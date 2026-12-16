//! Every query of `solr/cases.rs` against the documents real Riak indexed,
//! compared with what real Riak answered.

use std::sync::Arc;
use twin_model::{Doc, FieldDef, FieldType, Schema, Value};
use twin_query::{SearchError, compile, parse_value};

#[path = "solr/cases.rs"]
mod cases;

pub enum Expected {
    Ids(&'static [&'static str]),
    /// Status and Solr's message. Syntax errors are compared on status only.
    Error(u16, &'static str),
    /// Real Solr runs it; the twin refuses it.
    NotImplemented,
}

/// 2026-12-15T09:00:00Z, the day the answers were recorded.
const NOW_MS: i64 = 1_797_325_200_000;

fn def(name: &str, ty: FieldType, multi_valued: bool) -> FieldDef {
    FieldDef {
        name: name.into(),
        ty,
        multi_valued,
        indexed: true,
        stored: true,
        required: false,
    }
}

/// The schema `qry_s` used on the real server.
fn schema() -> Schema {
    use FieldType::*;
    let mut fields = vec![
        def("type", Str, false),
        def("repair_stage", Str, false),
        def("detail_depot_id", Str, false),
        def("detail_rushed", Bool, false),
        def("depot_list", Str, true),
    ];
    for f in ["_yz_id", "_yz_rk", "_yz_rt", "_yz_rb"] {
        fields.push(def(f, Str, false));
    }
    for f in ["_yz_ed", "_yz_pn", "_yz_fpn", "_yz_vtag", "_yz_err"] {
        fields.push(FieldDef {
            stored: false,
            ..def(f, Str, false)
        });
    }
    let mut ignored = def("*", Ignored, true);
    ignored.indexed = false;
    ignored.stored = false;
    let dynamic = vec![
        def("*_id", Str, false),
        def("*_int", Int, false),
        def("*_str", Str, false),
        def("*_bool", Bool, false),
        def("*_ts", Int, false),
        def("*_dt", Date, false),
        def("*_dts", Date, true),
        ignored,
    ];
    Schema::new("qry_s".into(), fields, dynamic, "_yz_id".into())
}

fn docs(schema: &Schema) -> Vec<Arc<Doc>> {
    cases::DOCS
        .iter()
        .map(|(key, fields)| {
            let mut doc = Doc::default();
            for (name, raw) in fields.iter() {
                let ty = schema.field(name).unwrap().ty;
                if ty != FieldType::Ignored {
                    doc.push(name, parse_value(raw, ty, NOW_MS).unwrap());
                }
            }
            doc.push("_yz_rk", Value::Str((*key).into()));
            doc.push("_yz_rb", Value::Str("qry_b".into()));
            doc.push("_yz_rt", Value::Str("default".into()));
            Arc::new(doc)
        })
        .collect()
}

fn run(schema: &Schema, docs: &[Arc<Doc>], q: &str) -> Result<Vec<String>, SearchError> {
    let m = compile(q, schema, NOW_MS)?;
    let mut ids: Vec<String> = docs
        .iter()
        .filter(|d| m.matches(d))
        .map(|d| match &d.values("_yz_rk")[0] {
            Value::Str(s) => s.to_string(),
            v => panic!("{v:?}"),
        })
        .collect();
    ids.sort();
    Ok(ids)
}

#[test]
fn same_answers_as_riak() {
    let schema = schema();
    let docs = docs(&schema);
    let mut failures = Vec::new();
    for (q, expected) in cases::CASES {
        let got = run(&schema, &docs, q);
        let ok = match (expected, &got) {
            (Expected::Ids(ids), Ok(got)) => got == ids,
            (Expected::Error(status, msg), Err(e)) => {
                e.status == *status
                    && if msg.starts_with("org.apache.solr.search.SyntaxError") {
                        e.msg.starts_with("org.apache.solr.search.SyntaxError")
                    } else {
                        e.msg == *msg
                    }
            }
            (Expected::NotImplemented, Err(e)) => {
                e.status == 400 && e.msg.starts_with("not implemented by the twin")
            }
            _ => false,
        };
        if !ok {
            let want = match expected {
                Expected::Ids(ids) => format!("{ids:?}"),
                Expected::Error(s, m) => format!("{s} {m}"),
                Expected::NotImplemented => "not implemented".into(),
            };
            failures.push(format!("{q:?}\n    want {want}\n    got  {got:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases::CASES.len(),
        failures.join("\n")
    );
}

#[test]
fn empty_query_matches_nothing() {
    let schema = schema();
    assert_eq!(run(&schema, &docs(&schema), ""), Ok(vec![]));
}

/// Measured: 1024 clauses in one group pass, 1025 are refused.
#[test]
fn boolean_clause_limit() {
    let schema = schema();
    let docs = docs(&schema);
    let list = |n: usize| {
        let values: Vec<String> = (1..=n).map(|i| i.to_string()).collect();
        format!("detail_depot_id:({} OR 100)", values.join(" OR "))
    };
    assert_eq!(
        run(&schema, &docs, &list(1023)).unwrap(),
        ["d1", "d10", "d2", "d3", "d4"]
    );
    let err = run(&schema, &docs, &list(1024)).unwrap_err();
    assert_eq!(err.status, 400);
    assert!(err.msg.ends_with("too many boolean clauses"), "{}", err.msg);
}

#[test]
fn deep_nesting_is_refused() {
    let schema = schema();
    let q = format!("{}type:a{}", "(".repeat(100_000), ")".repeat(100_000));
    assert_eq!(compile(&q, &schema, NOW_MS).unwrap_err().status, 400);
    let q = format!("{}type:a{}", "(".repeat(50), ")".repeat(50));
    assert!(compile(&q, &schema, NOW_MS).is_ok());
}
