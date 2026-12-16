//! Expected values were recorded from Riak 2.2.3 / Solr 4.10.4 on the same ten
//! documents (index `sea_idx`, 2026-12-15). Ties between equal sort keys are
//! left out: Solr breaks them by its internal document order.

use super::*;
use serde_json::json;
use twin_model::{FieldDef, FieldType, Value as V};

fn def(name: &str, ty: FieldType, multi: bool, indexed: bool, stored: bool) -> FieldDef {
    FieldDef {
        name: name.into(),
        ty,
        multi_valued: multi,
        indexed,
        stored,
        required: false,
    }
}

/// The `sea_schema` of the measurements.
pub(crate) fn schema() -> Schema {
    use FieldType::*;
    let mut fields = vec![
        def("type", Str, false, true, true),
        def("repair_stage", Str, false, true, true),
        def("detail_depot_id", Str, false, true, true),
        def("detail_ticket_id", Str, false, true, true),
        def("detail_rushed", Bool, false, true, true),
        def("depot_list", Str, true, true, true),
        def("int_list", Int, true, true, true),
        def("bool_list", Bool, true, true, true),
        def("hidden", Str, false, true, false),
        def("noidx", Str, false, false, true),
    ];
    for f in ["_yz_id", "_yz_rk", "_yz_rt", "_yz_rb"] {
        fields.push(def(f, Str, false, true, true));
    }
    for f in ["_yz_ed", "_yz_pn", "_yz_fpn", "_yz_vtag", "_yz_err"] {
        fields.push(def(f, Str, false, true, false));
    }
    let dynamic = vec![
        def("*_id", Str, false, true, true),
        def("*_int", Int, false, true, true),
        def("*_str", Str, false, true, true),
        def("*_bool", Bool, false, true, true),
        def("*_dt", Date, false, true, true),
        def("*_dts", Date, true, true, true),
        def("*", Ignored, true, false, false),
    ];
    Schema::new("sea_schema".into(), fields, dynamic, "_yz_id".into())
}

fn ms(text: &str) -> V {
    let ts: jiff::Timestamp = text.parse().unwrap();
    V::Date(ts.as_millisecond())
}

fn s(text: &str) -> V {
    V::Str(text.into())
}

pub(crate) fn doc(key: &str, fields: &[(&str, V)]) -> Arc<Doc> {
    let mut doc = Doc::default();
    doc.push("_yz_id", s(&format!("1*default*sea_b*{key}*1")));
    doc.push("_yz_rk", s(key));
    doc.push("_yz_rt", s("default"));
    doc.push("_yz_rb", s("sea_b"));
    for (name, value) in fields {
        doc.push(name, value.clone());
    }
    Arc::new(doc)
}

/// The ten documents, lists in the order Riak stores them (reversed).
fn docs() -> Vec<Arc<Doc>> {
    vec![
        doc(
            "d01",
            &[
                ("type", s("a")),
                ("repair_stage", s("sold")),
                ("detail_depot_id", s("100")),
                ("detail_ticket_id", s("r1")),
                ("detail_rushed", V::Bool(true)),
                ("depot_list", s("100")),
                ("depot_list", s("200")),
                ("int_list", V::Int(-3)),
                ("int_list", V::Int(5)),
                ("n_int", V::Int(3)),
                ("detail_received_dt", ms("2026-01-01T10:00:00Z")),
                ("detail_rider_id", s("c1")),
                ("hidden", s("h1")),
                ("noidx", s("x1")),
                ("tags_dts", ms("2025-06-01T00:00:00.5Z")),
                ("tags_dts", ms("2026-01-01T00:00:00Z")),
                ("flag_bool", V::Bool(true)),
            ],
        ),
        doc(
            "d02",
            &[
                ("type", s("a")),
                ("repair_stage", s("canceled")),
                ("detail_depot_id", s("100")),
                ("detail_ticket_id", s("r1")),
                ("detail_rushed", V::Bool(false)),
                ("depot_list", s("200")),
                ("n_int", V::Int(10)),
                ("detail_received_dt", ms("2026-01-02T10:00:00.123Z")),
                ("flag_bool", V::Bool(false)),
            ],
        ),
        doc(
            "d03",
            &[
                ("type", s("b")),
                ("repair_stage", s("allocated")),
                ("detail_depot_id", s("200")),
                ("detail_ticket_id", s("r2")),
                ("n_int", V::Int(2)),
                ("detail_received_dt", ms("2026-01-03T10:00:00.1Z")),
                ("detail_rider_id", s("c2")),
                ("noidx", s("x3")),
            ],
        ),
        doc(
            "d04",
            &[
                ("type", s("b")),
                ("repair_stage", s("allocated")),
                ("detail_depot_id", s("200")),
                ("detail_ticket_id", s("r3")),
                ("detail_rushed", V::Bool(true)),
                ("n_int", V::Int(-5)),
            ],
        ),
        doc(
            "D05",
            &[
                ("repair_stage", s("Sold")),
                ("detail_depot_id", s("0100")),
                ("detail_rider_id", s("")),
                ("detail_received_dt", ms("2999-01-01T00:00:00Z")),
            ],
        ),
        doc(
            "d06",
            &[
                ("type", s("a")),
                ("repair_stage", s("sold")),
                ("detail_depot_id", s("300")),
                ("n_int", V::Int(3)),
                ("detail_received_dt", ms("2026-01-01T10:00:00Z")),
            ],
        ),
        doc(
            "d07",
            &[
                ("type", s("c")),
                ("repair_stage", s("")),
                ("detail_ticket_id", s("r2")),
                ("detail_rushed", V::Bool(false)),
                ("n_int", V::Int(0)),
                ("detail_received_dt", ms("1969-12-31T23:59:59.999Z")),
            ],
        ),
        doc(
            "d08",
            &[
                ("type", s("b")),
                ("repair_stage", s("allocated")),
                ("detail_depot_id", s("100")),
                ("detail_ticket_id", s("r1")),
                ("int_list", V::Int(7)),
                ("bool_list", V::Bool(false)),
                ("bool_list", V::Bool(true)),
            ],
        ),
        doc(
            "d09",
            &[
                ("type", s(" a")),
                ("repair_stage", s("é")),
                ("detail_depot_id", s("Z")),
                ("detail_ticket_id", s("r10")),
            ],
        ),
        doc(
            "d10",
            &[
                ("type", s("a")),
                ("repair_stage", s("sold")),
                ("detail_depot_id", s("100")),
                ("detail_ticket_id", s("R1")),
            ],
        ),
    ]
}

/// Runs a request with `filter` standing for `q`; `wt=json` is added.
fn run_on(
    docs: &[Arc<Doc>],
    query: &str,
    filter: impl Fn(&Doc) -> bool,
) -> Result<Value, SearchError> {
    let mut list = vec![("wt".to_string(), "json".to_string())];
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        list.push((k.to_string(), v.replace('+', " ")));
    }
    let params = Params::new(&list)?;
    search_with(&schema(), docs, &params, || Ok(filter))
}

fn run(query: &str) -> Value {
    run_on(&docs(), query, |_| true).unwrap()
}

fn run_where(query: &str, field: &str, value: &str) -> Value {
    run_on(&docs(), query, |d| {
        d.values(field)
            .iter()
            .any(|v| matches!(v, V::Str(x) if &**x == value))
    })
    .unwrap()
}

fn err(query: &str) -> (u16, String) {
    let e = run_on(&docs(), query, |_| true).unwrap_err();
    (e.status, e.msg)
}

/// The `_yz_rk` of each returned document.
fn keys(body: &Value) -> Vec<&str> {
    body["response"]["docs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["_yz_rk"].as_str().unwrap())
        .collect()
}

#[test]
fn sorts_by_type_with_missing_values_last() {
    let cases = [
        (
            "detail_rushed+asc,_yz_rk+asc",
            "d02 d07 d01 d04 D05 d03 d06 d08 d09 d10",
        ),
        (
            "detail_rushed+desc,_yz_rk+desc",
            "d04 d01 d07 d02 d10 d09 d08 d06 d03 D05",
        ),
        (
            "detail_received_dt+asc,_yz_rk+desc",
            "d07 d06 d01 d02 d03 D05 d10 d09 d08 d04",
        ),
        (
            "repair_stage+asc,_yz_rk+asc",
            "d07 D05 d03 d04 d08 d02 d01 d06 d10 d09",
        ),
        (
            "repair_stage+desc,_yz_rk+asc",
            "d09 d01 d06 d10 d02 d03 d04 d08 D05 d07",
        ),
        (
            "n_int+desc,_yz_rk+desc",
            "d02 d06 d01 d03 d07 d04 d10 d09 d08 D05",
        ),
        (
            "detail_depot_id+desc,detail_rushed+asc,type+desc,n_int+asc",
            "d09 d06 d04 d03 d02 d01 d08 d10 D05 d07",
        ),
        (
            "hidden+desc,_yz_rk+asc",
            "d01 D05 d02 d03 d04 d06 d07 d08 d09 d10",
        ),
        // Odd but accepted spellings.
        (
            "type+asc+,+n_int+desc,_yz_rk+asc",
            "d09 d02 d01 d06 d10 d03 d04 d08 d07 D05",
        ),
        (
            "type+top,n_int+bottom,_yz_rk+asc",
            "d07 d04 d03 d08 d01 d06 d02 d10 d09 D05",
        ),
        ("_yz_rk+ASC,", "D05 d01 d02 d03 d04 d06 d07 d08 d09 d10"),
        ("+_yz_rk++Desc+", "d10 d09 d08 d07 d06 d04 d03 d02 d01 D05"),
        ("_yz_rk\tasc", "D05 d01 d02 d03 d04 d06 d07 d08 d09 d10"),
    ];
    for (sort, expected) in cases {
        let body = run(&format!("q=*:*&fl=_yz_rk&sort={sort}"));
        assert_eq!(keys(&body).join(" "), expected, "sort={sort}");
        assert!(body["response"].get("maxScore").is_none());
    }
}

#[test]
fn stray_commas_make_field_names() {
    // `,n_int` falls on `*_int`: a valid int field that no document has.
    let body = run("q=*:*&fl=_yz_rk,type&sort=type+asc,,n_int+desc");
    let types: Vec<&str> = body["response"]["docs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["type"].as_str().unwrap_or("-"))
        .collect();
    assert_eq!(types, [" a", "a", "a", "a", "a", "b", "b", "b", "c", "-"]);
    assert_eq!(keys(&run("q=*:*&fl=_yz_rk&sort=,n_int+asc")).len(), 10);
    assert_eq!(keys(&run("q=*:*&fl=_yz_rk&sort=type,n_int+desc")).len(), 10);
}

#[test]
fn sort_errors() {
    let order = |spec: &str, pos: usize| {
        (
            400,
            format!("Can't determine a Sort Order (asc or desc) in sort spec '{spec}', pos={pos}"),
        )
    };
    let field = |name: &str| {
        (
            400,
            format!("can not sort on a field which is neither indexed nor has doc values: {name}"),
        )
    };
    let multi = |name: &str| (400, format!("can not sort on multivalued field: {name}"));
    assert_eq!(err("sort=_yz_rk"), order("_yz_rk", 6));
    assert_eq!(err("sort=+"), order(" ", 1));
    assert_eq!(err("sort=_yz_rk+up"), order("_yz_rk up", 6));
    assert_eq!(
        err("sort=_yz_rk+asc+n_int+desc"),
        order("_yz_rk asc n_int desc", 6)
    );
    assert_eq!(
        err("sort=type+asc,n_int+desc,+"),
        order("type asc,n_int desc, ", 21)
    );
    assert_eq!(err("sort=type+asc,n_int"), order("type asc,n_int", 14));
    assert_eq!(err("sort=type+asc,n_int+"), order("type asc,n_int ", 14));
    assert_eq!(err("sort=,_yz_rk+asc"), field(",_yz_rk"));
    assert_eq!(err("sort=,,_yz_rk+asc"), field(",,_yz_rk"));
    assert_eq!(err("sort=nofield+asc"), field("nofield"));
    assert_eq!(err("sort=noidx+asc"), field("noidx"));
    assert_eq!(err("sort=depot_list+asc"), multi("depot_list"));
    assert_eq!(err("sort=int_list+asc"), multi("int_list"));
    assert_eq!(err("sort=tags_dts+asc"), multi("tags_dts"));
    // Solr checks start and rows before the sort.
    assert_eq!(
        err("rows=abc&sort=nofield+asc"),
        (500, "For input string: \"abc\"".into())
    );
    assert_eq!(
        err("rows=abc&start=x"),
        (500, "For input string: \"x\"".into())
    );
}

#[test]
fn rows_and_start() {
    let body = run("q=*:*&fl=_yz_rk&sort=_yz_rk+asc&rows=-1");
    assert_eq!(
        body["response"],
        json!({"numFound": 10, "start": 0, "docs": []})
    );
    let body = run("q=*:*&fl=_yz_rk&sort=_yz_rk+asc&start=20");
    assert_eq!(
        body["response"],
        json!({"numFound": 10, "start": 20, "docs": []})
    );
    assert_eq!(
        keys(&run("q=*:*&fl=_yz_rk&sort=_yz_rk+asc&start=8&rows=5")),
        ["d09", "d10"]
    );
    assert_eq!(
        keys(&run("q=*:*&fl=_yz_rk&sort=_yz_rk+asc&rows=2&rows=3")),
        ["D05", "d01"]
    );
    assert_eq!(keys(&run("q=*:*&fl=_yz_rk&sort=_yz_rk+asc")).len(), 10);
    assert_eq!(
        keys(&run("q=*:*&fl=_yz_rk&sort=_yz_rk+asc&rows=100000")).len(),
        10
    );
    assert_eq!(err("rows=2.5"), (500, "For input string: \"2.5\"".into()));
    assert_eq!(err("rows"), (500, "For input string: \"\"".into()));
    assert_eq!(err("start=-1&rows=2").0, 500);
    assert_eq!(err("rows=2147483647&start=1").0, 500);
    assert_eq!(
        err("rows=99999999999"),
        (500, "For input string: \"99999999999\"".into())
    );
}

#[test]
fn score_order_and_max_score() {
    let body = run("q=*:*&fl=_yz_rk&rows=3");
    assert_eq!(body["response"]["maxScore"], json!(1.0));
    assert_eq!(keys(&body).len(), 3);
    let body = run("q=*:*&fl=_yz_rk&rows=3&sort=");
    assert_eq!(body["response"]["maxScore"], json!(1.0));
    let body = run("q=*:*&fl=_yz_rk,score&sort=_yz_rk+asc&rows=1");
    assert_eq!(
        body["response"]["docs"],
        json!([{"_yz_rk": "D05", "score": 1.0}])
    );
    assert_eq!(body["response"]["maxScore"], json!(1.0));
    let body = run_on(&docs(), "fl=_yz_rk,score&sort=_yz_rk+asc", |_| false).unwrap();
    assert_eq!(
        body["response"],
        json!({"numFound": 0, "start": 0, "maxScore": 0.0, "docs": []})
    );
}

#[test]
fn field_lists() {
    let one = |fl: &str| {
        run_where(&format!("{fl}&rows=1"), "_yz_rk", "d01")["response"]["docs"][0].clone()
    };
    let all = json!({
        "flag_bool": true, "tags_dts": ["2025-06-01T00:00:00.5Z", "2026-01-01T00:00:00Z"], "noidx": "x1",
        "detail_rider_id": "c1", "detail_received_dt": "2026-01-01T10:00:00Z", "n_int": 3,
        "int_list": [-3, 5], "depot_list": ["100", "200"], "detail_rushed": true, "detail_ticket_id": "r1",
        "detail_depot_id": "100", "repair_stage": "sold", "type": "a", "_yz_id": "1*default*sea_b*d01*1",
        "_yz_rk": "d01", "_yz_rt": "default", "_yz_rb": "sea_b"
    });
    assert_eq!(one(""), all);
    assert_eq!(one("fl=*"), all);
    assert_eq!(one("fl="), all);
    assert_eq!(one("fl=_yz_rk,*"), all);
    let mut with_score = all.clone();
    with_score["score"] = json!(1.0);
    assert_eq!(one("fl=*,score"), with_score);
    assert_eq!(one("fl=_yz_rk+type"), json!({"type": "a", "_yz_rk": "d01"}));
    assert_eq!(
        one("fl=+_yz_rk+,+type+"),
        json!({"type": "a", "_yz_rk": "d01"})
    );
    assert_eq!(
        one("fl=_yz_rk&fl=type"),
        json!({"type": "a", "_yz_rk": "d01"})
    );
    assert_eq!(
        one("fl=_yz_rk,type,_yz_rk"),
        json!({"type": "a", "_yz_rk": "d01"})
    );
    assert_eq!(one("fl=nofield,_yz_rk"), json!({"_yz_rk": "d01"}));
    assert_eq!(one("fl=nofield"), json!({}));
    assert_eq!(one("fl=score"), json!({"score": 1.0}));
    assert_eq!(
        one("fl=_yz_*"),
        json!({"_yz_id": "1*default*sea_b*d01*1", "_yz_rk": "d01", "_yz_rt": "default", "_yz_rb": "sea_b"})
    );
    assert_eq!(one("fl=*_int"), json!({"n_int": 3}));
    assert_eq!(
        one("fl=hidden,noidx,_yz_pn,_yz_rk"),
        json!({"noidx": "x1", "_yz_rk": "d01"})
    );
    for fl in [
        "x:_yz_rk",
        "_yz_rk,[docid]",
        "_yz_rk,,type",
        "sum(n_int,1)",
        "_yz_rk|type",
    ] {
        let (status, msg) = err(&format!("fl={fl}"));
        assert_eq!(status, 400);
        assert!(
            msg.starts_with("not implemented by the twin: fl item"),
            "{fl}: {msg}"
        );
    }
}

#[test]
fn cursor_walk_ends_with_the_same_mark() {
    let page = |mark: &str| {
        run(&format!(
            "q=*:*&fl=_yz_rk&rows=3&sort=_yz_id+asc&cursorMark={mark}"
        ))
    };
    let mut mark = "*".to_string();
    let mut pages = Vec::new();
    loop {
        let body = page(&mark);
        assert_eq!(body["response"]["numFound"], 10);
        assert!(body["response"].get("maxScore").is_none());
        let next = body["nextCursorMark"].as_str().unwrap().to_string();
        assert!(
            next.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '*'),
            "{next}"
        );
        if next == mark {
            assert!(keys(&body).is_empty());
            break;
        }
        pages.push(keys(&body).join(" "));
        mark = next;
    }
    assert_eq!(pages, ["D05 d01 d02", "d03 d04 d06", "d07 d08 d09", "d10"]);
}

#[test]
fn cursor_marks_hold_values_only() {
    let first = run("q=*:*&fl=_yz_rk&rows=3&sort=_yz_id+asc&cursorMark=*");
    let mark = first["nextCursorMark"].as_str().unwrap();
    // The same mark with the direction reversed, as in Solr.
    let back = run(&format!(
        "q=*:*&fl=_yz_rk&rows=3&sort=_yz_id+desc&cursorMark={mark}"
    ));
    assert_eq!(keys(&back), ["d01", "D05"]);
    // A mark of another sort.
    assert_eq!(
        err(&format!("sort=n_int+asc,_yz_id+asc&cursorMark={mark}")),
        (
            400,
            format!("cursorMark does not work with current sort (wrong size): {mark}")
        )
    );
    let two = run("q=*:*&fl=_yz_rk&rows=3&sort=n_int+asc,_yz_id+asc&cursorMark=*");
    assert_eq!(keys(&two), ["d04", "d07", "d03"]);
    let mark2 = two["nextCursorMark"].as_str().unwrap();
    assert_eq!(
        keys(&run(&format!(
            "q=*:*&fl=_yz_rk&rows=3&sort=n_int+asc,_yz_id+asc&cursorMark={mark2}"
        )))
        .len(),
        3
    );
    assert_eq!(
        err(&format!("sort=type+asc,_yz_id+asc&cursorMark={mark2}")).0,
        500
    );
}

#[test]
fn cursor_survives_writes_between_pages() {
    let mut index = docs();
    let first = run_on(
        &index,
        "q=*:*&fl=_yz_rk&rows=4&sort=detail_depot_id+asc,_yz_id+asc&cursorMark=*",
        |_| true,
    )
    .unwrap();
    assert_eq!(keys(&first), ["D05", "d01", "d02", "d08"]);
    let mark = first["nextCursorMark"].as_str().unwrap();
    index.retain(|d| d.values("_yz_rk")[0] != s("d01") && d.values("_yz_rk")[0] != s("d10"));
    index.push(doc("e1", &[("detail_depot_id", s("100"))]));
    index.push(doc("a0", &[("detail_depot_id", s("100"))]));
    let q =
        format!("q=*:*&fl=_yz_rk&rows=10&sort=detail_depot_id+asc,_yz_id+asc&cursorMark={mark}");
    let next = run_on(&index, &q, |_| true).unwrap();
    assert_eq!(keys(&next), ["e1", "d03", "d04", "d06", "d09", "d07"]);
}

#[test]
fn cursor_edges_and_errors() {
    let tie = (
        400,
        "Cursor functionality requires a sort containing a uniqueKey field tie breaker".to_string(),
    );
    let unparsable = |m: &str| {
        (
            400,
            format!(
                "Unable to parse 'cursorMark' after totem: value must either be '*' or the 'nextCursorMark' returned by a previous search: {m}"
            ),
        )
    };
    assert_eq!(err("cursorMark=*&rows=3"), tie);
    assert_eq!(err("cursorMark=*&sort=_yz_rk+desc"), tie);
    assert_eq!(err("cursorMark=&sort=_yz_rk+asc"), tie);
    assert_eq!(
        err("cursorMark=*&sort=_yz_id+asc&start=1"),
        (400, "Cursor functionality requires start=0".into())
    );
    assert_eq!(
        err("cursorMark=zzz&sort=_yz_rk+desc,_yz_id+asc"),
        unparsable("zzz")
    );
    assert_eq!(err("cursorMark=&sort=_yz_id+asc"), unparsable(""));
    assert_eq!(
        err("cursorMark=zz&sort=_yz_id+asc&group=true&group.field=type"),
        unparsable("zz")
    );
    assert_eq!(
        err("cursorMark=*&sort=_yz_id+asc&group=true&group.field=type"),
        (400, "Can not use Grouping with cursorMark".into())
    );
    assert_eq!(
        err("sort=nofield+asc&cursorMark=*&start=1").1,
        "can not sort on a field which is neither indexed nor has doc values: nofield"
    );
    for q in [
        "cursorMark=*&rows=0&sort=_yz_id+asc",
        "cursorMark=*&rows=-1&sort=_yz_id+asc",
    ] {
        let body = run(q);
        assert_eq!(body["nextCursorMark"], "*");
        assert_eq!(body["response"]["docs"], json!([]));
    }
    let none = run_on(&docs(), "cursorMark=*&sort=_yz_id+asc", |_| false).unwrap();
    assert_eq!(none["nextCursorMark"], "*");
    let first = run("q=*:*&fl=_yz_rk&rows=3&sort=score+desc,_yz_id+asc&cursorMark=*&cursorMark=zz");
    assert_eq!(keys(&first), ["D05", "d01", "d02"]);
    assert_eq!(first["response"]["maxScore"], json!(1.0));
}

#[test]
fn facet_fields_of_every_type() {
    let body = run_where(
        "rows=0&facet=true&facet.field=n_int&facet.field=detail_received_dt&facet.field=detail_rushed&facet.field=int_list&facet.field=depot_list&facet.field=tags_dts&facet.field=bool_list",
        "type",
        "b",
    );
    assert_eq!(
        body["facet_counts"],
        json!({"facet_queries": {}, "facet_fields": {
            "n_int": ["-5", 1, "2", 1, "0", 0, "3", 0, "10", 0],
            "detail_received_dt": ["2026-01-03T10:00:00.1Z", 1, "1969-12-31T23:59:59.999Z", 0, "2026-01-01T10:00:00Z", 0, "2026-01-02T10:00:00.123Z", 0, "2999-01-01T00:00:00Z", 0],
            "detail_rushed": ["true", 1, "false", 0],
            "int_list": ["7", 1, "-3", 0, "5", 0],
            "depot_list": ["100", 0, "200", 0],
            "tags_dts": ["2025-06-01T00:00:00.5Z", 0, "2026-01-01T00:00:00Z", 0],
            "bool_list": ["false", 1, "true", 1]
        }, "facet_dates": {}, "facet_ranges": {}, "facet_intervals": {}})
    );
}

#[test]
fn facet_order_limit_and_mincount() {
    let fields =
        |q: &str| run(&format!("rows=0&facet=true&{q}"))["facet_counts"]["facet_fields"].clone();
    let by_count = json!({"type": ["a", 4, "b", 3, " a", 1, "c", 1]});
    let by_value = json!({"type": [" a", 1, "a", 4, "b", 3, "c", 1]});
    assert_eq!(fields("facet.field=type"), by_count);
    assert_eq!(fields("facet.field=type&facet.field=type"), by_count);
    assert_eq!(fields("facet.field=type&facet.sort=true"), by_count);
    assert_eq!(
        fields("facet.field=type&facet.sort=count&facet.limit=-1"),
        by_count
    );
    assert_eq!(fields("facet.field=type&facet.sort=COUNT"), by_value);
    assert_eq!(fields("facet.field=type&facet.sort=_yz_rk+desc"), by_value);
    assert_eq!(fields("facet.field=type&facet.sort="), by_value);
    assert_eq!(
        fields("facet.field=type&facet.limit=-7&facet.mincount=-3"),
        by_value
    );
    assert_eq!(
        fields("facet.field=type&facet.limit=2"),
        json!({"type": ["a", 4, "b", 3]})
    );
    assert_eq!(
        fields("facet.field=type&facet.sort=index&facet.limit=2"),
        json!({"type": [" a", 1, "a", 4]})
    );
    assert_eq!(
        fields("facet.field=type&facet.limit=0"),
        json!({"type": []})
    );
    assert_eq!(
        fields("facet.field=n_int&facet.mincount=1&facet.sort=count"),
        json!({"n_int": ["3", 2, "-5", 1, "0", 1, "2", 1, "10", 1]})
    );
    assert_eq!(
        fields("facet.field=hidden&facet.field=noidx&facet.field=nofield"),
        json!({"hidden": ["h1", 1], "noidx": [], "nofield": []})
    );
    assert_eq!(fields("facet.field="), json!({"": []}));
    let b = run_where(
        "rows=0&facet=true&facet.field=type&facet.mincount=-3",
        "type",
        "b",
    );
    assert_eq!(
        b["facet_counts"]["facet_fields"],
        json!({"type": ["b", 3, " a", 0, "a", 0, "c", 0]})
    );
    // Without facet=true, facet parameters are not read.
    assert!(
        run("rows=0&facet.field=type&facet.mincount=x")
            .get("facet_counts")
            .is_none()
    );
    assert!(
        run("rows=0&facet=false&facet.field=type")
            .get("facet_counts")
            .is_none()
    );
    // Stray parameters of the live client.
    let stray = run(
        "q=*:*&rows=0&facet=true&repair_stage&facet.mincount=0&facet.limit=-1&facet.sort=_yz_rk+desc&&facet.pivot.mincount=-1",
    );
    assert_eq!(stray["facet_counts"]["facet_fields"], json!({}));
    assert!(stray["facet_counts"].get("facet_pivot").is_none());
}

#[test]
fn facet_errors() {
    assert_eq!(err("facet="), (400, "invalid boolean value: ".into()));
    assert_eq!(
        err("facet=1&facet.field=type"),
        (400, "invalid boolean value: 1".into())
    );
    assert_eq!(
        err("facet=true&facet.mincount=&facet.field=type"),
        (400, "For input string: \"\"".into())
    );
    assert_eq!(
        err("facet=true&facet.limit&facet.field=type"),
        (400, "For input string: \"\"".into())
    );
    assert_eq!(
        err("facet=true&facet.pivot=type&facet.pivot.mincount=x"),
        (400, "For input string: \"x\"".into())
    );
    assert_eq!(
        err("facet=true&facet.pivot="),
        (400, "Pivot Facet needs at least one field name: ".into())
    );
    assert_eq!(
        err("sort=nofield+asc&facet=").1,
        "can not sort on a field which is neither indexed nor has doc values: nofield"
    );
    assert_eq!(err("group=x&facet=y").1, "invalid boolean value: x");
    assert_eq!(
        err("group=true&group.field=type&facet=x").1,
        "invalid boolean value: x"
    );
    assert_eq!(err("facet=true&facet.offset=1").0, 400);
    assert_eq!(
        err("facet=true&facet.pivot=type,detail_rushed&facet.pivot=type,detail_rushed").0,
        400
    );
}

#[test]
fn pivots() {
    let pivot =
        |q: &str| run(&format!("rows=0&facet=true&{q}"))["facet_counts"]["facet_pivot"].clone();
    let e = |f: &str, v: Value, c: u32| json!({"field": f, "value": v, "count": c});
    let with = |mut entry: Value, below: Vec<Value>| {
        entry["pivot"] = Value::Array(below);
        entry
    };
    let b = run_where(
        "rows=0&facet=true&facet.pivot=type,detail_rushed",
        "type",
        "b",
    );
    assert_eq!(
        b["facet_counts"]["facet_pivot"],
        json!({"type,detail_rushed": [with(e("type", json!("b"), 3), vec![e("detail_rushed", json!(true), 1)])]})
    );
    let zeros = |t: &str| {
        with(
            e("type", json!(t), 0),
            vec![
                e("detail_rushed", json!(false), 0),
                e("detail_rushed", json!(true), 0),
            ],
        )
    };
    let expected = json!({"type,detail_rushed": [
        with(e("type", json!("b"), 3), vec![e("detail_rushed", json!(true), 1), e("detail_rushed", json!(false), 0)]),
        zeros(" a"), zeros("a"), zeros("c"),
    ]});
    for mincount in ["0", "-1"] {
        let b = run_where(
            &format!(
                "rows=0&facet=true&facet.pivot=type,detail_rushed&facet.pivot.mincount={mincount}"
            ),
            "type",
            "b",
        );
        assert_eq!(b["facet_counts"]["facet_pivot"], expected);
    }
    assert_eq!(
        pivot("facet.pivot=detail_depot_id,n_int,detail_rushed&facet.limit=2"),
        json!({"detail_depot_id,n_int,detail_rushed": [
            with(e("detail_depot_id", json!("100"), 4), vec![
                with(e("n_int", json!(3), 1), vec![e("detail_rushed", json!(true), 1)]),
                with(e("n_int", json!(10), 1), vec![e("detail_rushed", json!(false), 1)]),
            ]),
            with(e("detail_depot_id", json!("200"), 2), vec![
                with(e("n_int", json!(-5), 1), vec![e("detail_rushed", json!(true), 1)]),
                e("n_int", json!(2), 1),
            ]),
        ]})
    );
    assert_eq!(
        pivot("facet.pivot=detail_depot_id,depot_list&facet.pivot=detail_rushed"),
        json!({
            "detail_depot_id,depot_list": [
                with(e("detail_depot_id", json!("100"), 4), vec![e("depot_list", json!("200"), 2), e("depot_list", json!("100"), 1)]),
                e("detail_depot_id", json!("200"), 2), e("detail_depot_id", json!("0100"), 1),
                e("detail_depot_id", json!("300"), 1), e("detail_depot_id", json!("Z"), 1),
            ],
            "detail_rushed": [e("detail_rushed", json!(false), 2), e("detail_rushed", json!(true), 2)],
        })
    );
    assert_eq!(
        pivot("facet.pivot=detail_rushed,detail_depot_id&facet.sort=count&facet.pivot.mincount=1"),
        json!({"detail_rushed,detail_depot_id": [
            with(e("detail_rushed", json!(false), 2), vec![e("detail_depot_id", json!("100"), 1)]),
            with(e("detail_rushed", json!(true), 2), vec![e("detail_depot_id", json!("100"), 1), e("detail_depot_id", json!("200"), 1)]),
        ]})
    );
    let types = |order: [(&str, u32); 4]| order.map(|(t, c)| e("type", json!(t), c)).to_vec();
    assert_eq!(
        pivot("facet.pivot=type&facet.limit=-1"),
        json!({"type": types([(" a", 1), ("a", 4), ("b", 3), ("c", 1)])})
    );
    // facet.mincount does not apply to pivots.
    assert_eq!(
        pivot("facet.pivot=type&facet.mincount=2"),
        json!({"type": types([("a", 4), ("b", 3), (" a", 1), ("c", 1)])})
    );
    assert_eq!(
        pivot("facet.pivot=type,nofield"),
        json!({"type,nofield": types([("a", 4), ("b", 3), (" a", 1), ("c", 1)])})
    );
    assert_eq!(
        pivot("facet.pivot=nofield,type"),
        json!({"nofield,type": []})
    );
    assert_eq!(pivot("facet.pivot=noidx,type"), json!({"noidx,type": []}));
    assert_eq!(pivot("facet.pivot=type&facet.limit=0"), json!({"type": []}));
    assert_eq!(
        pivot("facet.pivot=type+,detail_rushed"),
        json!({"type ,detail_rushed": []})
    );
    let doubled = pivot("facet.pivot=type,,detail_rushed");
    assert_eq!(
        doubled["type,,detail_rushed"][0],
        with(
            e("type", json!("a"), 4),
            vec![
                e("detail_rushed", json!(false), 1),
                e("detail_rushed", json!(true), 1)
            ]
        )
    );
    assert_eq!(
        pivot("facet.pivot=detail_received_dt&facet.limit=2"),
        json!({"detail_received_dt": [e("detail_received_dt", json!("2026-01-01T10:00:00Z"), 2), e("detail_received_dt", json!("1969-12-31T23:59:59.999Z"), 1)]})
    );
}

#[test]
fn pivot_with_zero_counts_in_index_order() {
    let body = run(
        "q=*:*&rows=0&facet=true&facet.pivot=detail_depot_id,repair_stage&facet.pivot.mincount=-1&facet.limit=-1&facet.sort=_yz_rk+desc&facet.field=detail_rushed&facet.field=detail_depot_id&facet.mincount=0",
    );
    let counts = &body["facet_counts"];
    assert_eq!(
        counts["facet_fields"],
        json!({"detail_rushed": ["false", 2, "true", 2], "detail_depot_id": ["0100", 1, "100", 4, "200", 2, "300", 1, "Z", 1]})
    );
    // Solr also listed "tmp", 0: a value of a deleted document.
    let states = ["", "Sold", "allocated", "canceled", "sold", "é"];
    let store = |v: &str, c: u32, counts: [u32; 6]| {
        let below: Vec<Value> = states
            .iter()
            .zip(counts)
            .map(|(s, n)| json!({"field": "repair_stage", "value": s, "count": n}))
            .collect();
        json!({"field": "detail_depot_id", "value": v, "count": c, "pivot": below})
    };
    assert_eq!(
        counts["facet_pivot"],
        json!({"detail_depot_id,repair_stage": [
            store("0100", 1, [0, 1, 0, 0, 0, 0]),
            store("100", 4, [0, 0, 1, 1, 2, 0]),
            store("200", 2, [0, 0, 2, 0, 0, 0]),
            store("300", 1, [0, 0, 0, 0, 1, 0]),
            store("Z", 1, [0, 0, 0, 0, 0, 1]),
        ]})
    );
}

#[test]
fn group_main_with_facets() {
    let body = run(
        "q=*:*&fl=detail_ticket_id,_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.main=true&facet=true&facet.field=detail_ticket_id&facet.field=depot_list&facet.mincount=1&facet.limit=-1&facet.sort=_yz_rk+asc&rows=3",
    );
    assert_eq!(
        body["response"],
        json!({"numFound": 10, "start": 0, "docs": [{"_yz_rk": "D05"}, {"detail_ticket_id": "r1", "_yz_rk": "d01"}, {"detail_ticket_id": "r2", "_yz_rk": "d03"}]})
    );
    assert_eq!(
        body["facet_counts"]["facet_fields"],
        json!({"detail_ticket_id": ["R1", 1, "r1", 3, "r10", 1, "r2", 2, "r3", 1], "depot_list": ["100", 1, "200", 2]})
    );
    let all = run(
        "q=*:*&fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.main=true",
    );
    assert_eq!(keys(&all), ["D05", "d01", "d03", "d04", "d09", "d10"]);
    let two = run(
        "q=*:*&fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.limit=2&group.main=true",
    );
    assert_eq!(
        keys(&two),
        [
            "D05", "d06", "d01", "d02", "d03", "d07", "d04", "d09", "d10"
        ]
    );
    let page = run(
        "q=*:*&fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&rows=2&start=1&group.limit=2&group.main=true",
    );
    assert_eq!(page["response"]["start"], 1);
    assert_eq!(keys(&page), ["d01", "d02", "d03", "d07"]);
    let empty = run(
        "q=*:*&fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&rows=0&group.main=true",
    );
    assert_eq!(
        empty["response"],
        json!({"numFound": 10, "start": 0, "docs": []})
    );
    let unsorted = run("q=*:*&fl=_yz_rk&group=true&group.field=type&group.main=true&rows=2");
    assert_eq!(unsorted["response"]["maxScore"], json!(1.0));
    let none = run_on(
        &docs(),
        "fl=_yz_rk&group=true&group.field=type&group.main=true",
        |_| false,
    )
    .unwrap();
    assert_eq!(
        none["response"],
        json!({"numFound": 0, "start": 0, "docs": []})
    );
    // group.main without group=true is a plain search.
    assert_eq!(
        keys(&run(
            "q=*:*&fl=_yz_rk&sort=_yz_rk+asc&group.main=true&rows=3"
        )),
        ["D05", "d01", "d02"]
    );
}

/// `[groupValue, numFound, first keys]` of each group.
fn groups(body: &Value, field: &str) -> Vec<(Value, u64, String)> {
    body["grouped"][field]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            let docs = g["doclist"]["docs"].as_array().unwrap();
            let keys: Vec<&str> = docs.iter().map(|d| d["_yz_rk"].as_str().unwrap()).collect();
            (
                g["groupValue"].clone(),
                g["doclist"]["numFound"].as_u64().unwrap(),
                keys.join(" "),
            )
        })
        .collect()
}

#[test]
fn grouped_form() {
    let g = |v: Value, n: u64, k: &str| (v, n, k.to_string());
    let body = run("q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+desc&group.field=detail_ticket_id");
    assert_eq!(body["grouped"]["detail_ticket_id"]["matches"], 10);
    assert_eq!(
        groups(&body, "detail_ticket_id"),
        [
            g(json!("R1"), 1, "d10"),
            g(json!("r10"), 1, "d09"),
            g(json!("r1"), 3, "d08"),
            g(json!("r2"), 2, "d07"),
            g(Value::Null, 2, "d06"),
            g(json!("r3"), 1, "d04")
        ]
    );
    let body = run(
        "q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+asc&group.field=detail_ticket_id&group.limit=2",
    );
    assert_eq!(
        groups(&body, "detail_ticket_id"),
        [
            g(Value::Null, 2, "D05 d06"),
            g(json!("r1"), 3, "d01 d02"),
            g(json!("r2"), 2, "d03 d07"),
            g(json!("r3"), 1, "d04"),
            g(json!("r10"), 1, "d09"),
            g(json!("R1"), 1, "d10")
        ]
    );
    let body = run(
        "q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+asc&group.field=detail_ticket_id&rows=2&start=1",
    );
    assert_eq!(
        groups(&body, "detail_ticket_id"),
        [g(json!("r1"), 3, "d01"), g(json!("r2"), 2, "d03")]
    );
    assert!(
        body["grouped"]["detail_ticket_id"]["groups"][0]["doclist"]
            .get("maxScore")
            .is_none()
    );
    let body =
        run("q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+asc&group.field=detail_ticket_id&rows=0");
    assert_eq!(
        body["grouped"],
        json!({"detail_ticket_id": {"matches": 10, "groups": []}})
    );
    let body = run("q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+asc&group.field=detail_rushed");
    assert_eq!(
        groups(&body, "detail_rushed"),
        [
            g(Value::Null, 6, "D05"),
            g(json!(true), 2, "d01"),
            g(json!(false), 2, "d02")
        ]
    );
    for field in ["nofield", "noidx"] {
        let body = run(&format!(
            "q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+asc&group.field={field}"
        ));
        assert_eq!(groups(&body, field), [g(Value::Null, 10, "D05")]);
    }
    let body = run("q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+asc&group.field=hidden");
    assert_eq!(
        groups(&body, "hidden"),
        [g(Value::Null, 9, "D05"), g(json!("h1"), 1, "d01")]
    );
    let body = run(
        "q=*:*&group=true&fl=_yz_rk&sort=_yz_rk+asc&group.field=type&group.field=detail_rushed&rows=2",
    );
    assert_eq!(
        groups(&body, "type"),
        [g(Value::Null, 1, "D05"), g(json!("a"), 4, "d01")]
    );
    assert_eq!(
        groups(&body, "detail_rushed"),
        [g(Value::Null, 6, "D05"), g(json!(true), 2, "d01")]
    );
    let body = run_where(
        "fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=",
        "type",
        "b",
    );
    assert_eq!(groups(&body, ""), [g(Value::Null, 3, "d03")]);
    assert_eq!(
        run("q=*:*&fl=_yz_rk&sort=_yz_rk+asc&group=true")["grouped"],
        json!({})
    );
    let scored = run("q=*:*&fl=_yz_rk,score&group=true&group.field=type&rows=2&sort=_yz_rk+asc");
    assert_eq!(
        scored["grouped"]["type"]["groups"][0],
        json!({"groupValue": null, "doclist": {"numFound": 1, "start": 0, "maxScore": 1.0, "docs": [{"_yz_rk": "D05", "score": 1.0}]}})
    );
}

#[test]
fn group_errors() {
    let hits = "numHits must be > 0; please use TotalHitCountCollector if you just need the total hit count";
    assert_eq!(
        err("group=true&group.field=type&group.limit=0"),
        (500, hits.into())
    );
    assert_eq!(
        err("group=true&group.field=type&group.limit=-1&group.main=true"),
        (500, hits.into())
    );
    assert_eq!(
        err("group=true&group.field=type&group.limit=x"),
        (400, "For input string: \"x\"".into())
    );
    assert_eq!(
        err("group=true&group.field=type&group.main=x"),
        (400, "invalid boolean value: x".into())
    );
    assert_eq!(err("group="), (400, "invalid boolean value: ".into()));
    assert_eq!(err("group=true&group.main=true"), (500, "0".into()));
    for q in [
        "group=true&group.field=n_int",
        "group=true&group.field=detail_received_dt",
        "group=true&group.field=depot_list",
        "group=true&group.field=type&group.field=detail_rushed&group.main=true",
        "group=true&group.field=type&group.sort=_yz_rk+asc",
    ] {
        let (status, msg) = err(q);
        assert_eq!(status, 400, "{q}");
        assert!(msg.starts_with("not implemented by the twin"), "{q}: {msg}");
    }
}

#[test]
fn header_and_error_body() {
    let body = run("q=_yz_rk:d10&fl=_yz_rk&_=123&foo&&");
    assert_eq!(
        body["responseHeader"],
        json!({"status": 0, "QTime": 0, "params": {"wt": "json", "q": "_yz_rk:d10", "fl": "_yz_rk", "_": "123", "foo": ""}})
    );
    let params = vec![
        ("q".to_string(), "*:*".to_string()),
        ("rows".to_string(), "abc".to_string()),
    ];
    let e = SearchError {
        status: 500,
        msg: "For input string: \"abc\"".into(),
    };
    assert_eq!(
        error_body(&e, &params),
        json!({"responseHeader": {"status": 500, "QTime": 0, "params": {"q": "*:*", "rows": "abc"}}, "error": {"msg": "For input string: \"abc\"", "code": 500}})
    );
}

#[test]
fn paging_reuses_sorted_matches() {
    let index = docs();
    let only_a = |d: &Doc| d.values("type").first() == Some(&s("a"));
    let page = |query: &str| {
        run_on(
            &index,
            &format!("q=type:a&fl=_yz_rk&rows=2&{query}"),
            only_a,
        )
        .unwrap()
    };
    let sort = "sort=n_int+desc,_yz_id+asc";
    let first = page(&format!("{sort}&cursorMark=*"));
    assert_eq!(keys(&first), ["d02", "d01"]);
    assert!(memo::find(&schema(), &index, "type:a", "n_int desc,_yz_id asc").is_some());
    let mark = first["nextCursorMark"].as_str().unwrap();
    let second = page(&format!(
        "{sort}&cursorMark={mark}&facet=true&facet.field=detail_depot_id"
    ));
    assert_eq!(keys(&second), ["d06", "d10"]);
    assert_eq!(second["response"]["numFound"], 4);
    assert_eq!(
        second["facet_counts"]["facet_fields"]["detail_depot_id"],
        json!(["100", 3, "300", 1, "0100", 0, "200", 0, "Z", 0])
    );
    let mark = second["nextCursorMark"].as_str().unwrap();
    let end = page(&format!("{sort}&cursorMark={mark}"));
    assert_eq!(
        (keys(&end).len(), end["nextCursorMark"].as_str().unwrap()),
        (0, mark)
    );
    // `start` paging over the same documents.
    assert_eq!(keys(&page("sort=_yz_rk+desc&start=1")), ["d06", "d02"]);
    assert_eq!(keys(&page("sort=_yz_rk+desc&start=3")), ["d01"]);
    // Another index, even with equal documents, is not taken for the same one.
    let other = docs();
    assert!(memo::find(&schema(), &other, "type:a", "_yz_rk desc").is_none());
}

#[test]
fn search_with_the_query_language() {
    let index = docs();
    let go = |query: &str| {
        let mut list = vec![("wt".to_string(), "json".to_string())];
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            list.push((k.to_string(), v.replace('+', " ")));
        }
        search(&schema(), &index, &list, 1_800_000_000_000)
    };
    let body = go("q=type:b&fl=_yz_rk&sort=_yz_rk+asc").unwrap();
    assert_eq!(keys(&body), ["d03", "d04", "d08"]);
    let body = go("q=repair_stage:(sold+OR+canceled)&fl=_yz_rk&sort=_yz_rk+asc").unwrap();
    assert_eq!(keys(&body), ["d01", "d02", "d06", "d10"]);
    for q in ["q=&fl=_yz_rk", "fl=_yz_rk"] {
        let body = go(q).unwrap();
        assert_eq!(
            body["response"],
            json!({"numFound": 0, "start": 0, "maxScore": 0.0, "docs": []})
        );
    }
    // A syntax error in q comes before errors of other parameters.
    let e = go("q=repair_stage:(sold&rows=abc&sort=nofield+asc").unwrap_err();
    assert_eq!(e.status, 400);
    assert!(
        e.msg
            .starts_with("org.apache.solr.search.SyntaxError: Cannot parse 'repair_stage:(sold'"),
        "{}",
        e.msg
    );
}
