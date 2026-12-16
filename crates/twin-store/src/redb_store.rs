use crate::{IndexDef, Object, Props, Store, Tombstone, add_checked};
use redb::{
    Database, ReadTransaction, ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction,
};
use std::collections::BTreeMap;

type Key<'a> = (&'a str, &'a str);

/// (bucket, key) to an encoded [`Object`], see [`encode`].
const OBJECTS: TableDefinition<Key, &[u8]> = TableDefinition::new("objects");
/// (bucket, key) to (version, deleted_ms).
const TOMBSTONES: TableDefinition<Key, (u64, i64)> = TableDefinition::new("tombstones");
/// Bucket to its properties as a JSON object.
const PROPS: TableDefinition<&str, &str> = TableDefinition::new("props");
const COUNTERS: TableDefinition<Key, i64> = TableDefinition::new("counters");
const SCHEMAS: TableDefinition<&str, &[u8]> = TableDefinition::new("schemas");
/// Index name to (created_ms, schema name, schema XML).
const INDEXES: TableDefinition<&str, (i64, &str, &[u8])> = TableDefinition::new("indexes");

pub struct RedbStore {
    db: Database,
}

impl RedbStore {
    pub fn open(dir: &std::path::Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let db = Database::create(dir.join("riak-twin.redb"))?;
        let store = RedbStore { db };
        // Tables must exist for read transactions to open them.
        store.write(|_| Ok(()))?;
        Ok(store)
    }

    /// Runs `f` in a write transaction and commits it. Commits are durable
    /// (redb's default `Durability::Immediate`).
    fn write<T>(
        &self,
        f: impl FnOnce(&WriteTransaction) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let txn = self.db.begin_write()?;
        create_tables(&txn)?;
        let value = f(&txn)?;
        txn.commit()?;
        Ok(value)
    }

    fn read(&self) -> anyhow::Result<ReadTransaction> {
        Ok(self.db.begin_read()?)
    }
}

fn create_tables(txn: &WriteTransaction) -> anyhow::Result<()> {
    txn.open_table(OBJECTS)?;
    txn.open_table(TOMBSTONES)?;
    txn.open_table(PROPS)?;
    txn.open_table(COUNTERS)?;
    txn.open_table(SCHEMAS)?;
    txn.open_table(INDEXES)?;
    Ok(())
}

/// version (8 bytes), modified_ms (8), content type length (4), content type, body.
fn encode(o: &Object) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(20 + o.content_type.len() + o.body.len());
    bytes.extend_from_slice(&o.version.to_be_bytes());
    bytes.extend_from_slice(&o.modified_ms.to_be_bytes());
    bytes.extend_from_slice(&(o.content_type.len() as u32).to_be_bytes());
    bytes.extend_from_slice(o.content_type.as_bytes());
    bytes.extend_from_slice(&o.body);
    bytes
}

fn decode(bytes: &[u8]) -> anyhow::Result<Object> {
    let corrupt = || anyhow::anyhow!("corrupt object record");
    let version = u64::from_be_bytes(bytes.get(0..8).ok_or_else(corrupt)?.try_into()?);
    let modified_ms = i64::from_be_bytes(bytes.get(8..16).ok_or_else(corrupt)?.try_into()?);
    let ct_len = u32::from_be_bytes(bytes.get(16..20).ok_or_else(corrupt)?.try_into()?) as usize;
    let content_type = bytes.get(20..20 + ct_len).ok_or_else(corrupt)?;
    Ok(Object {
        version,
        content_type: String::from_utf8(content_type.to_vec())?,
        body: bytes[20 + ct_len..].to_vec(),
        modified_ms,
    })
}

fn object_version(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes[0..8].try_into().expect("8 bytes"))
}

/// Calls `f` for each (key, value) of one bucket, in key order.
fn each_in_bucket<V: redb::Value + 'static>(
    table: &impl ReadableTable<Key<'static>, V>,
    bucket: &str,
    mut f: impl FnMut(&str, V::SelfType<'_>) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    for entry in table.range((bucket, "")..)? {
        let (k, v) = entry?;
        let (b, key) = k.value();
        if b != bucket {
            break;
        }
        f(key, v.value())?;
    }
    Ok(())
}

impl Store for RedbStore {
    fn get(&self, bucket: &str, key: &str) -> anyhow::Result<Option<Object>> {
        let txn = self.read()?;
        let table = txn.open_table(OBJECTS)?;
        table
            .get((bucket, key))?
            .map(|v| decode(v.value()))
            .transpose()
    }

    fn put(
        &self,
        bucket: &str,
        key: &str,
        content_type: &str,
        body: &[u8],
        now_ms: i64,
    ) -> anyhow::Result<Object> {
        self.write(|txn| {
            let mut objects = txn.open_table(OBJECTS)?;
            let mut tombstones = txn.open_table(TOMBSTONES)?;
            let previous = match objects.get((bucket, key))? {
                Some(v) => object_version(v.value()),
                None => tombstones.get((bucket, key))?.map_or(0, |t| t.value().0),
            };
            tombstones.remove((bucket, key))?;
            let object = Object {
                version: previous + 1,
                content_type: content_type.to_owned(),
                body: body.to_vec(),
                modified_ms: now_ms,
            };
            objects.insert((bucket, key), encode(&object).as_slice())?;
            Ok(object)
        })
    }

    fn delete(&self, bucket: &str, key: &str, now_ms: i64) -> anyhow::Result<Option<Tombstone>> {
        self.write(|txn| {
            let mut objects = txn.open_table(OBJECTS)?;
            let Some(version) = objects
                .remove((bucket, key))?
                .map(|v| object_version(v.value()))
            else {
                return Ok(None);
            };
            let tombstone = Tombstone {
                version: version + 1,
                deleted_ms: now_ms,
            };
            txn.open_table(TOMBSTONES)?
                .insert((bucket, key), (tombstone.version, tombstone.deleted_ms))?;
            Ok(Some(tombstone))
        })
    }

    fn tombstone(&self, bucket: &str, key: &str) -> anyhow::Result<Option<Tombstone>> {
        let txn = self.read()?;
        let table = txn.open_table(TOMBSTONES)?;
        Ok(table.get((bucket, key))?.map(|v| {
            let (version, deleted_ms) = v.value();
            Tombstone {
                version,
                deleted_ms,
            }
        }))
    }

    fn keys(&self, bucket: &str) -> anyhow::Result<Vec<String>> {
        let txn = self.read()?;
        let mut keys = Vec::new();
        each_in_bucket(&txn.open_table(OBJECTS)?, bucket, |k, _| {
            keys.push(k.to_owned());
            Ok(())
        })?;
        Ok(keys)
    }

    fn deleted_since(&self, bucket: &str, since_ms: i64) -> anyhow::Result<Vec<String>> {
        let txn = self.read()?;
        let mut keys = Vec::new();
        each_in_bucket(
            &txn.open_table(TOMBSTONES)?,
            bucket,
            |k, (_, deleted_ms)| {
                if deleted_ms >= since_ms {
                    keys.push(k.to_owned());
                }
                Ok(())
            },
        )?;
        Ok(keys)
    }

    fn for_each(&self, bucket: &str, f: &mut dyn FnMut(&str, Object)) -> anyhow::Result<()> {
        let txn = self.read()?;
        each_in_bucket(&txn.open_table(OBJECTS)?, bucket, |k, v| {
            f(k, decode(v)?);
            Ok(())
        })
    }

    fn props(&self, bucket: &str) -> anyhow::Result<Props> {
        let txn = self.read()?;
        let table = txn.open_table(PROPS)?;
        match table.get(bucket)? {
            Some(v) => Ok(serde_json::from_str(v.value())?),
            None => Ok(Props::new()),
        }
    }

    fn set_props(&self, bucket: &str, props: Props) -> anyhow::Result<()> {
        self.write(|txn| {
            let mut table = txn.open_table(PROPS)?;
            let mut all: Props = match table.get(bucket)? {
                Some(v) => serde_json::from_str(v.value())?,
                None => Props::new(),
            };
            all.extend(props);
            table.insert(bucket, serde_json::to_string(&all)?.as_str())?;
            Ok(())
        })
    }

    fn reset_props(&self, bucket: &str) -> anyhow::Result<()> {
        self.write(|txn| {
            txn.open_table(PROPS)?.remove(bucket)?;
            Ok(())
        })
    }

    fn all_props(&self) -> anyhow::Result<Vec<(String, Props)>> {
        let txn = self.read()?;
        let table = txn.open_table(PROPS)?;
        let mut all = Vec::new();
        for entry in table.iter()? {
            let (k, v) = entry?;
            all.push((k.value().to_owned(), serde_json::from_str(v.value())?));
        }
        Ok(all)
    }

    fn counter(&self, bucket: &str, name: &str) -> anyhow::Result<Option<i64>> {
        let txn = self.read()?;
        Ok(txn
            .open_table(COUNTERS)?
            .get((bucket, name))?
            .map(|v| v.value()))
    }

    fn add_to_counter(&self, bucket: &str, name: &str, delta: i64) -> anyhow::Result<i64> {
        self.write(|txn| {
            let mut table = txn.open_table(COUNTERS)?;
            let current = table.get((bucket, name))?.map_or(0, |v| v.value());
            let value = add_checked(bucket, name, current, delta)?;
            table.insert((bucket, name), value)?;
            Ok(value)
        })
    }

    fn counters(&self, bucket: &str) -> anyhow::Result<Vec<String>> {
        let txn = self.read()?;
        let mut names = Vec::new();
        each_in_bucket(&txn.open_table(COUNTERS)?, bucket, |k, _| {
            names.push(k.to_owned());
            Ok(())
        })?;
        Ok(names)
    }

    fn schema(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let txn = self.read()?;
        Ok(txn
            .open_table(SCHEMAS)?
            .get(name)?
            .map(|v| v.value().to_vec()))
    }

    fn put_schema(&self, name: &str, xml: &[u8]) -> anyhow::Result<()> {
        self.write(|txn| {
            txn.open_table(SCHEMAS)?.insert(name, xml)?;
            Ok(())
        })
    }

    fn indexes(&self) -> anyhow::Result<BTreeMap<String, IndexDef>> {
        let txn = self.read()?;
        let table = txn.open_table(INDEXES)?;
        let mut all = BTreeMap::new();
        for entry in table.iter()? {
            let (k, v) = entry?;
            let (created_ms, schema, xml) = v.value();
            let index = IndexDef {
                schema: schema.to_owned(),
                schema_xml: xml.to_vec(),
                created_ms,
            };
            all.insert(k.value().to_owned(), index);
        }
        Ok(all)
    }

    fn put_index(&self, name: &str, index: &IndexDef) -> anyhow::Result<()> {
        self.write(|txn| {
            let value = (
                index.created_ms,
                index.schema.as_str(),
                index.schema_xml.as_slice(),
            );
            txn.open_table(INDEXES)?.insert(name, value)?;
            Ok(())
        })
    }

    fn delete_index(&self, name: &str) -> anyhow::Result<()> {
        self.write(|txn| {
            txn.open_table(INDEXES)?.remove(name)?;
            Ok(())
        })
    }

    fn reset(&self) -> anyhow::Result<()> {
        self.write(|txn| {
            txn.delete_table(OBJECTS)?;
            txn.delete_table(TOMBSTONES)?;
            txn.delete_table(PROPS)?;
            txn.delete_table(COUNTERS)?;
            txn.delete_table(SCHEMAS)?;
            txn.delete_table(INDEXES)?;
            create_tables(txn)
        })
    }
}
