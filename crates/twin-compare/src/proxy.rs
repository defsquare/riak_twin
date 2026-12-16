//! A forwarding proxy that corrupts some answers, to prove that the harness sees differences.
//! Which answers are corrupted depends only on the request line and the seed.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use serde_json::Value;

use crate::http::{Client, Req, Resp};

pub fn serve(
    listen: &str,
    upstream: &str,
    solr_upstream: Option<&str>,
    percent: u64,
    seed: u64,
) -> anyhow::Result<()> {
    let listener = TcpListener::bind(listen)?;
    eprintln!(
        "proxy on {listen} -> {upstream}, corrupting {percent}% of the answers (seed {seed})"
    );
    let client = Client::new();
    for stream in listener.incoming() {
        let stream = stream?;
        let client = client.clone();
        let upstream = upstream.to_string();
        let solr = solr_upstream.map(str::to_owned);
        thread::spawn(move || {
            let _ = connection(stream, &client, &upstream, solr.as_deref(), percent, seed);
        });
    }
    Ok(())
}

fn connection(
    stream: TcpStream,
    client: &Client,
    upstream: &str,
    solr: Option<&str>,
    percent: u64,
    seed: u64,
) -> anyhow::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut parts = line.split_whitespace();
        let (method, target) = (
            parts.next().unwrap_or("GET").to_string(),
            parts.next().unwrap_or("/").to_string(),
        );
        let mut headers = Vec::new();
        let mut length = 0;
        loop {
            let mut h = String::new();
            reader.read_line(&mut h)?;
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                let (k, v) = (k.trim(), v.trim());
                if k.eq_ignore_ascii_case("content-length") {
                    length = v.parse().unwrap_or(0);
                } else if !["host", "connection", "transfer-encoding"]
                    .iter()
                    .any(|n| k.eq_ignore_ascii_case(n))
                {
                    headers.push((k.to_string(), v.to_string()));
                }
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        let base = match solr {
            Some(s) if target.starts_with("/internal_solr") => s,
            _ => upstream,
        };
        let req = Req {
            method,
            url: format!("{base}{target}"),
            headers,
            body: (length > 0).then_some(body),
        };
        let mut resp = client.send(&req);
        let mut h = DefaultHasher::new();
        (seed, &req.method, &target).hash(&mut h);
        let roll = h.finish();
        if roll % 100 < percent {
            corrupt(&mut resp, roll / 100);
        }
        write_response(&mut writer, &resp)?;
    }
}

/// Changes one thing a client would notice.
fn corrupt(resp: &mut Resp, roll: u64) {
    let Some(mut json) = resp.json() else {
        if resp.status == 200 && !resp.body.is_empty() {
            resp.body.push(b'!');
        } else if resp.status == 204 {
            resp.status = 200;
        }
        return;
    };
    match roll % 5 {
        0 => {
            if let Some(Value::Array(docs)) = json.pointer_mut("/response/docs") {
                docs.pop();
            }
        }
        1 => {
            if let Some(Value::Array(docs)) = json.pointer_mut("/response/docs") {
                docs.reverse();
            }
        }
        2 => {
            if let Some(n) = json.pointer_mut("/response/numFound") {
                *n = Value::from(n.as_u64().unwrap_or(0) + 1);
            }
        }
        3 => {
            if let Some(Value::Object(fields)) = json.pointer_mut("/facet_counts/facet_fields") {
                for counts in fields.values_mut() {
                    if let Value::Array(c) = counts
                        && c.len() >= 2
                    {
                        c[1] = Value::from(c[1].as_u64().unwrap_or(0) + 1);
                    }
                }
            }
        }
        _ => resp.status = 500,
    }
    resp.body = json.to_string().into_bytes();
}

fn write_response(w: &mut TcpStream, resp: &Resp) -> std::io::Result<()> {
    let status = if resp.status == 0 { 502 } else { resp.status };
    let mut head = format!("HTTP/1.1 {status} X\r\n");
    for (k, v) in &resp.headers {
        if !["content-length", "transfer-encoding", "connection"]
            .iter()
            .any(|n| k.eq_ignore_ascii_case(n))
        {
            head += &format!("{k}: {v}\r\n");
        }
    }
    head += &format!("Content-Length: {}\r\n\r\n", resp.body.len());
    w.write_all(head.as_bytes())?;
    w.write_all(&resp.body)?;
    w.flush()
}
