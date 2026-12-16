//! Every request shape of `riak-probe.sh` and `riak-probe-2.sh`, as data, with what to compare.
//! Names get the side's prefix (`{p}probe`), so the reference and the candidate may share a
//! server. Steps that need the previous answer capture a header or a JSON value as `{NAME}`
//! (raw) or `{NAME:enc}` (URL-encoded).

use std::collections::HashMap;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::compare::{self, Norm, Outcome, status_first};
use crate::http::{Req, Resp, encode_www_form};
use crate::side::Side;

pub enum Check {
    Status,
    /// Status; for success also content type and body bytes (prefix replaced by `{p}`).
    Text,
    /// `Text`, and the same presence of these headers.
    Headers(&'static [&'static str]),
    Json,
    /// Only these JSON pointers.
    Fields(&'static [&'static str]),
    Search,
    Keys,
    /// Index names (with `{p}`) that must be listed alike, with their `schema`.
    Cores(&'static [&'static str]),
}

pub enum Capture {
    Header(&'static str),
    Json(&'static str),
}

pub enum Action {
    Http {
        method: &'static str,
        path: String,
        headers: Vec<(&'static str, String)>,
        body: Option<Vec<u8>>,
        check: Check,
        capture: Option<(&'static str, Capture)>,
    },
    Sleep(u64),
    /// Polls until `numFound` of `q` on the index is `n`, at most 20 s.
    WaitFound(String, String, u64),
    /// Polls until the index is listed in (`true`) or gone from (`false`) the Solr cores.
    WaitCores(String, bool),
}

pub struct Step {
    pub label: String,
    pub action: Action,
}

impl Step {
    fn header(mut self, name: &'static str, value: &str) -> Step {
        if let Action::Http { headers, .. } = &mut self.action {
            headers.push((name, value.into()));
        }
        self
    }

    fn body(self, content_type: &str, body: impl Into<Vec<u8>>) -> Step {
        let mut s = self.header("Content-Type", content_type);
        if let Action::Http { body: b, .. } = &mut s.action {
            *b = Some(body.into());
        }
        s
    }

    fn capture(mut self, name: &'static str, what: Capture) -> Step {
        if let Action::Http { capture, .. } = &mut self.action {
            *capture = Some((name, what));
        }
        self
    }
}

fn http(label: &str, method: &'static str, path: &str, check: Check) -> Step {
    Step {
        label: label.into(),
        action: Action::Http {
            method,
            path: path.into(),
            headers: Vec::new(),
            body: None,
            check,
            capture: None,
        },
    }
}

fn get(label: &str, path: &str, check: Check) -> Step {
    http(label, "GET", path, check)
}

fn json_put(label: &str, path: &str, json: &str) -> Step {
    http(label, "PUT", path, Check::Status).body("application/json", json)
}

fn q(label: &str, index: &str, params: &str) -> Step {
    get(
        &format!("{label} :: {params}"),
        &format!("/search/query/{{p}}{index}?wt=json&{params}"),
        Check::Search,
    )
}

fn wait_found(index: &str, q: &str, n: u64) -> Step {
    Step {
        label: format!("wait until {q} finds {n} in {index}"),
        action: Action::WaitFound(format!("{{p}}{index}"), q.into(), n),
    }
}

fn wait_cores(index: &str, listed: bool) -> Step {
    Step {
        label: format!(
            "wait until {index} is {} the cores",
            if listed { "in" } else { "gone from" }
        ),
        action: Action::WaitCores(format!("{{p}}{index}"), listed),
    }
}

fn sleep(ms: u64) -> Step {
    Step {
        label: format!("sleep {ms} ms"),
        action: Action::Sleep(ms),
    }
}

/// The schema of `riak-probe.sh`.
fn probe_schema() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" ?>
<schema name="{p}probe" version="1.5">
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
"#
    .into()
}

/// The schema of `riak-probe-2.sh`, with its extra fields.
fn probe2_schema(name: &str, fields: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" ?>
<schema name="{{p}}{name}" version="1.5">
<fields>
{fields}
  <field name="_yz_id"   type="_yz_str" indexed="true" stored="true"  multiValued="false" required="true"/>
  <field name="_yz_ed"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_pn"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_fpn"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_vtag" type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_rk"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rt"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rb"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_err"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <dynamicField name="*_dt"  type="date" indexed="true" stored="true"/>
  <dynamicField name="*" type="ignored"/>
</fields>
<uniqueKey>_yz_id</uniqueKey>
<types>
  <fieldType name="string" class="solr.StrField" sortMissingLast="true"/>
  <fieldType name="date" class="solr.TrieDateField" sortMissingLast="true"/>
  <fieldType name="_yz_str" class="solr.StrField" sortMissingLast="true"/>
  <fieldtype name="ignored" stored="false" indexed="false" multiValued="true" class="solr.StrField"/>
</types>
</schema>
"#
    )
}

const V1: &str = r#"<field name="repair_stage" type="string" multiValued="false" indexed="true" />
<field name="color" type="string" multiValued="false" indexed="true" />"#;
const V2: &str = r#"<field name="repair_stage" type="string" multiValued="false" indexed="true" />
<field name="size" type="string" multiValued="false" indexed="true" />"#;

/// `term_to_binary([{id,<<"b1">>},{repair,[{stage,<<"sold">>}]},{detail,nil}])`.
fn erlang_term() -> Vec<u8> {
    fn atom(out: &mut Vec<u8>, a: &str) {
        out.push(100);
        out.extend((a.len() as u16).to_be_bytes());
        out.extend(a.as_bytes());
    }
    fn binary(out: &mut Vec<u8>, b: &str) {
        out.push(109);
        out.extend((b.len() as u32).to_be_bytes());
        out.extend(b.as_bytes());
    }
    fn list_header(out: &mut Vec<u8>, n: u32) {
        out.push(108);
        out.extend(n.to_be_bytes());
    }
    let mut t = vec![131];
    list_header(&mut t, 3);
    t.extend([104, 2]);
    atom(&mut t, "id");
    binary(&mut t, "b1");
    t.extend([104, 2]);
    atom(&mut t, "repair");
    list_header(&mut t, 1);
    t.extend([104, 2]);
    atom(&mut t, "stage");
    binary(&mut t, "sold");
    t.push(106);
    t.extend([104, 2]);
    atom(&mut t, "detail");
    atom(&mut t, "nil");
    t.push(106);
    t
}

/// Buckets and indexes the replay uses, to drop before and after it.
pub const BUCKETS: &[&str] = &[
    "probe", "other", "kv", "never", "cnt0", "cnt", "bert", "keys", "cnt2", "ens", "imm", "pre",
];
pub const INDEXES: &[&str] = &["probe", "bert", "ens", "imm"];

pub fn steps() -> Vec<Step> {
    use Check::*;
    let mut s = vec![
        // riak-probe.sh, ADMIN
        get("get index before creation", "/search/index/{p}probe", Text),
        http("put schema", "PUT", "/search/schema/{p}probe", Status)
            .body("application/xml", probe_schema()),
        json_put(
            "put index",
            "/search/index/{p}probe",
            r#"{"schema":"{p}probe"}"#,
        ),
        wait_cores("probe", true),
        get("get index", "/search/index/{p}probe", Json),
        json_put(
            "put prop search_index",
            "/buckets/{p}probe/props",
            r#"{"props":{"search_index":"{p}probe"}}"#,
        ),
        json_put(
            "put prop allow_mult",
            "/buckets/{p}probe/props",
            r#"{"props":{"allow_mult":false}}"#,
        ),
        json_put(
            "put prop last_write_wins",
            "/buckets/{p}probe/props",
            r#"{"props":{"last_write_wins":false}}"#,
        ),
        get(
            "get props",
            "/buckets/{p}probe/props",
            Fields(&[
                "/props/allow_mult",
                "/props/last_write_wins",
                "/props/search_index",
                "/props/n_val",
                "/props/name",
            ]),
        ),
        http(
            "put prop unknown index",
            "PUT",
            "/buckets/{p}other/props",
            Json,
        )
        .body(
            "application/json",
            r#"{"props":{"search_index":"{p}nope"}}"#,
        ),
    ];
    // DATA
    let docs = [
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
    for (k, body) in docs {
        s.push(
            http(
                &format!("put {k}"),
                "PUT",
                &format!("/riak/{{p}}probe/{k}?returnbody=true"),
                Text,
            )
            .body("application/json", body),
        );
    }
    s.push(wait_found("probe", "*:*", 5));
    // QUERIES
    let queries = [
        (
            "all, default sort",
            "q=*:*&rows=100&sort=_yz_rk+desc&fl=_yz_rk",
        ),
        ("all fields", "q=_yz_rk:k1&rows=1&start=0&fl=*"),
        ("stored dropped fields", "q=_yz_rk:k4&fl=*"),
        ("unparsable date doc", "q=_yz_rk:k6&fl=*"),
        ("doc flagged with extraction error", "q=_yz_err:1&fl=*"),
        ("rows=0", "q=*:*&rows=0"),
        ("no rows param", "q=*:*&fl=_yz_rk"),
        ("empty q", "q=&rows=10&fl=_yz_rk"),
        ("term case sensitive", "q=repair_stage:sold&fl=_yz_rk"),
        (
            "grouped OR",
            "q=repair_stage:(sold+OR+canceled)&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "implicit operator",
            "q=repair_stage:sold+detail_depot_id:200&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "A OR B AND C",
            "q=repair_stage:sold+OR+repair_stage:allocated+AND+detail_ticket_id:r2&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "A AND B OR C",
            "q=repair_stage:allocated+AND+detail_ticket_id:r2+OR+repair_stage:sold&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "top-level negation",
            "q=-repair_stage:(sold+OR+canceled)&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "AND -neg",
            "q=detail_depot_id:100+AND+-repair_stage:(sold)&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "AND !(..)",
            "q=detail_depot_id:100+AND+!(repair_stage:sold+AND+detail_rushed:true)&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "AND NOT",
            "q=detail_depot_id:100+AND+NOT+repair_stage:canceled&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "nested pure negative",
            "q=detail_depot_id:(100+OR+200)+AND+repair_stage:(-(canceled+OR+sold))&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "nested pure negative in parens",
            "q=detail_depot_id:100+AND+(-repair_stage:sold)&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "A OR -B",
            "q=detail_depot_id:100+OR+-repair_stage:sold&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "missing field idiom",
            "q=type:(a+OR+b)+AND+(detail_rider_id:(c1)+OR+(*:*+-detail_rider_id:*))&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "missing via range",
            "q=type:(a+OR+b)+AND+-detail_rider_id:[*+TO+*]&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "empty string field exists",
            "q=detail_rider_id:*&fl=_yz_rk,detail_rider_id&sort=_yz_rk+asc",
        ),
        ("wildcards", "q=_yz_rk:*k*&fl=_yz_rk&sort=_yz_rk+asc"),
        (
            "wildcard value list",
            "q=detail_depot_id:(*)&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "question mark wildcard",
            "q=_yz_rk:k?&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        ("escaped char", r"q=_yz_rk:k\-1&fl=_yz_rk"),
        (
            "quoted",
            "q=repair_stage:%22sold%22&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "date range open",
            "q=detail_received_dt:[2026-01-02T00:00:00Z+TO+*]&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "date range 5-digit fraction",
            "q=detail_received_dt:[*+TO+2026-01-02T23:00:00.00000Z]&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "NOW",
            "q=detail_received_dt:[*+TO+NOW]&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "NOW-7DAY",
            "q=detail_received_dt:[*+TO+NOW-7DAY]&fl=_yz_rk&sort=_yz_rk+asc",
        ),
        (
            "bad date",
            "q=detail_received_dt:[2026-01-02+TO+*]&fl=_yz_rk",
        ),
        ("lowercase to", "q=detail_received_dt:[*+to+NOW]&fl=_yz_rk"),
        ("boolean", "q=detail_rushed:true&fl=_yz_rk&sort=_yz_rk+asc"),
        (
            "multivalued",
            "q=depot_list:200&fl=_yz_rk,depot_list&sort=_yz_rk+asc",
        ),
        ("unknown field in q", "q=nofield:x&fl=_yz_rk"),
        ("syntax error", "q=repair_stage:(sold&fl=_yz_rk"),
        ("AND at end", "q=repair_stage:sold+AND+&fl=_yz_rk"),
        (
            "sort date missing last desc",
            "q=*:*&fl=_yz_rk&sort=detail_received_dt+desc,_yz_rk+asc",
        ),
        (
            "sort date missing last asc",
            "q=*:*&fl=_yz_rk&sort=detail_received_dt+asc,_yz_rk+asc",
        ),
        (
            "sort 4 keys",
            "q=*:*&fl=_yz_rk&sort=detail_received_dt+desc,detail_rushed+desc,n_int+desc,_yz_rk+asc",
        ),
        ("sort unknown field", "q=*:*&fl=_yz_rk&sort=nofield+asc"),
        ("sort int", "q=*:*&fl=_yz_rk&sort=n_int+asc,_yz_rk+asc"),
        (
            "cursor without unique key",
            "q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc&cursorMark=*",
        ),
        (
            "cursor with start",
            "q=*:*&fl=_yz_rk&rows=4&start=1&sort=_yz_rk+desc,_yz_id+asc&cursorMark=*",
        ),
        (
            "cursor garbage",
            "q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc&cursorMark=zzz",
        ),
        (
            "group.main",
            "q=type:(a+OR+b)&fl=detail_ticket_id,_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.main=true&facet=true&facet.field=detail_ticket_id&facet.mincount=1&facet.limit=-1&facet.sort=_yz_rk+asc",
        ),
        (
            "group.main start/rows",
            "q=type:(a+OR+b)&fl=_yz_rk&sort=_yz_rk+asc&rows=1&start=1&group=true&group.field=detail_ticket_id&group.main=true",
        ),
        (
            "group not main",
            "q=type:(a+OR+b)&fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.main=false",
        ),
        (
            "facet, sort=garbage, mincount 0",
            "q=type:a&rows=0&facet=true&facet.field=repair_stage&facet.field=detail_rushed&facet.mincount=0&facet.limit=-1&facet.sort=_yz_rk+desc",
        ),
        (
            "facet, no facet.sort, limit -1",
            "q=*:*&rows=0&facet=true&facet.field=repair_stage&facet.limit=-1&facet.mincount=1",
        ),
        (
            "facet, no facet.sort, no limit",
            "q=*:*&rows=0&facet=true&facet.field=repair_stage&facet.mincount=1",
        ),
        (
            "facet stray params",
            "q=*:*&rows=0&facet=true&repair_stage&facet.mincount=0&facet.limit=-1&facet.sort=_yz_rk+desc&&facet.pivot.mincount=-1",
        ),
        (
            "facet pivot",
            "q=*:*&rows=0&facet=true&facet.pivot=detail_depot_id,repair_stage&facet.pivot.mincount=-1&facet.limit=-1&facet.sort=_yz_rk+desc",
        ),
    ];
    for (label, params) in queries {
        s.push(q(label, "probe", params));
    }
    let cursor =
        "/search/query/{p}probe?wt=json&q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc";
    s.extend([
        get("cursor page 1", &format!("{cursor}&cursorMark=*"), Search).capture("C", Capture::Json("/nextCursorMark")),
        get("cursor page 2, raw mark in URL", &format!("{cursor}&cursorMark={{C}}"), Search)
            .capture("C2", Capture::Json("/nextCursorMark")),
        get("cursor page 3, escaped mark", &format!("{cursor}&cursorMark={{C2:enc}}"), Search),
        get("unknown index", "/search/query/{p}nope?wt=json&q=*:*", Status),
        http("POST query form", "POST", "/search/query/{p}probe", Search)
            .body("application/x-www-form-urlencoded", "q=*:*&wt=json&rows=0"),
        // KV
        get("get missing", "/riak/{p}probe/none", Text),
        get("get headers", "/riak/{p}probe/k1", Headers(&["X-Riak-Vclock"])),
        http("put returnbody, bad erlang term", "PUT", "/riak/{p}kv/a?returnbody=true", Status)
            .body("application/x-erlang-binary", b"\x83h\x00".to_vec()),
        http("put without returnbody", "PUT", "/riak/{p}kv/a", Text).body("text/plain", "x"),
        Step {
            label: "put no content type".into(),
            action: Action::Http {
                method: "PUT",
                path: "/riak/{p}kv/b".into(),
                headers: Vec::new(),
                body: Some(b"x".to_vec()),
                check: Status,
                capture: None,
            },
        },
        get("get for vclock", "/riak/{p}kv/a", Headers(&["X-Riak-Vclock"])).capture("V", Capture::Header("X-Riak-Vclock")),
        http("put newer", "PUT", "/riak/{p}kv/a", Text).header("X-Riak-Vclock", "{V}").body("text/plain", "y"),
        http("put with stale vclock", "PUT", "/riak/{p}kv/a", Text)
            .header("X-Riak-Vclock", "{V}")
            .body("text/plain", "z"),
        get("read after stale put", "/riak/{p}kv/a", Headers(&["X-Riak-Vclock"])),
        http("put bad vclock", "PUT", "/riak/{p}kv/a", Status).header("X-Riak-Vclock", "zzz").body("text/plain", "z"),
        http("delete with vclock", "DELETE", "/riak/{p}kv/a", Text).header("X-Riak-Vclock", "{V}"),
        http("delete missing", "DELETE", "/riak/{p}kv/never", Text),
        get("get deleted at once", "/riak/{p}kv/a", Headers(&["X-Riak-Deleted", "X-Riak-Vclock"])),
        http("url-escaped key put", "PUT", "/riak/{p}kv/a%20b%2Fc%3Bd?returnbody=true", Text).body("text/plain", "esc"),
        get("url-escaped key get", "/riak/{p}kv/a%20b%2Fc%3Bd", Text),
        get("keys stream", "/buckets/{p}kv/keys?keys=stream", Keys),
        get("keys empty bucket", "/buckets/{p}never/keys?keys=stream", Keys),
        http("delete props", "DELETE", "/buckets/{p}kv/props", Status),
        // COUNTERS
        http("counter bucket without allow_mult", "POST", "/buckets/{p}cnt0/counters/c?returnvalue=true", Text)
            .body("application/json", "1"),
        json_put("allow_mult on cnt", "/buckets/{p}cnt/props", r#"{"props":{"allow_mult":true}}"#),
        get("counter get missing", "/buckets/{p}cnt/counters/c", Text),
        http("counter incr", "POST", "/buckets/{p}cnt/counters/c?returnvalue=true", Text).body("application/json", "5"),
        http("counter decr", "POST", "/buckets/{p}cnt/counters/c?returnvalue=true", Text).body("application/json", "-2"),
        http("counter incr no returnvalue", "POST", "/buckets/{p}cnt/counters/c", Text).body("application/json", "1"),
        http("counter bad body", "POST", "/buckets/{p}cnt/counters/c", Status).body("application/json", "abc"),
        get("counter get", "/buckets/{p}cnt/counters/c", Text),
        // EXTRACTION AND INDEX LAG
        json_put("put index bert", "/search/index/{p}bert", r#"{"schema":"{p}probe"}"#),
        wait_cores("bert", true),
        json_put("search_index on bert", "/buckets/{p}bert/props", r#"{"props":{"search_index":"{p}bert"}}"#),
        http("put erlang term", "PUT", "/riak/{p}bert/b1?returnbody=true", Text)
            .body("application/x-erlang-binary", erlang_term()),
        json_put("put nested", "/riak/{p}bert/nested", r#"{"repair_stage":"s1","detail":{"depot_id":"9"}}"#),
        json_put("put list1", "/riak/{p}bert/list1", r#"{"repair_stage":"s2","one_id":["x"],"null_id":null}"#),
        json_put("put list2", "/riak/{p}bert/list2", r#"{"repair_stage":"s3","two_id":["x","y"]}"#),
        wait_found("bert", "*:*", 3),
        q("stock extractor: erlang term, nested json, lists, null", "bert", "q=*:*&fl=*&sort=_yz_rk+asc"),
        q("pivot, full", "bert", "q=*:*&rows=0&facet=true&facet.pivot=repair_stage,_yz_rt&facet.pivot.mincount=-1&facet.limit=-1"),
        json_put("put nested again", "/riak/{p}bert/nested", r#"{"repair_stage":"new"}"#),
        wait_found("bert", "repair_stage:new", 1),
        http("delete nested", "DELETE", "/riak/{p}bert/nested", Status),
        wait_found("bert", "*:*", 2),
        q("after delete", "bert", "q=*:*&fl=_yz_rk&sort=_yz_rk+asc"),
        // ADMIN 2
        get("ping", "/ping", Text),
        get("stats", "/stats", Fields(&["/ring_members", "/connected_nodes"])),
        get("solr cores", "solr:/internal_solr/admin/cores?wt=json&indexInfo=false&_=1", Cores(&["{p}probe", "{p}bert"])),
        http("delete index while in use", "DELETE", "/search/index/{p}probe", Status),
        http("delete props probe", "DELETE", "/buckets/{p}probe/props", Status),
        http("delete index", "DELETE", "/search/index/{p}probe", Status),
        http("delete missing index", "DELETE", "/search/index/{p}never", Status),
        http("delete props bert", "DELETE", "/buckets/{p}bert/props", Status),
        http("delete index bert", "DELETE", "/search/index/{p}bert", Status),
    ]);
    s.extend(probe2_steps());
    s
}

fn probe2_steps() -> Vec<Step> {
    use Check::*;
    let mut s = Vec::new();
    // KEYS
    for k in [
        "a+b", "a%20b", "a%2Bb", "a%2bb", "a%2Fb", "a/b", "a%3Bb", "a;b", "a%25b", "a*b",
    ] {
        s.push(
            http(
                &format!("put key {k}"),
                "PUT",
                &format!("/riak/{{p}}keys/{k}"),
                Status,
            )
            .body("text/plain", format!("sent as {k}")),
        );
    }
    for k in ["a+b", "a%20b", "a%2Bb", "a%2Fb", "a/b", "a;b", "a%25b"] {
        s.push(get(
            &format!("get key {k}"),
            &format!("/riak/{{p}}keys/{k}"),
            Text,
        ));
    }
    s.extend([
        get(
            "keys of escaped keys",
            "/buckets/{p}keys/keys?keys=stream",
            Keys,
        ),
        get("keys=true", "/buckets/{p}keys/keys?keys=true", Keys),
        http("delete a+b", "DELETE", "/riak/{p}keys/a+b", Status),
        get(
            "get a%20b after deleting a+b",
            "/riak/{p}keys/a%20b",
            Status,
        ),
        json_put(
            "allow_mult on cnt2",
            "/buckets/{p}cnt2/props",
            r#"{"props":{"allow_mult":true}}"#,
        ),
        http(
            "counter c+1",
            "POST",
            "/buckets/{p}cnt2/counters/c+1?returnvalue=true",
            Text,
        )
        .body("application/json", "2"),
        get("counter c%201", "/buckets/{p}cnt2/counters/c%201", Text),
    ]);
    for k in ["a%20b", "a%2Bb", "a%2Fb", "a%3Bb", "a%25b", "a*b"] {
        s.push(http(
            &format!("delete key {k}"),
            "DELETE",
            &format!("/riak/{{p}}keys/{k}"),
            Status,
        ));
    }
    s.extend([
        get("keys at once after deleting all of them", "/buckets/{p}keys/keys?keys=true", Keys),
        // SCHEMA AND INDEX ERRORS
        http("put schema, malformed XML", "PUT", "/search/schema/{p}bad", Status).body("application/xml", r#"<schema name="x""#),
        http("put schema, no uniqueKey", "PUT", "/search/schema/{p}bad", Status).body(
            "application/xml",
            r#"<?xml version="1.0"?><schema name="{p}bad" version="1.5"><fields><field name="a" type="string"/></fields></schema>"#,
        ),
        get("get missing schema", "/search/schema/{p}none", Status),
        json_put("put index, unknown schema", "/search/index/{p}noschema", r#"{"schema":"{p}none"}"#),
        get("get index after failed put", "/search/index/{p}noschema", Text),
        // INDEX SETUP, FIRST RUN
        http("reset props", "DELETE", "/buckets/{p}ens/props", Status),
        http("delete index", "DELETE", "/search/index/{p}ens", Status),
        wait_cores("ens", false),
        http("put schema v1", "PUT", "/search/schema/{p}ens", Status).body("application/xml", probe2_schema("ens", V1)),
        get("get schema", "/search/schema/{p}ens", Text),
        json_put("put index", "/search/index/{p}ens", r#"{"schema":"{p}ens"}"#),
        get("get index at once", "/search/index/{p}ens", Json),
        json_put("put index again while it exists", "/search/index/{p}ens", r#"{"schema":"{p}ens"}"#),
        json_put("put props", "/buckets/{p}ens/props", r#"{"props":{"search_index":"{p}ens","last_write_wins":false}}"#),
        json_put("put d1", "/riak/{p}ens/d1", r#"{"repair_stage":"s","color":"red","size":"L"}"#),
        json_put("put d2", "/riak/{p}ens/d2", r#"{"repair_stage":"s","color":"red"}"#),
        wait_found("ens", "color:red", 2),
        // SCHEMA UPLOADED AGAIN, INDEX KEPT
        http("put schema v2", "PUT", "/search/schema/{p}ens", Status).body("application/xml", probe2_schema("ens", V2)),
        sleep(3000),
        q("old field after the new schema", "ens", "q=color:red&rows=0"),
        q("new field after the new schema", "ens", "q=size:L&rows=0"),
        json_put("put d3", "/riak/{p}ens/d3", r#"{"repair_stage":"s","color":"red","size":"L"}"#),
        wait_found("ens", "color:red", 3),
        q("new field after a new put", "ens", "q=size:L&rows=0"),
        // INDEX SETUP, SECOND RUN
        http("reset props", "DELETE", "/buckets/{p}ens/props", Status),
        http("delete index", "DELETE", "/search/index/{p}ens", Status),
        get("get index at once after delete", "/search/index/{p}ens", Status),
        wait_cores("ens", false),
        http("put schema v2 again", "PUT", "/search/schema/{p}ens", Status).body("application/xml", probe2_schema("ens", V2)),
        json_put("put index", "/search/index/{p}ens", r#"{"schema":"{p}ens"}"#),
        wait_cores("ens", true),
        json_put("put props", "/buckets/{p}ens/props", r#"{"props":{"search_index":"{p}ens","last_write_wins":false}}"#),
        sleep(3000),
        q("re-created index holds nothing", "ens", "q=*:*&rows=0"),
        json_put("re-put d2", "/riak/{p}ens/d2", r#"{"repair_stage":"s","color":"red","size":"L"}"#),
        wait_found("ens", "size:L", 1),
        q("after re-put, all", "ens", "q=*:*&rows=0"),
        q("after re-put, old field", "ens", "q=color:red&rows=0"),
        // PROPS AT ONCE AFTER INDEX CREATION
        http("put schema imm", "PUT", "/search/schema/{p}imm", Status).body("application/xml", probe2_schema("imm", V1)),
        json_put("put index imm", "/search/index/{p}imm", r#"{"schema":"{p}imm"}"#),
        json_put("put props at once", "/buckets/{p}imm/props", r#"{"props":{"search_index":"{p}imm"}}"#),
        json_put("put early", "/riak/{p}imm/early", r#"{"repair_stage":"early"}"#),
        wait_found("imm", "repair_stage:early", 1),
        // SEARCH_INDEX SET ON A BUCKET THAT ALREADY HOLDS DATA
        json_put("put old1", "/riak/{p}pre/old1", r#"{"repair_stage":"old"}"#),
        json_put("put old2", "/riak/{p}pre/old2", r#"{"repair_stage":"old"}"#),
        json_put("search_index on pre", "/buckets/{p}pre/props", r#"{"props":{"search_index":"{p}imm"}}"#),
        sleep(3000),
        q("objects written before search_index", "imm", "q=repair_stage:old&rows=0"),
        json_put("re-put old1", "/riak/{p}pre/old1", r#"{"repair_stage":"old"}"#),
        wait_found("imm", "repair_stage:old", 1),
        q("two buckets on one index", "imm", "q=*:*&rows=0&facet=true&facet.field=_yz_rb"),
        // URL LENGTH AND CLAUSE COUNT
        get("longest URL", "/search/query/{p}imm?wt=json&rows=0&q=repair_stage:{pad:8177}", Status),
        get("URL one byte too long", "/search/query/{p}imm?wt=json&rows=0&q=repair_stage:{pad:8178}", Status),
        q("1024 values in a group", "imm", &format!("rows=0&q=repair_stage:(a{})", "+OR+a".repeat(1023))),
        q("1025 values in a group", "imm", &format!("rows=0&q=repair_stage:(a{})", "+OR+a".repeat(1024))),
        q(
            "1025 values in two groups",
            "imm",
            &format!("rows=0&q=repair_stage:(a{})+OR+repair_stage:(a{})", "+OR+a".repeat(511), "+OR+a".repeat(512)),
        ),
        // CLEANUP
        http("reset props ens", "DELETE", "/buckets/{p}ens/props", Status),
        http("reset props imm", "DELETE", "/buckets/{p}imm/props", Status),
        http("reset props pre", "DELETE", "/buckets/{p}pre/props", Status),
        http("delete index ens", "DELETE", "/search/index/{p}ens", Status),
        http("delete index imm", "DELETE", "/search/index/{p}imm", Status),
    ]);
    s
}

pub struct Answer {
    pub req: Option<Req>,
    pub resp: Resp,
}

fn substitute(text: &str, side: &Side, vars: &HashMap<&str, String>) -> String {
    let mut t = text.replace("{p}", &side.prefix);
    for (k, v) in vars {
        t = t.replace(&format!("{{{k}:enc}}"), &encode_www_form(v));
        t = t.replace(&format!("{{{k}}}"), v);
    }
    t
}

/// `{pad:N}`: x's so that the path and query string are N bytes long.
fn pad(url: &str, base_len: usize) -> String {
    let Some(start) = url.find("{pad:") else {
        return url.to_string();
    };
    let end = start + url[start..].find('}').unwrap();
    let n: usize = url[start + 5..end].parse().unwrap();
    let fixed = url.len() - base_len - (end + 1 - start);
    format!(
        "{}{}{}",
        &url[..start],
        "x".repeat(n.saturating_sub(fixed)),
        &url[end + 1..]
    )
}

/// Runs every step on one side and returns the answers, one per step.
pub fn run(steps: &[Step], side: &Side) -> Vec<Answer> {
    let mut vars: HashMap<&str, String> = HashMap::new();
    let mut out = Vec::new();
    for step in steps {
        let answer = match &step.action {
            Action::Http {
                method,
                path,
                headers,
                body,
                capture,
                ..
            } => {
                let url = side.url(&substitute(path, side, &vars));
                let url = if path.starts_with("solr:") {
                    url
                } else {
                    pad(&url, side.base.len())
                };
                let mut req = Req::new(method, &url);
                for (k, v) in headers {
                    req = req.header(k, &substitute(v, side, &vars));
                }
                req.body = body.as_ref().map(|b| match std::str::from_utf8(b) {
                    Ok(text) => substitute(text, side, &vars).into_bytes(),
                    Err(_) => b.clone(),
                });
                let mut resp = side.send(&req);
                // Riak's /stats times out now and then under load.
                for _ in 0..5 {
                    if !(path == "/stats" && resp.status == 500) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(500));
                    resp = side.send(&req);
                }
                if let Some((name, what)) = capture {
                    let value = match what {
                        Capture::Header(h) => resp.header(h).map(str::to_owned),
                        Capture::Json(p) => resp
                            .json()
                            .and_then(|j| j.pointer(p).and_then(Value::as_str).map(str::to_owned)),
                    };
                    vars.insert(name, value.unwrap_or_default());
                }
                Answer {
                    req: Some(req),
                    resp,
                }
            }
            Action::Sleep(ms) => {
                thread::sleep(Duration::from_millis(*ms));
                synthetic(true, String::new())
            }
            Action::WaitFound(index, q, n) => {
                let index = substitute(index, side, &vars);
                let ok = side.wait(20, || side.num_found(&index, q) == Some(*n));
                synthetic(ok, format!("numFound {:?}", side.num_found(&index, q)))
            }
            Action::WaitCores(index, listed) => {
                let index = substitute(index, side, &vars);
                let ok = side.wait(60, || side.in_cores(&index) == *listed);
                synthetic(ok, String::new())
            }
        };
        out.push(answer);
    }
    out
}

fn synthetic(ok: bool, body: String) -> Answer {
    Answer {
        req: None,
        resp: Resp {
            status: if ok { 200 } else { 408 },
            headers: Vec::new(),
            body: body.into_bytes(),
        },
    }
}

pub fn compare(step: &Step, r: &Answer, c: &Answer, norm: &Norm) -> Outcome {
    let (r, c) = (&r.resp, &c.resp);
    let check = match &step.action {
        Action::Http { check, .. } => check,
        _ => &Check::Status,
    };
    let status_only = || match status_first(r, c) {
        Some(Outcome::Diff(d)) => Outcome::Diff(d),
        Some(Outcome::NotImplemented) => Outcome::NotImplemented,
        _ => Outcome::Same,
    };
    match check {
        Check::Status => {
            if compare::not_implemented(c) && r.status != 400 {
                Outcome::NotImplemented
            } else if r.status != c.status {
                Outcome::Diff(format!(
                    "status {} vs {}: {}",
                    r.status,
                    c.status,
                    compare::short(&c.text())
                ))
            } else {
                Outcome::Same
            }
        }
        Check::Search => {
            let qs = r_query_string(step);
            compare::search(&qs, r, c, norm)
        }
        _ => {
            if let Some(o) = status_first(r, c) {
                return o;
            }
            match check {
                Check::Text => text(r, c, norm),
                Check::Headers(names) => {
                    for name in *names {
                        if r.header(name).is_some() != c.header(name).is_some() {
                            return Outcome::Diff(format!(
                                "header {name}: {:?} vs {:?}",
                                r.header(name),
                                c.header(name)
                            ));
                        }
                    }
                    text(r, c, norm)
                }
                Check::Json => json_diff(norm.reference(r), norm.candidate(c), |v| v),
                Check::Fields(pointers) => json_diff(norm.reference(r), norm.candidate(c), |v| {
                    let picked: serde_json::Map<String, Value> = pointers
                        .iter()
                        .map(|p| (p.to_string(), v.pointer(p).cloned().unwrap_or(Value::Null)))
                        .collect();
                    Value::Object(picked)
                }),
                Check::Keys => {
                    let (rk, ck) = (keys(&norm.ref_text(r)), keys(&norm.cand_text(c)));
                    if rk == ck {
                        Outcome::Same
                    } else {
                        Outcome::Diff(format!("keys {rk:?} vs {ck:?}"))
                    }
                }
                Check::Cores(names) => {
                    let pick = |resp: &Resp, prefix: &str| -> Vec<String> {
                        let j = resp.json().unwrap_or(Value::Null);
                        names
                            .iter()
                            .map(|n| {
                                let core = &j["status"][n.replace("{p}", prefix)];
                                format!(
                                    "{n}: listed {}, schema {}, startTime {}, uptime {}",
                                    core.is_object(),
                                    core["schema"]
                                        .as_str()
                                        .unwrap_or("-")
                                        .replace(prefix, "{p}"),
                                    core.get("startTime").is_some(),
                                    core.get("uptime").is_some()
                                )
                            })
                            .collect()
                    };
                    let (a, b) = (pick(r, norm.ref_prefix), pick(c, norm.cand_prefix));
                    if a == b {
                        Outcome::Same
                    } else {
                        Outcome::Diff(format!("{a:?} vs {b:?}"))
                    }
                }
                Check::Status | Check::Search => status_only(),
            }
        }
    }
}

fn r_query_string(step: &Step) -> String {
    match &step.action {
        Action::Http { path, body, .. } => match path.split_once('?') {
            Some((_, qs)) => qs.to_string(),
            None => body
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default(),
        },
        _ => String::new(),
    }
}

fn text(r: &Resp, c: &Resp, norm: &Norm) -> Outcome {
    let same = if std::str::from_utf8(&r.body).is_ok() {
        norm.ref_text(r) == norm.cand_text(c)
    } else {
        r.body == c.body
    };
    if same {
        Outcome::Same
    } else {
        Outcome::Diff(format!(
            "body {:?} vs {:?}",
            compare::short(&norm.ref_text(r)),
            compare::short(&norm.cand_text(c))
        ))
    }
}

fn json_diff(r: Option<Value>, c: Option<Value>, pick: impl Fn(Value) -> Value) -> Outcome {
    match (r, c) {
        (Some(r), Some(c)) => match compare::diff("", &pick(r), &pick(c)) {
            Some(d) => Outcome::Diff(d),
            None => Outcome::Same,
        },
        (r, c) => Outcome::Diff(format!("JSON {r:?} vs {c:?}")),
    }
}

/// The keys of a `keys=stream` answer (concatenated objects) or a `keys=true` one, sorted.
fn keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = serde_json::Deserializer::from_str(text)
        .into_iter::<Value>()
        .map_while(Result::ok)
        .flat_map(|v| match v.get("keys") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    keys.sort();
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_keys_are_merged() {
        assert_eq!(
            keys(r#"{"keys":[]}{"keys":["b"]}{"keys":["a"]}"#),
            vec!["a", "b"]
        );
    }

    #[test]
    fn pads_to_the_length() {
        let url = pad("http://h:1/s?q=a:{pad:20}", "http://h:1".len());
        assert_eq!(url.len() - "http://h:1".len(), 20);
    }

    #[test]
    fn erlang_term_starts_with_the_version() {
        let t = erlang_term();
        assert_eq!(&t[..2], &[131, 108]);
        assert_eq!(*t.last().unwrap(), 106);
    }
}
