//! `sort`: parsing as Solr 4.10 does, the order of documents, and cursor marks.

use crate::{bad_request, not_implemented, server_error};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::cmp::Ordering;
use twin_model::{Doc, FieldType, Schema, Value};
use twin_query::SearchError;

/// A value as Lucene orders its terms: byte order for strings, numeric order
/// for numbers and dates, `false` before `true`. Within one field all values
/// have the same variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Term<'a> {
    Bool(bool),
    Int(i32),
    Date(i64),
    Str(&'a str),
}

impl<'a> From<&'a Value> for Term<'a> {
    fn from(value: &'a Value) -> Self {
        match value {
            Value::Str(s) => Term::Str(s),
            Value::Int(i) => Term::Int(*i),
            Value::Date(d) => Term::Date(*d),
            Value::Bool(b) => Term::Bool(*b),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    /// The twin gives every match the same score, so this key never decides.
    Score,
    Field {
        name: String,
        ty: FieldType,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub key: Key,
    pub desc: bool,
}

/// Parses a non-empty `sort`. Solr reads each clause as the text up to the next
/// whitespace, then a direction followed by a comma or the end. So `a,b desc`
/// is one field named `a,b`, and a stray comma becomes part of a field name;
/// such names usually fall on the `*` catch-all, which cannot be sorted on.
pub fn parse(spec: &str, schema: &Schema) -> Result<Vec<Clause>, SearchError> {
    let chars: Vec<char> = spec.chars().collect();
    let mut pos = 0;
    let mut clauses = Vec::new();
    while pos < chars.len() {
        while pos < chars.len() && chars[pos].is_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < chars.len() && !chars[pos].is_whitespace() {
            pos += 1;
        }
        let name: String = chars[start..pos].iter().collect();
        let desc = match direction(&chars, &mut pos) {
            Some(desc) if !name.is_empty() => desc,
            _ => {
                return Err(bad_request(format!(
                    "Can't determine a Sort Order (asc or desc) in sort spec '{spec}', pos={pos}"
                )));
            }
        };
        clauses.push(Clause {
            key: key(name, schema)?,
            desc,
        });
    }
    Ok(clauses)
}

/// Reads `asc`, `desc`, `top` or `bottom` (any case) and the comma after it.
/// Leaves `pos` unchanged when that fails.
fn direction(chars: &[char], pos: &mut usize) -> Option<bool> {
    let mut p = *pos;
    while p < chars.len() && chars[p].is_whitespace() {
        p += 1;
    }
    let start = p;
    if p < chars.len() && (chars[p].is_alphabetic() || chars[p] == '_' || chars[p] == '$') {
        p += 1;
        while p < chars.len() && (chars[p].is_alphanumeric() || matches!(chars[p], '_' | '$' | '.'))
        {
            p += 1;
        }
    }
    let word: String = chars[start..p].iter().collect::<String>().to_lowercase();
    let desc = match word.as_str() {
        "desc" | "top" => true,
        "asc" | "bottom" => false,
        _ => return None,
    };
    while p < chars.len() && chars[p].is_whitespace() {
        p += 1;
    }
    match chars.get(p) {
        None => {}
        Some(',') => p += 1,
        Some(_) => return None,
    }
    *pos = p;
    Some(desc)
}

fn key(name: String, schema: &Schema) -> Result<Key, SearchError> {
    if name == "score" {
        return Ok(Key::Score);
    }
    if name.contains('(') {
        return Err(not_implemented(format!("sort by function {name}")));
    }
    let Some(def) = schema.field(&name) else {
        return Err(bad_request(format!(
            "sort param field can't be found: {name}"
        )));
    };
    if def.ty == FieldType::Ignored || !def.indexed {
        return Err(bad_request(format!(
            "can not sort on a field which is neither indexed nor has doc values: {name}"
        )));
    }
    if def.multi_valued {
        return Err(bad_request(format!(
            "can not sort on multivalued field: {name}"
        )));
    }
    Ok(Key::Field { name, ty: def.ty })
}

/// The sort values of every matching document, computed once: row `i` holds
/// the values of document `i` for each clause. `None` is a missing value, and
/// also the score, which never decides.
pub struct Keys<'a> {
    clauses: &'a [Clause],
    values: Vec<Option<&'a Value>>,
}

impl<'a> Keys<'a> {
    pub fn new(clauses: &'a [Clause], docs: &[&'a Doc]) -> Self {
        let mut values = Vec::with_capacity(docs.len() * clauses.len());
        for doc in docs {
            for clause in clauses {
                values.push(match &clause.key {
                    Key::Score => None,
                    Key::Field { name, .. } => doc.values(name).first(),
                });
            }
        }
        Keys { clauses, values }
    }

    fn row(&self, i: usize) -> &[Option<&'a Value>] {
        let k = self.clauses.len();
        &self.values[i * k..(i + 1) * k]
    }

    /// Document order; equal keys keep the order of the index, which stands in
    /// for Solr's internal document order.
    pub fn cmp(&self, a: usize, b: usize) -> Ordering {
        compare(self.clauses, self.row(a), self.row(b)).then(a.cmp(&b))
    }

    /// Whether document `i` comes strictly after the position of a cursor mark.
    pub fn after(&self, i: usize, mark: &[Option<&Value>]) -> bool {
        compare(self.clauses, self.row(i), mark) == Ordering::Greater
    }

    /// The positions `start..end` of the sorted `candidates`, sorting only what
    /// is needed: with `rows` much smaller than the match count, a selection
    /// followed by a sort of the first `end` documents.
    pub fn page(&self, mut candidates: Vec<usize>, start: usize, end: usize) -> Vec<usize> {
        let end = end.min(candidates.len());
        if start >= end {
            return Vec::new();
        }
        if end < candidates.len() {
            candidates.select_nth_unstable_by(end, |&a, &b| self.cmp(a, b));
            candidates.truncate(end);
        }
        candidates.sort_unstable_by(|&a, &b| self.cmp(a, b));
        candidates.drain(..start);
        candidates
    }

    /// The cursor mark that resumes after document `i`.
    pub fn mark(&self, i: usize) -> String {
        let mut bytes = vec![MARK_VERSION];
        for (clause, value) in self.clauses.iter().zip(self.row(i)) {
            match (&clause.key, value) {
                (Key::Score, _) => bytes.push(TAG_SCORE),
                (_, None) => bytes.push(TAG_MISSING),
                (_, Some(Value::Str(s))) => {
                    bytes.push(TAG_STR);
                    bytes.extend_from_slice(&(s.len() as u32).to_be_bytes());
                    bytes.extend_from_slice(s.as_bytes());
                }
                (_, Some(Value::Int(n))) => {
                    bytes.push(TAG_INT);
                    bytes.extend_from_slice(&n.to_be_bytes());
                }
                (_, Some(Value::Date(ms))) => {
                    bytes.push(TAG_DATE);
                    bytes.extend_from_slice(&ms.to_be_bytes());
                }
                (_, Some(Value::Bool(b))) => bytes.push(if *b { TAG_TRUE } else { TAG_FALSE }),
            }
        }
        URL_SAFE_NO_PAD.encode(bytes)
    }
}

fn compare(clauses: &[Clause], a: &[Option<&Value>], b: &[Option<&Value>]) -> Ordering {
    for ((clause, x), y) in clauses.iter().zip(a).zip(b) {
        // As with sortMissingLast="true": missing values come last in both
        // directions.
        let order = match (x, y) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(x), Some(y)) => {
                let order = Term::from(*x).cmp(&Term::from(*y));
                if clause.desc { order.reverse() } else { order }
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    Ordering::Equal
}

// A mark is URL-safe base64, without padding, of a version byte then one tagged
// value per sort clause. Only the values are kept, as in Solr: the same mark
// works with the directions reversed.
const MARK_VERSION: u8 = 1;
const TAG_MISSING: u8 = 0;
const TAG_STR: u8 = 1;
const TAG_INT: u8 = 2;
const TAG_DATE: u8 = 3;
const TAG_FALSE: u8 = 4;
const TAG_TRUE: u8 = 5;
const TAG_SCORE: u8 = 6;

/// Decodes a mark other than `*` into one value per clause, with Solr's errors.
pub fn parse_mark(mark: &str, clauses: &[Clause]) -> Result<Vec<Option<Value>>, SearchError> {
    let values = decode(mark).ok_or_else(|| {
        bad_request(format!(
            "Unable to parse 'cursorMark' after totem: value must either be '*' or the 'nextCursorMark' returned by a previous search: {mark}"
        ))
    })?;
    if values.len() != clauses.len() {
        return Err(bad_request(format!(
            "cursorMark does not work with current sort (wrong size): {mark}"
        )));
    }
    let mut out = Vec::with_capacity(values.len());
    for (clause, value) in clauses.iter().zip(values) {
        let expected = match &clause.key {
            Key::Score => Kind::Score,
            Key::Field { ty, .. } => Kind::of_type(*ty),
        };
        match value {
            Decoded::Missing if expected != Kind::Score => out.push(None),
            Decoded::Score if expected == Kind::Score => out.push(None),
            Decoded::Value(v) if Kind::of_value(&v) == expected => out.push(Some(v)),
            other => {
                let found = match other {
                    Decoded::Value(v) => Kind::of_value(&v),
                    Decoded::Score => Kind::Score,
                    Decoded::Missing => Kind::Str,
                };
                return Err(server_error(format!(
                    "{} cannot be cast to {}",
                    found.java(),
                    expected.java()
                )));
            }
        }
    }
    Ok(out)
}

enum Decoded {
    Missing,
    Score,
    Value(Value),
}

fn decode(mark: &str) -> Option<Vec<Decoded>> {
    let bytes = URL_SAFE_NO_PAD.decode(mark).ok()?;
    let (&version, mut rest) = bytes.split_first()?;
    if version != MARK_VERSION {
        return None;
    }
    let mut values = Vec::new();
    while let Some((&tag, tail)) = rest.split_first() {
        rest = tail;
        values.push(match tag {
            TAG_MISSING => Decoded::Missing,
            TAG_SCORE => Decoded::Score,
            TAG_FALSE => Decoded::Value(Value::Bool(false)),
            TAG_TRUE => Decoded::Value(Value::Bool(true)),
            TAG_INT => Decoded::Value(Value::Int(i32::from_be_bytes(take(&mut rest)?))),
            TAG_DATE => Decoded::Value(Value::Date(i64::from_be_bytes(take(&mut rest)?))),
            TAG_STR => {
                let len = u32::from_be_bytes(take(&mut rest)?) as usize;
                if rest.len() < len {
                    return None;
                }
                let (s, tail) = rest.split_at(len);
                rest = tail;
                Decoded::Value(Value::Str(std::str::from_utf8(s).ok()?.into()))
            }
            _ => return None,
        });
    }
    Some(values)
}

fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (head, tail) = rest.split_first_chunk::<N>()?;
    *rest = tail;
    Some(*head)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Str,
    Int,
    Date,
    Bool,
    Score,
}

impl Kind {
    fn of_type(ty: FieldType) -> Kind {
        match ty {
            FieldType::Int => Kind::Int,
            FieldType::Date => Kind::Date,
            FieldType::Bool => Kind::Bool,
            FieldType::Str | FieldType::Ignored => Kind::Str,
        }
    }

    fn of_value(value: &Value) -> Kind {
        match value {
            Value::Str(_) => Kind::Str,
            Value::Int(_) => Kind::Int,
            Value::Date(_) => Kind::Date,
            Value::Bool(_) => Kind::Bool,
        }
    }

    /// What Solr names in its `ClassCastException` (500) for a mark of another sort.
    fn java(self) -> &'static str {
        match self {
            Kind::Str | Kind::Bool => "java.lang.String",
            Kind::Int => "java.lang.Integer",
            Kind::Date => "java.lang.Long",
            Kind::Score => "java.lang.Float",
        }
    }
}
