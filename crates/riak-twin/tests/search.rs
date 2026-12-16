//! End to end: schema, index, JSON objects, search after the index delay,
//! rebuild at start. Expected answers come from the probe (`# DATA`, `# QUERIES`).

mod common;

use common::{Server, temp_dir};
use serde_json::{Value, json};
use std::time::Duration;

const SCHEMA: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<schema name="probe" version="1.5">
 <fields>
  <field name="type" type="string" multiValued="false" indexed="true" />
  <field name="repair_stage" type="string" multiValued="false" indexed="true" />
  <field name="detail_depot_id" type="string" multiValued="false" indexed="true" />
  <field name="detail_ticket_id" type="string" multiValued="false" indexed="true" />
  <field name="detail_rushed" type="boolean" multiValued="false" indexed="true" />
  <field name="depot_list" type="string" multiValued="true" indexed="true" />
  <field name="_yz_id"   type="_yz_str" indexed="true" stored="true"  multiValued="false" required="true"/>
  <field name="_yz_ed"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_pn"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_fpn"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_vtag" type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_rk"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rt"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rb"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_err"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <dynamicField name="*_id"  type="string" indexed="true" stored="true" multiValued="false"/>
  <dynamicField name="detail_step_log_*" type="ignored"/>
  <dynamicField name="*_int" type="int" indexed="true" stored="true"/>
  <dynamicField name="*_dt"  type="date" indexed="true" stored="true"/>
  <dynamicField name="*" type="ignored"/>
 </fields>
 <uniqueKey>_yz_id</uniqueKey>
 <types>
  <fieldType name="string" class="solr.StrField" sortMissingLast="true"/>
  <fieldType name="int" class="solr.TrieIntField" sortMissingLast="true"/>
  <fieldType name="date" class="solr.TrieDateField" sortMissingLast="true"/>
  <fieldType name="boolean" class="solr.BoolField" sortMissingLast="true"/>
  <fieldType name="_yz_str" class="solr.StrField" sortMissingLast="true"/>
  <fieldtype name="ignored" stored="false" indexed="false" multiValued="true" class="solr.StrField"/>
 </types>
</schema>
"#;

const DATA: [(&str, &str); 6] = [
    (
        "k1",
        r#"{"type":"a","repair_stage":"sold","detail_depot_id":"100","detail_ticket_id":"r1","detail_rushed":true,"depot_list":["100","200"],"detail_received_dt":"2026-01-01T10:00:00Z","n_int":3,"detail_rider_id":"c1"}"#,
    ),
    (
        "k2",
        r#"{"type":"a","repair_stage":"canceled","detail_depot_id":"100","detail_ticket_id":"r1","detail_rushed":false,"depot_list":["200"],"detail_received_dt":"2026-01-02T10:00:00Z","n_int":10}"#,
    ),
    (
        "k3",
        r#"{"type":"b","repair_stage":"allocated","detail_depot_id":"200","detail_ticket_id":"r2","detail_received_dt":"2026-01-03T10:00:00Z","n_int":2,"detail_rider_id":"c2"}"#,
    ),
    (
        "k4",
        r#"{"type":"b","repair_stage":"allocated","detail_depot_id":"200","detail_ticket_id":"r3","detail_rushed":true,"unknown":"dropped","detail_step_log_x_id":"dropped"}"#,
    ),
    (
        "K5",
        r#"{"repair_stage":"Sold","detail_depot_id":"0100","detail_rider_id":"","detail_received_dt":"2999-01-01T00:00:00Z"}"#,
    ),
    (
        "k6",
        r#"{"repair_stage":"sold","detail_received_dt":"not a date"}"#,
    ),
];

fn setup(s: &Server) {
    let r = s.put("/search/schema/probe", "application/xml", SCHEMA.as_bytes());
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(
        s.put_json("/search/index/probe", r#"{"schema":"probe"}"#)
            .status,
        204
    );
    let r = s.put_json(
        "/buckets/probe/props",
        r#"{"props":{"search_index":"probe"}}"#,
    );
    assert_eq!(r.status, 204);
    for (key, body) in DATA {
        let r = s.put_json(&format!("/riak/probe/{key}?returnbody=true"), body);
        assert_eq!(r.status, 200);
    }
}

fn search(s: &Server, query: &str) -> Value {
    let r = s.get(&format!("/search/query/probe?wt=json&{query}"));
    assert_eq!(
        r.summary(),
        "200 application/json; charset=UTF-8",
        "{query}: {}",
        r.text()
    );
    r.json()
}

fn keys(v: &Value) -> Vec<String> {
    v["response"]["docs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["_yz_rk"].as_str().unwrap().to_owned())
        .collect()
}

fn check_probe_queries(s: &Server) {
    let v = search(s, "q=*:*&rows=100&sort=_yz_rk+desc&fl=_yz_rk");
    assert_eq!(v["response"]["numFound"], 5);
    assert_eq!(keys(&v), ["k4", "k3", "k2", "k1", "K5"]);
    let v = search(s, "q=_yz_rk:k1&rows=1&start=0&fl=*");
    assert_eq!(
        v["response"]["docs"][0],
        json!({"detail_rider_id":"c1","n_int":3,"detail_received_dt":"2026-01-01T10:00:00Z","depot_list":["200","100"],"detail_rushed":true,"detail_ticket_id":"r1","detail_depot_id":"100","repair_stage":"sold","type":"a","_yz_id":v["response"]["docs"][0]["_yz_id"],"_yz_rk":"k1","_yz_rt":"default","_yz_rb":"probe"})
    );
    let v = search(s, "q=_yz_rk:k6&fl=*");
    assert_eq!(v["response"]["numFound"], 0, "k6 has a bad date: kept out");
    let v = search(
        s,
        "q=repair_stage:sold+OR+repair_stage:allocated+AND+detail_ticket_id:r2&fl=_yz_rk&sort=_yz_rk+asc",
    );
    assert_eq!(keys(&v), ["k3"]);
    let v = search(
        s,
        "q=detail_depot_id:(100+OR+200)+AND+repair_stage:(-(canceled+OR+sold))&fl=_yz_rk",
    );
    assert_eq!(v["response"]["numFound"], 0);
}

#[test]
fn index_search_after_delay_and_rebuild_at_start() {
    let dir = temp_dir();
    let s = Server::with_data_dir(dir.path(), 300);
    setup(&s);
    // Riak shows a write about 0.9 s later; here after --index-delay.
    assert_eq!(search(&s, "q=*:*&rows=0")["response"]["numFound"], 0);
    std::thread::sleep(Duration::from_millis(600));
    check_probe_queries(&s);

    // Updates and deletes follow, in write order.
    s.put_json("/riak/probe/k4", r#"{"type":"b","repair_stage":"new"}"#);
    s.put_json("/riak/probe/k4", r#"{"type":"b","repair_stage":"newer"}"#);
    s.delete("/riak/probe/k3");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(keys(&search(&s, "q=repair_stage:newer&fl=_yz_rk")), ["k4"]);
    assert_eq!(
        search(&s, "q=repair_stage:new&rows=0")["response"]["numFound"],
        0
    );
    assert_eq!(search(&s, "q=_yz_rk:k3&rows=0")["response"]["numFound"], 0);
    let before = search(&s, "q=*:*&rows=100&sort=_yz_rk+asc&fl=*");
    s.kill9();

    let s = Server::with_data_dir(dir.path(), 300);
    assert_eq!(
        search(&s, "q=*:*&rows=100&sort=_yz_rk+asc&fl=*")["response"],
        before["response"]
    );
}

#[test]
fn search_errors_and_unknown_index() {
    let s = Server::ephemeral(0);
    setup(&s);
    std::thread::sleep(Duration::from_millis(200));
    let r = s.get("/search/query/probe?wt=json&q=repair_stage:(sold");
    assert_eq!(r.summary(), "400 text/plain");
    assert_eq!(r.json()["error"]["code"], 400);
    let r = s.get("/search/query/nope?wt=json&q=*:*");
    assert_eq!(r.summary(), "404 text/html");
    let r = s
        .req("POST", "/search/query/probe")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(b"q=*:*&wt=json&rows=0")
        .send();
    assert_eq!(r.summary(), "200 application/json; charset=UTF-8");
    assert_eq!(r.json()["response"]["numFound"], 5);
}

#[test]
fn objects_written_before_the_bucket_used_the_index_stay_out() {
    // Measured: setting search_index on a bucket that holds objects does not
    // index them, and neither does a restart here.
    let dir = temp_dir();
    let s = Server::with_data_dir(dir.path(), 0);
    s.put_json("/riak/probe/old", r#"{"repair_stage":"old"}"#);
    std::thread::sleep(Duration::from_millis(5));
    setup(&s);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(search(&s, "q=_yz_rk:old&rows=0")["response"]["numFound"], 0);
    assert_eq!(search(&s, "q=*:*&rows=0")["response"]["numFound"], 5);
    s.kill9();
    let s = Server::with_data_dir(dir.path(), 0);
    assert_eq!(search(&s, "q=*:*&rows=0")["response"]["numFound"], 5);
    // A new write of the old object indexes it.
    s.put_json("/riak/probe/old", r#"{"repair_stage":"old"}"#);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(search(&s, "q=_yz_rk:old&rows=0")["response"]["numFound"], 1);
}

#[test]
fn replacing_a_schema_does_not_change_its_index() {
    let s = Server::ephemeral(0);
    setup(&s);
    let without_status = SCHEMA.replace(
        r#"<field name="repair_stage" type="string" multiValued="false" indexed="true" />"#,
        "",
    );
    let r = s.put(
        "/search/schema/probe",
        "application/xml",
        without_status.as_bytes(),
    );
    assert_eq!(r.status, 204, "{}", r.text());
    s.put_json("/riak/probe/k9", r#"{"repair_stage":"nine"}"#);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        search(&s, "q=repair_stage:nine&rows=0")["response"]["numFound"],
        1
    );
}
