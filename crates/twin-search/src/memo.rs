//! The sorted matches of recent paged queries. Without them a cursor walk, or
//! `start` paging, matches and sorts the whole index again for every page:
//! 500 pages of 200 over 100 000 documents took 30 s.

use std::sync::{Arc, Mutex};
use twin_model::{Doc, Schema};

/// How many queries are kept, for walks running side by side.
const KEEP: usize = 4;

pub struct Sorted {
    schema: Schema,
    /// The index as it was. Holding the documents keeps their addresses from
    /// being reused, so the same pointers mean the same documents.
    docs: Vec<Arc<Doc>>,
    q: String,
    sort: String,
    /// The matches, as indices into `docs`, in sort order.
    pub order: Vec<usize>,
}

static RECENT: Mutex<Vec<Arc<Sorted>>> = Mutex::new(Vec::new());

/// A query whose matches can depend on the clock is never kept.
fn cacheable(q: &str, sort: &str) -> bool {
    !sort.is_empty() && !q.contains("NOW")
}

/// The kept matches of the same query over the very same documents.
pub fn find(schema: &Schema, docs: &[Arc<Doc>], q: &str, sort: &str) -> Option<Arc<Sorted>> {
    if !cacheable(q, sort) {
        return None;
    }
    let candidates: Vec<Arc<Sorted>> = RECENT
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.q == q && s.sort == sort)
        .cloned()
        .collect();
    candidates.into_iter().find(|s| {
        s.docs.len() == docs.len()
            && s.docs.iter().zip(docs).all(|(a, b)| Arc::ptr_eq(a, b))
            && s.schema == *schema
    })
}

pub fn keep(schema: &Schema, docs: &[Arc<Doc>], q: &str, sort: &str, order: Vec<usize>) {
    if !cacheable(q, sort) {
        return;
    }
    let sorted = Sorted {
        schema: schema.clone(),
        docs: docs.to_vec(),
        q: q.into(),
        sort: sort.into(),
        order,
    };
    let mut recent = RECENT.lock().unwrap();
    recent.retain(|s| !(s.q == q && s.sort == sort && s.schema.name == schema.name));
    recent.insert(0, Arc::new(sorted));
    recent.truncate(KEEP);
}
