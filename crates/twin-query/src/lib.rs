//! Solr's query language: parsing, and matching a query against a document.
//! Pure: no I/O, the clock is an argument.
//!
//! The parser is Solr 4.10.4's default ("lucene") parser as Riak 2.2.3 runs it:
//! default operator `OR`, no default field, at most 1024 clauses per group.
//! What real Solr accepts but the twin does not implement (regular expressions,
//! fuzzy and proximity searches, local parameters, `_query_`, wildcards on
//! numbers and dates) is a 400 error starting with "not implemented by the twin".

mod node;
mod parse;
mod wildcard;

use twin_model::{Doc, FieldType, Schema, Value};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{msg}")]
pub struct SearchError {
    /// HTTP status, also Solr's error code.
    pub status: u16,
    pub msg: String,
}

impl SearchError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        SearchError {
            status: 400,
            msg: msg.into(),
        }
    }
}

/// Solr's `maxBooleanClauses` in Riak's stock `solrconfig.xml`.
pub const MAX_BOOLEAN_CLAUSES: usize = 1024;

/// A query ready to run on every document: fields resolved, wildcards and dates
/// compiled once.
#[derive(Debug)]
pub struct Matcher {
    root: node::Node,
}

/// `q` is the decoded parameter. An empty `q` matches nothing.
pub fn compile(q: &str, schema: &Schema, now_ms: i64) -> Result<Matcher, SearchError> {
    compile_with_max_clauses(q, schema, now_ms, MAX_BOOLEAN_CLAUSES)
}

/// [`compile`] with another limit on the clauses of one group, for a cluster
/// whose `maxBooleanClauses` was raised.
pub fn compile_with_max_clauses(
    q: &str,
    schema: &Schema,
    now_ms: i64,
    max_clauses: usize,
) -> Result<Matcher, SearchError> {
    if q.is_empty() {
        return Ok(Matcher {
            root: node::Node::Nothing,
        });
    }
    let root = parse::Parser::new(q, schema, now_ms, max_clauses).parse()?;
    Ok(Matcher { root })
}

impl Matcher {
    pub fn matches(&self, doc: &Doc) -> bool {
        self.root.matches(doc)
    }
}

/// Parses a value as Solr does in a query, date math included (`NOW-7DAY`):
/// `twin_index::parse_value` with the query-time messages and statuses.
///
/// Errors are Solr's: `Invalid Number: x`, `Invalid Date String:'x'`. A boolean
/// is true when the text starts with `1`, `t` or `T`, false otherwise.
pub fn parse_value(text: &str, ty: FieldType, now_ms: i64) -> Result<Value, SearchError> {
    Ok(match ty {
        FieldType::Str => Value::Str(text.into()),
        FieldType::Int => Value::Int(
            twin_index::parse_int(text)
                .ok_or_else(|| SearchError::bad_request(format!("Invalid Number: {text}")))?,
        ),
        FieldType::Date => Value::Date(parse::parse_date(text, now_ms)?),
        FieldType::Bool => Value::Bool(twin_index::parse_bool(text)),
        FieldType::Ignored => {
            return Err(SearchError::bad_request("an ignored field has no value"));
        }
    })
}
