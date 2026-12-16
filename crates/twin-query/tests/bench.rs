//! Scan time over 100 000 documents of about 20 fields. Run with
//! `cargo test --release -p twin-query --test bench -- --ignored --nocapture`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use twin_model::{Doc, FieldDef, FieldType, Schema, Value};
use twin_query::compile_with_max_clauses;

const DOCS: usize = 100_000;
const NOW_MS: i64 = 1_797_325_200_000;
const DAY_MS: i64 = 86_400_000;

fn schema() -> Schema {
    let def = |name: &str, ty, multi_valued| FieldDef {
        name: name.into(),
        ty,
        multi_valued,
        indexed: true,
        stored: true,
        required: false,
    };
    let fields = [
        "type",
        "repair_stage",
        "detail_depot_id",
        "_yz_id",
        "_yz_rk",
        "_yz_rt",
        "_yz_rb",
    ]
    .into_iter()
    .map(|f| def(f, FieldType::Str, false))
    .chain([
        def("depot_list", FieldType::Str, true),
        def("detail_rushed", FieldType::Bool, false),
    ])
    .collect();
    let dynamic = vec![
        def("*_id", FieldType::Str, false),
        def("*_int", FieldType::Int, false),
        def("*_str", FieldType::Str, false),
        def("*_dt", FieldType::Date, false),
        FieldDef {
            indexed: false,
            stored: false,
            ..def("*", FieldType::Ignored, true)
        },
    ];
    Schema::new("bench".into(), fields, dynamic, "_yz_id".into())
}

fn docs() -> Vec<Arc<Doc>> {
    let mut names: HashMap<String, Arc<str>> = HashMap::new();
    let s = |v: String| Value::Str(v.into());
    (0..DOCS)
        .map(|i| {
            let mut d = Doc::default();
            let key = format!("REQ{:07}X{}", i * 7919 % 10_000_000, i % 13);
            d.push("_yz_id", s(format!("1*default*bucket*{key}*{}", i % 64)));
            d.push("_yz_rk", s(key));
            d.push("_yz_rt", s("default".into()));
            d.push("_yz_rb", s("bucket".into()));
            d.push("type", s(["a", "b", "c", "d"][i % 4].into()));
            d.push("repair_stage", s(format!("state_{}", i % 12)));
            d.push("detail_depot_id", s(format!("{}", 100 + i % 900)));
            d.push("detail_ticket_id", s(format!("r{i}")));
            d.push("detail_rider_id", s(format!("c{}", i / 3)));
            d.push("detail_public_status_id", s(format!("S{:02}", i % 10)));
            d.push("detail_docket_number", s(format!("INT-{i:08}")));
            d.push("detail_frame_grade", s(format!("q{}", i % 7)));
            d.push("detail_rushed", Value::Bool(i % 5 == 0));
            d.push(
                "detail_received_dt",
                Value::Date(NOW_MS - (i as i64 % 400) * DAY_MS),
            );
            d.push("changed_dt", Value::Date(NOW_MS - (i as i64 % 90) * DAY_MS));
            d.push("n_int", Value::Int(i as i32 % 1000));
            d.push("label_str", s(format!("Label number {i} for the bench")));
            for k in 0..3 {
                d.push("depot_list", s(format!("{}", 100 + (i + k * 31) % 900)));
            }
            // As `twin_index::Table::put` does: one name per field for all documents.
            d.share_names(|n| {
                names
                    .entry(n.to_owned())
                    .or_insert_with(|| n.into())
                    .clone()
            });
            Arc::new(d)
        })
        .collect()
}

fn time(name: &str, q: &str, schema: &Schema, docs: &[Arc<Doc>]) {
    let start = Instant::now();
    let m = compile_with_max_clauses(q, schema, NOW_MS, usize::MAX).unwrap();
    let compiled = start.elapsed();
    let mut runs: Vec<(Duration, usize)> = (0..7)
        .map(|_| {
            let start = Instant::now();
            let n = docs.iter().filter(|d| m.matches(d)).count();
            (start.elapsed(), n)
        })
        .collect();
    runs.sort();
    let (median, n) = runs[runs.len() / 2];
    println!("{name:<28} compile {compiled:>10.2?}  scan median {median:>9.2?}  ({n} matches)");
}

#[test]
#[ignore]
fn scan_100k() {
    let schema = schema();
    let docs = docs();
    println!(
        "{} documents of {} fields",
        docs.len(),
        docs[0].fields().count()
    );
    time(
        "typical",
        "type:(a OR b) AND repair_stage:(state_1 OR state_2 OR state_5) AND -detail_depot_id:(100 OR 200) \
         AND detail_received_dt:[NOW-30DAYS TO NOW] AND (detail_rider_id:(c1) OR (*:* -detail_rider_id:*))",
        &schema,
        &docs,
    );
    time("all", "*:*", &schema, &docs);
    time("leading wildcard", "_yz_rk:*0042*", &schema, &docs);
    time(
        "two wildcards and a term",
        "(detail_docket_number:*0042* OR _yz_rk:*0042*) AND detail_public_status_id:stage3",
        &schema,
        &docs,
    );
    let list: Vec<String> = (0..5000).map(|i| format!("r{}", i * 17)).collect();
    time(
        "5000-value list",
        &format!("detail_ticket_id:({})", list.join(" OR ")),
        &schema,
        &docs,
    );
}
