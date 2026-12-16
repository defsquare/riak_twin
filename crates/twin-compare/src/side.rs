//! One server under comparison: its URLs, the prefix of its bucket and index names, and the
//! loading of the documents.

use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::Value;

use crate::http::{Client, Req, Resp, encode_www_form};
use crate::par_map;
use crate::schema::Index;

/// An object to load: key, content type, body.
pub struct Object {
    pub key: String,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

pub struct Side {
    pub name: &'static str,
    pub base: String,
    pub solr: String,
    pub prefix: String,
    pub client: Client,
}

impl Side {
    /// `path` may hold `{p}` for the prefix; a path starting with `solr:` goes to the Solr port.
    pub fn url(&self, path: &str) -> String {
        let path = path.replace("{p}", &self.prefix);
        match path.strip_prefix("solr:") {
            Some(p) => format!("{}{p}", self.solr),
            None => format!("{}{path}", self.base),
        }
    }

    pub fn name_of(&self, index: Index) -> String {
        format!("{}{}", self.prefix, index.base())
    }

    pub fn send(&self, req: &Req) -> Resp {
        self.client.send(req)
    }

    pub fn get(&self, path: &str) -> Resp {
        self.send(&Req::get(self.url(path)))
    }

    fn expect(&self, req: Req, ok: &[u16]) -> anyhow::Result<Resp> {
        let resp = self.send(&req);
        if !ok.contains(&resp.status) {
            bail!(
                "{}: {} {} answered {}: {}",
                self.name,
                req.method,
                req.url,
                resp.status,
                resp.text()
            );
        }
        Ok(resp)
    }

    pub fn num_found(&self, index: &str, q: &str) -> Option<u64> {
        self.get(&format!("/search/query/{index}?wt=json&rows=0&q={q}"))
            .json()?
            .pointer("/response/numFound")?
            .as_u64()
    }

    pub fn in_cores(&self, index: &str) -> bool {
        self.get("solr:/internal_solr/admin/cores?wt=json&indexInfo=false")
            .json()
            .and_then(|j| j.get("status").map(|s| s.get(index).is_some()))
            .unwrap_or(false)
    }

    /// Polls every 100 ms until `cond` holds; false after `secs`.
    pub fn wait(&self, secs: u64, mut cond: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        cond()
    }

    pub fn keys(&self, bucket: &str) -> Vec<String> {
        let resp = self.get(&format!("/buckets/{bucket}/keys?keys=true"));
        resp.json()
            .and_then(|j| {
                j.get("keys")?.as_array().map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// Removes a bucket's search index, props and objects.
    pub fn drop_bucket(
        &self,
        bucket: &str,
        index: Option<&str>,
        threads: usize,
    ) -> anyhow::Result<()> {
        self.expect(
            Req::new("DELETE", self.url(&format!("/buckets/{bucket}/props"))),
            &[200, 204, 404],
        )?;
        if let Some(index) = index {
            self.expect(
                Req::new("DELETE", self.url(&format!("/search/index/{index}"))),
                &[200, 204, 404],
            )?;
            if !self.wait(60, || !self.in_cores(index)) {
                bail!(
                    "{}: index {index} still listed 60 s after its deletion",
                    self.name
                );
            }
        }
        par_map(self.keys(bucket), threads, |k| {
            self.send(&Req::new(
                "DELETE",
                self.url(&format!("/riak/{bucket}/{}", encode_www_form(&k))),
            ));
        });
        Ok(())
    }

    /// Creates the index of `index` , puts the documents, and waits
    /// until the number of indexed documents is stable. Returns that number.
    pub fn load(&self, index: Index, docs: &[Object], threads: usize) -> anyhow::Result<u64> {
        let name = self.name_of(index);
        self.drop_bucket(&name, Some(&name), threads)?;
        let xml = index.schema_xml(&name);
        self.expect(
            Req::new("PUT", self.url(&format!("/search/schema/{name}")))
                .body("application/xml", xml),
            &[204],
        )?;
        self.expect(
            Req::new("PUT", self.url(&format!("/search/index/{name}")))
                .body("application/json", format!(r#"{{"schema":"{name}"}}"#)),
            &[204],
        )?;
        if !self.wait(120, || self.in_cores(&name)) {
            bail!(
                "{}: index {name} not listed in the cores 120 s after its creation",
                self.name
            );
        }
        let props = format!(r#"{{"props":{{"search_index":"{name}","last_write_wins":false}}}}"#);
        self.expect(
            Req::new("PUT", self.url(&format!("/buckets/{name}/props")))
                .body("application/json", props),
            &[204],
        )?;
        let failures: Vec<String> = par_map(docs.iter().collect(), threads, |d| {
            let url = self.url(&format!("/riak/{name}/{}", encode_www_form(&d.key)));
            let resp = self.send(&Req::new("PUT", url).body(d.content_type, d.body.clone()));
            (resp.status != 204).then(|| format!("{} {}", d.key, resp.status))
        })
        .into_iter()
        .flatten()
        .collect();
        if !failures.is_empty() {
            bail!("{}: puts failed: {}", self.name, failures.join(", "));
        }
        self.settle(&name)
    }

    /// Waits until `*:*` gives the same count three times in a row, 500 ms apart.
    pub fn settle(&self, index: &str) -> anyhow::Result<u64> {
        thread::sleep(Duration::from_millis(1500));
        let mut last = None;
        let mut same = 0;
        for _ in 0..120 {
            let n = self.num_found(index, "*:*").context("numFound")?;
            if last == Some(n) && n > 0 {
                same += 1;
                if same == 3 {
                    return Ok(n);
                }
            } else {
                same = 0;
            }
            last = Some(n);
            thread::sleep(Duration::from_millis(500));
        }
        bail!(
            "{}: the document count of {index} does not settle",
            self.name
        )
    }
}
