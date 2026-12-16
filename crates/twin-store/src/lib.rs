//! Durable state: objects, bucket properties, counters, schemas, index definitions.
//! Two implementations behind one trait: memory only, and a `redb` file.

use std::collections::BTreeMap;
use std::sync::Arc;

mod memory;
mod redb_store;

#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    /// Increases by one at every write of this key, also across a delete.
    pub version: u64,
    pub content_type: String,
    /// Exactly the bytes the client sent.
    pub body: Vec<u8>,
    /// Milliseconds since the epoch.
    pub modified_ms: i64,
}

/// What remains of a deleted key. Riak keeps a tombstone for a few seconds
/// after a delete; the store keeps it for good, so that versions keep growing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tombstone {
    /// The version of the delete itself: one more than the deleted object's.
    pub version: u64,
    pub deleted_ms: i64,
}

/// A search index. Riak copies the schema into the core when the index is
/// created: replacing the schema afterwards does not change the index.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexDef {
    pub schema: String,
    /// The schema's XML when the index was created.
    pub schema_xml: Vec<u8>,
    pub created_ms: i64,
}

/// Properties explicitly set on a bucket, by name. Absent means the Riak default.
pub type Props = BTreeMap<String, serde_json::Value>;

pub trait Store: Send + Sync {
    fn get(&self, bucket: &str, key: &str) -> anyhow::Result<Option<Object>>;
    /// Returns the stored object, with its new version.
    fn put(
        &self,
        bucket: &str,
        key: &str,
        content_type: &str,
        body: &[u8],
        now_ms: i64,
    ) -> anyhow::Result<Object>;
    /// Replaces the object by a tombstone. Returns `None` if the key did not exist.
    fn delete(&self, bucket: &str, key: &str, now_ms: i64) -> anyhow::Result<Option<Tombstone>>;
    /// The tombstone of a key that is currently deleted.
    fn tombstone(&self, bucket: &str, key: &str) -> anyhow::Result<Option<Tombstone>>;
    /// Live keys, in byte order.
    fn keys(&self, bucket: &str) -> anyhow::Result<Vec<String>>;
    /// Keys deleted at or after `since_ms`, in byte order.
    fn deleted_since(&self, bucket: &str, since_ms: i64) -> anyhow::Result<Vec<String>>;
    /// Calls `f` for every object of a bucket, without loading them all at once.
    fn for_each(&self, bucket: &str, f: &mut dyn FnMut(&str, Object)) -> anyhow::Result<()>;

    fn props(&self, bucket: &str) -> anyhow::Result<Props>;
    /// Merges `props` into the ones already set.
    fn set_props(&self, bucket: &str, props: Props) -> anyhow::Result<()>;
    fn reset_props(&self, bucket: &str) -> anyhow::Result<()>;
    /// Every bucket that has at least one property set.
    fn all_props(&self) -> anyhow::Result<Vec<(String, Props)>>;

    fn counter(&self, bucket: &str, name: &str) -> anyhow::Result<Option<i64>>;
    /// Atomic. Creates the counter if needed; returns the new value. Fails on overflow.
    fn add_to_counter(&self, bucket: &str, name: &str, delta: i64) -> anyhow::Result<i64>;
    /// Counter names of a bucket, in byte order.
    fn counters(&self, bucket: &str) -> anyhow::Result<Vec<String>>;

    fn schema(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>>;
    fn put_schema(&self, name: &str, xml: &[u8]) -> anyhow::Result<()>;

    fn indexes(&self) -> anyhow::Result<BTreeMap<String, IndexDef>>;
    fn put_index(&self, name: &str, index: &IndexDef) -> anyhow::Result<()>;
    fn delete_index(&self, name: &str) -> anyhow::Result<()>;

    /// Empties everything.
    fn reset(&self) -> anyhow::Result<()>;
}

pub fn in_memory() -> Arc<dyn Store> {
    Arc::new(memory::MemoryStore::default())
}

/// Opens or creates the store in `dir`. A write is on disk when the call returns.
pub fn open(dir: &std::path::Path) -> anyhow::Result<Arc<dyn Store>> {
    Ok(Arc::new(redb_store::RedbStore::open(dir)?))
}

fn add_checked(bucket: &str, name: &str, value: i64, delta: i64) -> anyhow::Result<i64> {
    value
        .checked_add(delta)
        .ok_or_else(|| anyhow::anyhow!("counter {bucket}/{name} would overflow 64 bits"))
}

#[cfg(test)]
mod tests;
