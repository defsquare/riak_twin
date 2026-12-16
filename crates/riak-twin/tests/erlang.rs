//! Objects stored as Erlang terms, found through their fields. The extraction
//! rules are in `twin-index/src/erlang.rs`.

mod common;

use common::Server;
use eetf::{Atom, Binary, FixInteger, List, Term, Tuple};
use std::time::{Duration, Instant};

const ERLANG: &str = "application/x-erlang-binary";
const FRAME_ORDERS: &str = include_str!("../../twin-index/tests/fixtures/frame_orders.xml");
const PAINT_JOBS: &str = include_str!("../../twin-index/tests/fixtures/paint_jobs.xml");

fn atom(name: &str) -> Term {
    Atom::from(name).into()
}

fn bin(text: &str) -> Term {
    Binary::from(text.as_bytes()).into()
}

fn list(elements: Vec<Term>) -> Term {
    List::from(elements).into()
}

/// A map with atom keys, as a list of pairs.
fn atoms(pairs: Vec<(&str, Term)>) -> Term {
    list(
        pairs
            .into_iter()
            .map(|(k, v)| Tuple::from(vec![atom(k), v]).into())
            .collect(),
    )
}

/// A map with string keys.
fn strings(pairs: Vec<(&str, Term)>) -> Term {
    list(
        pairs
            .into_iter()
            .map(|(k, v)| Tuple::from(vec![bin(k), v]).into())
            .collect(),
    )
}

fn encode(term: &Term) -> Vec<u8> {
    let mut bytes = Vec::new();
    term.encode(&mut bytes).unwrap();
    bytes
}

fn create_bucket(s: &Server, name: &str, schema: &str) {
    let put = |target: String, content_type: &str, body: &str| {
        let r = s.put(&target, content_type, body.as_bytes());
        assert_eq!(r.status, 204, "{target}: {}", r.text());
    };
    put(format!("/search/schema/{name}"), "application/xml", schema);
    let index = format!(r#"{{"schema":"{name}"}}"#);
    put(format!("/search/index/{name}"), "application/json", &index);
    let props = format!(r#"{{"props":{{"search_index":"{name}"}}}}"#);
    put(format!("/buckets/{name}/props"), "application/json", &props);
}

fn store(s: &Server, bucket: &str, key: &str, object: &Term) {
    let r = s.put(
        &format!("/riak/{bucket}/{key}?returnbody=true"),
        ERLANG,
        &encode(object),
    );
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.body, encode(object), "the bytes come back untouched");
}

/// The keys a search finds, in key order.
fn keys(s: &Server, index: &str, q: &str) -> Vec<String> {
    let r = s.get(&format!(
        "/search/query/{index}?q={q}&wt=json&rows=100&start=0&sort=_yz_rk+asc&fl=_yz_rk"
    ));
    assert_eq!(r.status, 200, "{q}: {}", r.text());
    let json = r.json();
    let docs = json["response"]["docs"].as_array().unwrap();
    docs.iter()
        .map(|d| d["_yz_rk"].as_str().unwrap().to_owned())
        .collect()
}

fn wait_for(s: &Server, index: &str, key: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while keys(s, index, &format!("_yz_rk:{key}")).is_empty() {
        assert!(Instant::now() < end, "{key} not indexed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// One entry of `visit_history`; `date_key` names the snapshot's deadline.
fn event(date_key: &str) -> Term {
    let snapshot = strings(vec![
        ("paints", list(vec![bin("red")])),
        (date_key, bin("2027-01-31T00:00:00Z")),
    ]);
    atoms(vec![
        ("date", bin("2026-12-01T09:00:00.123456Z")),
        ("action", atom("create")),
        ("frame_snapshot", snapshot),
    ])
}

/// An order with nested maps, lists, dates and missing values.
fn frame(id: &str, stage: &str, grade: Term, events: Vec<Term>) -> Term {
    let frame = strings(vec![
        ("model", bin("Tourer 25")),
        ("styles", list(vec![])),
        ("sizes", list(vec![bin("25"), bin("28")])),
        ("accepts_variant", atom("true")),
        ("first_in_line", atom("nil")),
        ("deadline_dt", bin("2026-01-31T00:00:00.000000Z")),
        ("grade", grade),
    ]);
    let detail = strings(vec![
        (
            "public_status",
            atoms(vec![("id", bin("stage1")), ("value", bin("Pending"))]),
        ),
        ("rider_id", bin("c1")),
        ("docket_number", bin("F-2026-17")),
        ("frame", frame),
        (
            "part",
            strings(vec![("code", atom("nil")), ("chosen_stock", atom("nil"))]),
        ),
        ("papers", list(vec![])),
        ("depot", strings(vec![("id", bin("100"))])),
        ("received_dt", bin("2026-12-01T09:00:00.123456Z")),
        ("visit_history", list(events)),
    ]);
    atoms(vec![
        ("__struct__", atom("Elixir.Workshop.Order")),
        ("id", bin(id)),
        ("type", bin("bike_frame_order")),
        ("received_date_int", FixInteger::from(1_764_579_600).into()),
        (
            "repair",
            atoms(vec![
                ("__struct__", atom("Elixir.Workshop.Repair")),
                ("stage", atom(stage)),
                ("detail", list(vec![])),
                ("error", atom("nil")),
            ]),
        ),
        ("detail", detail),
    ])
}

#[test]
fn frame_orders_are_found_by_their_fields() {
    let s = Server::ephemeral(0);
    create_bucket(&s, "frame_orders", FRAME_ORDERS);
    let two_events = || vec![event("deadline_dt_x"), event("deadline_dt_x")];
    store(
        &s,
        "frame_orders",
        "F1",
        &frame("F1", "pending", atom("nil"), two_events()),
    );
    store(
        &s,
        "frame_orders",
        "F2",
        &frame("F2", "deleted", bin("vintage"), two_events()),
    );
    wait_for(&s, "frame_orders", "F2");

    let found = |q: &str| keys(&s, "frame_orders", q);
    assert_eq!(found("repair_stage:pending"), ["F1"]);
    assert_eq!(
        found("type:bike_frame_order+AND+detail_depot_id:(100+OR+200)"),
        ["F1", "F2"]
    );
    assert_eq!(
        found("detail_frame_sizes:28+AND+detail_frame_accepts_variant:true"),
        ["F1", "F2"]
    );
    assert_eq!(
        found("detail_public_status_id:(stage1)+AND+detail_frame_deadline_dt:[*+TO+NOW]"),
        ["F1", "F2"]
    );
    // F1 has no grade: stored as nil, so it must not be indexed.
    assert_eq!(
        found("(detail_frame_grade:(hot)+OR+(*:*+-detail_frame_grade:*))"),
        ["F1"]
    );
    assert_eq!(found("detail_part_code:*"), [""; 0]);
    assert_eq!(found("detail_frame_first_in_line:*"), [""; 0]);
}

/// Named `deadline_dt`, the date of each event is one more value for a `*_dt`
/// field, and Solr refuses the whole document. `deadline_dt_x` is ignored.
#[test]
fn a_repeated_single_valued_field_keeps_the_object_out_of_the_index() {
    let s = Server::ephemeral(0);
    create_bucket(&s, "frame_orders", FRAME_ORDERS);
    let events = |n| vec![event("deadline_dt"); n];
    store(
        &s,
        "frame_orders",
        "one",
        &frame("one", "pending", atom("nil"), events(1)),
    );
    store(
        &s,
        "frame_orders",
        "two",
        &frame("two", "pending", atom("nil"), events(2)),
    );
    store(
        &s,
        "frame_orders",
        "last",
        &frame("last", "pending", atom("nil"), vec![]),
    );
    wait_for(&s, "frame_orders", "last");
    assert_eq!(keys(&s, "frame_orders", "*:*"), ["last", "one"]);
    assert_eq!(s.get("/riak/frame_orders/two").status, 200);
}

#[test]
fn paint_jobs_with_a_long_history_are_indexed() {
    let s = Server::ephemeral(0);
    create_bucket(&s, "paint_jobs", PAINT_JOBS);
    let log = |to: &str| {
        let user = atoms(vec![("user_id", bin("u1"))]);
        atoms(vec![("to", atom(to)), ("params", user)])
    };
    let paint_job = atoms(vec![
        ("repair", atoms(vec![("stage", atom("paint_ordered"))])),
        (
            "detail",
            list(vec![
                Tuple::from(vec![bin("process"), atom("spray")]).into(),
                Tuple::from(vec![bin("paint_order_id"), bin("po1")]).into(),
                Tuple::from(vec![bin("call_by_mechanic"), atom("false")]).into(),
                Tuple::from(vec![atom("step_log"), list(vec![log("init"), log("sent")])]).into(),
            ]),
        ),
    ]);
    store(&s, "paint_jobs", "P1", &paint_job);
    wait_for(&s, "paint_jobs", "P1");
    for q in [
        "detail_process:spray+AND+repair_stage:paint_ordered",
        "detail_paint_order_id:po1+AND+NOT+repair_stage:canceled",
        "detail_call_by_mechanic:false",
    ] {
        assert_eq!(keys(&s, "paint_jobs", q), ["P1"], "{q}");
    }
}

#[test]
fn without_the_rules_only_the_key_is_indexed() {
    let args = [
        "--ephemeral",
        "--index-delay",
        "0",
        "--erlang-fields",
        "none",
    ];
    let s = Server::start(&args);
    create_bucket(&s, "frame_orders", FRAME_ORDERS);
    let object = frame("F1", "pending", atom("nil"), vec![]);
    store(&s, "frame_orders", "F1", &object);
    wait_for(&s, "frame_orders", "F1");
    assert_eq!(keys(&s, "frame_orders", "repair_stage:*"), [""; 0]);
    let r = s.put("/search/extract", ERLANG, &encode(&object));
    assert_eq!(r.summary(), "500 text/plain");
    assert_eq!(
        r.text(),
        format!("no extractor registered for content-type {ERLANG}")
    );
}

/// Statuses and bodies recorded from Riak 2.2.3, except for the Erlang term.
#[test]
fn extract_endpoint() {
    let s = Server::ephemeral(0);
    let put = |content_type: &str, body: &[u8]| {
        let r = s.put("/search/extract", content_type, body);
        (r.status, r.text())
    };
    let term = atoms(vec![(
        "a",
        strings(vec![("b", list(vec![bin("x"), bin("y")]))]),
    )]);
    assert_eq!(
        put(ERLANG, &encode(&term)),
        (200, r#"{"a_b":"x","a_b":"y"}"#.into())
    );
    assert_eq!(
        put("application/json", br#"{"a":{"b":1},"c":["x","y"]}"#),
        (200, r#"{"c":"y","c":"x","a.b":"1"}"#.into())
    );
    assert_eq!(put("application/json", b"{}"), (200, "{}".into()));
    assert_eq!(
        put("application/json; charset=utf-8", b"{}"),
        (
            500,
            "no extractor registered for content-type application/json; charset=utf-8".into()
        )
    );
    assert_eq!(
        put("application/json", b""),
        (400, "no content was given".into())
    );
    assert_eq!(put("application/json", b"{").0, 500);
    assert_eq!(put(ERLANG, b"not a term").0, 500);
    let r = s.req("PUT", "/search/extract").body(b"x").send();
    assert_eq!(
        (r.status, r.text().as_str()),
        (400, "the content-type or yz-extractor header must be set")
    );
    assert_eq!(s.get("/search/extract").status, 405);
}
