//! Normalisation and comparison of two answers.
//!
//! Ignored: vector clocks, dates, `QTime`, scores, cursor mark text, error message text,
//! `responseHeader`, and the partition number at the end of `_yz_id` (it depends on the ring and
//! the bucket name). Names carrying the run prefix are compared with
//! the prefix replaced by `{p}`.

use serde_json::{Map, Value};

use crate::http::Resp;

/// The prefix of the twin's answers to features it does not implement.
pub const NOT_IMPLEMENTED: &str = "not implemented by the twin";

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Same,
    /// Same, but only counts were compared: the sort leaves ties and the page is partial.
    Weak,
    NotImplemented,
    Diff(String),
}

/// What a search URL asks for, as far as the comparison is concerned.
#[derive(Debug, Default)]
pub struct Params {
    pub sort: Option<String>,
    pub rows: Option<usize>,
    pub start: usize,
    pub group: bool,
    pub group_main: bool,
}

impl Params {
    pub fn parse(query_string: &str) -> Params {
        let mut p = Params::default();
        for (k, v) in query_pairs(query_string) {
            match k.as_str() {
                "sort" => p.sort = Some(v),
                "rows" => p.rows = v.parse().ok(),
                "start" => p.start = v.parse().unwrap_or(0),
                "group" => p.group = v == "true",
                "group.main" => p.group_main = v == "true",
                _ => {}
            }
        }
        p
    }

    /// True when the sort fully orders the documents: it holds a unique key.
    pub fn total_order(&self) -> bool {
        self.sort.as_deref().is_some_and(|s| {
            s.split(',')
                .any(|k| matches!(k.split_whitespace().next(), Some("_yz_rk" | "_yz_id")))
        })
    }
}

pub fn query_pairs(query_string: &str) -> Vec<(String, String)> {
    query_string
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|s| {
            let (k, v) = s.split_once('=').unwrap_or((s, ""));
            (decode(k), decode(v))
        })
        .collect()
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(&s.replace('+', " "))
        .decode_utf8_lossy()
        .into_owned()
}

pub struct Norm<'a> {
    pub ref_prefix: &'a str,
    pub cand_prefix: &'a str,
}

impl Norm<'_> {
    pub fn reference(&self, resp: &Resp) -> Option<Value> {
        normalized(resp, self.ref_prefix)
    }

    pub fn candidate(&self, resp: &Resp) -> Option<Value> {
        normalized(resp, self.cand_prefix)
    }

    pub fn ref_text(&self, resp: &Resp) -> String {
        resp.text().replace(self.ref_prefix, "{p}")
    }

    pub fn cand_text(&self, resp: &Resp) -> String {
        resp.text().replace(self.cand_prefix, "{p}")
    }
}

fn normalized(resp: &Resp, prefix: &str) -> Option<Value> {
    let mut v = resp.json()?;
    clean(&mut v, prefix);
    Some(v)
}

fn clean(v: &mut Value, prefix: &str) {
    match v {
        Value::String(s) if !prefix.is_empty() && s.contains(prefix) => {
            *s = s.replace(prefix, "{p}")
        }
        Value::Array(items) => items.iter_mut().for_each(|i| clean(i, prefix)),
        Value::Object(map) => {
            for k in [
                "responseHeader",
                "maxScore",
                "score",
                "QTime",
                "startTime",
                "uptime",
            ] {
                map.remove(k);
            }
            if let Some(Value::String(id)) = map.get_mut("_yz_id") {
                strip_partition(id);
            }
            let old = std::mem::take(map);
            for (k, mut val) in old {
                clean(&mut val, prefix);
                let k = if prefix.is_empty() {
                    k
                } else {
                    k.replace(prefix, "{p}")
                };
                map.insert(k, val);
            }
        }
        _ => {}
    }
}

fn strip_partition(id: &mut String) {
    if let Some(pos) = id.rfind('*')
        && id[pos + 1..].bytes().all(|b| b.is_ascii_digit())
    {
        id.truncate(pos);
    }
}

/// The candidate refused a request with the twin's "not implemented" answer.
pub fn not_implemented(c: &Resp) -> bool {
    c.status == 400 && {
        let text = c.text();
        text.starts_with(NOT_IMPLEMENTED)
            || c.json()
                .and_then(|j| {
                    j.pointer("/error/msg")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .is_some_and(|m| m.starts_with(NOT_IMPLEMENTED))
    }
}

/// Status, then content type for successful answers. `None` when both are errors with the same
/// status (message text is ignored), `Some(Ok)` when the bodies must be compared.
pub fn status_first(r: &Resp, c: &Resp) -> Option<Outcome> {
    if not_implemented(c) && r.status != 400 {
        return Some(Outcome::NotImplemented);
    }
    if r.status != c.status {
        return Some(Outcome::Diff(format!(
            "status {} vs {}: {}",
            r.status,
            c.status,
            short(&if c.status >= 300 { c.text() } else { r.text() })
        )));
    }
    if r.status >= 300 || r.status == 0 {
        return Some(Outcome::Same);
    }
    let (rt, ct) = (r.header("content-type"), c.header("content-type"));
    if rt != ct {
        return Some(Outcome::Diff(format!("content type {rt:?} vs {ct:?}")));
    }
    None
}

/// Compares two search answers to the same query string.
pub fn search(query_string: &str, r: &Resp, c: &Resp, norm: &Norm) -> Outcome {
    if let Some(o) = status_first(r, c) {
        return o;
    }
    let (Some(mut rv), Some(mut cv)) = (norm.reference(r), norm.candidate(c)) else {
        return Outcome::Diff(format!("answer is not JSON: {}", short(&c.text())));
    };
    for v in [&mut rv, &mut cv] {
        if let Some(m) = v.get_mut("nextCursorMark") {
            *m = Value::String("<mark>".into());
        }
    }
    let p = Params::parse(query_string);
    let mut weak = false;
    if !p.total_order() {
        let rows = p.rows.unwrap_or(10);
        // Solr's own order among ties cannot be reproduced: compare the documents as a set when
        // the page holds every match (or every group), and only their number otherwise.
        let docs_len = rv
            .pointer("/response/docs")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let found = rv
            .pointer("/response/numFound")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let complete = p.start == 0
            && if p.group_main {
                docs_len < rows
            } else {
                docs_len == found
            };
        for v in [&mut rv, &mut cv] {
            if let Some(Value::Array(docs)) = v.pointer_mut("/response/docs") {
                if complete || docs_len == 0 {
                    docs.sort_by_cached_key(|d| d.to_string());
                } else {
                    let n = docs.len();
                    *docs = vec![Value::from(format!("{n} documents"))];
                    weak = true;
                }
            }
            if let Some(Value::Object(grouped)) = v.get_mut("grouped") {
                for g in grouped.values_mut() {
                    if let Some(Value::Array(groups)) = g.get_mut("groups") {
                        let mut values: Vec<Value> =
                            groups.iter().map(|g| g["groupValue"].clone()).collect();
                        values.sort_by_cached_key(|v| v.to_string());
                        *groups = values;
                        weak = true;
                    }
                }
            }
        }
    }
    match diff("", &rv, &cv) {
        Some(d) => Outcome::Diff(d),
        None if weak => Outcome::Weak,
        None => Outcome::Same,
    }
}

/// Compares the pages of two cursor walks or start/rows walks.
pub fn pages(query_string: &str, r: &[Resp], c: &[Resp], norm: &Norm) -> Outcome {
    let mut weak = false;
    for (i, (rp, cp)) in r.iter().zip(c).enumerate() {
        match search(query_string, rp, cp, norm) {
            Outcome::Same => {}
            Outcome::Weak => weak = true,
            Outcome::Diff(d) => return Outcome::Diff(format!("page {}: {d}", i + 1)),
            Outcome::NotImplemented => return Outcome::NotImplemented,
        }
    }
    if r.len() != c.len() {
        return Outcome::Diff(format!("{} pages vs {}", r.len(), c.len()));
    }
    if weak { Outcome::Weak } else { Outcome::Same }
}

/// Compares two cursor walks as a client sees them: the documents of every page in a row,
/// consecutive duplicates removed. Real Riak indexes each object once per replica and picks a
/// coverage plan per query, so a page may repeat the last document of the previous one.
pub fn cursor_walk(query_string: &str, r: &[Resp], c: &[Resp], norm: &Norm) -> Outcome {
    let failed = |pages: &[Resp]| pages.iter().position(|p| p.status != 200);
    if let (Some(i), _) | (_, Some(i)) = (failed(r), failed(c)) {
        let (rp, cp) = (&r[i.min(r.len() - 1)], &c[i.min(c.len() - 1)]);
        return match search(query_string, rp, cp, norm) {
            Outcome::Diff(d) => Outcome::Diff(format!("page {}: {d}", i + 1)),
            o => o,
        };
    }
    let walk = |pages: &[Resp], clean: &dyn Fn(&Resp) -> Option<Value>| -> Value {
        let mut docs: Vec<Value> = Vec::new();
        for page in pages {
            let v = clean(page).unwrap_or(Value::Null);
            for d in v
                .pointer("/response/docs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if docs.last() != Some(d) {
                    docs.push(d.clone());
                }
            }
        }
        let first = clean(&pages[0]).unwrap_or(Value::Null);
        serde_json::json!({"numFound": first.pointer("/response/numFound"), "docs": docs})
    };
    let (rv, cv) = (
        walk(r, &|p| norm.reference(p)),
        walk(c, &|p| norm.candidate(p)),
    );
    match diff("walk", &rv, &cv) {
        Some(d) => Outcome::Diff(d),
        None => Outcome::Same,
    }
}

/// The first difference between two JSON values, as `path: a vs b`.
pub fn diff(path: &str, a: &Value, b: &Value) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => diff_objects(path, x, y),
        (Value::Array(x), Value::Array(y)) => {
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                if let Some(d) = diff(&format!("{path}[{i}]"), u, v) {
                    return Some(if path.ends_with("docs") {
                        format!(
                            "{d}\n    reference ids {}\n    candidate ids {}",
                            ids(x),
                            ids(y)
                        )
                    } else {
                        d
                    });
                }
            }
            (x.len() != y.len()).then(|| {
                format!(
                    "{path}: {} items vs {}\n    reference {}\n    candidate {}",
                    x.len(),
                    y.len(),
                    short(&a.to_string()),
                    short(&b.to_string())
                )
            })
        }
        _ => (a != b).then(|| {
            format!(
                "{path}: {} vs {}",
                short(&a.to_string()),
                short(&b.to_string())
            )
        }),
    }
}

fn diff_objects(path: &str, x: &Map<String, Value>, y: &Map<String, Value>) -> Option<String> {
    for (k, u) in x {
        let p = format!("{path}.{k}");
        match y.get(k) {
            Some(v) => {
                if let Some(d) = diff(&p, u, v) {
                    return Some(d);
                }
            }
            None => {
                return Some(format!(
                    "{p}: missing from the candidate (reference {})",
                    short(&u.to_string())
                ));
            }
        }
    }
    y.keys().find(|k| !x.contains_key(*k)).map(|k| {
        format!(
            "{path}.{k}: only in the candidate ({})",
            short(&y[k].to_string())
        )
    })
}

fn ids(docs: &[Value]) -> String {
    let ids: Vec<String> = docs
        .iter()
        .map(|d| match d.get("_yz_rk") {
            Some(Value::String(s)) => s.clone(),
            _ => short(&d.to_string()),
        })
        .collect();
    short(&ids.join(" "))
}

pub fn short(s: &str) -> String {
    const MAX: usize = 400;
    if s.len() <= MAX {
        return s.to_string();
    }
    let mut end = MAX;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resp(v: Value) -> Resp {
        Resp {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: v.to_string().into_bytes(),
        }
    }

    const NORM: Norm = Norm {
        ref_prefix: "cmp_a_",
        cand_prefix: "cmp_b_",
    };

    #[test]
    fn total_order_needs_a_unique_key() {
        assert!(Params::parse("sort=detail_received_dt+desc,_yz_rk+asc").total_order());
        assert!(Params::parse("sort=_yz_id%20asc").total_order());
        assert!(!Params::parse("sort=detail_received_dt+desc").total_order());
        assert!(!Params::parse("rows=3").total_order());
    }

    #[test]
    fn prefix_partition_and_scores_are_ignored() {
        let r = resp(
            json!({"responseHeader": {"QTime": 3}, "response": {"numFound": 1, "start": 0, "maxScore": 1.0,
            "docs": [{"_yz_id": "1*default*cmp_a_x*k1*12", "_yz_rb": "cmp_a_x", "score": 2.0}]}}),
        );
        let c = resp(json!({"response": {"numFound": 1, "start": 0,
            "docs": [{"_yz_id": "1*default*cmp_b_x*k1*7", "_yz_rb": "cmp_b_x"}]}}));
        assert_eq!(search("sort=_yz_rk+asc", &r, &c, &NORM), Outcome::Same);
    }

    #[test]
    fn order_matters_only_with_a_total_sort() {
        let r = resp(
            json!({"response": {"numFound": 2, "start": 0, "docs": [{"_yz_rk": "a"}, {"_yz_rk": "b"}]}}),
        );
        let c = resp(
            json!({"response": {"numFound": 2, "start": 0, "docs": [{"_yz_rk": "b"}, {"_yz_rk": "a"}]}}),
        );
        assert_eq!(search("sort=x+asc", &r, &c, &NORM), Outcome::Same);
        assert!(matches!(
            search("sort=_yz_rk+asc", &r, &c, &NORM),
            Outcome::Diff(_)
        ));
        let partial = resp(
            json!({"response": {"numFound": 5, "start": 0, "docs": [{"_yz_rk": "b"}, {"_yz_rk": "c"}]}}),
        );
        let partial_c = resp(
            json!({"response": {"numFound": 5, "start": 0, "docs": [{"_yz_rk": "a"}, {"_yz_rk": "e"}]}}),
        );
        assert_eq!(search("rows=2", &partial, &partial_c, &NORM), Outcome::Weak);
    }

    #[test]
    fn error_text_is_ignored_but_not_the_status() {
        let e = |status, text: &str| Resp {
            status,
            headers: vec![],
            body: text.as_bytes().to_vec(),
        };
        assert_eq!(search("", &e(400, "a"), &e(400, "b"), &NORM), Outcome::Same);
        assert!(matches!(
            search("", &e(400, "a"), &e(500, "a"), &NORM),
            Outcome::Diff(_)
        ));
        let ni = e(400, "not implemented by the twin: group.limit");
        assert_eq!(
            search("", &resp(json!({})), &ni, &NORM),
            Outcome::NotImplemented
        );
    }

    #[test]
    fn facet_order_matters() {
        let r = resp(json!({"response": {"numFound": 0, "start": 0, "docs": []},
            "facet_counts": {"facet_fields": {"f": ["a", 2, "b", 1]}}}));
        let c = resp(json!({"response": {"numFound": 0, "start": 0, "docs": []},
            "facet_counts": {"facet_fields": {"f": ["b", 1, "a", 2]}}}));
        assert!(matches!(search("", &r, &c, &NORM), Outcome::Diff(_)));
    }
}
