//! Random queries from a grammar of the usual query forms, and random valid combinations of sort,
//! rows, start, fl, cursor, facets, pivots and grouping. Queries are trees, so that a failing
//! one can be shrunk clause by clause.

use rand::prelude::*;

use crate::data::{self, DATES, INTS};
use crate::schema::{Field, Index, Kind};

#[derive(Clone, Debug, PartialEq)]
pub struct Query(pub Vec<Clause>);

#[derive(Clone, Debug, PartialEq)]
pub struct Clause {
    pub conj: Conj,
    pub modifier: Modifier,
    pub atom: Atom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Conj {
    And,
    Or,
    Space,
    AndAnd,
    OrOr,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Modifier {
    None,
    Minus,
    Plus,
    Bang,
    Not,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Atom {
    All,
    /// `field:atom`, the atom being a value, a group of values or a range.
    Field(String, Box<Atom>),
    Value(String),
    Group(Query),
    Range(char, String, String, char),
}

impl Query {
    pub fn text(&self) -> String {
        let mut s = String::new();
        for (i, c) in self.0.iter().enumerate() {
            if i > 0 {
                s += match c.conj {
                    Conj::And => " AND ",
                    Conj::Or => " OR ",
                    Conj::Space => " ",
                    Conj::AndAnd => " && ",
                    Conj::OrOr => " || ",
                };
            }
            s += match c.modifier {
                Modifier::None => "",
                Modifier::Minus => "-",
                Modifier::Plus => "+",
                Modifier::Bang => "!",
                Modifier::Not => "NOT ",
            };
            s += &c.atom.text();
        }
        s
    }

    /// Simpler variants: one clause less, one modifier less, one group flattened.
    pub fn shrink(&self) -> Vec<Query> {
        let mut out = Vec::new();
        if self.0.len() > 1 {
            for i in 0..self.0.len() {
                let mut q = self.clone();
                q.0.remove(i);
                out.push(q);
            }
        }
        for (i, c) in self.0.iter().enumerate() {
            let mut with = |clause: Clause| {
                let mut q = self.clone();
                q.0[i] = clause;
                out.push(q);
            };
            if c.modifier != Modifier::None {
                with(Clause {
                    modifier: Modifier::None,
                    ..c.clone()
                });
            }
            for atom in c.atom.shrink() {
                with(Clause { atom, ..c.clone() });
            }
        }
        out
    }
}

impl Atom {
    fn text(&self) -> String {
        match self {
            Atom::All => "*:*".into(),
            Atom::Field(f, a) => format!("{f}:{}", a.text()),
            Atom::Value(v) => v.clone(),
            Atom::Group(q) => format!("({})", q.text()),
            Atom::Range(o, lo, hi, c) => format!("{o}{lo} TO {hi}{c}"),
        }
    }

    fn shrink(&self) -> Vec<Atom> {
        match self {
            Atom::Group(q) => {
                let mut out: Vec<Atom> = q.shrink().into_iter().map(Atom::Group).collect();
                if let [only] = q.0.as_slice() {
                    out.push(only.atom.clone());
                }
                out
            }
            Atom::Field(f, a) => a
                .shrink()
                .into_iter()
                .filter(|a| !matches!(a, Atom::Field(..) | Atom::All))
                .map(|a| Atom::Field(f.clone(), Box::new(a)))
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Escapes a value for a query: a backslash before each special character and space.
pub fn escape(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if "+-&|!(){}[]^\"~*?:\\/ ".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub struct Gen<'a> {
    pub rng: StdRng,
    pub index: Index,
    keys: &'a [String],
}

impl<'a> Gen<'a> {
    pub fn new(seed: u64, index: Index, keys: &'a [String]) -> Gen<'a> {
        Gen {
            rng: StdRng::seed_from_u64(seed),
            index,
            keys,
        }
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        *items.choose(&mut self.rng).unwrap()
    }

    fn chance(&mut self, p: f64) -> bool {
        self.rng.random_bool(p)
    }

    fn field(&mut self) -> Field {
        let fields = self.index.fields();
        match self.rng.random_range(0..40) {
            0 => Field {
                name: "nofield",
                kind: Kind::Str,
                multi: false,
            },
            1..=3 => Field {
                name: "_yz_rk",
                kind: Kind::Str,
                multi: false,
            },
            _ => *fields.choose(&mut self.rng).unwrap(),
        }
    }

    /// A query, or a malformed one now and then.
    pub fn query(&mut self) -> Result<Query, String> {
        if self.chance(0.04) {
            return Err(self.malformed());
        }
        Ok(self.clauses(2, None))
    }

    fn clauses(&mut self, depth: u32, field: Option<Field>) -> Query {
        let n = self.pick(&[1, 1, 2, 2, 2, 3, 3, 4]);
        let clauses = (0..n)
            .map(|_| Clause {
                conj: self.pick(&[
                    Conj::And,
                    Conj::And,
                    Conj::And,
                    Conj::Or,
                    Conj::Or,
                    Conj::Or,
                    Conj::Space,
                    Conj::AndAnd,
                    Conj::OrOr,
                ]),
                modifier: self.pick(&[
                    Modifier::None,
                    Modifier::None,
                    Modifier::None,
                    Modifier::None,
                    Modifier::None,
                    Modifier::None,
                    Modifier::None,
                    Modifier::Minus,
                    Modifier::Minus,
                    Modifier::Not,
                    Modifier::Bang,
                    Modifier::Plus,
                ]),
                atom: match field {
                    Some(f) => self.inner_atom(depth, f),
                    None => self.atom(depth),
                },
            })
            .collect();
        Query(clauses)
    }

    fn atom(&mut self, depth: u32) -> Atom {
        let f = self.field();
        match self.rng.random_range(0..100) {
            0..=4 => Atom::All,
            5..=54 => Atom::Field(f.name.into(), Box::new(self.value(f))),
            55..=67 => Atom::Field(
                f.name.into(),
                Box::new(Atom::Group(self.clauses(depth.min(1), Some(f)))),
            ),
            68..=81 => Atom::Field(f.name.into(), Box::new(self.range(f))),
            82..=86 => {
                // Missing field idioms: (*:* -f:*) and -f:[* TO *] (the caller may add a '-').
                if self.chance(0.5) {
                    Atom::Group(Query(vec![
                        Clause {
                            conj: Conj::Or,
                            modifier: Modifier::None,
                            atom: Atom::All,
                        },
                        Clause {
                            conj: Conj::Space,
                            modifier: Modifier::Minus,
                            atom: Atom::Field(f.name.into(), Box::new(Atom::Value("*".into()))),
                        },
                    ]))
                } else {
                    Atom::Field(
                        f.name.into(),
                        Box::new(Atom::Range('[', "*".into(), "*".into(), ']')),
                    )
                }
            }
            _ if depth > 0 => Atom::Group(self.clauses(depth - 1, None)),
            _ => Atom::Field(f.name.into(), Box::new(self.value(f))),
        }
    }

    fn inner_atom(&mut self, depth: u32, f: Field) -> Atom {
        if depth > 0 && self.chance(0.15) {
            Atom::Group(self.clauses(depth - 1, Some(f)))
        } else {
            self.value(f)
        }
    }

    fn string_value(&mut self, f: Field) -> String {
        if f.name == "_yz_rk" {
            let keys = self.keys;
            return keys.choose(&mut self.rng).cloned().unwrap_or_default();
        }
        let pool = data::pool(f.name);
        match self.rng.random_range(0..20) {
            0 => "zz".into(),
            1 => pool.choose(&mut self.rng).unwrap().to_uppercase(),
            2 => pool.choose(&mut self.rng).unwrap().to_lowercase(),
            _ => pool.choose(&mut self.rng).unwrap().to_string(),
        }
    }

    fn value(&mut self, f: Field) -> Atom {
        Atom::Value(match f.kind {
            Kind::Str => {
                let v = self.string_value(f);
                match self.rng.random_range(0..100) {
                    0..=59 => escape(&v),
                    60..=64 => "*".into(),
                    65..=79 => self.wildcard(&v),
                    80..=89 => format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")),
                    90..=93 => "\"\"".into(),
                    _ => v.replace(' ', "\\ "),
                }
            }
            Kind::Bool => self
                .pick(&["true", "false", "true", "false", "*", "TRUE", "1", "yes"])
                .into(),
            Kind::Int => {
                let n = self.pick(INTS);
                match self.rng.random_range(0..10) {
                    0 => "*".into(),
                    1 => (n + 1).to_string(),
                    2 if n < 0 => n.to_string(),
                    _ => escape(&n.to_string()),
                }
            }
            Kind::Date => {
                let d = self.pick(DATES);
                match self.rng.random_range(0..12) {
                    0 | 1 => "*".into(),
                    2 | 3 => format!("\"{d}\""),
                    4 => d.into(),
                    _ => escape(d),
                }
            }
        })
    }

    fn wildcard(&mut self, v: &str) -> String {
        let chars: Vec<char> = v.chars().collect();
        if chars.is_empty() {
            return "*".into();
        }
        let a = self.rng.random_range(0..chars.len());
        let b = self.rng.random_range(a..=chars.len());
        let part = |s: &[char]| escape(&s.iter().collect::<String>());
        match self.rng.random_range(0..5) {
            0 => format!("{}*", part(&chars[..b.max(1)])),
            1 => format!("*{}", part(&chars[a..])),
            2 => format!("*{}*", part(&chars[a..b])),
            3 => format!(
                "{}?{}",
                part(&chars[..a]),
                part(&chars[(a + 1).min(chars.len())..])
            ),
            _ => format!("{}*{}", part(&chars[..a]), part(&chars[b..])),
        }
    }

    fn range(&mut self, f: Field) -> Atom {
        let open = if self.chance(0.85) { '[' } else { '{' };
        let close = if self.chance(0.85) { ']' } else { '}' };
        let (lo, hi) = match f.kind {
            Kind::Date => (self.date_bound(), self.date_bound()),
            Kind::Int => {
                let mut b = || {
                    if self.chance(0.2) {
                        "*".to_string()
                    } else {
                        self.pick(INTS).to_string()
                    }
                };
                (b(), b())
            }
            Kind::Bool => ("false".into(), "true".into()),
            Kind::Str => {
                let mut b = || {
                    if self.chance(0.2) {
                        "*".to_string()
                    } else {
                        let v = self.string_value(f);
                        if v.contains(' ') || self.chance(0.3) {
                            format!("\"{v}\"")
                        } else {
                            escape(&v)
                        }
                    }
                };
                (b(), b())
            }
        };
        Atom::Range(open, lo, hi, close)
    }

    /// A date bound: '*', a date (escaped or not, with a fraction or not) or date math on NOW
    /// with offsets small enough to stay away from the documents' dates.
    fn date_bound(&mut self) -> String {
        match self.rng.random_range(0..10) {
            0 | 1 => "*".into(),
            2..=4 => {
                let d = self.pick(DATES);
                match self.rng.random_range(0..4) {
                    0 => escape(d),
                    1 => d.replace('-', "\\-"),
                    2 if !d.contains('.') => d.replace('Z', ".00000Z"),
                    _ => d.into(),
                }
            }
            _ => {
                let unit = self.pick(&[
                    "DAY", "DAYS", "MONTH", "MONTHS", "YEAR", "YEARS", "HOURS", "MINUTES",
                ]);
                let n = match unit {
                    "YEAR" | "YEARS" => self.rng.random_range(0..=1),
                    "MONTH" | "MONTHS" => self.rng.random_range(0..=11),
                    "DAY" | "DAYS" => self.rng.random_range(0..=300),
                    _ => self.rng.random_range(0..=1000),
                };
                let sign = self.pick(&["-", "+"]);
                let round = self.pick(&["", "", "/DAY", "/MONTH", "/YEAR"]);
                match self.rng.random_range(0..4) {
                    0 => "NOW".into(),
                    1 => format!("NOW{round}"),
                    _ => format!("NOW{round}{sign}{n}{unit}"),
                }
            }
        }
    }

    fn malformed(&mut self) -> String {
        let f = self.pick(&["repair_stage", "detail_received_dt", "detail_depot_id"]);
        self.pick(&[
            "repair_stage:(sold",
            "repair_stage:sold AND",
            "detail_received_dt:[* to NOW]",
            "detail_received_dt:[2021-01-01 TO *]",
            "detail_received_dt:[NOW-1FORTNIGHT TO *]",
            "received_date_int:[a TO b]",
            "",
            "repair_stage:",
            ":sold",
            "repair_stage:\"sold",
            "*:*)",
            "AND",
            "repair_stage:sold OR OR repair_stage:canceled",
            "repair_stage:sold^2",
            "repair_stage:sold~",
            "repair_stage:/so.d/",
            "detail_rushed:maybe",
            "received_date_int:abc",
            "{!lucene}repair_stage:sold",
            "*",
            "repair_stage:*o*d",
        ])
        .replace("repair_stage", f)
    }

    /// Search parameters after `q` and `wt`, such as `sort=a+asc,b+desc`.
    pub fn params(&mut self) -> Vec<(String, String)> {
        let mut p: Vec<(String, String)> = Vec::new();
        let mut push = |k: &str, v: String| p.push((k.into(), v));
        let grouping = self.chance(0.08);
        if grouping || self.chance(0.75) {
            let unique_last = grouping || self.chance(0.85);
            push("sort", self.sort(unique_last));
        }
        if let Some(rows) = self.maybe(&["0", "1", "3", "10", "50", "100000", "100000"], 0.85) {
            push("rows", rows);
        }
        if let Some(start) = self.maybe(&["0", "1", "5", "20", "1000"], 0.4) {
            push("start", start);
        }
        if let Some(fl) = self.fl() {
            push("fl", fl);
        }
        if grouping {
            let f = self.single_string_field();
            push("group", "true".into());
            push("group.field", f.into());
            push(
                "group.main",
                if self.chance(0.7) { "true" } else { "false" }.into(),
            );
        }
        if self.chance(0.2) {
            p.extend(self.facets());
        }
        if self.chance(0.04) {
            let stray = self.pick(&["_=1765790000000", "repair_stage", ""]);
            p.push((stray.into(), String::new()));
        }
        p
    }

    /// Parameters of a cursor walk: a sort with `_yz_id`, rows, fl.
    pub fn cursor_params(&mut self) -> Vec<(String, String)> {
        let sort = match self.rng.random_range(0..4) {
            0 => "_yz_id asc".to_string(),
            1 => format!("_yz_id asc,{}", self.sort(false)),
            2 => format!("{},_yz_id asc", self.sort(false)),
            _ => format!("{},_yz_id desc", self.sort(false)),
        };
        let mut p = vec![
            (
                "rows".to_string(),
                self.pick(&["1", "7", "50", "200"]).to_string(),
            ),
            ("sort".to_string(), sort),
        ];
        if let Some(fl) = self.fl() {
            p.push(("fl".into(), fl));
        }
        if self.chance(0.05) {
            p.push(("start".into(), "0".into()));
        }
        p
    }

    fn maybe(&mut self, values: &[&str], p: f64) -> Option<String> {
        self.chance(p).then(|| self.pick(values).to_string())
    }

    fn sortable(&mut self) -> &'static str {
        let fields: Vec<&Field> = self.index.fields().iter().filter(|f| !f.multi).collect();
        if self.chance(0.02) {
            return self.pick(&["nofield", "detail_frame_paints", "events_dts"]);
        }
        fields.choose(&mut self.rng).unwrap().name
    }

    /// Distinct fields: Solr 4.10 loses documents in a cursor walk sorted on
    /// the same date field twice in opposite directions when some documents lack it.
    fn sort(&mut self, unique_last: bool) -> String {
        let n = self.rng.random_range(1..=3);
        let mut fields: Vec<&str> = (0..n).map(|_| self.sortable()).collect();
        fields.sort_unstable();
        fields.dedup();
        fields.shuffle(&mut self.rng);
        let mut keys: Vec<String> = fields
            .into_iter()
            .map(|f| format!("{f} {}", self.pick(&["asc", "desc"])))
            .collect();
        if unique_last {
            keys.push(
                self.pick(&["_yz_rk asc", "_yz_rk desc", "_yz_id asc"])
                    .into(),
            );
        }
        keys.truncate(4);
        keys.join(",")
    }

    fn fl(&mut self) -> Option<String> {
        match self.rng.random_range(0..20) {
            0..=5 => None,
            6..=11 => Some("_yz_rk".into()),
            12 | 13 => Some("*".into()),
            14 => Some("_yz_rk,nofield".into()),
            _ => {
                let n = self.rng.random_range(1..=3);
                let mut names: Vec<&str> = self
                    .index
                    .fields()
                    .sample(&mut self.rng, n)
                    .map(|f| f.name)
                    .collect();
                if self.chance(0.6) {
                    names.push("_yz_rk");
                }
                if self.chance(0.1) {
                    names.push("_yz_id");
                }
                Some(names.join(","))
            }
        }
    }

    fn single_string_field(&mut self) -> &'static str {
        let fields: Vec<&Field> = self
            .index
            .fields()
            .iter()
            .filter(|f| !f.multi && f.kind == Kind::Str)
            .collect();
        fields.choose(&mut self.rng).unwrap().name
    }

    fn facets(&mut self) -> Vec<(String, String)> {
        let mut p = vec![("facet".to_string(), "true".to_string())];
        let n = self.rng.random_range(0..=3);
        for f in self.index.fields().sample(&mut self.rng, n) {
            p.push(("facet.field".into(), f.name.into()));
        }
        let options = [
            ("facet.mincount", &["0", "1", "2"][..]),
            ("facet.limit", &["-1", "2", "5"][..]),
            ("facet.sort", &["count", "index", "_yz_rk desc"][..]),
        ];
        for (k, values) in options {
            if let Some(v) = self.maybe(values, 0.6) {
                p.push((k.into(), v));
            }
        }
        if self.chance(0.25) {
            let n = self.rng.random_range(2..=3);
            let names: Vec<&str> = self
                .index
                .fields()
                .iter()
                .filter(|f| !f.multi)
                .collect::<Vec<_>>()
                .sample(&mut self.rng, n)
                .map(|f| f.name)
                .collect();
            p.push(("facet.pivot".into(), names.join(",")));
        }
        if let Some(v) = self.maybe(&["-1", "0", "1"], 0.6) {
            p.push(("facet.pivot.mincount".into(), v));
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_and_shrinks() {
        let q = Query(vec![
            Clause {
                conj: Conj::Or,
                modifier: Modifier::None,
                atom: Atom::Field("a".into(), Box::new(Atom::Value("x".into()))),
            },
            Clause {
                conj: Conj::And,
                modifier: Modifier::Bang,
                atom: Atom::Group(Query(vec![Clause {
                    conj: Conj::Or,
                    modifier: Modifier::None,
                    atom: Atom::Field(
                        "b".into(),
                        Box::new(Atom::Range('[', "*".into(), "NOW".into(), ']')),
                    ),
                }])),
            },
        ]);
        assert_eq!(q.text(), "a:x AND !(b:[* TO NOW])");
        let shrunk: Vec<String> = q.shrink().iter().map(Query::text).collect();
        assert!(shrunk.contains(&"a:x".to_string()));
        assert!(shrunk.contains(&"a:x AND (b:[* TO NOW])".to_string()));
        assert!(shrunk.contains(&"a:x AND !b:[* TO NOW]".to_string()));
    }

    #[test]
    fn escapes_special_characters() {
        assert_eq!(escape("a-b c/d"), r"a\-b\ c\/d");
        assert_eq!(escape("2026-01-02T00:00:00Z"), r"2026\-01\-02T00\:00\:00Z");
    }

    #[test]
    fn same_seed_same_queries() {
        let keys = vec!["l0001".to_string()];
        let mut a = Gen::new(7, Index::RepairLines, &keys);
        let mut b = Gen::new(7, Index::RepairLines, &keys);
        for _ in 0..50 {
            assert_eq!(a.query(), b.query());
            assert_eq!(a.params(), b.params());
        }
    }
}
