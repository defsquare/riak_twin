//! Request routing and the pieces of Riak's HTTP behaviour shared by all routes.
//!
//! Paths are routed by hand rather than with axum's router: keys need Riak's
//! own decoding (`+` is a space, `%2F` stays inside the key), and every
//! request that is not implemented must be refused and logged.

mod kv;
mod search;

use crate::engine::Engine;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

#[derive(Clone)]
pub struct App {
    pub engine: Arc<Engine>,
}

pub fn kv_router(app: App) -> axum::Router {
    axum::Router::new().fallback(kv_entry).with_state(app)
}

pub fn solr_router(app: App) -> axum::Router {
    axum::Router::new().fallback(solr_entry).with_state(app)
}

/// Mochiweb refuses a request line (method, target, version, CRLF) longer than this.
const MAX_REQUEST_LINE: usize = 8192;

/// Bodies are read up to this size; Riak refuses objects of about 50 MiB anyway.
const MAX_BODY: usize = 64 * 1024 * 1024;

/// What a handler needs from the request; the body is read only by those that use it.
pub struct Req {
    pub method: Method,
    /// Path and query as received, for logs.
    pub target: String,
    pub headers: HeaderMap,
    /// Query parameters, decoded, in order. A parameter without `=` has an empty
    /// value; empty pieces (`&&`) give an empty name.
    pub params: Vec<(String, String)>,
    body: Body,
}

impl Req {
    async fn body(self) -> Result<(Req, Bytes), Response> {
        let Req {
            method,
            target,
            headers,
            params,
            body,
        } = self;
        let req = Req {
            method,
            target,
            headers,
            params,
            body: Body::empty(),
        };
        match axum::body::to_bytes(body, MAX_BODY).await {
            Ok(bytes) => Ok((req, bytes)),
            Err(e) => {
                tracing::warn!(target = %req.target, "body not read: {e}");
                let length = req.header("content-length").unwrap_or("?").to_owned();
                Err(text(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "text/plain",
                    format!("Error:\n{{too_large,{length}}}\n"),
                ))
            }
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// Refuses parameters other than `allowed`, and values other than the
    /// listed ones when a list is given.
    pub fn check_params(&self, allowed: &[(&str, &[&str])]) -> Result<(), Response> {
        for (name, value) in self.params.iter().filter(|(name, _)| !name.is_empty()) {
            match allowed.iter().find(|(n, _)| n == name) {
                Some((_, values)) if values.is_empty() || values.contains(&value.as_str()) => {}
                Some(_) => {
                    return Err(
                        self.not_implemented(&format!("value {value:?} of parameter {name}"))
                    );
                }
                None => return Err(self.not_implemented(&format!("query parameter {name:?}"))),
            }
        }
        Ok(())
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// 400 for what the twin does not implement, logged so that it is noticed.
    pub fn not_implemented(&self, what: &str) -> Response {
        tracing::warn!(method = %self.method, target = %self.target, "not implemented: {what}");
        text(
            StatusCode::BAD_REQUEST,
            "text/plain",
            format!("riak-twin does not implement {what}\n"),
        )
    }
}

pub fn text(status: StatusCode, content_type: &'static str, body: impl Into<Body>) -> Response {
    (status, [(header::CONTENT_TYPE, content_type)], body.into()).into_response()
}

pub fn json(status: StatusCode, value: &serde_json::Value) -> Response {
    text(status, "application/json", value.to_string())
}

pub fn not_found() -> Response {
    text(StatusCode::NOT_FOUND, "text/plain", "not found\n")
}

pub fn no_content(content_type: &'static str) -> Response {
    text(StatusCode::NO_CONTENT, content_type, Body::empty())
}

/// Webmachine's own error page, as Riak sends it for 400, 405 and 415.
pub fn webmachine_page(status: StatusCode) -> Response {
    let reason = status.canonical_reason().unwrap_or("");
    let body = format!(
        "<html><head><title>{} {reason}</title></head><body><h1>{reason}</h1>{reason}<p><hr><address>mochiweb+webmachine web server</address></body></html>",
        status.as_u16()
    );
    text(status, "text/html", body)
}

/// Webmachine's page for a crash in a resource, like Riak's answer to a body
/// it cannot decode.
pub fn crash_page(error: &str) -> Response {
    let body = format!(
        "<html><head><title>500 Internal Server Error</title></head><body><h1>Internal Server Error</h1>The server encountered an error while processing this request:<br><pre>{error}</pre><P><HR><ADDRESS>mochiweb+webmachine web server</ADDRESS></body></html>"
    );
    text(StatusCode::INTERNAL_SERVER_ERROR, "text/html", body)
}

/// The 404 Riak sends for a path no resource serves.
pub fn not_found_page() -> Response {
    text(
        StatusCode::NOT_FOUND,
        "text/html",
        "<HTML><HEAD><TITLE>404 Not Found</TITLE></HEAD><BODY><H1>Not Found</H1>The requested document was not found on this server.<P><HR><ADDRESS>mochiweb+webmachine web server</ADDRESS></BODY></HTML>",
    )
}

pub fn internal(e: anyhow::Error) -> Response {
    tracing::error!("internal error: {e:#}");
    text(
        StatusCode::INTERNAL_SERVER_ERROR,
        "text/plain",
        format!("riak-twin internal error: {e:#}\n"),
    )
}

/// Runs blocking work (store access, indexing, searching) off the async threads.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Response> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(internal(e)),
        Err(e) => Err(internal(anyhow::anyhow!("task failed: {e}"))),
    }
}

/// Decodes a path segment or a form value as Riak does: `+` is a space, `%XX`
/// a byte, an invalid escape is kept as is. `None` if the result is not UTF-8.
pub fn form_decode(raw: &str) -> Option<String> {
    let spaced = raw.replace('+', " ");
    let bytes: Vec<u8> = percent_encoding::percent_decode_str(&spaced).collect();
    String::from_utf8(bytes).ok()
}

/// Mochiweb splits on `;` as well as `&`. Empty pieces are kept, as `("", "")`:
/// Solr refuses some of them (`=x`), so the search decides.
pub fn parse_query(raw: &str) -> Option<Vec<(String, String)>> {
    if raw.is_empty() {
        return Some(Vec::new());
    }
    raw.split(['&', ';'])
        .map(|piece| {
            let (name, value) = piece.split_once('=').unwrap_or((piece, ""));
            Some((form_decode(name)?, form_decode(value)?))
        })
        .collect()
}

/// Common start of both listeners: request line limit, query parsing.
fn prepare(request: Request) -> Result<(Req, Vec<String>), Response> {
    let (parts, body) = request.into_parts();
    let target = parts
        .uri
        .path_and_query()
        .map_or("/", |pq| pq.as_str())
        .to_owned();
    let line = parts.method.as_str().len() + 1 + target.len() + " HTTP/1.1\r\n".len();
    if line > MAX_REQUEST_LINE {
        tracing::warn!(method = %parts.method, length = line, "request line too long for Riak, refused");
        return Err(StatusCode::BAD_REQUEST.into_response());
    }
    let segments: Vec<String> = parts
        .uri
        .path()
        .trim_start_matches('/')
        .split('/')
        .map(str::to_owned)
        .collect();
    let mut req = Req {
        method: parts.method,
        target,
        headers: parts.headers,
        params: Vec::new(),
        body,
    };
    match parse_query(parts.uri.query().unwrap_or("")) {
        Some(params) => req.params = params,
        None => return Err(req.not_implemented("a query parameter that is not UTF-8")),
    }
    Ok((req, segments))
}

async fn kv_entry(State(app): State<App>, request: Request) -> Response {
    let (req, segments) = match prepare(request) {
        Ok(prepared) => prepared,
        Err(response) => return response,
    };
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let response = match segments.as_slice() {
        ["ping"] => kv::ping(req),
        ["stats"] => kv::stats(req),
        ["riak", bucket, key] | ["buckets", bucket, "keys", key] => {
            match names(&req, bucket, Some(key)) {
                Ok((bucket, key)) => kv::object(app, req, bucket, key).await,
                Err(response) => response,
            }
        }
        // A raw `/` after the key is Riak's link walking, which serves GET only.
        ["riak", _, _, _, ..] => match req.method {
            Method::GET | Method::HEAD => {
                tracing::warn!(target = %req.target, "not implemented: link walking");
                text(
                    StatusCode::BAD_REQUEST,
                    "text/plain",
                    "Invalid link walk query submitted. Valid link walk query format is: /riak/some_bucket/some_key/<bucket>,<riaktag>,0|1/...",
                )
            }
            _ => webmachine_page(StatusCode::METHOD_NOT_ALLOWED),
        },
        ["buckets", bucket, "keys"] => match names(&req, bucket, None) {
            Ok((bucket, _)) => kv::keys(app, req, bucket).await,
            Err(response) => response,
        },
        ["buckets", bucket, "props"] => match names(&req, bucket, None) {
            Ok((bucket, _)) => kv::props(app, req, bucket).await,
            Err(response) => response,
        },
        ["buckets", bucket, "counters", name] => match names(&req, bucket, Some(name)) {
            Ok((bucket, name)) => kv::counter(app, req, bucket, name).await,
            Err(response) => response,
        },
        ["search", "schema", name] => match names(&req, name, None) {
            Ok((name, _)) => search::schema(app, req, name).await,
            Err(response) => response,
        },
        ["search", "extract"] => search::extract(app, req).await,
        ["search", "index"] => search::list_indexes(app, req),
        ["search", "index", name] => match names(&req, name, None) {
            Ok((name, _)) => search::index(app, req, name).await,
            Err(response) => response,
        },
        ["search", "query", name] => match names(&req, name, None) {
            Ok((name, _)) => search::query(app, req, name).await,
            Err(response) => response,
        },
        ["_twin", "reset"] if req.method == Method::POST => reset(app).await,
        _ => req.not_implemented("this path"),
    };
    log_response(response)
}

async fn solr_entry(State(app): State<App>, request: Request) -> Response {
    let (req, segments) = match prepare(request) {
        Ok(prepared) => prepared,
        Err(response) => return response,
    };
    let response = match segments
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["internal_solr", "admin", "cores"] => search::cores(app, req),
        _ => req.not_implemented("this path"),
    };
    log_response(response)
}

fn log_response(response: Response) -> Response {
    tracing::debug!(status = response.status().as_u16(), "answered");
    response
}

/// Decodes the bucket (or index, or schema) name and the key of a path.
fn names(req: &Req, bucket: &str, key: Option<&str>) -> Result<(String, String), Response> {
    let decode = |raw: &str| {
        form_decode(raw)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| req.not_implemented("an empty or non-UTF-8 name or key"))
    };
    Ok((
        decode(bucket)?,
        key.map(decode).transpose()?.unwrap_or_default(),
    ))
}

async fn reset(app: App) -> Response {
    let engine = app.engine.clone();
    match blocking(move || engine.reset()).await {
        Ok(()) => {
            tracing::info!("store and indexes reset");
            no_content("text/plain")
        }
        Err(response) => response,
    }
}

pub fn header_value(s: &str) -> HeaderValue {
    HeaderValue::from_str(s).unwrap_or_else(|_| HeaderValue::from_static("invalid"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_like_riak() {
        assert_eq!(form_decode("a+b").unwrap(), "a b");
        assert_eq!(form_decode("a%20b").unwrap(), "a b");
        assert_eq!(form_decode("a%2Bb").unwrap(), "a+b");
        assert_eq!(form_decode("x%2Fy%3Bz").unwrap(), "x/y;z");
        assert_eq!(form_decode("a%zz%2").unwrap(), "a%zz%2");
        assert_eq!(form_decode("%FF%FE"), None);
    }

    #[test]
    fn query_pieces() {
        let q = parse_query("q=a+b&&facet&_=1&x=%3D;fl=k").unwrap();
        let q: Vec<(&str, &str)> = q.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        assert_eq!(
            q,
            [
                ("q", "a b"),
                ("", ""),
                ("facet", ""),
                ("_", "1"),
                ("x", "="),
                ("fl", "k")
            ]
        );
        assert!(parse_query("").unwrap().is_empty());
    }
}
