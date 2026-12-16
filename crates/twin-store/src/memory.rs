use crate::{IndexDef, Object, Props, Store, Tombstone, add_checked};
use std::collections::BTreeMap;
use std::sync::Mutex;

type Key = (String, String);

#[derive(Default)]
struct Inner {
    objects: BTreeMap<Key, Object>,
    tombstones: BTreeMap<Key, Tombstone>,
    props: BTreeMap<String, Props>,
    counters: BTreeMap<Key, i64>,
    schemas: BTreeMap<String, Vec<u8>>,
    indexes: BTreeMap<String, IndexDef>,
}

#[derive(Default)]
pub struct MemoryStore {
    inner: Mutex<Inner>,
}

impl MemoryStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn key(bucket: &str, key: &str) -> Key {
    (bucket.to_owned(), key.to_owned())
}

/// The entries of one bucket in a map keyed by (bucket, key).
fn in_bucket<'a, V>(
    map: &'a BTreeMap<Key, V>,
    bucket: &'a str,
) -> impl Iterator<Item = (&'a str, &'a V)> + 'a {
    map.range(key(bucket, "")..)
        .take_while(move |((b, _), _)| b == bucket)
        .map(|((_, k), v)| (k.as_str(), v))
}

impl Store for MemoryStore {
    fn get(&self, bucket: &str, k: &str) -> anyhow::Result<Option<Object>> {
        Ok(self.lock().objects.get(&key(bucket, k)).cloned())
    }

    fn put(
        &self,
        bucket: &str,
        k: &str,
        content_type: &str,
        body: &[u8],
        now_ms: i64,
    ) -> anyhow::Result<Object> {
        let mut inner = self.lock();
        let id = key(bucket, k);
        let tombstone = inner.tombstones.remove(&id);
        let previous = match (inner.objects.get(&id), tombstone) {
            (Some(o), _) => o.version,
            (None, Some(t)) => t.version,
            (None, None) => 0,
        };
        let object = Object {
            version: previous + 1,
            content_type: content_type.to_owned(),
            body: body.to_vec(),
            modified_ms: now_ms,
        };
        inner.objects.insert(id, object.clone());
        Ok(object)
    }

    fn delete(&self, bucket: &str, k: &str, now_ms: i64) -> anyhow::Result<Option<Tombstone>> {
        let mut inner = self.lock();
        let id = key(bucket, k);
        let Some(object) = inner.objects.remove(&id) else {
            return Ok(None);
        };
        let tombstone = Tombstone {
            version: object.version + 1,
            deleted_ms: now_ms,
        };
        inner.tombstones.insert(id, tombstone);
        Ok(Some(tombstone))
    }

    fn tombstone(&self, bucket: &str, k: &str) -> anyhow::Result<Option<Tombstone>> {
        Ok(self.lock().tombstones.get(&key(bucket, k)).copied())
    }

    fn keys(&self, bucket: &str) -> anyhow::Result<Vec<String>> {
        Ok(in_bucket(&self.lock().objects, bucket)
            .map(|(k, _)| k.to_owned())
            .collect())
    }

    fn deleted_since(&self, bucket: &str, since_ms: i64) -> anyhow::Result<Vec<String>> {
        Ok(in_bucket(&self.lock().tombstones, bucket)
            .filter(|(_, t)| t.deleted_ms >= since_ms)
            .map(|(k, _)| k.to_owned())
            .collect())
    }

    fn for_each(&self, bucket: &str, f: &mut dyn FnMut(&str, Object)) -> anyhow::Result<()> {
        // Copy first: `f` may take its time, and must not run under the lock.
        let objects: Vec<(String, Object)> = in_bucket(&self.lock().objects, bucket)
            .map(|(k, o)| (k.to_owned(), o.clone()))
            .collect();
        for (k, o) in objects {
            f(&k, o);
        }
        Ok(())
    }

    fn props(&self, bucket: &str) -> anyhow::Result<Props> {
        Ok(self.lock().props.get(bucket).cloned().unwrap_or_default())
    }

    fn set_props(&self, bucket: &str, props: Props) -> anyhow::Result<()> {
        self.lock()
            .props
            .entry(bucket.to_owned())
            .or_default()
            .extend(props);
        Ok(())
    }

    fn reset_props(&self, bucket: &str) -> anyhow::Result<()> {
        self.lock().props.remove(bucket);
        Ok(())
    }

    fn all_props(&self) -> anyhow::Result<Vec<(String, Props)>> {
        Ok(self
            .lock()
            .props
            .iter()
            .map(|(b, p)| (b.clone(), p.clone()))
            .collect())
    }

    fn counter(&self, bucket: &str, name: &str) -> anyhow::Result<Option<i64>> {
        Ok(self.lock().counters.get(&key(bucket, name)).copied())
    }

    fn add_to_counter(&self, bucket: &str, name: &str, delta: i64) -> anyhow::Result<i64> {
        let mut inner = self.lock();
        let value = inner.counters.entry(key(bucket, name)).or_insert(0);
        *value = add_checked(bucket, name, *value, delta)?;
        Ok(*value)
    }

    fn counters(&self, bucket: &str) -> anyhow::Result<Vec<String>> {
        Ok(in_bucket(&self.lock().counters, bucket)
            .map(|(k, _)| k.to_owned())
            .collect())
    }

    fn schema(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.lock().schemas.get(name).cloned())
    }

    fn put_schema(&self, name: &str, xml: &[u8]) -> anyhow::Result<()> {
        self.lock().schemas.insert(name.to_owned(), xml.to_vec());
        Ok(())
    }

    fn indexes(&self) -> anyhow::Result<BTreeMap<String, IndexDef>> {
        Ok(self.lock().indexes.clone())
    }

    fn put_index(&self, name: &str, index: &IndexDef) -> anyhow::Result<()> {
        self.lock().indexes.insert(name.to_owned(), index.clone());
        Ok(())
    }

    fn delete_index(&self, name: &str) -> anyhow::Result<()> {
        self.lock().indexes.remove(name);
        Ok(())
    }

    fn reset(&self) -> anyhow::Result<()> {
        *self.lock() = Inner::default();
        Ok(())
    }
}
