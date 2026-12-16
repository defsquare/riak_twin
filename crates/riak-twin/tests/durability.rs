//! Writes survive `kill -9`: each one is on disk when its answer is sent.

mod common;

use common::{Server, temp_dir};

#[test]
fn data_survives_kill_9() {
    let dir = temp_dir();
    let s = Server::with_data_dir(dir.path(), 0);
    for i in 0..50 {
        assert_eq!(
            s.put(
                &format!("/riak/b/k{i}"),
                "text/plain",
                format!("v{i}").as_bytes()
            )
            .status,
            204
        );
    }
    let k7_before = s
        .get("/riak/b/k7")
        .header("x-riak-vclock")
        .unwrap()
        .to_owned();
    s.delete("/riak/b/k7");
    let vclock = s
        .get("/riak/b/k3")
        .header("x-riak-vclock")
        .unwrap()
        .to_owned();
    s.put_json("/buckets/cnt/props", r#"{"props":{"allow_mult":true}}"#);
    let incr = |s: &Server| {
        s.req("POST", "/buckets/cnt/counters/c?returnvalue=true")
            .header("Content-Type", "application/json")
            .body(b"2")
            .send()
    };
    assert_eq!(incr(&s).text(), "2");
    s.kill9();

    let s = Server::with_data_dir(dir.path(), 0);
    assert_eq!(s.get("/riak/b/k49").text(), "v49");
    let r = s.get("/riak/b/k7");
    assert_eq!(r.status, 404);
    let k7_tombstone = r.header("x-riak-vclock").unwrap().to_owned();
    assert_eq!(s.get("/riak/b/k3").header("x-riak-vclock").unwrap(), vclock);
    // 50: the tombstone of k7 is listed for its first 3 seconds.
    assert_eq!(
        s.get("/buckets/b/keys?keys=true").json()["keys"]
            .as_array()
            .unwrap()
            .len(),
        50
    );
    assert_eq!(incr(&s).text(), "4");
    // The version of a deleted key keeps growing after a restart.
    s.put("/riak/b/k7", "text/plain", b"back");
    let v = s
        .get("/riak/b/k7")
        .header("x-riak-vclock")
        .unwrap()
        .to_owned();
    assert!(v != k7_before && v != k7_tombstone);
    assert!(s.terminate().success());

    let s = Server::with_data_dir(dir.path(), 0);
    assert_eq!(s.get("/riak/b/k7").text(), "back");
    assert_eq!(s.get("/riak/b/k7").header("x-riak-vclock").unwrap(), v);
}
