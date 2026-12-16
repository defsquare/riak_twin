//! Timings on 100 000 documents of 20 fields, everything after matching:
//! `cargo test --release -p twin-search -- --ignored --nocapture`.

use super::*;
use crate::tests::{doc, schema};
use std::time::Instant;
use twin_model::Value as V;

fn index(n: usize) -> Vec<Arc<Doc>> {
    let mut seed: u64 = 42;
    let mut next = move |m: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % m
    };
    let states = [
        "new",
        "sold",
        "canceled",
        "allocated",
        "shipped",
        "returned",
        "lost",
        "closed",
    ];
    let s = |t: String| V::Str(t.into());
    let mut names: std::collections::HashMap<String, Arc<str>> = std::collections::HashMap::new();
    (0..n)
        .map(|i| {
            let created = 1_700_000_000_000 + next(100_000_000) as i64 * 1000;
            let mut fields = vec![
                ("type", s(format!("t{}", next(5)))),
                ("repair_stage", s(states[next(8) as usize].to_string())),
                ("detail_depot_id", s(format!("{}", next(500)))),
                ("detail_ticket_id", s(format!("r{}", next(50_000)))),
                ("detail_rider_id", s(format!("c{}", next(20_000)))),
                ("detail_rushed", V::Bool(next(2) == 0)),
                ("detail_ready_bool", V::Bool(next(3) == 0)),
                ("detail_received_dt", V::Date(created)),
                ("changed_dt", V::Date(created + next(1_000_000) as i64)),
                ("n_int", V::Int(next(1000) as i32)),
                ("amount_int", V::Int(next(100_000) as i32)),
                ("label_str", s(format!("label {}", next(1000)))),
                ("channel_str", s(format!("ch{}", next(4)))),
                ("depot_list", s(format!("{}", next(500)))),
                ("depot_list", s(format!("{}", next(500)))),
                ("hidden", s(format!("h{}", next(10)))),
            ];
            if next(10) == 0 {
                fields.retain(|(name, _)| *name != "detail_received_dt");
            }
            let mut doc = Arc::unwrap_or_clone(doc(&format!("key{i:06}"), &fields));
            // As twin-index does: one shared name per distinct field.
            doc.share_names(|name| {
                names
                    .entry(name.to_string())
                    .or_insert_with(|| Arc::from(name))
                    .clone()
            });
            Arc::new(doc)
        })
        .collect()
}

fn time(label: &str, runs: u32, mut f: impl FnMut()) {
    f();
    let start = Instant::now();
    for _ in 0..runs {
        f();
    }
    println!(
        "{label}: {:.1} ms",
        start.elapsed().as_secs_f64() * 1000.0 / f64::from(runs)
    );
}

fn run(schema: &Schema, docs: &[Arc<Doc>], query: &str) -> Value {
    let mut list = vec![
        ("wt".to_string(), "json".to_string()),
        ("q".to_string(), "*:*".to_string()),
    ];
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap();
        list.push((k.to_string(), v.replace('+', " ")));
    }
    search_with(schema, docs, &Params::new(&list).unwrap(), || {
        Ok(|_: &Doc| true)
    })
    .unwrap()
}

#[test]
#[ignore]
fn timings_on_100_000_documents() {
    let schema = schema();
    let docs = index(100_000);
    time("reference: one field lookup in every document", 10, || {
        let n = docs
            .iter()
            .filter(|d| !d.values("_yz_id").is_empty())
            .count();
        assert_eq!(n, 100_000);
    });
    time("4-key sort, rows=50", 10, || {
        let body = run(
            &schema,
            &docs,
            "rows=50&fl=_yz_rk&sort=detail_received_dt+desc,detail_rushed+desc,detail_ready_bool+desc,_yz_rk+asc",
        );
        assert_eq!(body["response"]["docs"].as_array().unwrap().len(), 50);
    });
    time("rows=100000, fl=_yz_rk, sort=_yz_rk desc", 5, || {
        let body = run(&schema, &docs, "rows=100000&fl=_yz_rk&sort=_yz_rk+desc");
        assert_eq!(body["response"]["docs"].as_array().unwrap().len(), 100_000);
    });
    time("rows=100000, all fields, sort=_yz_rk desc", 2, || {
        run(&schema, &docs, "rows=100000&sort=_yz_rk+desc");
    });
    time("3 facets, mincount 0, limit -1", 5, || {
        run(
            &schema,
            &docs,
            "rows=0&facet=true&facet.field=detail_depot_id&facet.field=repair_stage&facet.field=detail_ticket_id&facet.mincount=0&facet.limit=-1&facet.sort=_yz_rk+desc",
        );
    });
    time("group.main on detail_ticket_id, rows=50", 5, || {
        run(
            &schema,
            &docs,
            "rows=50&fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.main=true",
        );
    });
    time(
        "cursor walk, rows=200, sort=_yz_id asc (500 pages)",
        1,
        || {
            let mut mark = "*".to_string();
            let mut seen = 0;
            loop {
                let body = run(
                    &schema,
                    &docs,
                    &format!("rows=200&fl=_yz_rk&sort=_yz_id+asc&cursorMark={mark}"),
                );
                let next = body["nextCursorMark"].as_str().unwrap().to_string();
                if next == mark {
                    break;
                }
                seen += body["response"]["docs"].as_array().unwrap().len();
                mark = next;
            }
            assert_eq!(seen, 100_000);
        },
    );
}
