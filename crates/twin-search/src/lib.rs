//! Everything around the query itself: parameters, sorting, paging, cursors,
//! facets, grouping and the response body. No I/O, the clock is an argument.
//! The only state is a memo of the sorted matches of recent paged queries
//! (see `memo`), which never changes an answer.

mod facets;
mod groups;
mod memo;
mod params;
mod response;
mod sort;

use facets::Facets;
use groups::Grouping;
use params::Params;
use response::{FieldList, term_json};
use serde_json::{Map, Value, json};
use sort::{Clause, Key, Keys};
use std::sync::Arc;
use twin_model::{Doc, Schema};
pub use twin_query::SearchError;

/// Runs one `/search/query/{index}` request. `params` are the decoded query
/// parameters in the order received, repeated names included. Returns the whole
/// response body: `responseHeader`, `response` or `grouped`, `facet_counts`,
/// `nextCursorMark`. Must not depend on the order of `docs` except for ties.
pub fn search(
    schema: &Schema,
    docs: &[Arc<Doc>],
    params: &[(String, String)],
    now_ms: i64,
) -> Result<serde_json::Value, SearchError> {
    let params = Params::new(params)?;
    let q = params.first("q").unwrap_or("");
    search_with(schema, docs, &params, || {
        let matcher = twin_query::compile(q, schema, now_ms)?;
        Ok(move |doc: &Doc| matcher.matches(doc))
    })
}

/// [`search`] with the query compiler as an argument, for tests.
fn search_with<F: Fn(&Doc) -> bool>(
    schema: &Schema,
    docs: &[Arc<Doc>],
    params: &Params,
    compile: impl FnOnce() -> Result<F, SearchError>,
) -> Result<serde_json::Value, SearchError> {
    let (q, sort) = (
        params.first("q").unwrap_or(""),
        params.first("sort").unwrap_or(""),
    );
    if let Some(memo) = memo::find(schema, docs, q, sort) {
        return execute(schema, docs, params, Source::Memo(memo));
    }
    // Solr parses `q` before any other parameter, so its errors come first.
    let matches = compile()?;
    execute(schema, docs, params, Source::Query(&matches))
}

/// The body Riak returns with a [`SearchError`].
pub fn error_body(error: &SearchError, params: &[(String, String)]) -> serde_json::Value {
    json!({
        "responseHeader": {"status": error.status, "QTime": 0, "params": params::echo_raw(params)},
        "error": {"msg": error.msg, "code": error.status},
    })
}

fn bad_request(msg: impl Into<String>) -> SearchError {
    SearchError {
        status: 400,
        msg: msg.into(),
    }
}

fn server_error(msg: impl Into<String>) -> SearchError {
    SearchError {
        status: 500,
        msg: msg.into(),
    }
}

/// What the twin refuses rather than answer differently from Solr.
fn not_implemented(what: impl std::fmt::Display) -> SearchError {
    bad_request(format!("not implemented by the twin: {what}"))
}

/// A validated request, everything but `q`.
struct Plan {
    start: i32,
    /// Never negative: Solr returns no document for a negative `rows`.
    rows: i32,
    /// `None`: no `sort`, Solr orders by score; the twin keeps the index order.
    sort: Option<Vec<Clause>>,
    fl: FieldList,
    cursor: Option<Cursor>,
    grouping: Option<Grouping>,
    facets: Option<Facets>,
}

struct Cursor {
    given: String,
    /// `None` for `*`.
    after: Option<Vec<Option<twin_model::Value>>>,
}

impl Plan {
    /// Validation in the order Solr runs it, so that the first error is the same.
    fn new(params: &Params, schema: &Schema) -> Result<Plan, SearchError> {
        let start = params.int("start", 0)?;
        let rows = params.int("rows", 10)?;
        let sort = match params.first("sort") {
            None | Some("") => None,
            Some(spec) => Some(sort::parse(spec, schema)?),
        };
        let cursor = match params.first("cursorMark") {
            None => None,
            Some(given) => {
                let clauses = sort.as_deref().unwrap_or_default();
                let tie_breaker = clauses.iter().any(
                    |c| matches!(&c.key, Key::Field { name, .. } if *name == schema.unique_key),
                );
                if !tie_breaker {
                    return Err(bad_request(
                        "Cursor functionality requires a sort containing a uniqueKey field tie breaker",
                    ));
                }
                if start != 0 {
                    return Err(bad_request("Cursor functionality requires start=0"));
                }
                let after = if given == "*" {
                    None
                } else {
                    Some(sort::parse_mark(given, clauses)?)
                };
                Some(Cursor {
                    given: given.to_string(),
                    after,
                })
            }
        };
        let grouping = Grouping::new(params, schema, cursor.is_some())?;
        let facets = Facets::new(params, schema)?;
        let fl = FieldList::new(params, schema)?;
        if start < 0 {
            // NullPointerException while merging shard results in Solr.
            return Err(server_error("java.lang.NullPointerException"));
        }
        if i64::from(start) + i64::from(rows) >= i64::from(i32::MAX) {
            return Err(server_error("java.lang.NegativeArraySizeException"));
        }
        if let Some(grouping) = &grouping {
            grouping.check()?;
        }
        Ok(Plan {
            start,
            rows: rows.max(0),
            sort,
            fl,
            cursor,
            grouping,
            facets,
        })
    }

    /// Solr computes scores, and adds `maxScore`, when it sorts by score or
    /// returns it.
    fn scores(&self) -> bool {
        self.fl.score
            || self
                .sort
                .as_ref()
                .is_none_or(|s| s.iter().any(|c| c.key == Key::Score))
    }

    fn window(&self, len: usize) -> (usize, usize) {
        let start = self.start as usize;
        (start, start.saturating_add(self.rows as usize).min(len))
    }
}

/// Where the matching documents come from.
enum Source<'f> {
    /// The compiled query.
    Query(&'f dyn Fn(&Doc) -> bool),
    /// The sorted matches kept from an earlier page of the same query.
    Memo(Arc<memo::Sorted>),
}

/// Everything after parsing `q`.
fn execute(
    schema: &Schema,
    docs: &[Arc<Doc>],
    params: &Params,
    source: Source,
) -> Result<Value, SearchError> {
    let plan = Plan::new(params, schema)?;
    let clauses = plan.sort.as_deref().unwrap_or_default();
    // Indices into `docs`; `sorted` when they are in sort order.
    let (mut found, mut sorted) = match source {
        Source::Memo(memo) => (memo.order.clone(), true),
        Source::Query(matches) => (
            (0..docs.len())
                .filter(|&i| matches(&docs[i]))
                .collect::<Vec<_>>(),
            false,
        ),
    };
    let mut matched: Vec<&Doc> = found.iter().map(|&i| &*docs[i]).collect();
    // A cursor walk or `start` paging asks for the next page of the same query
    // again and again: sort every match once and keep the order.
    let pages = plan.cursor.is_some() || plan.start > 0;
    if !sorted && pages && plan.sort.is_some() && plan.grouping.is_none() {
        let order =
            Keys::new(clauses, &matched).page((0..matched.len()).collect(), 0, matched.len());
        found = order.iter().map(|&i| found[i]).collect();
        matched = found.iter().map(|&i| &*docs[i]).collect();
        let (q, sort) = (
            params.first("q").unwrap_or(""),
            params.first("sort").unwrap_or(""),
        );
        memo::keep(schema, docs, q, sort, found.clone());
        sorted = true;
    }
    let render = |doc: &Doc| plan.fl.render(doc, schema);
    let max_score = |found: usize| Value::from(if found > 0 { 1.0 } else { 0.0 });

    let mut body = Map::new();
    body.insert(
        "responseHeader".into(),
        json!({"status": 0, "QTime": 0, "params": params.echo()}),
    );
    if let Some(grouping) = &plan.grouping {
        let ordered = if sorted {
            (0..matched.len()).collect()
        } else {
            Keys::new(clauses, &matched).page((0..matched.len()).collect(), 0, matched.len())
        };
        if grouping.main {
            let groups = grouping.groups(&grouping.fields[0], &matched, &ordered);
            let (start, end) = plan.window(groups.len());
            let docs: Vec<Value> = groups
                .get(start..end)
                .unwrap_or_default()
                .iter()
                .flat_map(|g| &g.docs)
                .map(|&i| render(matched[i]))
                .collect();
            let mut response = json!({"numFound": matched.len(), "start": plan.start});
            if plan.scores() && !matched.is_empty() {
                response["maxScore"] = max_score(1);
            }
            response["docs"] = Value::Array(docs);
            body.insert("response".into(), response);
        } else {
            let mut grouped = Map::new();
            for field in &grouping.fields {
                let groups = grouping.groups(field, &matched, &ordered);
                let (start, end) = plan.window(groups.len());
                let list: Vec<Value> = groups
                    .get(start..end)
                    .unwrap_or_default()
                    .iter()
                    .map(|g| {
                        let mut doclist = json!({"numFound": g.count, "start": 0});
                        if plan.scores() {
                            doclist["maxScore"] = max_score(1);
                        }
                        doclist["docs"] = g.docs.iter().map(|&i| render(matched[i])).collect();
                        json!({"groupValue": g.value.map_or(Value::Null, term_json), "doclist": doclist})
                    })
                    .collect();
                grouped.insert(
                    field.name.clone(),
                    json!({"matches": matched.len(), "groups": list}),
                );
            }
            body.insert("grouped".into(), Value::Object(grouped));
        }
    } else {
        let mark = match &plan.cursor {
            Some(Cursor {
                after: Some(mark), ..
            }) => Some(mark.iter().map(Option::as_ref).collect::<Vec<_>>()),
            _ => None,
        };
        let page: Vec<&Doc> = if sorted {
            let first = match &mark {
                Some(mark) => {
                    matched.partition_point(|doc| !Keys::new(clauses, &[doc]).after(0, mark))
                }
                None => plan.start as usize,
            };
            let end = first.saturating_add(plan.rows as usize).min(matched.len());
            matched.get(first..end).unwrap_or_default().to_vec()
        } else {
            let keys = Keys::new(clauses, &matched);
            let mut candidates: Vec<usize> = (0..matched.len()).collect();
            if let Some(mark) = &mark {
                candidates.retain(|&i| keys.after(i, mark));
            }
            let (start, end) = plan.window(candidates.len());
            let page = match plan.sort {
                Some(_) => keys.page(candidates, start, end),
                None => candidates.get(start..end).unwrap_or_default().to_vec(),
            };
            page.into_iter().map(|i| matched[i]).collect()
        };
        let mut response = json!({"numFound": matched.len(), "start": plan.start});
        if plan.scores() {
            response["maxScore"] = max_score(matched.len());
        }
        response["docs"] = page.iter().map(|doc| render(doc)).collect();
        body.insert("response".into(), response);
        if let Some(cursor) = &plan.cursor {
            // At the end the mark given comes back, which is how clients stop.
            let next = match page.last() {
                Some(last) => Keys::new(clauses, &[*last]).mark(0),
                None => cursor.given.clone(),
            };
            body.insert("nextCursorMark".into(), Value::from(next));
        }
    }
    if let Some(facets) = &plan.facets {
        body.insert("facet_counts".into(), facets.counts(&matched, docs, &found));
    }
    Ok(Value::Object(body))
}

#[cfg(test)]
mod bench;
#[cfg(test)]
mod tests;
