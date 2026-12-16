//! Key-value and counter behaviour, against what Riak 2.2.3 answered
//! (`docs/riak-2.2.3-probe.txt`, `# KV` and `# COUNTERS`, and the
//! extra measurements noted in each test).

mod common;

use common::Server;

#[test]
fn get_missing_is_404_not_found() {
    let s = Server::ephemeral(0);
    let r = s.get("/riak/kv/none");
    assert_eq!(r.summary(), "404 text/plain");
    assert_eq!(r.text(), "not found\n");
}

#[test]
fn put_returnbody_then_get_with_headers() {
    let s = Server::ephemeral(0);
    let body = br#"{"type":"a","repair_stage":"sold"}"#;
    let r = s.put("/riak/probe/k1?returnbody=true", "application/json", body);
    assert_eq!(r.summary(), "200 application/json");
    assert_eq!(r.body, body);
    let vclock = r.header("x-riak-vclock").unwrap().to_owned();

    let r = s.get("/riak/probe/k1");
    assert_eq!(r.summary(), "200 application/json");
    assert_eq!(r.body, body);
    assert_eq!(r.header("x-riak-vclock").unwrap(), vclock);
    assert_eq!(r.header("link"), Some("</riak/probe>; rel=\"up\""));
    let etag = r.header("etag").unwrap();
    assert!(
        etag.starts_with('"') && etag.ends_with('"') && etag.len() == 24,
        "{etag}"
    );
    let modified = r.header("last-modified").unwrap();
    assert!(
        modified.ends_with(" GMT") && modified.len() == 29,
        "{modified}"
    );

    // The same object through the other path.
    let r = s.get("/buckets/probe/keys/k1");
    assert_eq!(r.body, body);
}

#[test]
fn put_without_returnbody_is_204_text_plain() {
    let s = Server::ephemeral(0);
    let r = s.put("/riak/kv/a", "text/plain", b"x");
    assert_eq!(r.summary(), "204 text/plain");
    assert!(r.body.is_empty());
    let r = s.put("/riak/kv/a?returnbody=false", "text/plain", b"x");
    assert_eq!(r.status, 204);
}

#[test]
fn invalid_erlang_term_is_500() {
    let s = Server::ephemeral(0);
    let r = s.put(
        "/riak/kv/a?returnbody=true",
        "application/x-erlang-binary",
        b"\x83h",
    );
    assert_eq!(r.summary(), "500 text/html");
    assert!(r.text().contains("binary_to_term"));
    assert_eq!(s.get("/riak/kv/a").status, 404);
    // A valid term is stored and returned untouched, trailing bytes included.
    let term = b"\x83l\x00\x00\x00\x01h\x02d\x00\x02idm\x00\x00\x00\x02b1j\xff";
    let r = s.put(
        "/riak/kv/a?returnbody=true",
        "application/x-erlang-binary",
        term,
    );
    assert_eq!(r.summary(), "200 application/x-erlang-binary");
    assert_eq!(r.body, term);
}

#[test]
fn content_type_rules() {
    let s = Server::ephemeral(0);
    // No Content-Type: Riak crashes with function_clause.
    let r = s.req("PUT", "/riak/kv/b").body(b"x").send();
    assert_eq!(r.summary(), "500 text/html");
    // Upper case or no slash: 415.
    for ct in ["Text/Plain", "application/JSON", "garbage"] {
        assert_eq!(s.put("/riak/kv/b", ct, b"x").status, 415, "{ct}");
    }
    // Only the charset parameter is kept.
    s.put(
        "/riak/kv/b",
        "application/json;charset=UTF-8;foo=bar",
        b"{}",
    );
    assert_eq!(
        s.get("/riak/kv/b").content_type(),
        "application/json; charset=UTF-8"
    );
    s.put("/riak/kv/b", "text/plain; Charset=UTF-8", b"x");
    assert_eq!(s.get("/riak/kv/b").content_type(), "text/plain");
}

#[test]
fn vclocks_stale_wins_bad_is_500() {
    let s = Server::ephemeral(0);
    s.put("/riak/kv/a", "text/plain", b"x");
    let v = s
        .get("/riak/kv/a")
        .header("x-riak-vclock")
        .unwrap()
        .to_owned();
    let put = |body: &[u8], vclock: &str| {
        s.req("PUT", "/riak/kv/a")
            .header("Content-Type", "text/plain")
            .header("X-Riak-Vclock", vclock)
            .body(body)
            .send()
    };
    assert_eq!(put(b"y", &v).status, 204);
    assert_eq!(put(b"z", &v).status, 204, "stale vclock is accepted");
    let r = s.get("/riak/kv/a");
    assert_eq!(r.text(), "z");
    assert_ne!(r.header("x-riak-vclock").unwrap(), v);

    let r = put(b"z", "zzz");
    assert_eq!(r.summary(), "500 text/html");
    let r = s
        .req("DELETE", "/riak/kv/a")
        .header("X-Riak-Vclock", "zzz")
        .send();
    assert_eq!(r.status, 500);
}

#[test]
fn delete_then_tombstone_then_gone() {
    let s = Server::ephemeral(0);
    s.put("/riak/kv/a", "text/plain", b"x");
    let before = s
        .get("/riak/kv/a")
        .header("x-riak-vclock")
        .unwrap()
        .to_owned();
    let r = s
        .req("DELETE", "/riak/kv/a")
        .header("X-Riak-Vclock", &before)
        .send();
    assert_eq!(r.summary(), "204 text/plain");
    let r = s.delete("/riak/kv/never");
    assert_eq!(r.summary(), "404 text/plain");
    assert_eq!(r.text(), "not found\n");

    let r = s.get("/riak/kv/a");
    assert_eq!(r.summary(), "404 text/plain");
    assert_eq!(r.header("x-riak-deleted"), Some("true"));
    let tomb = r.header("x-riak-vclock").unwrap().to_owned();
    assert_ne!(tomb, before);
    assert_eq!(s.delete("/riak/kv/a").status, 404, "deleting a tombstone");
    // Listed while the tombstone lives (3 s on Riak), then forgotten.
    assert_eq!(
        s.get("/buckets/kv/keys?keys=true").json()["keys"],
        serde_json::json!(["a"])
    );
    std::thread::sleep(std::time::Duration::from_millis(3100));
    let r = s.get("/riak/kv/a");
    assert_eq!(r.header("x-riak-deleted"), None);
    assert_eq!(r.header("x-riak-vclock"), None);
    assert_eq!(
        s.get("/buckets/kv/keys?keys=true").json()["keys"],
        serde_json::json!([])
    );

    // Re-created, its version moves on.
    s.put("/riak/kv/a", "text/plain", b"again");
    let after = s
        .get("/riak/kv/a")
        .header("x-riak-vclock")
        .unwrap()
        .to_owned();
    assert!(after != before && after != tomb);
}

#[test]
fn key_escapes_decode_like_riak() {
    let s = Server::ephemeral(0);
    // The probe's key, and measured: `+` and `%20` are a space, `%2B` a plus.
    let r = s.put(
        "/riak/kv/a%20b%2Fc%3Bd?returnbody=true",
        "text/plain",
        b"esc",
    );
    assert_eq!(r.summary(), "200 text/plain");
    assert_eq!(s.get("/riak/kv/a%20b%2Fc%3Bd").text(), "esc");
    assert_eq!(s.get("/riak/kv/a+b%2Fc;d").text(), "esc");
    s.put("/riak/kv/p+q", "text/plain", b"space");
    s.put("/riak/kv/p%2Bq", "text/plain", b"plus");
    assert_eq!(s.get("/riak/kv/p%20q").text(), "space");
    assert_eq!(s.get("/buckets/kv/keys/p%2Bq").text(), "plus");
    // An invalid escape stays as typed.
    s.put("/riak/kv/a%zz%2", "text/plain", b"inv");
    assert_eq!(s.get("/riak/kv/a%25zz%252").text(), "inv");
    let keys = s.get("/buckets/kv/keys?keys=true").json();
    assert_eq!(
        keys["keys"],
        serde_json::json!(["a b/c;d", "a%zz%2", "p q", "p+q"])
    );
    // Not UTF-8: refused rather than half supported.
    assert_eq!(s.put("/riak/kv/%FF%FE", "text/plain", b"x").status, 400);
    // A raw `/` is link walking on Riak, a 400 too.
    assert_eq!(s.get("/riak/kv/a/b").status, 400);
    assert_eq!(s.put("/riak/kv/a/b", "text/plain", b"x").status, 405);
}

#[test]
fn keys_stream_is_chunked_json_objects() {
    let s = Server::ephemeral(0);
    let r = s.get("/buckets/never/keys?keys=stream");
    assert_eq!(r.summary(), "200 application/json");
    assert_eq!(r.header("transfer-encoding"), Some("chunked"));
    assert!(r.chunks.iter().all(|c| c == br#"{"keys":[]}"#));

    for i in 0..2500 {
        s.put(&format!("/riak/many/k{i:04}"), "text/plain", b"");
    }
    let r = s.get("/buckets/many/keys?keys=stream");
    let mut keys = Vec::new();
    for chunk in &r.chunks {
        let v: serde_json::Value = serde_json::from_slice(chunk).unwrap();
        keys.extend(
            v["keys"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| k.as_str().unwrap().to_owned()),
        );
    }
    assert_eq!(keys.len(), 2500);
    assert!(r.chunks.len() >= 3);
}

#[test]
fn not_implemented_requests_are_400() {
    let s = Server::ephemeral(0);
    s.put("/riak/kv/a", "text/plain", b"x");
    assert_eq!(s.get("/riak/kv/a?r=1").status, 400);
    assert_eq!(
        s.put("/riak/kv/a?returnbody=yes", "text/plain", b"x")
            .status,
        400
    );
    let r = s
        .req("PUT", "/riak/kv/a")
        .header("Content-Type", "text/plain")
        .header("X-Riak-Index-x_bin", "v")
        .send();
    assert_eq!(r.status, 400);
    let r = s
        .req("PUT", "/riak/kv/a")
        .header("Content-Type", "text/plain")
        .header("X-Riak-Meta-x", "v")
        .send();
    assert_eq!(r.status, 400);
    assert_eq!(
        s.req("POST", "/riak/kv/a")
            .header("Content-Type", "text/plain")
            .send()
            .status,
        400
    );
    assert_eq!(s.get("/riak/kv").status, 400);
    assert_eq!(s.get("/nothing/here").status, 400);
    assert_eq!(s.get("/buckets?buckets=true").status, 400);
    assert_eq!(s.get("/buckets/kv/keys").status, 400);
    assert_eq!(s.req("PATCH", "/riak/kv/a").send().status, 405);
    assert_eq!(s.get("/riak/kv/a").text(), "x", "nothing changed");
}

#[test]
fn request_line_limit_matches_mochiweb() {
    let s = Server::ephemeral(0);
    // Measured: "GET " + target + " HTTP/1.1\r\n" may be 8192 bytes, not more.
    let target = |len: usize| format!("/riak/kv/{}", "k".repeat(len - "/riak/kv/".len()));
    assert_eq!(s.get(&target(8177)).status, 404);
    let r = s.get(&target(8178));
    assert_eq!(r.status, 400);
    assert!(r.body.is_empty());
    assert_eq!(s.put(&target(8177), "text/plain", b"x").status, 204);
    assert_eq!(
        s.delete(&target(8177)).status,
        400,
        "DELETE is 3 bytes longer"
    );
}

#[test]
fn large_bodies() {
    let s = Server::ephemeral(0);
    let body = vec![b'a'; 20 * 1024 * 1024];
    assert_eq!(s.put("/riak/big/b", "text/plain", &body).status, 204);
    assert_eq!(s.get("/riak/big/b").body.len(), body.len());
    // Measured: 52428614 bytes are accepted, one more is too large.
    let body = vec![b'a'; 52_428_615];
    let r = s.put("/riak/big/c", "text/plain", &body);
    assert_eq!(r.status, 500);
    assert_eq!(r.text(), "Error:\n{too_large,52428801}\n");
}

#[test]
fn counters() {
    let s = Server::ephemeral(0);
    let post = |target: &str, body: &[u8]| {
        s.req("POST", target)
            .header("Content-Type", "application/json")
            .body(body)
            .send()
    };
    let r = post("/buckets/cnt0/counters/c?returnvalue=true", b"1");
    assert_eq!(r.summary(), "409 text/plain");
    assert_eq!(
        r.text(),
        "Counters require bucket property 'allow_mult=true'"
    );

    assert_eq!(
        s.put_json("/buckets/cnt/props", r#"{"props":{"allow_mult":true}}"#)
            .status,
        204
    );
    let r = s.get("/buckets/cnt/counters/c");
    assert_eq!(r.summary(), "404 text/plain");
    assert_eq!(r.text(), "not found\n");
    let r = post("/buckets/cnt/counters/c?returnvalue=true", b"5");
    assert_eq!(r.summary(), "200 text/plain");
    assert_eq!(r.text(), "5");
    assert_eq!(
        post("/buckets/cnt/counters/c?returnvalue=true", b"-2").text(),
        "3"
    );
    let r = post("/buckets/cnt/counters/c", b"1");
    assert_eq!(r.summary(), "204 text/plain");
    let r = post("/buckets/cnt/counters/c", b"abc");
    assert_eq!(r.summary(), "400 text/html");
    assert_eq!(
        post("/buckets/cnt/counters/c?returnvalue=true", b"+0").text(),
        "4"
    );
    for bad in [&b" 5"[..], b"5\n", b"5.0", b""] {
        assert_eq!(post("/buckets/cnt/counters/c", bad).status, 400);
    }
    let r = s.get("/buckets/cnt/counters/c");
    assert_eq!(r.summary(), "200 text/plain");
    assert_eq!(r.text(), "4");
    // Counters are keys of their bucket.
    assert_eq!(
        s.get("/buckets/cnt/keys?keys=true").json()["keys"],
        serde_json::json!(["c"])
    );
    assert_eq!(s.req("PUT", "/buckets/cnt/counters/c").send().status, 405);
}
