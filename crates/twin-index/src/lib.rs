//! Schemas, field extraction and the in-memory table of documents of one index.

mod erlang;
mod extract;
mod schema;
mod value;

pub use erlang::{ERLANG_TERM, FlatErlangExtractor};
pub use extract::{ExtractError, Extractor, Extractors, StockExtractor, extract_json, media_type};
pub use schema::{SchemaError, parse_schema};
pub use value::{ValueError, format_date, parse_bool, parse_date, parse_int, parse_value};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use twin_model::{Doc, FieldType, Schema};

/// The partition in `_yz_id`. Riak puts the object's ring partition there;
/// the twin has one node and no ring.
pub const PARTITION: u32 = 1;

/// Why a document was kept out of the index. The write itself succeeds.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct Rejected(pub String);

/// What a put does to the index, as Riak 2.2.3 does it.
#[derive(Debug)]
pub struct Indexing {
    /// The document, or why Solr refuses it (the object is then not indexed).
    pub doc: Result<Doc, Rejected>,
    /// Set when extraction failed or is not supported; worth logging. After
    /// [`ExtractError::Failed`], the document has only its `_yz_*` fields and
    /// `_yz_err`, as in Riak.
    pub extract_error: Option<ExtractError>,
}

/// Extracts the fields of an object and builds its document.
pub fn index_object(
    extractor: &dyn Extractor,
    schema: &Schema,
    bucket: &str,
    key: &str,
    content_type: &str,
    body: &[u8],
) -> Indexing {
    match extractor.extract(content_type, body) {
        Ok(fields) => Indexing {
            doc: build_doc(schema, bucket, key, fields),
            extract_error: None,
        },
        Err(error @ ExtractError::Failed(_)) => Indexing {
            doc: build_doc(
                schema,
                bucket,
                key,
                vec![("_yz_err".to_owned(), "1".to_owned())],
            ),
            extract_error: Some(error),
        },
        Err(error) => Indexing {
            doc: Err(Rejected(error.to_string())),
            extract_error: Some(error),
        },
    }
}

/// Types the extracted pairs with the schema and adds the `_yz_*` fields.
/// `NOW` in a date is the current time.
pub fn build_doc(
    schema: &Schema,
    bucket: &str,
    key: &str,
    extracted: Vec<(String, String)>,
) -> Result<Doc, Rejected> {
    build_doc_at(
        schema,
        bucket,
        key,
        extracted,
        jiff::Timestamp::now().as_millisecond(),
    )
}

/// [`build_doc`] with `NOW` given, in milliseconds since the epoch.
///
/// Solr refuses the whole document when a field matches nothing in the
/// schema, when a single-valued field gets several values (ignored fields
/// included), when a value does not parse (see [`parse_value`]), or when a
/// required field is missing. An extracted field named like a `_yz_*` field
/// adds a second value to it.
pub fn build_doc_at(
    schema: &Schema,
    bucket: &str,
    key: &str,
    mut extracted: Vec<(String, String)>,
    now_ms: i64,
) -> Result<Doc, Rejected> {
    let id = format!("1*default*{bucket}*{key}*{PARTITION}");
    let reject = |message: String| Rejected(format!("[doc={id}] {message}"));
    extracted.extend([
        ("_yz_id".to_owned(), id.clone()),
        ("_yz_rk".to_owned(), key.to_owned()),
        ("_yz_rt".to_owned(), "default".to_owned()),
        ("_yz_rb".to_owned(), bucket.to_owned()),
    ]);

    // Solr groups the values of a field, in the order of its first occurrence.
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for (name, value) in extracted {
        match positions.get(&name) {
            Some(&i) => groups[i].1.push(value),
            None => {
                positions.insert(name.clone(), groups.len());
                groups.push((name, vec![value]));
            }
        }
    }

    let mut doc = Doc::default();
    for (name, values) in groups {
        let def = schema
            .field(&name)
            .ok_or_else(|| reject(format!("unknown field '{name}'")))?;
        if !def.multi_valued && values.len() > 1 {
            return Err(reject(format!(
                "multiple values encountered for non multiValued field {name}: [{}]",
                values.join(", ")
            )));
        }
        if def.ty == FieldType::Ignored {
            continue;
        }
        for text in values {
            let value = parse_value(&text, def.ty, now_ms)
                .map_err(|e| reject(format!("Error adding field '{name}'='{text}' msg={e}")))?;
            doc.push(&name, value);
        }
    }
    if let Some(f) = schema
        .fields
        .iter()
        .find(|f| f.required && doc.values(&f.name).is_empty())
    {
        return Err(reject(format!("missing required field: {}", f.name)));
    }
    Ok(doc)
}

/// The documents of one index. Not synchronised: the caller holds the lock.
/// The order of the documents is not significant: a removal moves the last
/// document into the hole. Between two writes, [`Table::docs`] gives the same
/// `Arc<Doc>`s in the same order; a replaced document keeps its position.
pub struct Table {
    pub schema: Arc<Schema>,
    docs: Vec<Arc<Doc>>,
    /// One shared name per distinct field name of the documents.
    names: HashSet<Arc<str>>,
    /// The (bucket, key) of each document, in the order of `docs`.
    keys: Vec<(String, String)>,
    /// (bucket, key) to position in `docs`.
    positions: HashMap<(String, String), usize>,
}

impl Table {
    pub fn new(schema: Arc<Schema>) -> Self {
        Table {
            schema,
            docs: Vec::new(),
            names: HashSet::new(),
            keys: Vec::new(),
            positions: HashMap::new(),
        }
    }

    pub fn docs(&self) -> &[Arc<Doc>] {
        &self.docs
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    pub fn get(&self, bucket: &str, key: &str) -> Option<&Arc<Doc>> {
        let i = *self.positions.get(&(bucket.to_owned(), key.to_owned()))?;
        Some(&self.docs[i])
    }

    /// Adds or replaces a document. Its field names are replaced by names
    /// shared with the other documents of the table.
    pub fn put(&mut self, bucket: &str, key: &str, mut doc: Doc) {
        doc.share_names(|name| match self.names.get(name) {
            Some(shared) => shared.clone(),
            None => {
                let shared: Arc<str> = name.into();
                self.names.insert(shared.clone());
                shared
            }
        });
        let id = (bucket.to_owned(), key.to_owned());
        match self.positions.get(&id) {
            Some(&i) => self.docs[i] = Arc::new(doc),
            None => {
                self.positions.insert(id.clone(), self.docs.len());
                self.docs.push(Arc::new(doc));
                self.keys.push(id);
            }
        }
    }

    pub fn remove(&mut self, bucket: &str, key: &str) {
        let Some(i) = self.positions.remove(&(bucket.to_owned(), key.to_owned())) else {
            return;
        };
        self.docs.swap_remove(i);
        self.keys.swap_remove(i);
        if let Some(moved) = self.keys.get(i) {
            *self
                .positions
                .get_mut(moved)
                .expect("every key has a position") = i;
        }
    }

    pub fn clear(&mut self) {
        self.docs.clear();
        self.keys.clear();
        self.positions.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use twin_model::Value;

    // 2026-12-15T10:23:32.045Z
    const NOW: i64 = 1_797_330_212_045;

    fn default_schema() -> String {
        include_str!("../tests/fixtures/default_schema.xml").to_owned()
    }

    /// The `idx_typed` schema used for the measurements on Riak 2.2.3.
    fn typed() -> Schema {
        let fields = r#"<field name="req_s" type="string" required="true"/>
  <dynamicField name="*_i" type="int"/>
  <dynamicField name="*_is" type="int" multiValued="true"/>
  <dynamicField name="*_d" type="date"/>
  <dynamicField name="*_ds" type="date" multiValued="true"/>
  <dynamicField name="*_b" type="boolean"/>
  <dynamicField name="*_s" type="string"/>
  <dynamicField name="*_ss" type="string" multiValued="true"/>
  <dynamicField name="*_ig" type="ignored" multiValued="false"/>
  <dynamicField name="*_ni" type="int" indexed="false" stored="false"/>
  <!-- All of these fields"#;
        parse_schema(
            default_schema()
                .replacen("<!-- All of these fields", fields, 1)
                .as_bytes(),
        )
        .unwrap()
    }

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    fn doc(schema: &Schema, p: &[(&str, &str)]) -> Result<Doc, Rejected> {
        build_doc_at(schema, "b", "k", pairs(p), NOW)
    }

    fn rejected(schema: &Schema, p: &[(&str, &str)]) -> String {
        doc(schema, p).expect_err("should be rejected").0
    }

    #[test]
    fn adds_the_riak_fields() {
        let d = doc(&typed(), &[("req_s", "r")]).unwrap();
        let fields: Vec<_> = d
            .fields()
            .map(|(n, v)| (n.to_owned(), v.to_vec()))
            .collect();
        let s = |v: &str| vec![Value::Str(v.into())];
        assert_eq!(
            fields,
            [
                ("_yz_id".to_owned(), s("1*default*b*k*1")),
                ("_yz_rb".to_owned(), s("b")),
                ("_yz_rk".to_owned(), s("k")),
                ("_yz_rt".to_owned(), s("default")),
                ("req_s".to_owned(), s("r")),
            ]
        );
    }

    // Expected values: what Solr stored in `idx_typed` on Riak 2.2.3.
    #[test]
    fn values_are_typed() {
        let d = doc(
            &typed(),
            &[
                ("req_s", ""),
                ("x_s", ""),
                ("x_b", "tomato"),
                ("y_b", ""),
                ("x_i", "\u{661}\u{662}"),
                ("y_i", "+1"),
                ("x_d", "2026-01-01T00:00:00.1234Z"),
                ("y_d", "NOW/DAY"),
                ("x_ni", "notanint"),
                ("x_ig", "1"),
                ("other", "a"),
                ("other", "b"),
            ],
        )
        .unwrap();
        assert_eq!(d.values("x_s"), [Value::Str("".into())]);
        assert_eq!(d.values("x_b"), [Value::Bool(true)]);
        assert_eq!(d.values("y_b"), [Value::Bool(false)]);
        assert_eq!(d.values("x_i"), [Value::Int(12)]);
        assert_eq!(d.values("y_i"), [Value::Int(1)]);
        assert_eq!(d.values("x_d"), [Value::Date(1_767_225_600_123)]);
        assert_eq!(d.values("y_d"), [Value::Date(1_797_292_800_000)]);
        assert!(
            d.values("x_ni").is_empty()
                && d.values("x_ig").is_empty()
                && d.values("other").is_empty()
        );
    }

    #[test]
    fn multiple_values_keep_their_order() {
        // The extractor already reversed the JSON order: Solr keeps this one.
        let d = doc(
            &typed(),
            &[
                ("req_s", "r"),
                ("x_is", "1"),
                ("x_is", "3"),
                ("x_ss", "b"),
                ("x_ss", "a"),
            ],
        )
        .unwrap();
        assert_eq!(d.values("x_is"), [Value::Int(1), Value::Int(3)]);
        assert_eq!(
            d.values("x_ss"),
            [Value::Str("b".into()), Value::Str("a".into())]
        );
    }

    #[test]
    fn whole_document_rejected() {
        let s = typed();
        assert_eq!(
            rejected(&s, &[("req_s", "r"), ("x_s", "b"), ("x_s", "a")]),
            "[doc=1*default*b*k*1] multiple values encountered for non multiValued field x_s: [b, a]"
        );
        // Even in fields that are dropped.
        assert!(
            rejected(&s, &[("req_s", "r"), ("x_ig", "2"), ("x_ig", "1")]).contains("x_ig: [2, 1]")
        );
        assert!(
            rejected(&s, &[("req_s", "r"), ("x_ni", "2"), ("x_ni", "1")]).contains("x_ni: [2, 1]")
        );
        assert!(
            rejected(&s, &[("req_s", "r"), ("x_is", "1"), ("x_is", "x")]).contains("'x_is'='x'")
        );
        assert!(rejected(&s, &[("req_s", "r"), ("x_b", "true"), ("x_b", "false")]).contains("x_b"));
        assert_eq!(
            rejected(&s, &[("req_s", "r"), ("x_i", "")]),
            "[doc=1*default*b*k*1] Error adding field 'x_i'='' msg=For input string: \"\""
        );
        assert!(
            rejected(&s, &[("req_s", "r"), ("x_i", "2147483648")]).contains("For input string")
        );
        assert!(rejected(&s, &[("req_s", "r"), ("x_i", "1.0")]).contains("For input string"));
        assert!(rejected(&s, &[("req_s", "r"), ("x_d", "")]).contains("Invalid Date String:''"));
        assert!(
            rejected(&s, &[("req_s", "r"), ("x_d", "not a date")]).contains("Invalid Date String")
        );
        assert!(
            rejected(&s, &[("req_s", "r"), ("x_d", "2026-01-01")]).contains("Invalid Date String")
        );
        assert_eq!(
            rejected(&s, &[("x_s", "noreq")]),
            "[doc=1*default*b*k*1] missing required field: req_s"
        );
        assert!(rejected(&s, &[("req_s", "r"), ("req_s", "s")]).contains("req_s"));
        assert!(
            rejected(&s, &[("req_s", "r"), ("_yz_rk", "evil")]).contains("field _yz_rk: [evil, k]")
        );
        let no_catch_all =
            default_schema().replace("<dynamicField name=\"*\" type=\"ignored\"  />", "");
        let strict = parse_schema(no_catch_all.as_bytes()).unwrap();
        assert_eq!(
            rejected(&strict, &[("text", "hi")]),
            "[doc=1*default*b*k*1] unknown field 'text'"
        );
    }

    #[test]
    fn index_object_as_riak() {
        let s = typed();
        let json = br#"{"req_s":"r","x_is":["3","1"]}"#;
        let ok = index_object(&StockExtractor, &s, "b", "k", "application/json", json);
        assert!(ok.extract_error.is_none());
        assert_eq!(
            ok.doc.unwrap().values("x_is"),
            [Value::Int(1), Value::Int(3)]
        );

        let raw = parse_schema(default_schema().as_bytes()).unwrap();
        let failed = index_object(
            &StockExtractor,
            &raw,
            "b",
            "k",
            "application/json",
            b"{\"a\":",
        );
        assert!(matches!(
            failed.extract_error,
            Some(ExtractError::Failed(_))
        ));
        let d = failed.doc.unwrap();
        assert_eq!(d.values("_yz_err"), [Value::Str("1".into())]);
        assert_eq!(d.values("_yz_rk"), [Value::Str("k".into())]);

        // With a required field, the error document itself is refused.
        assert!(
            index_object(&StockExtractor, &s, "b", "k", "application/json", b"{")
                .doc
                .is_err()
        );

        let refused = index_object(&StockExtractor, &raw, "b", "k", "text/plain", b"\xff");
        assert!(refused.doc.is_err());
        let erlang = index_object(
            &StockExtractor,
            &raw,
            "b",
            "k",
            "application/x-erlang-binary",
            b"\x83a\x01",
        );
        assert_eq!(erlang.doc.unwrap().fields().count(), 4);
    }

    #[test]
    fn table_put_replace_remove() {
        let schema = Arc::new(typed());
        let mut t = Table::new(schema.clone());
        let d = |k: &str| doc(&schema, &[("req_s", k)]).unwrap();
        for k in ["a", "b", "c"] {
            t.put("bk", k, d(k));
        }
        t.put("bk", "b", d("b2"));
        assert_eq!(t.len(), 3);
        assert_eq!(
            t.get("bk", "b").unwrap().values("req_s"),
            [Value::Str("b2".into())]
        );
        t.remove("bk", "a");
        t.remove("bk", "missing");
        assert_eq!(t.len(), 2);
        assert!(t.get("bk", "a").is_none());
        // "c" moved into the hole and is still found.
        assert_eq!(
            t.get("bk", "c").unwrap().values("req_s"),
            [Value::Str("c".into())]
        );
        t.remove("bk", "c");
        t.remove("bk", "b");
        assert!(t.is_empty());
        t.put("other", "a", d("x"));
        t.put("other", "b", d("y"));
        assert_eq!(t.docs().len(), 2);
        let name = |doc: &Doc| {
            doc.fields()
                .find(|(n, _)| *n == "req_s")
                .unwrap()
                .0
                .as_ptr()
        };
        assert_eq!(name(&t.docs()[0]), name(&t.docs()[1]), "names are shared");
        t.clear();
        assert!(t.get("other", "a").is_none());
    }
}
