//! Schemas, indexes, Solr cores and the search query itself.

use super::{
    App, Req, blocking, crash_page, no_content, not_found, not_found_page, text, webmachine_page,
};
use crate::engine::IndexError;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use twin_index::{ERLANG_TERM, ExtractError, Extractor, SchemaError};

fn media_type(req: &Req) -> Option<&str> {
    req.header("content-type")
        .map(|ct| ct.split(';').next().unwrap_or("").trim())
}

pub async fn schema(app: App, req: Req, name: String) -> Response {
    if let Err(response) = req.check_params(&[]) {
        return response;
    }
    let engine = app.engine.clone();
    match req.method {
        Method::GET | Method::HEAD => blocking(move || {
            Ok(match engine.store.schema(&name)? {
                Some(xml) => text(StatusCode::OK, "application/xml", xml),
                None => not_found_page(),
            })
        })
        .await
        .unwrap_or_else(|response| response),
        Method::PUT => {
            if media_type(&req) != Some("application/xml") {
                return webmachine_page(StatusCode::UNSUPPORTED_MEDIA_TYPE);
            }
            let (req, xml) = match req.body().await {
                Ok(read) => read,
                Err(response) => return response,
            };
            blocking(move || {
                match twin_index::parse_schema(&xml) {
                    Ok(_) => {}
                    // Riak stores it; creating an index from it fails.
                    Err(e @ SchemaError::Solr(_)) => {
                        tracing::warn!(schema = %name, "schema stored, but Solr will refuse it: {e}");
                    }
                    Err(e) => {
                        tracing::warn!(target = %req.target, "schema refused: {e}");
                        return Ok(text(
                            StatusCode::BAD_REQUEST,
                            "text/plain",
                            format!("Error storing schema: {e}\n"),
                        ));
                    }
                }
                if engine.indexes().iter().any(|i| i.schema_name == name) {
                    tracing::warn!(schema = %name, "schema replaced while an index uses it");
                }
                engine.store.put_schema(&name, &xml)?;
                Ok(no_content("application/xml"))
            })
            .await
            .unwrap_or_else(|response| response)
        }
        _ => webmachine_page(StatusCode::METHOD_NOT_ALLOWED),
    }
}

/// `PUT /search/extract`: the fields Riak would index for the body, without
/// storing anything. Values are all strings here; Riak leaves JSON booleans as is.
pub async fn extract(app: App, req: Req) -> Response {
    if req.method != Method::PUT {
        return webmachine_page(StatusCode::METHOD_NOT_ALLOWED);
    }
    if let Err(response) = req.check_params(&[]) {
        return response;
    }
    if req.header("yz-extractor").is_some() {
        return req.not_implemented("the yz-extractor header");
    }
    let bad_request = |message: &'static str| text(StatusCode::BAD_REQUEST, "text/plain", message);
    let Some(content_type) = req.header("content-type").map(str::to_owned) else {
        return bad_request("the content-type or yz-extractor header must be set");
    };
    let (req, body) = match req.body().await {
        Ok(read) => read,
        Err(response) => return response,
    };
    if body.is_empty() {
        return bad_request("no content was given");
    }
    let extractors = app.engine.extractors.clone();
    // Parameters included: Riak looks the whole header up.
    if !extractors.is_registered(&content_type) {
        return text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "text/plain",
            format!("no extractor registered for content-type {content_type}"),
        );
    }
    blocking(move || {
        // The check a put does: what it refuses is never extracted.
        if content_type == ERLANG_TERM && !crate::etf::is_valid_term(&body) {
            return Ok(crash_page(
                "{error,{error,badarg,[{erlang,binary_to_term,1}]}}",
            ));
        }
        Ok(match extractors.extract(&content_type, &body) {
            Ok(fields) => text(StatusCode::OK, "application/json", fields_json(&fields)),
            Err(ExtractError::Unsupported(what)) => req.not_implemented(&what),
            Err(e) => crash_page(&e.to_string()),
        })
    })
    .await
    .unwrap_or_else(|response| response)
}

/// Written by hand: a field with several values is several members of the same
/// name, which a `serde_json` map would merge.
fn fields_json(fields: &[(String, String)]) -> String {
    let members: Vec<String> = fields
        .iter()
        .map(|(name, value)| {
            format!(
                "{}:{}",
                Value::from(name.as_str()),
                Value::from(value.as_str())
            )
        })
        .collect();
    format!("{{{}}}", members.join(","))
}

/// In Riak's key order, which a `serde_json` map would sort.
fn index_json(name: &str, schema: &str) -> String {
    let quote = |s: &str| Value::from(s).to_string();
    format!(
        r#"{{"name":{},"n_val":3,"schema":{}}}"#,
        quote(name),
        quote(schema)
    )
}

pub fn list_indexes(app: App, req: Req) -> Response {
    if req.method != Method::GET && req.method != Method::HEAD {
        return webmachine_page(StatusCode::METHOD_NOT_ALLOWED);
    }
    if let Err(response) = req.check_params(&[]) {
        return response;
    }
    let list: Vec<String> = app
        .engine
        .indexes()
        .iter()
        .map(|i| index_json(&i.name, &i.schema_name))
        .collect();
    text(
        StatusCode::OK,
        "application/json",
        format!("[{}]", list.join(",")),
    )
}

pub async fn index(app: App, req: Req, name: String) -> Response {
    if let Err(response) = req.check_params(&[]) {
        return response;
    }
    let engine = app.engine.clone();
    match req.method {
        Method::GET | Method::HEAD => match engine.index(&name) {
            Some(index) => text(
                StatusCode::OK,
                "application/json",
                index_json(&index.name, &index.schema_name),
            ),
            None => not_found(),
        },
        Method::PUT => {
            match media_type(&req) {
                None => {
                    return text(
                        StatusCode::BAD_REQUEST,
                        "text/plain",
                        "Missing Content-Type request header\n",
                    );
                }
                Some("application/json") => {}
                Some(_) => return webmachine_page(StatusCode::UNSUPPORTED_MEDIA_TYPE),
            }
            let (req, body) = match req.body().await {
                Ok(read) => read,
                Err(response) => return response,
            };
            let schema = match index_body(&req, &body) {
                Ok(schema) => schema,
                Err(response) => return response,
            };
            blocking(move || {
                Ok(match engine.create_index(&name, &schema) {
                    Ok(()) => no_content("application/json"),
                    Err(e @ IndexError::UnknownSchema(_)) => {
                        text(StatusCode::BAD_REQUEST, "text/plain", format!("{e}\n"))
                    }
                    Err(IndexError::Schema(body)) => {
                        tracing::warn!(index = %name, schema = %schema, "index refused: {body}");
                        text(StatusCode::BAD_REQUEST, "text/plain", body)
                    }
                    Err(e) => return Err(anyhow::anyhow!(e)),
                })
            })
            .await
            .unwrap_or_else(|response| response)
        }
        Method::DELETE => blocking(move || {
            Ok(match engine.delete_index(&name) {
                Ok(()) => no_content("application/json"),
                Err(e @ IndexError::InUse(_)) => {
                    text(StatusCode::CONFLICT, "text/plain", e.to_string())
                }
                Err(e) => return Err(anyhow::anyhow!(e)),
            })
        })
        .await
        .unwrap_or_else(|response| response),
        _ => webmachine_page(StatusCode::METHOD_NOT_ALLOWED),
    }
}

/// The schema named in a `PUT /search/index/{name}` body.
fn index_body(req: &Req, body: &[u8]) -> Result<String, Response> {
    if body.is_empty() {
        return Err(req.not_implemented("an index without a schema (Riak's default schema)"));
    }
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(body) else {
        tracing::warn!(target = %req.target, "index body is not a JSON object, 500 as Riak");
        return Err(crash_page(
            "{error,{badmatch,any},[{mochijson2,tokenize,2}]}",
        ));
    };
    match fields.remove("n_val") {
        None => {}
        Some(n) if n == 3 => {}
        Some(n) => return Err(req.not_implemented(&format!("n_val {n}"))),
    }
    let schema = match fields.remove("schema") {
        Some(Value::String(schema)) => schema,
        None => {
            return Err(req.not_implemented("an index without a schema (Riak's default schema)"));
        }
        Some(other) => return Err(req.not_implemented(&format!("schema {other}"))),
    };
    if let Some(field) = fields.keys().next() {
        return Err(req.not_implemented(&format!("the index field {field}")));
    }
    Ok(schema)
}

/// Solr ends its JSON bodies, errors included, with a newline.
pub async fn query(app: App, req: Req, name: String) -> Response {
    let mut params = req.params.clone();
    let target = req.target.clone();
    match req.method {
        Method::GET | Method::HEAD => {}
        Method::POST => {
            if media_type(&req) != Some("application/x-www-form-urlencoded") {
                return req.not_implemented("a search POST body that is not a form");
            }
            let (req, body) = match req.body().await {
                Ok(read) => read,
                Err(response) => return response,
            };
            match std::str::from_utf8(&body).ok().and_then(super::parse_query) {
                Some(form) => params.extend(form),
                None => return req.not_implemented("a form body that is not UTF-8"),
            }
        }
        _ => return webmachine_page(StatusCode::METHOD_NOT_ALLOWED),
    }
    let Some(index) = app.engine.index(&name) else {
        return not_found_page();
    };
    let result = blocking(move || {
        let table = index.table.read();
        let result = twin_search::search(&table.schema, table.docs(), &params, crate::now_ms());
        Ok(result.map_err(|e| (twin_search::error_body(&e, &params), e)))
    })
    .await;
    match result {
        Ok(Ok(body)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json; charset=UTF-8")],
            format!("{body}\n"),
        )
            .into_response(),
        Ok(Err((body, e))) => {
            if e.msg.starts_with("not implemented by the twin") {
                tracing::warn!(index = %name, target = %target, "{}", e.msg);
            } else {
                tracing::info!(index = %name, status = e.status, "search refused: {}", e.msg);
            }
            let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_REQUEST);
            text(status, "text/plain", format!("{body}\n"))
        }
        Err(response) => response,
    }
}

/// `GET /internal_solr/admin/cores` on the Solr port: polled by clients until
/// a new index appears or a deleted one is gone.
pub fn cores(app: App, req: Req) -> Response {
    if req.method != Method::GET && req.method != Method::HEAD {
        return req.not_implemented("this method on the Solr cores");
    }
    if let Err(response) =
        req.check_params(&[("wt", &["json"]), ("indexInfo", &["false"]), ("_", &[])])
    {
        return response;
    }
    if req.param("wt").is_none() || req.param("indexInfo").is_none() {
        return req.not_implemented("the Solr cores without wt=json&indexInfo=false");
    }
    let now = crate::now_ms();
    let status: serde_json::Map<String, Value> = app
        .engine
        .indexes()
        .iter()
        .map(|index| {
            let core = json!({
                "name": index.name,
                "isDefaultCore": false,
                "instanceDir": format!("/var/lib/riak/yz/{}/", index.name),
                "dataDir": format!("/var/lib/riak/yz/{}/data/", index.name),
                "config": "solrconfig.xml",
                "schema": format!("./{}.xml", index.schema_name),
                "startTime": iso_ms(index.created_ms),
                "uptime": now - index.created_ms,
            });
            (index.name.clone(), core)
        })
        .collect();
    let body = json!({
        "responseHeader": {"status": 0, "QTime": 0},
        "defaultCoreName": "collection1",
        "initFailures": {},
        "status": status,
    });
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=UTF-8")],
        format!("{body}\n"),
    )
        .into_response()
}

fn iso_ms(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|ts| format!("{ts:.3}"))
        .unwrap_or_default()
}
