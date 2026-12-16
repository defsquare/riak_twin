//! One suite, run against both implementations.

use super::*;

fn with_each_store(test: impl Fn(&dyn Store)) {
    test(&*in_memory());
    let dir = tempfile::tempdir().unwrap();
    test(&*open(dir.path()).unwrap());
}

#[test]
fn put_get_overwrite() {
    with_each_store(|s| {
        assert_eq!(s.get("b", "k").unwrap(), None);
        let o = s.put("b", "k", "text/plain", b"one", 10).unwrap();
        assert_eq!(o.version, 1);
        assert_eq!(s.get("b", "k").unwrap(), Some(o));
        let o = s.put("b", "k", "application/json", b"{}", 20).unwrap();
        assert_eq!(
            s.get("b", "k").unwrap(),
            Some(Object {
                version: 2,
                content_type: "application/json".into(),
                body: b"{}".to_vec(),
                modified_ms: 20
            })
        );
        assert_eq!(o.version, 2);
        assert_eq!(s.get("other", "k").unwrap(), None);
    });
}

#[test]
fn version_grows_across_delete_and_recreate() {
    with_each_store(|s| {
        s.put("b", "k", "text/plain", b"1", 1).unwrap();
        s.put("b", "k", "text/plain", b"2", 2).unwrap();
        let t = s.delete("b", "k", 3).unwrap().unwrap();
        assert_eq!(
            t,
            Tombstone {
                version: 3,
                deleted_ms: 3
            }
        );
        assert_eq!(s.get("b", "k").unwrap(), None);
        assert_eq!(s.tombstone("b", "k").unwrap(), Some(t));
        assert_eq!(s.delete("b", "k", 4).unwrap(), None);
        let o = s.put("b", "k", "text/plain", b"3", 5).unwrap();
        assert_eq!(o.version, 4);
        assert_eq!(s.tombstone("b", "k").unwrap(), None);
    });
}

#[test]
fn keys_and_tombstones_by_bucket() {
    with_each_store(|s| {
        for k in ["b", "a b", "a/c;d", ""] {
            s.put("x", k, "text/plain", b"", 1).unwrap();
        }
        s.put("xy", "z", "text/plain", b"", 1).unwrap();
        s.put("w", "z", "text/plain", b"", 1).unwrap();
        assert_eq!(s.keys("x").unwrap(), ["", "a b", "a/c;d", "b"]);
        s.delete("x", "b", 100).unwrap();
        s.delete("x", "a b", 200).unwrap();
        assert_eq!(s.keys("x").unwrap(), ["", "a/c;d"]);
        assert_eq!(s.deleted_since("x", 150).unwrap(), ["a b"]);
        assert_eq!(s.deleted_since("x", 0).unwrap(), ["a b", "b"]);
        assert!(s.keys("nothing").unwrap().is_empty());

        let mut seen = Vec::new();
        s.for_each("x", &mut |k, o| seen.push((k.to_owned(), o.version)))
            .unwrap();
        assert_eq!(seen, [("".to_owned(), 1), ("a/c;d".to_owned(), 1)]);
    });
}

#[test]
fn props_merge_and_reset() {
    with_each_store(|s| {
        assert!(s.props("b").unwrap().is_empty());
        let mut p = Props::new();
        p.insert("allow_mult".into(), true.into());
        s.set_props("b", p).unwrap();
        let mut p = Props::new();
        p.insert("search_index".into(), "i".into());
        s.set_props("b", p).unwrap();
        let props = s.props("b").unwrap();
        assert_eq!(props.len(), 2);
        assert_eq!(props["allow_mult"], serde_json::json!(true));
        assert_eq!(s.all_props().unwrap(), [("b".to_owned(), props)]);
        s.reset_props("b").unwrap();
        assert!(s.props("b").unwrap().is_empty());
        assert!(s.all_props().unwrap().is_empty());
    });
}

#[test]
fn counters() {
    with_each_store(|s| {
        assert_eq!(s.counter("c", "n").unwrap(), None);
        assert_eq!(s.add_to_counter("c", "n", 5).unwrap(), 5);
        assert_eq!(s.add_to_counter("c", "n", -7).unwrap(), -2);
        assert_eq!(s.counter("c", "n").unwrap(), Some(-2));
        assert_eq!(s.add_to_counter("c", "m", 0).unwrap(), 0);
        assert_eq!(s.counters("c").unwrap(), ["m", "n"]);
        s.add_to_counter("c", "big", i64::MAX).unwrap();
        assert!(s.add_to_counter("c", "big", 1).is_err());
        assert_eq!(s.counter("c", "big").unwrap(), Some(i64::MAX));
    });
}

#[test]
fn schemas_indexes_reset() {
    with_each_store(|s| {
        s.put_schema("s", b"<schema/>").unwrap();
        assert_eq!(s.schema("s").unwrap().as_deref(), Some(&b"<schema/>"[..]));
        let def = IndexDef {
            schema: "s".into(),
            schema_xml: b"<schema/>".to_vec(),
            created_ms: 7,
        };
        s.put_index("i", &def).unwrap();
        s.put_index("j", &def).unwrap();
        s.delete_index("j").unwrap();
        assert_eq!(
            s.indexes().unwrap(),
            BTreeMap::from([("i".to_owned(), def)])
        );

        s.put("b", "k", "text/plain", b"x", 1).unwrap();
        s.delete("b", "k", 2).unwrap();
        s.add_to_counter("c", "n", 1).unwrap();
        s.set_props("b", Props::from([("allow_mult".to_owned(), true.into())]))
            .unwrap();
        s.reset().unwrap();
        assert_eq!(s.schema("s").unwrap(), None);
        assert!(s.indexes().unwrap().is_empty());
        assert_eq!(s.tombstone("b", "k").unwrap(), None);
        assert_eq!(s.counter("c", "n").unwrap(), None);
        assert!(s.all_props().unwrap().is_empty());
        assert_eq!(s.put("b", "k", "text/plain", b"x", 3).unwrap().version, 1);
    });
}

#[test]
fn large_body_round_trips() {
    with_each_store(|s| {
        let body: Vec<u8> = (0..5_000_000u32).map(|i| i as u8).collect();
        s.put("b", "big", "application/x-erlang-binary", &body, 1)
            .unwrap();
        assert_eq!(s.get("b", "big").unwrap().unwrap().body, body);
    });
}

#[test]
fn redb_reopens_with_data() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = open(dir.path()).unwrap();
        s.put("b", "k", "text/plain", b"x", 1).unwrap();
        s.add_to_counter("c", "n", 3).unwrap();
    }
    let s = open(dir.path()).unwrap();
    assert_eq!(s.get("b", "k").unwrap().unwrap().body, b"x");
    assert_eq!(s.counter("c", "n").unwrap(), Some(3));
}
