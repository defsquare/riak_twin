//! Flat JSON documents with the fields of [`crate::schema`] and a small set of values, so that generated
//! queries match often. Some documents lack fields, some hold empty strings, and a few are
//! refused by Solr (bad date, bad int, two values in a single-valued field).

use rand::prelude::*;
use serde_json::{Map, Value, json};

use crate::schema::{Index, Kind};

pub const STATES: &[&str] = &[
    "to_be_checked",
    "sold",
    "canceled",
    "allocated",
    "fulfilled",
    "deleted",
    "expired",
    "Sold",
    "paint_ordered",
    "parts_held_main_warehouse",
    "in progress",
];

/// Dates far from the time of a run (2026-12), so that `NOW` and its date math with offsets
/// up to two years never fall between two documents.
pub const DATES: &[&str] = &[
    "2019-01-01T00:00:00Z",
    "2019-06-15T12:30:00Z",
    "2019-12-31T23:59:59Z",
    "2020-02-29T08:00:00Z",
    "2020-07-14T10:00:00.5Z",
    "2021-01-01T00:00:00Z",
    "2021-03-04T05:06:07.123Z",
    "2021-11-11T11:11:11Z",
    "2022-01-01T00:00:00Z",
    "2022-06-30T23:00:00Z",
    "2022-06-30T23:00:00.001Z",
    "2023-05-05T05:05:05Z",
    "2023-12-01T00:00:00Z",
    "2030-01-01T00:00:00Z",
    "2031-08-20T16:45:00Z",
    "2035-12-31T23:59:59.999Z",
];

pub const INTS: &[i64] = &[-5, 0, 1, 7, 42, 100, 2_000_000_000];

/// Values of a string field, shared by the documents and the query generator.
pub fn pool(field: &str) -> &'static [&'static str] {
    match field {
        "repair_stage" => STATES,
        "type" => &["line", "Line", "frame", "a", "b"],
        "detail_depot_id" | "detail_sourcing_target_depot_id" => {
            &["100", "200", "0100", "300", "1000"]
        }
        "detail_rider_id" => &["c1", "c2", "c3", "C1", "c-4", "c 5", ""],
        "detail_ticket_id" => &[
            "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12",
        ],
        "detail_public_status_id" => &["stage1", "stage2", "stage3", "stage6", "stage7", "stage8"],
        "detail_opened_by_id" => &["u1", "u2", "u3", "U1"],
        "detail_opened_by_name" => &["Ann", "ann", "Bob Lee", "Zoë"],
        "detail_docket_number" => &["REF-001", "ref-002", "REF 003", "a:b", "REF-0010", "x/y"],
        "detail_part_family_id" => &["M1", "M2", "M3"],
        "detail_part_code_id" | "detail_part_code" => {
            &["abc", "Abc", "ABC", "part+1", "é1", "x(1)"]
        }
        "detail_sourcing_kind_id" => &["kind1", "kind2", "kind7"],
        "detail_sourcing_target_depot_label" => &["Paris", "paris", "Lyon Part-Dieu", "Zürich"],
        "detail_depot_country" => &["FR", "fr", "JP", "US"],
        "detail_region_group" => &["G1", "G2"],
        "detail_part_chosen_stock" => &["in_depot", "central", "none"],
        "detail_frame_model" => &["Roadster", "Tourer 25", "M1"],
        "detail_frame_styles" => &["road", "city", "Road"],
        "detail_frame_sizes" => &["25", "30", "35", "S", "M"],
        "detail_frame_paints" => &["red", "blue", "gold", "Red"],
        "detail_frame_tubings" => &["steel", "carbon"],
        "detail_frame_trims" => &["gold", "chrome"],
        "detail_frame_closing_reason_id" => &["reason1", "reason2", "reason3"],
        "detail_frame_grade" => &["hot", "cold", "Hot"],
        "detail_process" => &["powder", "spray", "POWDER"],
        "detail_paint_order_id" => &["po1", "po2", "po3", "po-4"],
        "note_str" => &["alpha", "beta", "alpha beta", "Ω"],
        _ => &["v1", "v2"],
    }
}

/// A document to put under `key`.
pub struct Doc {
    pub key: String,
    pub body: Value,
}

const SPECIAL_KEYS: &[&str] = &["a b", "x+y", "k;1", "é1", "UP1", "q/1"];

pub fn documents(index: Index, count: usize, seed: u64) -> Vec<Doc> {
    let mut rng = StdRng::seed_from_u64(seed ^ (index.base().len() as u64 * 0x9e37));
    (0..count)
        .map(|i| {
            let key = match SPECIAL_KEYS.get(i) {
                Some(k) if i % 2 == 0 || index == Index::RepairLines => {
                    format!("{}{k}", index.key_prefix())
                }
                _ => format!("{}{:04}", index.key_prefix(), i),
            };
            Doc {
                key,
                body: document(index, &mut rng),
            }
        })
        .collect()
}

fn document(index: Index, rng: &mut StdRng) -> Value {
    let mut doc = Map::new();
    for field in index.fields() {
        if !rng.random_bool(0.85) {
            continue;
        }
        let value = match field.kind {
            Kind::Str if field.multi => {
                let n = rng.random_range(0..=3);
                let values: Vec<&str> = pool(field.name).sample(rng, n).copied().collect();
                json!(values)
            }
            Kind::Str => {
                if rng.random_bool(0.04) {
                    json!("")
                } else {
                    json!(pool(field.name).choose(rng).unwrap())
                }
            }
            Kind::Bool => match rng.random_range(0..20) {
                0 => json!("true"),
                1 => json!("false"),
                2 => json!("1"),
                3 => json!("yes"),
                n => json!(n % 2 == 0),
            },
            Kind::Int => {
                let n = *INTS.choose(rng).unwrap();
                if rng.random_bool(0.1) {
                    json!(n.to_string())
                } else {
                    json!(n)
                }
            }
            Kind::Date if field.multi => {
                let n = rng.random_range(1..=3);
                json!(DATES.sample(rng, n).copied().collect::<Vec<_>>())
            }
            Kind::Date => json!(DATES.choose(rng).unwrap()),
        };
        doc.insert(field.name.into(), value);
    }
    // Fields the schema drops, and a nested object (the stock extractor joins keys with '.').
    if rng.random_bool(0.2) {
        doc.insert("unknown_field".into(), json!("dropped"));
        doc.insert("detail".into(), json!({"depot_id": "9", "flag_bool": true}));
    }
    if index == Index::PaintJobs && rng.random_bool(0.3) {
        doc.insert("detail_step_log_stage_id".into(), json!("ignored"));
    }
    // A few documents Solr refuses: the put succeeds but the document is not indexed.
    match rng.random_range(0..100) {
        0 => {
            doc.insert("detail_received_dt".into(), json!("not a date"));
        }
        1 => {
            doc.insert("detail_received_dt".into(), json!("2021-01-01"));
        }
        2 => {
            doc.insert("repair_stage".into(), json!(["sold", "canceled"]));
        }
        3 => {
            doc.insert("received_date_int".into(), json!("abc"));
        }
        _ => {}
    }
    Value::Object(doc)
}
