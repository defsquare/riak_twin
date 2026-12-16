//! The store plus the search indexes, kept up to date `--index-delay` after
//! each write, like Riak's soft commits.

use parking_lot::{Mutex, RwLock};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use twin_index::{Extractor, Extractors, SchemaError, Table};
use twin_model::{Doc, Schema};
use twin_store::{IndexDef, Object, Props, Store, Tombstone};

/// The `search_index` value that means "no index".
pub const DONT_INDEX: &str = "_dont_index_";

/// A property of the twin's own, kept with the bucket's: when `search_index`
/// last changed. Properties starting with `_twin` are never shown.
const SEARCH_INDEX_SET_MS: &str = "_twin_search_index_set_ms";

fn search_index(props: &Props) -> Option<&str> {
    props.get("search_index").and_then(|v| v.as_str())
}

pub struct Index {
    pub name: String,
    pub schema_name: String,
    pub table: RwLock<Table>,
    pub created_ms: i64,
}

impl Index {
    fn new(name: String, def: IndexDef, schema: Schema) -> Index {
        Index {
            name,
            schema_name: def.schema,
            table: RwLock::new(Table::new(Arc::new(schema))),
            created_ms: def.created_ms,
        }
    }
}

enum Change {
    Put { content_type: String, body: Vec<u8> },
    Delete,
}

struct Job {
    due: Instant,
    generation: u64,
    index: Arc<Index>,
    bucket: String,
    key: String,
    change: Change,
}

pub struct Engine {
    pub store: Arc<dyn Store>,
    pub extractors: Arc<Extractors>,
    indexes: RwLock<BTreeMap<String, Arc<Index>>>,
    delay: Duration,
    /// Held across a store write and the queuing of its index job, so that
    /// jobs are queued in write order.
    writes: Mutex<mpsc::Sender<Job>>,
    /// Bumped by a reset: jobs queued before it are dropped.
    generation: Arc<AtomicU64>,
}

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("Schema {0} does not exist")]
    UnknownSchema(String),
    /// The schema was stored but cannot make an index (Solr fails to load it).
    #[error("{0}")]
    Schema(String),
    #[error("Can't delete index with associate buckets [{}]", .0.iter().map(|b| format!("<<\"{b}\">>")).collect::<Vec<_>>().join(","))]
    InUse(Vec<String>),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl Engine {
    /// Loads the indexes and indexes every object of the buckets that use one.
    pub fn start(
        store: Arc<dyn Store>,
        extractors: Extractors,
        delay: Duration,
    ) -> anyhow::Result<Arc<Engine>> {
        let (sender, receiver) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let extractors = Arc::new(extractors);
        let engine = Arc::new(Engine {
            store,
            extractors: extractors.clone(),
            indexes: RwLock::new(BTreeMap::new()),
            delay,
            writes: Mutex::new(sender),
            generation: generation.clone(),
        });
        engine.load()?;
        std::thread::Builder::new()
            .name("indexer".into())
            .spawn(move || run_jobs(receiver, &*extractors, &generation))?;
        Ok(engine)
    }

    /// Riak indexes an object only when it is written while its bucket points
    /// to an existing index: neither setting `search_index` on a bucket nor
    /// re-creating an index indexes the objects already there. The rebuild keeps
    /// to that with the write times.
    fn load(&self) -> anyhow::Result<()> {
        let mut indexes = BTreeMap::new();
        for (name, def) in self.store.indexes()? {
            match twin_index::parse_schema(&def.schema_xml) {
                Ok(schema) => {
                    drop(indexes.insert(name.clone(), Arc::new(Index::new(name, def, schema))))
                }
                Err(e) => tracing::error!(index = %name, "cannot load index: {e}"),
            }
        }
        for (bucket, props) in self.store.all_props()? {
            let Some(index) = search_index(&props).and_then(|name| indexes.get(name)) else {
                continue;
            };
            let since = index.created_ms.max(
                props
                    .get(SEARCH_INDEX_SET_MS)
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
            );
            let mut table = index.table.write();
            let schema = table.schema.clone();
            let (mut indexed, mut older) = (0, 0);
            self.store.for_each(&bucket, &mut |key, object| {
                if object.modified_ms < since {
                    older += 1;
                    return;
                }
                let doc = document(
                    &*self.extractors,
                    &schema,
                    &index.name,
                    &bucket,
                    key,
                    &object.content_type,
                    &object.body,
                );
                apply(&mut table, &bucket, key, doc);
                indexed += 1;
            })?;
            tracing::info!(index = %index.name, %bucket, indexed, older, "indexed at start (older objects were written before the bucket used the index)");
        }
        *self.indexes.write() = indexes;
        Ok(())
    }

    pub fn index(&self, name: &str) -> Option<Arc<Index>> {
        self.indexes.read().get(name).cloned()
    }

    pub fn indexes(&self) -> Vec<Arc<Index>> {
        self.indexes.read().values().cloned().collect()
    }

    /// Creates an index; does nothing if it exists, whatever its schema (as Riak).
    pub fn create_index(&self, name: &str, schema_name: &str) -> Result<(), IndexError> {
        let mut indexes = self.indexes.write();
        if indexes.contains_key(name) {
            return Ok(());
        }
        let xml = self
            .store
            .schema(schema_name)?
            .ok_or_else(|| IndexError::UnknownSchema(schema_name.to_owned()))?;
        let schema = twin_index::parse_schema(&xml).map_err(|e| match e {
            SchemaError::Solr(_) => IndexError::Schema(e.solr_body(name, schema_name)),
            // Refused when the schema was stored; possible only for an older store.
            _ => IndexError::Schema(e.to_string()),
        })?;
        let def = IndexDef {
            schema: schema_name.to_owned(),
            schema_xml: xml,
            created_ms: crate::now_ms(),
        };
        self.store.put_index(name, &def)?;
        indexes.insert(
            name.to_owned(),
            Arc::new(Index::new(name.to_owned(), def, schema)),
        );
        Ok(())
    }

    pub fn delete_index(&self, name: &str) -> Result<(), IndexError> {
        let mut indexes = self.indexes.write();
        let users: Vec<String> = self
            .store
            .all_props()?
            .into_iter()
            .filter(|(_, props)| search_index(props) == Some(name))
            .map(|(bucket, _)| bucket)
            .collect();
        if !users.is_empty() {
            return Err(IndexError::InUse(users));
        }
        self.store.delete_index(name)?;
        indexes.remove(name);
        Ok(())
    }

    /// The index a bucket's writes go to.
    fn bucket_index(&self, bucket: &str) -> anyhow::Result<Option<Arc<Index>>> {
        let props = self.store.props(bucket)?;
        Ok(search_index(&props).and_then(|name| self.index(name)))
    }

    /// Sets bucket properties, noting when `search_index` changes.
    pub fn set_props(&self, bucket: &str, mut props: Props) -> anyhow::Result<()> {
        let _writes = self.writes.lock();
        let current = self.store.props(bucket)?;
        if props.contains_key("search_index") && search_index(&props) != search_index(&current) {
            props.insert(SEARCH_INDEX_SET_MS.to_owned(), crate::now_ms().into());
        }
        self.store.set_props(bucket, props)
    }

    pub fn put(
        &self,
        bucket: &str,
        key: &str,
        content_type: &str,
        body: &[u8],
    ) -> anyhow::Result<Object> {
        let sender = self.writes.lock();
        let object = self
            .store
            .put(bucket, key, content_type, body, crate::now_ms())?;
        if let Some(index) = self.bucket_index(bucket)? {
            let change = Change::Put {
                content_type: content_type.to_owned(),
                body: body.to_vec(),
            };
            self.queue(&sender, index, bucket, key, change);
        }
        Ok(object)
    }

    pub fn delete(&self, bucket: &str, key: &str) -> anyhow::Result<Option<Tombstone>> {
        let sender = self.writes.lock();
        let tombstone = self.store.delete(bucket, key, crate::now_ms())?;
        if tombstone.is_some()
            && let Some(index) = self.bucket_index(bucket)?
        {
            self.queue(&sender, index, bucket, key, Change::Delete);
        }
        Ok(tombstone)
    }

    fn queue(
        &self,
        sender: &mpsc::Sender<Job>,
        index: Arc<Index>,
        bucket: &str,
        key: &str,
        change: Change,
    ) {
        let job = Job {
            due: Instant::now() + self.delay,
            generation: self.generation.load(Ordering::SeqCst),
            index,
            bucket: bucket.to_owned(),
            key: key.to_owned(),
            change,
        };
        if sender.send(job).is_err() {
            tracing::error!("indexer thread is gone: {bucket}/{key} not indexed");
        }
    }

    /// Empties the store and the indexes; drops pending index jobs.
    pub fn reset(&self) -> anyhow::Result<()> {
        let _writes = self.writes.lock();
        let mut indexes = self.indexes.write();
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.store.reset()?;
        indexes.clear();
        Ok(())
    }
}

/// Jobs arrive in write order with a constant delay, so their due times are in
/// order too: waiting for the first one never delays the others.
fn run_jobs(receiver: mpsc::Receiver<Job>, extractor: &dyn Extractor, generation: &AtomicU64) {
    for job in receiver {
        let wait = job.due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        if job.generation != generation.load(Ordering::SeqCst) {
            continue;
        }
        let doc = match &job.change {
            Change::Put { content_type, body } => {
                let schema = job.index.table.read().schema.clone();
                document(
                    extractor,
                    &schema,
                    &job.index.name,
                    &job.bucket,
                    &job.key,
                    content_type,
                    body,
                )
            }
            Change::Delete => None,
        };
        apply(&mut job.index.table.write(), &job.bucket, &job.key, doc);
    }
}

/// The document an object gives, or `None` if it stays out of the index, as
/// Riak drops a whole document for one bad value while the write succeeds.
fn document(
    extractor: &dyn Extractor,
    schema: &Schema,
    index: &str,
    bucket: &str,
    key: &str,
    content_type: &str,
    body: &[u8],
) -> Option<Doc> {
    let indexing = twin_index::index_object(extractor, schema, bucket, key, content_type, body);
    if let Some(e) = &indexing.extract_error {
        tracing::warn!(%index, %bucket, %key, %content_type, "{e}");
    }
    match indexing.doc {
        Ok(doc) => Some(doc),
        Err(reason) => {
            tracing::warn!(%index, %bucket, %key, "document kept out of the index: {reason}");
            None
        }
    }
}

fn apply(table: &mut Table, bucket: &str, key: &str, doc: Option<Doc>) {
    match doc {
        Some(doc) => table.put(bucket, key, doc),
        None => table.remove(bucket, key),
    }
}
