//! Bucket properties, ping, stats, schemas, indexes and Solr cores, against
//! what Riak 2.2.3 answered (`# ADMIN` and `# ADMIN 2` of the probe, and the
//! extra measurements noted in each test).

mod common;

use common::{Request, Server};
use serde_json::json;

pub const SCHEMA: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<schema name="probe" version="1.5">
 <fields>
  <field name="type" type="string" multiValued="false" indexed="true" />
  <field name="repair_stage" type="string" multiValued="false" indexed="true" />
  <field name="detail_depot_id" type="string" multiValued="false" indexed="true" />
  <field name="_yz_id"   type="_yz_str" indexed="true" stored="true"  multiValued="false" required="true"/>
  <field name="_yz_ed"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_pn"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_fpn"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_vtag" type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_rk"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rt"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rb"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_err"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <dynamicField name="*_int" type="int" indexed="true" stored="true"/>
  <dynamicField name="*_dt"  type="date" indexed="true" stored="true"/>
  <dynamicField name="*" type="ignored"/>
 </fields>
 <uniqueKey>_yz_id</uniqueKey>
 <types>
  <fieldType name="string" class="solr.StrField" sortMissingLast="true"/>
  <fieldType name="int" class="solr.TrieIntField" sortMissingLast="true"/>
  <fieldType name="date" class="solr.TrieDateField" sortMissingLast="true"/>
  <fieldType name="_yz_str" class="solr.StrField" sortMissingLast="true"/>
  <fieldtype name="ignored" stored="false" indexed="false" multiValued="true" class="solr.StrField"/>
 </types>
</schema>
"#;

pub fn create_index(s: &Server, name: &str) {
    let r = s.put(
        &format!("/search/schema/{name}"),
        "application/xml",
        SCHEMA.as_bytes(),
    );
    assert_eq!(r.summary(), "204 application/xml", "{}", r.text());
    let r = s.put_json(
        &format!("/search/index/{name}"),
        &format!(r#"{{"schema":"{name}"}}"#),
    );
    assert_eq!(r.summary(), "204 application/json", "{}", r.text());
}

#[test]
fn ping_and_stats() {
    let s = Server::ephemeral(0);
    let r = s.get("/ping");
    assert_eq!(r.summary(), "200 text/html");
    assert_eq!(r.text(), "OK");
    assert_eq!(s.req("POST", "/ping").send().status, 405);
    let stats = s.get("/stats").json();
    assert_eq!(stats["ring_members"], json!(["riak@127.0.0.1"]));
    assert_eq!(stats["connected_nodes"], json!([]));
    assert_eq!(stats["nodename"], "riak@127.0.0.1");
}

#[test]
fn bucket_props() {
    let s = Server::ephemeral(0);
    let r = s.get("/buckets/b/props");
    assert_eq!(r.summary(), "200 application/json");
    // Measured on a fresh bucket: `name` comes first, then the rest in order.
    assert!(r.text().starts_with(
        r#"{"props":{"name":"b","allow_mult":false,"basic_quorum":false,"big_vclock":50,"#
    ));

    for (props, _) in [
        (r#"{"allow_mult":false}"#, ()),
        (r#"{"last_write_wins":false}"#, ()),
    ] {
        let r = s.put_json("/buckets/b/props", &format!(r#"{{"props":{props}}}"#));
        assert_eq!(r.summary(), "204 application/json");
    }
    let r = s.put_json("/buckets/b/props", r#"{"props":{"allow_mult":"true"}}"#);
    assert_eq!(r.status, 204, "Riak takes a boolean as a string");
    let props = s.get("/buckets/b/props").json();
    assert_eq!(props["props"]["allow_mult"], json!(true));
    assert_eq!(props["props"]["n_val"], json!(3));

    let r = s.put_json(
        "/buckets/other/props",
        r#"{"props":{"search_index":"nope"}}"#,
    );
    assert_eq!(r.summary(), "400 application/json");
    assert_eq!(r.text(), r#"{"search_index":"nope does not exist"}"#);
    let r = s.put_json("/buckets/b/props", r#"{"props":{"allow_mult":"yes"}}"#);
    assert_eq!(r.summary(), "400 application/json");
    assert_eq!(r.text(), r#"{"allow_mult":"not_boolean"}"#);
    for bad in [r#"{"props":"#, r#"{"foo":1}"#, r#"{"props":[1]}"#] {
        let r = s.put_json("/buckets/b/props", bad);
        assert_eq!(r.summary(), "400 text/plain");
        assert_eq!(
            r.text(),
            "bucket PUT must be a JSON object of the form:\n{\"props\":{...bucket properties...}}"
        );
    }
    let r = s.put(
        "/buckets/b/props",
        "text/plain",
        br#"{"props":{"allow_mult":false}}"#,
    );
    assert_eq!(r.status, 415);
    // Props that change behaviour and are not implemented.
    assert_eq!(
        s.put_json("/buckets/b/props", r#"{"props":{"n_val":1}}"#)
            .status,
        400
    );
    assert_eq!(
        s.put_json("/buckets/b/props", r#"{"props":{"allow_mult":1}}"#)
            .status,
        400
    );
    assert_eq!(s.req("POST", "/buckets/b/props").send().status, 405);

    let r = s.delete("/buckets/b/props");
    assert_eq!(r.summary(), "204 application/json");
    assert_eq!(s.delete("/buckets/b/props").status, 204);
    let props = s.get("/buckets/b/props").json();
    assert_eq!(props["props"]["allow_mult"], json!(false));
}

#[test]
fn schemas_and_indexes() {
    let s = Server::ephemeral(0);
    let r = s.get("/search/index/probe");
    assert_eq!(r.summary(), "404 text/plain");
    assert_eq!(r.text(), "not found\n");
    create_index(&s, "probe");
    let r = s.get("/search/index/probe");
    assert_eq!(r.summary(), "200 application/json");
    assert_eq!(r.text(), r#"{"name":"probe","n_val":3,"schema":"probe"}"#);
    assert_eq!(
        s.get("/search/index").json(),
        json!([{"name":"probe","n_val":3,"schema":"probe"}])
    );
    let r = s.get("/search/schema/probe");
    assert_eq!(r.summary(), "200 application/xml");
    assert_eq!(r.text(), SCHEMA);
    assert_eq!(s.get("/search/schema/none").status, 404);

    // Measured: unknown schema, wrong content types, broken XML.
    let r = s.put_json("/search/index/i2", r#"{"schema":"nope"}"#);
    assert_eq!(r.summary(), "400 text/plain");
    assert_eq!(r.text(), "Schema nope does not exist\n");
    let r = s.put("/search/index/i2", "text/plain", br#"{"schema":"probe"}"#);
    assert_eq!(r.status, 415);
    let r = s
        .req("PUT", "/search/index/i2")
        .body(br#"{"schema":"probe"}"#)
        .send();
    assert_eq!(r.summary(), "400 text/plain");
    assert_eq!(r.status, 400);
    assert_eq!(
        s.put("/search/schema/s2", "text/xml", SCHEMA.as_bytes())
            .status,
        415
    );
    let r = s.put("/search/schema/s2", "application/xml", b"<schema");
    assert_eq!(r.summary(), "400 text/plain");
    assert!(r.text().starts_with("Error storing schema: "));
    // Riak's default schema is not available.
    assert_eq!(s.put_json("/search/index/i3", "").status, 400);
    // An existing index keeps its schema.
    assert_eq!(
        s.put_json("/search/index/probe", r#"{"schema":"other"}"#)
            .status,
        204
    );
    assert_eq!(s.get("/search/index/probe").json()["schema"], "probe");

    let r = s.put_json(
        "/buckets/probe/props",
        r#"{"props":{"search_index":"probe"}}"#,
    );
    assert_eq!(r.status, 204);
    assert_eq!(
        s.get("/buckets/probe/props").json()["props"]["search_index"],
        "probe"
    );
    let r = s.delete("/search/index/probe");
    assert_eq!(r.summary(), "409 text/plain");
    assert_eq!(
        r.text(),
        r#"Can't delete index with associate buckets [<<"probe">>]"#
    );
    assert_eq!(s.delete("/buckets/probe/props").status, 204);
    let r = s.delete("/search/index/probe");
    assert_eq!(r.summary(), "204 application/json");
    assert_eq!(s.delete("/search/index/never").status, 204);
    assert_eq!(s.get("/search/index/probe").status, 404);
}

#[test]
fn solr_cores() {
    let s = Server::ephemeral(0);
    create_index(&s, "probe");
    let r = Request::new(
        &s.solr,
        "GET",
        "/internal_solr/admin/cores?wt=json&indexInfo=false&_=1",
    )
    .send();
    assert_eq!(r.summary(), "200 application/json; charset=UTF-8");
    let v = r.json();
    let core = &v["status"]["probe"];
    assert_eq!(core["name"], "probe");
    assert_eq!(core["schema"], "./probe.xml");
    assert!(core["startTime"].as_str().unwrap().ends_with('Z'));
    assert!(core["uptime"].as_i64().unwrap() >= 0);
    assert_eq!(s.delete("/search/index/probe").status, 204);
    let r = Request::new(
        &s.solr,
        "GET",
        "/internal_solr/admin/cores?wt=json&indexInfo=false",
    )
    .send();
    assert_eq!(r.json()["status"], json!({}));
    let r = Request::new(
        &s.solr,
        "GET",
        "/internal_solr/admin/cores?wt=xml&indexInfo=false",
    )
    .send();
    assert_eq!(r.status, 400);
    assert_eq!(
        Request::new(&s.solr, "GET", "/solr/x/select").send().status,
        400
    );
}

#[test]
fn reset_empties_everything() {
    let s = Server::ephemeral(0);
    create_index(&s, "probe");
    s.put("/riak/kv/a", "text/plain", b"x");
    s.put_json("/buckets/cnt/props", r#"{"props":{"allow_mult":true}}"#);
    let r = s.req("POST", "/_twin/reset").send();
    assert_eq!(r.status, 204);
    assert_eq!(s.get("/riak/kv/a").status, 404);
    assert_eq!(s.get("/search/index/probe").status, 404);
    assert_eq!(s.get("/search/schema/probe").status, 404);
    assert_eq!(
        s.get("/buckets/cnt/props").json()["props"]["allow_mult"],
        json!(false)
    );
}

#[test]
fn sigterm_stops_cleanly() {
    let s = Server::ephemeral(0);
    assert_eq!(s.get("/ping").status, 200);
    assert!(s.terminate().success());
}

#[test]
fn schema_that_solr_refuses_fails_at_index_creation() {
    // Measured by the index agent: Riak stores the schema, the index PUT is
    // a 400 with Solr's message, and the index does not exist.
    let s = Server::ephemeral(0);
    let bad = SCHEMA.replace(
        r#"<dynamicField name="*" type="ignored"/>"#,
        r#"<dynamicField name="*" type="nosuchtype"/>"#,
    );
    let r = s.put("/search/schema/bad", "application/xml", bad.as_bytes());
    assert_eq!(r.status, 204, "{}", r.text());
    let r = s.put_json("/search/index/bad", r#"{"schema":"bad"}"#);
    assert_eq!(r.summary(), "400 text/plain");
    assert!(
        r.text()
            .starts_with("org.apache.solr.common.SolrException:"),
        "{}",
        r.text()
    );
    assert!(
        r.text()
            .ends_with("Schema file is /var/lib/riak/yz/bad/conf/./bad.xml"),
        "{}",
        r.text()
    );
    assert_eq!(s.get("/search/index/bad").status, 404);
}
