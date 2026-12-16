//! Documents as Solr writes them: `fl`, JSON values, dates.

use crate::sort::Term;
use crate::{Params, not_implemented};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use twin_model::{Doc, FieldType, Schema};
use twin_query::SearchError;

/// The fields to return. The twin gives every match a score of 1.0.
pub struct FieldList {
    selection: Selection,
    pub score: bool,
    /// For each field name met while rendering every field or globs: `None`
    /// to leave it out, else whether it is multi-valued.
    seen: RefCell<HashMap<String, Option<bool>>>,
}

enum Selection {
    /// No `fl`, an empty `fl`, or `*`.
    All,
    Globs {
        names: Vec<String>,
        globs: Vec<String>,
    },
    /// Plain names only, resolved once: the stored ones, and whether each is
    /// multi-valued.
    Exact(Vec<(String, bool)>),
}

impl FieldList {
    /// All `fl` values together. Items are separated by commas or whitespace;
    /// anything but plain names, `*` globs and `score` (aliases, functions,
    /// `[transformers]`, doubled commas) is refused.
    pub fn new(params: &Params, schema: &Schema) -> Result<FieldList, SearchError> {
        let mut names = Vec::new();
        let mut globs = Vec::new();
        let mut all = false;
        let mut score = false;
        for fl in params.all("fl") {
            let chars: Vec<char> = fl.chars().collect();
            let mut pos = 0;
            loop {
                while pos < chars.len() && chars[pos].is_whitespace() {
                    pos += 1;
                }
                if chars.get(pos) == Some(&',') {
                    pos += 1;
                }
                while pos < chars.len() && chars[pos].is_whitespace() {
                    pos += 1;
                }
                if pos >= chars.len() {
                    break;
                }
                let start = pos;
                let ident_start =
                    chars[pos].is_alphabetic() || matches!(chars[pos], '_' | '*' | '?');
                while ident_start
                    && pos < chars.len()
                    && (chars[pos].is_alphanumeric()
                        || matches!(chars[pos], '_' | '.' | '-' | '*' | '?'))
                {
                    pos += 1;
                }
                if pos == start
                    || !chars
                        .get(pos)
                        .is_none_or(|c| *c == ',' || c.is_whitespace())
                {
                    let item: String = chars[start..]
                        .iter()
                        .take_while(|c| !c.is_whitespace())
                        .collect();
                    return Err(not_implemented(format!("fl item {item}")));
                }
                let item: String = chars[start..pos].iter().collect();
                match item.as_str() {
                    "*" => all = true,
                    "score" => score = true,
                    _ if item.contains(['*', '?']) => globs.push(item),
                    _ => names.push(item),
                }
            }
        }
        let selection = if all || (names.is_empty() && globs.is_empty() && !score) {
            Selection::All
        } else if globs.is_empty() {
            let mut exact: Vec<(String, bool)> = Vec::new();
            for name in names {
                if let Some(multi) = stored(schema, &name)
                    && !exact.iter().any(|(n, _)| *n == name)
                {
                    exact.push((name, multi));
                }
            }
            Selection::Exact(exact)
        } else {
            Selection::Globs { names, globs }
        };
        Ok(FieldList {
            selection,
            score,
            seen: RefCell::default(),
        })
    }

    /// The stored fields of `doc` that `fl` asks for. Multi-valued fields are
    /// always arrays, single-valued ones scalars.
    pub fn render(&self, doc: &Doc, schema: &Schema) -> Value {
        let mut out = Map::new();
        let mut add = |name: &str, values: &[twin_model::Value], multi: bool| {
            let value = if multi {
                Value::Array(values.iter().map(|v| term_json(v.into())).collect())
            } else {
                term_json((&values[0]).into())
            };
            out.insert(name.to_string(), value);
        };
        match &self.selection {
            Selection::Exact(fields) => {
                for (name, multi) in fields {
                    let values = doc.values(name);
                    if !values.is_empty() {
                        add(name, values, *multi);
                    }
                }
            }
            Selection::All | Selection::Globs { .. } => {
                let mut seen = self.seen.borrow_mut();
                for (name, values) in doc.fields() {
                    let decision = match seen.get(name) {
                        Some(decision) => *decision,
                        None => {
                            let decision = stored(schema, name).filter(|_| self.wants(name));
                            seen.insert(name.to_string(), decision);
                            decision
                        }
                    };
                    if let Some(multi) = decision {
                        add(name, values, multi);
                    }
                }
            }
        }
        if self.score {
            out.insert("score".into(), Value::from(1.0));
        }
        Value::Object(out)
    }

    fn wants(&self, name: &str) -> bool {
        match &self.selection {
            Selection::All => true,
            Selection::Globs { names, globs } => {
                names.iter().any(|n| n == name) || globs.iter().any(|g| glob(g, name))
            }
            Selection::Exact(fields) => fields.iter().any(|(n, _)| n == name),
        }
    }
}

/// For a field Solr returns, whether it is multi-valued.
fn stored(schema: &Schema, name: &str) -> Option<bool> {
    let def = schema.field(name)?;
    (def.stored && def.ty != FieldType::Ignored).then_some(def.multi_valued)
}

/// `*` for any run of characters, `?` for one.
fn glob(pattern: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match p.split_first() {
            None => n.is_empty(),
            Some(('*', rest)) => (0..=n.len()).any(|i| go(rest, &n[i..])),
            Some(('?', rest)) => !n.is_empty() && go(rest, &n[1..]),
            Some((c, rest)) => n.first() == Some(c) && go(rest, &n[1..]),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    go(&p, &n)
}

/// A value in a document or a pivot: typed JSON, dates as text.
pub fn term_json(term: Term) -> Value {
    match term {
        Term::Str(s) => Value::from(s),
        Term::Int(n) => Value::from(n),
        Term::Date(ms) => Value::from(date(ms)),
        Term::Bool(b) => Value::from(b),
    }
}

/// Solr's date format: UTC, milliseconds only when not zero, without trailing
/// zeros (`2026-01-03T10:00:00.1Z`).
pub fn date(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let milli = ms.rem_euclid(1000);
    let (days, sod) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let mut out = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        sod / 3600,
        sod % 3600 / 60,
        sod % 60
    );
    if milli != 0 {
        out.push('.');
        out.push_str(format!("{milli:03}").trim_end_matches('0'));
    }
    out.push('Z');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_as_solr_writes_them() {
        assert_eq!(date(1_767_261_600_000), "2026-01-01T10:00:00Z");
        assert_eq!(date(1_767_348_000_123), "2026-01-02T10:00:00.123Z");
        assert_eq!(date(1_767_434_400_100), "2026-01-03T10:00:00.1Z");
        assert_eq!(date(1_748_736_000_500), "2025-06-01T00:00:00.5Z");
        assert_eq!(date(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(date(32_472_144_000_000), "2999-01-01T00:00:00Z");
    }

    #[test]
    fn globs() {
        assert!(glob("_yz_*", "_yz_rk"));
        assert!(glob("*_int", "n_int"));
        assert!(!glob("*_int", "int_list"));
        assert!(glob("k?", "k1"));
    }
}
