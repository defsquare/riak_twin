//! A small blocking HTTP client over `ureq`, and the curl rendering of a request.

use std::time::Duration;

use ureq::Agent;
use ureq::http;

/// One HTTP request. `url` is absolute; bytes that are not allowed in a URI are escaped when sent.
#[derive(Clone, Debug)]
pub struct Req {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Req {
    pub fn get(url: impl Into<String>) -> Req {
        Req {
            method: "GET".into(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn new(method: &str, url: impl Into<String>) -> Req {
        Req {
            method: method.into(),
            ..Req::get(url)
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Req {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn body(mut self, content_type: &str, body: impl Into<Vec<u8>>) -> Req {
        self.headers
            .push(("Content-Type".into(), content_type.into()));
        self.body = Some(body.into());
        self
    }

    /// A shell command that sends the same request.
    pub fn curl(&self) -> String {
        let mut s = String::from("curl -s -i");
        if self.method != "GET" {
            s += &format!(" -X {}", self.method);
        }
        for (k, v) in &self.headers {
            s += &format!(" -H {}", shell_quote(&format!("{k}: {v}")));
        }
        if let Some(body) = &self.body {
            s += &format!(" --data-binary {}", shell_quote_bytes(body));
        }
        s + " " + &shell_quote(&escape_uri(&self.url))
    }
}

/// An HTTP answer. Status 0 means the request failed; the body then holds the error.
#[derive(Clone, Debug, Default)]
pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

#[derive(Clone)]
pub struct Client {
    agent: Agent,
}

impl Client {
    pub fn new() -> Client {
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(120)))
            .max_idle_connections_per_host(64)
            .build();
        Client {
            agent: config.into(),
        }
    }

    pub fn send(&self, req: &Req) -> Resp {
        match self.try_send(req) {
            Ok(resp) => resp,
            Err(e) => Resp {
                status: 0,
                headers: Vec::new(),
                body: e.to_string().into_bytes(),
            },
        }
    }

    fn try_send(&self, req: &Req) -> anyhow::Result<Resp> {
        let mut builder = http::Request::builder()
            .method(req.method.as_str())
            .uri(escape_uri(&req.url));
        for (k, v) in &req.headers {
            builder = builder.header(k, v);
        }
        let mut resp = match &req.body {
            Some(body) => self.agent.run(builder.body(body.clone())?)?,
            None => self.agent.run(builder.body(())?)?,
        };
        let headers = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();
        let body = resp
            .body_mut()
            .with_config()
            .limit(256 << 20)
            .read_to_vec()?;
        Ok(Resp {
            status: resp.status().as_u16(),
            headers,
            body,
        })
    }
}

/// Escapes the bytes a URI cannot hold (`"`, `[`, space, non-ASCII...). Riak decodes both forms alike.
pub fn escape_uri(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/?%".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// Encodes a query parameter value: space as `+`, reserved bytes as `%XX`,
/// and the characters common in Solr queries (`:*()!,`) left readable.
pub fn encode_param(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() || b"-._~:*()!,'/@$".contains(&b) => out.push(b as char),
            b => out += &format!("%{b:02X}"),
        }
    }
    out
}

/// Encodes a key or a cursor mark as `URI.encode_www_form` does.
pub fn encode_www_form(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => out.push(b as char),
            b => out += &format!("%{b:02X}"),
        }
    }
    out
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn shell_quote_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) if !s.chars().any(|c| c.is_control()) => shell_quote(s),
        _ => {
            let escaped: String = bytes.iter().map(|b| format!("\\x{b:02x}")).collect();
            format!("$'{escaped}'")
        }
    }
}
