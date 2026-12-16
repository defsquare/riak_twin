//! Objects, key lists, bucket properties, counters, ping and stats.

use super::{
    App, Req, blocking, crash_page, header_value, internal, json, no_content, not_found, text,
    webmachine_page,
};
use crate::engine::{DONT_INDEX, Engine};
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};
use twin_store::{Object, Props};

/// How long Riak keeps a tombstone visible (`delete_mode`, 3 s by default).
const TOMBSTONE_MS: i64 = 3000;

/// Riak refuses an object whose encoded size passes 50 MiB; the encoding adds
/// about this much to the body.
const MAX_OBJECT_SIZE: usize = 50 * 1024 * 1024;
const OBJECT_OVERHEAD: usize = 186;

pub fn ping(req: Req) -> Response {
    if req.method != Method::GET && req.method != Method::HEAD {
        return webmachine_page(StatusCode::METHOD_NOT_ALLOWED);
    }
    if let Err(response) = req.check_params(&[]) {
        return response;
    }
    text(StatusCode::OK, "text/html", "OK")
}

pub fn stats(req: Req) -> Response {
    if req.method != Method::GET && req.method != Method::HEAD {
        return webmachine_page(StatusCode::METHOD_NOT_ALLOWED);
    }
    if let Err(response) = req.check_params(&[]) {
        return response;
    }
    // A client may take the hosts of the cluster from `ring_members`, to ask
    // each one for its Solr cores: the host given here must be reachable.
    json(
        StatusCode::OK,
        &json!({
            "connected_nodes": [],
            "nodename": "riak@127.0.0.1",
            "ring_members": ["riak@127.0.0.1"],
            "ring_num_partitions": 64,
            "ring_ownership": "[{'riak@127.0.0.1',64}]",
            "riak_kv_version": "2.1.7-0-gbd8e312",
            "yokozuna_version": "2.1.10-0-gb53d999",
            "storage_backend": "riak_twin",
            "sys_otp_release": "R16B02_basho10",
        }),
    )
}

// ---------------------------------------------------------------- objects

/// `X-Riak-Vclock`: opaque to clients. Here, the key's version.
fn vclock(version: u64) -> String {
    let mut bytes = b"twin".to_vec();
    bytes.extend_from_slice(&version.to_be_bytes());
    BASE64.encode(bytes)
}

/// The version in a vclock this server produced; `None` for anything else,
/// which Riak would fail to decode too (it answers 500).
fn parse_vclock(text: &str) -> Option<u64> {
    let bytes = BASE64.decode(text.trim()).ok()?;
    let version = bytes.strip_prefix(b"twin")?;
    Some(u64::from_be_bytes(version.try_into().ok()?))
}

fn etag(bucket: &str, key: &str, object: &Object) -> String {
    use std::hash::{Hash, Hasher};
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (bucket, key, object.version, object.modified_ms).hash(&mut hasher);
    let mut n = u128::from(hasher.finish()) << 64 | u128::from(object.version);
    let mut tag = String::with_capacity(24);
    tag.push('"');
    for _ in 0..22 {
        tag.push(DIGITS[(n % 62) as usize] as char);
        n /= 62;
    }
    tag.push('"');
    tag
}

fn http_date(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .and_then(|ts| {
            jiff::fmt::rfc2822::DateTimePrinter::new()
                .timestamp_to_rfc9110_string(&ts)
                .ok()
        })
        .unwrap_or_default()
}

fn object_response(bucket: &str, key: &str, object: Object) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert("x-riak-vclock", header_value(&vclock(object.version)));
    headers.insert(header::VARY, header_value("Accept-Encoding"));
    headers.insert(
        header::LINK,
        header_value(&format!("</riak/{bucket}>; rel=\"up\"")),
    );
    headers.insert(
        header::LAST_MODIFIED,
        header_value(&http_date(object.modified_ms)),
    );
    headers.insert(header::ETAG, header_value(&etag(bucket, key, &object)));
    headers.insert(header::CONTENT_TYPE, header_value(&object.content_type));
    (StatusCode::OK, headers, object.body).into_response()
}

/// Riak keeps the media type and the `charset` parameter, and drops the other
/// parameters. Upper case in the media type, or no `/`, is a 415.
fn content_type(raw: &str) -> Result<String, Response> {
    let mut parts = raw.split(';');
    // Riak trims leading spaces only: `application/json ` is a 415.
    let media = parts.next().unwrap_or("").trim_start();
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$&^_.+-".contains(&b))
    };
    match media.split_once('/') {
        Some((kind, sub)) if valid_part(kind) && valid_part(sub) => {}
        _ => return Err(webmachine_page(StatusCode::UNSUPPORTED_MEDIA_TYPE)),
    }
    let charset = parts.find_map(|p| p.trim().strip_prefix("charset=").map(str::trim));
    Ok(match charset {
        Some(charset) => format!("{media}; charset={charset}"),
        None => media.to_owned(),
    })
}

/// Headers that would change what Riak stores or answers, and that the twin ignores.
fn unsupported_header(headers: &HeaderMap) -> Option<String> {
    headers.keys().map(|name| name.as_str()).find_map(|name| {
        let unsupported = name.starts_with("x-riak-index-")
            || name.starts_with("x-riak-meta-")
            || name.starts_with("if-")
            || name == "link"
            || name == "content-encoding";
        unsupported.then(|| format!("the {name} header"))
    })
}

fn vclock_header(req: &Req) -> Result<Option<u64>, Response> {
    let Some(raw) = req.headers.get("x-riak-vclock") else {
        return Ok(None);
    };
    match raw.to_str().ok().and_then(parse_vclock) {
        Some(version) => Ok(Some(version)),
        None => {
            tracing::warn!(target = %req.target, "undecodable X-Riak-Vclock, 500 as Riak");
            Err(crash_page(
                "{error,{error,function_clause,[{base64,decode,1}]}}",
            ))
        }
    }
}

pub async fn object(app: App, req: Req, bucket: String, key: String) -> Response {
    let result = match req.method {
        Method::GET | Method::HEAD => get_object(app, req, bucket, key).await,
        Method::PUT => put_object(app, req, bucket, key).await,
        Method::DELETE => delete_object(app, req, bucket, key).await,
        Method::POST => Err(req.not_implemented("POST of an object (use PUT)")),
        _ => Err(webmachine_page(StatusCode::METHOD_NOT_ALLOWED)),
    };
    result.unwrap_or_else(|response| response)
}

/// Counters live in the same key space as objects in Riak; the twin does not
/// let objects and counters share a key.
fn refuse_counter_key(engine: &Engine, req: &Req, bucket: &str, key: &str) -> Result<(), Response> {
    match engine.store.counter(bucket, key) {
        Ok(Some(_)) => Err(req.not_implemented("object access to a counter")),
        Ok(None) => Ok(()),
        Err(e) => Err(internal(e)),
    }
}

async fn get_object(app: App, req: Req, bucket: String, key: String) -> Result<Response, Response> {
    req.check_params(&[])?;
    if let Some(what) = unsupported_header(&req.headers) {
        return Err(req.not_implemented(&what));
    }
    let engine = app.engine.clone();
    blocking(move || {
        if let Err(response) = refuse_counter_key(&engine, &req, &bucket, &key) {
            return Ok(response);
        }
        if let Some(object) = engine.store.get(&bucket, &key)? {
            return Ok(object_response(&bucket, &key, object));
        }
        let response = match engine.store.tombstone(&bucket, &key)? {
            Some(t) if crate::now_ms() - t.deleted_ms < TOMBSTONE_MS => {
                let mut response = not_found();
                let headers = response.headers_mut();
                headers.insert("x-riak-vclock", header_value(&vclock(t.version)));
                headers.insert("x-riak-deleted", header_value("true"));
                response
            }
            _ => not_found(),
        };
        Ok(response)
    })
    .await
}

/// With `allow_mult`, a write that does not carry the current vclock makes
/// siblings, which the twin does not implement.
fn refuse_siblings(
    engine: &Engine,
    req: &Req,
    bucket: &str,
    key: &str,
    sent: Option<u64>,
) -> anyhow::Result<Result<(), Response>> {
    if !bool_prop(&engine.store.props(bucket)?, "allow_mult") {
        return Ok(Ok(()));
    }
    let current = engine.store.get(bucket, key)?.map(|o| o.version);
    Ok(match current {
        Some(version) if sent != Some(version) => {
            Err(req
                .not_implemented("siblings (allow_mult bucket, write without the current vclock)"))
        }
        _ => Ok(()),
    })
}

async fn put_object(app: App, req: Req, bucket: String, key: String) -> Result<Response, Response> {
    req.check_params(&[("returnbody", &["true", "false"])])?;
    if let Some(what) = unsupported_header(&req.headers) {
        return Err(req.not_implemented(&what));
    }
    let content_type = match req.headers.get(header::CONTENT_TYPE) {
        None => return Err(crash_page("{error,function_clause}")),
        Some(raw) => match raw.to_str() {
            Ok(raw) => content_type(raw)?,
            Err(_) => return Err(webmachine_page(StatusCode::UNSUPPORTED_MEDIA_TYPE)),
        },
    };
    let sent_vclock = vclock_header(&req)?;
    let return_body = req.param("returnbody") == Some("true");
    let (req, body) = req.body().await?;
    if body.len() + OBJECT_OVERHEAD > MAX_OBJECT_SIZE {
        tracing::warn!(%bucket, %key, size = body.len(), "object too large for Riak");
        return Err(text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "text/plain",
            format!("Error:\n{{too_large,{}}}\n", body.len() + OBJECT_OVERHEAD),
        ));
    }
    let engine = app.engine.clone();
    blocking(move || {
        if content_type == "application/x-erlang-binary" && !crate::etf::is_valid_term(&body) {
            tracing::warn!(%bucket, %key, "body is not an Erlang term, 500 as Riak");
            return Ok(crash_page(
                "{error,{error,badarg,[{erlang,binary_to_term,1}]}}",
            ));
        }
        if let Err(response) = refuse_counter_key(&engine, &req, &bucket, &key) {
            return Ok(response);
        }
        if let Err(response) = refuse_siblings(&engine, &req, &bucket, &key, sent_vclock)? {
            return Ok(response);
        }
        let object = engine.put(&bucket, &key, &content_type, &body)?;
        Ok(if return_body {
            object_response(&bucket, &key, object)
        } else {
            no_content("text/plain")
        })
    })
    .await
}

async fn delete_object(
    app: App,
    req: Req,
    bucket: String,
    key: String,
) -> Result<Response, Response> {
    req.check_params(&[])?;
    if let Some(what) = unsupported_header(&req.headers) {
        return Err(req.not_implemented(&what));
    }
    let sent_vclock = vclock_header(&req)?;
    let engine = app.engine.clone();
    blocking(move || {
        if let Err(response) = refuse_counter_key(&engine, &req, &bucket, &key) {
            return Ok(response);
        }
        if let Err(response) = refuse_siblings(&engine, &req, &bucket, &key, sent_vclock)? {
            return Ok(response);
        }
        Ok(match engine.delete(&bucket, &key)? {
            Some(_) => no_content("text/plain"),
            None => not_found(),
        })
    })
    .await
}

// ---------------------------------------------------------------- key lists

pub async fn keys(app: App, req: Req, bucket: String) -> Response {
    if req.method != Method::GET && req.method != Method::HEAD {
        return webmachine_page(StatusCode::METHOD_NOT_ALLOWED);
    }
    if let Err(response) = req.check_params(&[("keys", &["stream", "true"])]) {
        return response;
    }
    let stream = match req.param("keys") {
        Some("stream") => true,
        Some(_) => false,
        None => return req.not_implemented("a key list without keys=stream or keys=true"),
    };
    let engine = app.engine.clone();
    let keys = blocking(move || {
        let store = &engine.store;
        let mut keys = store.keys(&bucket)?;
        // Riak lists a key for a few seconds after its delete, and counters too.
        keys.extend(store.deleted_since(&bucket, crate::now_ms() - TOMBSTONE_MS)?);
        keys.extend(store.counters(&bucket)?);
        keys.sort_unstable();
        keys.dedup();
        Ok(keys)
    })
    .await;
    let keys = match keys {
        Ok(keys) => keys,
        Err(response) => return response,
    };
    if !stream {
        return json(StatusCode::OK, &json!({ "keys": keys }));
    }
    // Riak sends one object per partition, most of them empty.
    let mut chunks = vec![Bytes::from_static(br#"{"keys":[]}"#)];
    chunks.extend(
        keys.chunks(1000)
            .map(|batch| Bytes::from(json!({ "keys": batch }).to_string())),
    );
    let body = Body::from_stream(futures_util::stream::iter(
        chunks.into_iter().map(Ok::<_, std::convert::Infallible>),
    ));
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

// ---------------------------------------------------------------- properties

/// Riak 2.2.3's defaults, without `name`.
fn default_props() -> serde_json::Map<String, Value> {
    let value = json!({
        "allow_mult": false,
        "basic_quorum": false,
        "big_vclock": 50,
        "chash_keyfun": {"mod": "riak_core_util", "fun": "chash_std_keyfun"},
        "dvv_enabled": false,
        "dw": "quorum",
        "last_write_wins": false,
        "linkfun": {"mod": "riak_kv_wm_link_walker", "fun": "mapreduce_linkfun"},
        "n_val": 3,
        "notfound_ok": true,
        "old_vclock": 86400,
        "postcommit": [],
        "pr": 0,
        "precommit": [],
        "pw": 0,
        "r": "quorum",
        "rw": "quorum",
        "small_vclock": 50,
        "w": "quorum",
        "write_once": false,
        "young_vclock": 20,
    });
    match value {
        Value::Object(map) => map,
        _ => unreachable!(),
    }
}

pub fn bool_prop(props: &Props, name: &str) -> bool {
    props.get(name).and_then(Value::as_bool).unwrap_or(false)
}

fn props_body(bucket: &str, mut set: Props) -> String {
    set.retain(|name, _| !name.starts_with("_twin"));
    let mut all = default_props();
    if set.is_empty() {
        // A bucket with nothing set lists `name` first; once something is set,
        // Riak lists every property in name order.
        let rest = Value::Object(all).to_string();
        let name = Value::String(bucket.to_owned()).to_string();
        return format!("{{\"props\":{{\"name\":{name},{}}}", &rest[1..]);
    }
    all.insert("name".into(), bucket.into());
    all.extend(set);
    json!({ "props": all }).to_string()
}

pub async fn props(app: App, req: Req, bucket: String) -> Response {
    match req.method {
        Method::GET | Method::HEAD => {
            if let Err(response) = req.check_params(&[]) {
                return response;
            }
            let engine = app.engine.clone();
            blocking(move || {
                let set = engine.store.props(&bucket)?;
                Ok(text(
                    StatusCode::OK,
                    "application/json",
                    props_body(&bucket, set),
                ))
            })
            .await
            .unwrap_or_else(|response| response)
        }
        Method::PUT => set_props(app, req, bucket)
            .await
            .unwrap_or_else(|response| response),
        Method::DELETE => {
            if let Err(response) = req.check_params(&[]) {
                return response;
            }
            let engine = app.engine.clone();
            blocking(move || engine.store.reset_props(&bucket))
                .await
                .map_or_else(|response| response, |()| no_content("application/json"))
        }
        _ => webmachine_page(StatusCode::METHOD_NOT_ALLOWED),
    }
}

async fn set_props(app: App, req: Req, bucket: String) -> Result<Response, Response> {
    req.check_params(&[])?;
    let is_json = req
        .header("content-type")
        .is_some_and(|ct| ct.split(';').next().unwrap_or("").trim() == "application/json");
    if !is_json {
        return Err(webmachine_page(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    }
    let (req, body) = req.body().await?;
    let props = match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Object(mut top)) => match top.remove("props") {
            Some(Value::Object(props)) => props,
            _ => return Err(bad_props_body()),
        },
        _ => return Err(bad_props_body()),
    };
    let engine = app.engine.clone();
    blocking(move || {
        let mut accepted = Props::new();
        let mut errors = serde_json::Map::new();
        for (name, value) in props {
            match name.as_str() {
                "allow_mult" | "last_write_wins" => match riak_bool(&value) {
                    Coerced::Yes(b) => drop(accepted.insert(name, b.into())),
                    Coerced::Unsupported => {
                        return Ok(req.not_implemented(&format!("{name} = {value}")));
                    }
                    Coerced::No => drop(errors.insert(name, "not_boolean".into())),
                },
                "search_index" => match value.as_str() {
                    Some(index) if index == DONT_INDEX || engine.index(index).is_some() => {
                        accepted.insert(name, value);
                    }
                    Some(index) => {
                        drop(errors.insert(name, format!("{index} does not exist").into()))
                    }
                    None => return Ok(req.not_implemented(&format!("search_index = {value}"))),
                },
                _ => return Ok(req.not_implemented(&format!("the bucket property {name}"))),
            }
        }
        if !errors.is_empty() {
            return Ok(json(StatusCode::BAD_REQUEST, &Value::Object(errors)));
        }
        engine.set_props(&bucket, accepted)?;
        Ok(no_content("application/json"))
    })
    .await
}

fn bad_props_body() -> Response {
    text(
        StatusCode::BAD_REQUEST,
        "text/plain",
        "bucket PUT must be a JSON object of the form:\n{\"props\":{...bucket properties...}}",
    )
}

enum Coerced {
    Yes(bool),
    /// Riak would take it (an integer, `"True"`), the twin does not.
    Unsupported,
    No,
}

fn riak_bool(value: &Value) -> Coerced {
    match value {
        Value::Bool(b) => Coerced::Yes(*b),
        Value::String(s) if s == "true" => Coerced::Yes(true),
        Value::String(s) if s == "false" => Coerced::Yes(false),
        Value::String(s) if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("false") => {
            Coerced::Unsupported
        }
        Value::Number(_) => Coerced::Unsupported,
        _ => Coerced::No,
    }
}

// ---------------------------------------------------------------- counters

/// Erlang's `list_to_integer`: an optional sign, then digits.
fn parse_counter_delta(body: &[u8]) -> Option<Result<i64, ()>> {
    let digits = body
        .strip_prefix(b"+")
        .or_else(|| body.strip_prefix(b"-"))
        .unwrap_or(body);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // Riak's counters are big integers; past 64 bits, the twin gives up.
    Some(
        std::str::from_utf8(body)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(()),
    )
}

pub async fn counter(app: App, req: Req, bucket: String, name: String) -> Response {
    let result = match req.method {
        Method::GET | Method::HEAD => get_counter(app, req, bucket, name).await,
        Method::POST => add_to_counter(app, req, bucket, name).await,
        _ => Err(webmachine_page(StatusCode::METHOD_NOT_ALLOWED)),
    };
    result.unwrap_or_else(|response| response)
}

fn refuse_object_key(
    engine: &Engine,
    req: &Req,
    bucket: &str,
    name: &str,
) -> anyhow::Result<Result<(), Response>> {
    let taken = engine.store.get(bucket, name)?.is_some();
    Ok(if taken {
        Err(req.not_implemented("a counter on the key of an object"))
    } else {
        Ok(())
    })
}

async fn get_counter(
    app: App,
    req: Req,
    bucket: String,
    name: String,
) -> Result<Response, Response> {
    req.check_params(&[])?;
    let engine = app.engine.clone();
    blocking(move || {
        if let Err(response) = refuse_object_key(&engine, &req, &bucket, &name)? {
            return Ok(response);
        }
        Ok(match engine.store.counter(&bucket, &name)? {
            Some(value) => text(StatusCode::OK, "text/plain", value.to_string()),
            None => not_found(),
        })
    })
    .await
}

async fn add_to_counter(
    app: App,
    req: Req,
    bucket: String,
    name: String,
) -> Result<Response, Response> {
    req.check_params(&[("returnvalue", &["true", "false"])])?;
    let return_value = req.param("returnvalue") == Some("true");
    let (req, body) = req.body().await?;
    let engine = app.engine.clone();
    blocking(move || {
        if !bool_prop(&engine.store.props(&bucket)?, "allow_mult") {
            return Ok(text(
                StatusCode::CONFLICT,
                "text/plain",
                "Counters require bucket property 'allow_mult=true'",
            ));
        }
        let delta = match parse_counter_delta(&body) {
            None => return Ok(webmachine_page(StatusCode::BAD_REQUEST)),
            Some(Err(())) => return Ok(req.not_implemented("a counter increment beyond 64 bits")),
            Some(Ok(delta)) => delta,
        };
        if let Err(response) = refuse_object_key(&engine, &req, &bucket, &name)? {
            return Ok(response);
        }
        let value = match engine.store.add_to_counter(&bucket, &name, delta) {
            Ok(value) => value,
            Err(e) => return Ok(req.not_implemented(&format!("{e}"))),
        };
        Ok(if return_value {
            text(StatusCode::OK, "text/plain", value.to_string())
        } else {
            no_content("text/plain")
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vclock_round_trip() {
        assert_eq!(parse_vclock(&vclock(42)), Some(42));
        assert_eq!(parse_vclock("zzz"), None);
        assert_eq!(parse_vclock("YWJj"), None);
        assert_eq!(
            parse_vclock("a85hYGBgzGDKBVI8ypz/fqqqH0iBCCUy5rEyXGmZ+oQvCwA="),
            None
        );
    }

    #[test]
    fn content_types_as_riak_stores_them() {
        let ok = |raw: &str| content_type(raw).ok();
        assert_eq!(ok("text/plain").unwrap(), "text/plain");
        assert_eq!(
            ok("text/plain; charset=utf-8").unwrap(),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            ok("application/json;charset=UTF-8;foo=bar").unwrap(),
            "application/json; charset=UTF-8"
        );
        assert_eq!(
            ok("text/plain; Charset=UTF-8; boundary=x").unwrap(),
            "text/plain"
        );
        assert_eq!(ok("text/plain;charset").unwrap(), "text/plain");
        assert_eq!(ok("foo/bar").unwrap(), "foo/bar");
        assert_eq!(ok(" text/plain").unwrap(), "text/plain");
        for refused in [
            "Text/Plain",
            "application/JSON",
            "garbage",
            "a/b/c",
            "",
            "application/json ",
        ] {
            assert!(ok(refused).is_none(), "{refused}");
        }
    }

    #[test]
    fn counter_bodies() {
        assert_eq!(parse_counter_delta(b"5"), Some(Ok(5)));
        assert_eq!(parse_counter_delta(b"+5"), Some(Ok(5)));
        assert_eq!(parse_counter_delta(b"-2"), Some(Ok(-2)));
        assert_eq!(parse_counter_delta(b"-0"), Some(Ok(0)));
        assert_eq!(parse_counter_delta(b"99999999999999999999"), Some(Err(())));
        for bad in [
            &b" 5"[..],
            b"5 ",
            b"5\n",
            b"5.0",
            b"",
            b"0x10",
            b"1e3",
            b"\"5\"",
            b"+",
            b"-",
        ] {
            assert_eq!(parse_counter_delta(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn fresh_props_list_name_first() {
        let body = props_body("b", Props::new());
        assert!(
            body.starts_with(r#"{"props":{"name":"b","allow_mult":false,"basic_quorum""#),
            "{body}"
        );
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["props"]["young_vclock"], 20);
        let set = Props::from([("search_index".to_owned(), "i".into())]);
        let body = props_body("b", set);
        assert!(
            body.contains(r#""n_val":3,"name":"b","notfound_ok""#),
            "{body}"
        );
        assert!(
            body.contains(r#""rw":"quorum","search_index":"i","small_vclock""#),
            "{body}"
        );
    }
}
