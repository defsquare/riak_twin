//! The documents of [`crate::data`] as Erlang terms: a map is a list of `{key, value}` pairs,
//! keys are atoms or binaries.
//!
//! Each flat field name is cut at random underscores into nested keys. Under the rule "nested
//! keys are joined with `_`" every cut gives the same field, so the searches made for the flat
//! documents still apply.

use std::collections::BTreeMap;
use std::fmt;

use rand::prelude::*;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;

use crate::data::{self, Doc};
use crate::schema::Index;

pub const CONTENT_TYPE: &str = "application/x-erlang-binary";

#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    Atom(String),
    Bin(String),
    Int(i32),
    Float(f64),
    Tuple(Vec<Term>),
    List(Vec<Term>),
}

fn atom(name: &str) -> Term {
    Term::Atom(name.into())
}

impl Term {
    /// What `term_to_binary/1` gives.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![131];
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Term::Atom(a) => {
                out.push(100);
                out.extend((a.len() as u16).to_be_bytes());
                out.extend(a.as_bytes());
            }
            Term::Bin(b) => {
                out.push(109);
                out.extend((b.len() as u32).to_be_bytes());
                out.extend(b.as_bytes());
            }
            Term::Int(n) => match u8::try_from(*n) {
                Ok(byte) => out.extend([97, byte]),
                Err(_) => {
                    out.push(98);
                    out.extend(n.to_be_bytes());
                }
            },
            Term::Float(f) => {
                out.push(70);
                out.extend(f.to_be_bytes());
            }
            Term::Tuple(elements) => {
                out.extend([104, elements.len() as u8]);
                elements.iter().for_each(|e| e.write(out));
            }
            Term::List(elements) if elements.is_empty() => out.push(106),
            Term::List(elements) => {
                let bytes: Option<Vec<u8>> = elements
                    .iter()
                    .map(|e| match e {
                        Term::Int(n) => u8::try_from(*n).ok(),
                        _ => None,
                    })
                    .collect();
                if let Some(bytes) = bytes {
                    out.push(107);
                    out.extend((bytes.len() as u16).to_be_bytes());
                    out.extend(bytes);
                } else {
                    out.push(108);
                    out.extend((elements.len() as u32).to_be_bytes());
                    elements.iter().for_each(|e| e.write(out));
                    out.push(106);
                }
            }
        }
    }
}

/// In Erlang syntax, to paste in a shell.
impl fmt::Display for Term {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let sequence = |f: &mut fmt::Formatter, elements: &[Term]| {
            for (i, e) in elements.iter().enumerate() {
                write!(f, "{}{e}", if i == 0 { "" } else { "," })?;
            }
            Ok(())
        };
        match self {
            Term::Atom(a) => write!(f, "'{}'", a.replace('\\', "\\\\").replace('\'', "\\'")),
            Term::Bin(b) => write!(
                f,
                "<<\"{}\"/utf8>>",
                b.replace('\\', "\\\\").replace('"', "\\\"")
            ),
            Term::Int(n) => write!(f, "{n}"),
            Term::Float(x) => write!(f, "{x:?}"),
            Term::Tuple(elements) => {
                f.write_str("{")?;
                sequence(f, elements)?;
                f.write_str("}")
            }
            Term::List(elements) => {
                f.write_str("[")?;
                sequence(f, elements)?;
                f.write_str("]")
            }
        }
    }
}

enum Node {
    Leaf(Term),
    Map(Vec<(String, Node)>),
}

fn insert(map: &mut Vec<(String, Node)>, path: &[&str], leaf: Term) {
    let [key, rest @ ..] = path else { return };
    if rest.is_empty() {
        map.push(((*key).into(), Node::Leaf(leaf)));
        return;
    }
    let existing = map.iter_mut().find_map(|(k, node)| match node {
        Node::Map(inner) if k == key => Some(inner),
        _ => None,
    });
    match existing {
        Some(inner) => insert(inner, rest, leaf),
        None => {
            let mut inner = Vec::new();
            insert(&mut inner, rest, leaf);
            map.push(((*key).into(), Node::Map(inner)));
        }
    }
}

fn pair(key: &str, value: Term, rng: &mut StdRng) -> Term {
    let key = if rng.random_bool(0.5) {
        atom(key)
    } else {
        Term::Bin(key.into())
    };
    Term::Tuple(vec![key, value])
}

fn build(map: Vec<(String, Node)>, rng: &mut StdRng) -> Term {
    let pairs = map.into_iter().map(|(key, node)| {
        let value = match node {
            Node::Leaf(term) => term,
            Node::Map(inner) => build(inner, rng),
        };
        pair(&key, value, rng)
    });
    Term::List(pairs.collect())
}

/// Cuts a name at random underscores: `detail_depot_id` gives `[detail, depot, id]`,
/// `[detail, depot_id]`, `[detail_depot, id]` or `[detail_depot_id]`.
fn cut<'a>(name: &'a str, rng: &mut StdRng) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, _) in name.match_indices('_') {
        if i > start && i + 1 < name.len() && rng.random_bool(0.6) {
            parts.push(&name[start..i]);
            start = i + 1;
        }
    }
    parts.push(&name[start..]);
    parts
}

fn scalar(value: &Value, rng: &mut StdRng) -> Option<Term> {
    Some(match value {
        Value::Bool(b) => atom(&b.to_string()),
        Value::Number(n) => match n.as_i64().and_then(|n| i32::try_from(n).ok()) {
            Some(n) => Term::Int(n),
            None => Term::Float(n.as_f64()?),
        },
        Value::String(s) if s.is_ascii() && !s.is_empty() && rng.random_bool(0.2) => atom(s),
        Value::String(s) => Term::Bin(s.clone()),
        _ => return None,
    })
}

pub fn term(index: Index, doc: &Value, rng: &mut StdRng) -> Term {
    let mut root = Vec::new();
    let flat = doc.as_object().into_iter().flatten();
    for (name, value) in flat {
        let path = cut(name, rng);
        let Value::Array(values) = value else {
            if let Some(leaf) = scalar(value, rng) {
                insert(&mut root, &path, leaf);
            }
            continue;
        };
        let values: Vec<Term> = values.iter().filter_map(|v| scalar(v, rng)).collect();
        match path.as_slice() {
            // A list of maps with the same key, as in a history of events.
            [parents @ .., last] if !parents.is_empty() && rng.random_bool(0.4) => {
                let maps = values
                    .into_iter()
                    .map(|v| Term::List(vec![pair(last, v, rng)]))
                    .collect();
                insert(&mut root, parents, Term::List(maps));
            }
            _ => insert(&mut root, &path, Term::List(values)),
        }
    }
    // Some absent fields are there as `nil`, or as an empty map.
    for field in index.fields() {
        if doc.get(field.name).is_none() {
            let leaf = match rng.random_range(0..4) {
                0 | 1 => atom("nil"),
                2 => Term::List(Vec::new()),
                _ => continue,
            };
            insert(&mut root, &cut(field.name, rng), leaf);
        }
    }
    // Rarer values, under a name every schema ignores.
    if rng.random_bool(0.3) {
        let odd = [
            Term::Float(1.5),
            Term::Float(1e22),
            Term::Float(-2.5e-10),
            Term::List(vec![Term::Int(100), Term::Int(200)]),
            Term::List(vec![Term::Int(-1), Term::List(vec![atom("x")]), atom("y")]),
            Term::Tuple(vec![atom("a"), atom("b"), atom("c")]),
            Term::Tuple(vec![Term::Int(7), atom("seven")]),
            Term::List(vec![Term::Tuple(vec![Term::Int(7), atom("seven")])]),
            Term::List(vec![Term::Tuple(vec![Term::Float(0.5), atom("x")])]),
            Term::List(Vec::new()),
        ];
        insert(&mut root, &["odd"], odd.choose(rng).unwrap().clone());
    }
    build(root, rng)
}

/// The generated documents of an index as terms, with the same keys.
pub fn documents(index: Index, count: usize, seed: u64) -> Vec<(String, Term)> {
    let mut rng = StdRng::seed_from_u64(seed ^ 0x7e57);
    data::documents(index, count, seed)
        .into_iter()
        .map(|Doc { key, mut body, .. }| {
            // `detail: {depot_id: ..}` would be a second `detail_depot_id` here, and keep one
            // document in five out of the index.
            if let Some(doc) = body.as_object_mut() {
                doc.remove("detail");
            }
            let term = term(index, &body, &mut rng);
            (key, term)
        })
        .collect()
}

/// The members of a `/search/extract` answer, sorted: the order of the fields of a document
/// depends on how an extractor is written. A name given twice is kept twice.
pub fn extracted(body: &[u8]) -> Option<Vec<(String, String)>> {
    struct Members;
    impl<'de> Visitor<'de> for Members {
        type Value = Vec<(String, String)>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut members = Vec::new();
            while let Some((name, value)) = map.next_entry::<String, Value>()? {
                let text = match value {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                members.push((name, text));
            }
            Ok(members)
        }
    }
    let mut members = serde_json::Deserializer::from_slice(body)
        .deserialize_map(Members)
        .ok()?;
    members.sort();
    Some(members)
}

/// Pairs on one side only, as `-name = value` (reference) and `+name = value` (candidate).
pub fn difference(reference: &[(String, String)], candidate: &[(String, String)]) -> Vec<String> {
    let mut counts: BTreeMap<&(String, String), i64> = BTreeMap::new();
    for pair in reference {
        *counts.entry(pair).or_default() -= 1;
    }
    for pair in candidate {
        *counts.entry(pair).or_default() += 1;
    }
    counts
        .into_iter()
        .filter(|(_, n)| *n != 0)
        .map(|((name, value), n)| {
            let sign = if n < 0 { '-' } else { '+' };
            format!("{sign}{name} = {value:?}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_term_to_binary() {
        let term = Term::List(vec![
            Term::Tuple(vec![atom("a"), Term::Int(1)]),
            Term::Tuple(vec![Term::Bin("b".into()), Term::Int(-1)]),
            Term::List(vec![Term::Int(1), Term::Int(2)]),
        ]);
        let expected = [
            &[131, 108, 0, 0, 0, 3][..],
            &[104, 2, 100, 0, 1, b'a', 97, 1],
            &[104, 2, 109, 0, 0, 0, 1, b'b', 98, 255, 255, 255, 255],
            &[107, 0, 2, 1, 2],
            &[106],
        ]
        .concat();
        assert_eq!(term.encode(), expected);
        assert_eq!(term.to_string(), "[{'a',1},{<<\"b\"/utf8>>,-1},[1,2]]");
    }

    #[test]
    fn cuts_rejoin_to_the_name() {
        let mut rng = StdRng::seed_from_u64(1);
        for _ in 0..100 {
            assert_eq!(
                cut("detail_depot_id", &mut rng).join("_"),
                "detail_depot_id"
            );
        }
    }

    #[test]
    fn repeated_members_are_kept() {
        let a = extracted(br#"{"b":true,"a":"y","a":"x"}"#).unwrap();
        let b = extracted(br#"{"a":"x","b":"true"}"#).unwrap();
        assert_eq!(a.len(), 3);
        assert_eq!(difference(&a, &b), [r#"-a = "y""#]);
        assert!(extracted(b"no extractor").is_none());
    }
}
