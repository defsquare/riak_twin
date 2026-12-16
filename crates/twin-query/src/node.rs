//! The compiled query and its evaluation on a document.

use crate::wildcard::Wildcard;
use std::collections::{HashMap, HashSet};
use std::ops::Bound;
use twin_model::{Doc, Value};

/// Same-field equalities in one group are turned into a set past this count.
const SET_THRESHOLD: usize = 2;

#[derive(Debug)]
pub enum Node {
    All,
    Nothing,
    Field {
        name: Box<str>,
        pred: Pred,
    },
    /// Lucene's `BooleanQuery`. Built by the parser with every clause; after
    /// [`Node::simplify`], `should` is empty when `must` is not.
    Bool {
        must: Vec<Node>,
        should: Vec<Node>,
        must_not: Vec<Node>,
    },
}

/// A test on the values of one field; true if any value passes.
#[derive(Debug)]
pub enum Pred {
    Exists,
    StrEq(Box<str>),
    StrSet(HashSet<Box<str>>),
    StrPrefix(Box<str>),
    StrRange(Bound<Box<str>>, Bound<Box<str>>),
    StrWildcard(Wildcard),
    /// Inclusive bounds, also for equality.
    Int(i64, i64),
    IntSet(HashSet<i32>),
    /// Inclusive bounds in milliseconds, also for equality.
    Date(i64, i64),
    DateSet(HashSet<i64>),
    /// Whether `true` and `false` pass. Solr indexes booleans as the terms `T`
    /// and `F`, and wildcards and ranges apply to those.
    Bool {
        t: bool,
        f: bool,
    },
}

impl Pred {
    fn test(&self, v: &Value) -> bool {
        match (self, v) {
            (Pred::Exists, _) => true,
            (Pred::StrEq(e), Value::Str(s)) => **e == **s,
            (Pred::StrSet(set), Value::Str(s)) => set.contains(&**s),
            (Pred::StrPrefix(p), Value::Str(s)) => s.starts_with(&**p),
            (Pred::StrRange(lo, hi), Value::Str(s)) => {
                let s: &str = s;
                (match lo {
                    Bound::Included(l) => s >= &**l,
                    Bound::Excluded(l) => s > &**l,
                    Bound::Unbounded => true,
                }) && (match hi {
                    Bound::Included(h) => s <= &**h,
                    Bound::Excluded(h) => s < &**h,
                    Bound::Unbounded => true,
                })
            }
            (Pred::StrWildcard(w), Value::Str(s)) => w.matches(s),
            (Pred::Int(lo, hi), Value::Int(i)) => (*lo..=*hi).contains(&(*i as i64)),
            (Pred::IntSet(set), Value::Int(i)) => set.contains(i),
            (Pred::Date(lo, hi), Value::Date(d)) => (*lo..=*hi).contains(d),
            (Pred::DateSet(set), Value::Date(d)) => set.contains(d),
            (Pred::Bool { t, f }, Value::Bool(b)) => {
                if *b {
                    *t
                } else {
                    *f
                }
            }
            _ => false,
        }
    }
}

impl Node {
    pub fn matches(&self, doc: &Doc) -> bool {
        match self {
            Node::All => true,
            Node::Nothing => false,
            Node::Field { name, pred } => doc.values(name).iter().any(|v| pred.test(v)),
            Node::Bool {
                must,
                should,
                must_not,
            } => {
                must.iter().all(|n| n.matches(doc))
                    && (!must.is_empty() || should.iter().any(|n| n.matches(doc)))
                    && !must_not.iter().any(|n| n.matches(doc))
            }
        }
    }

    /// Applies Lucene's rules once, so that matching does no more than needed:
    /// a group with only forbidden clauses matches nothing, optional clauses do
    /// not filter next to a required one.
    pub fn simplify(self) -> Node {
        let Node::Bool {
            must,
            should,
            must_not,
        } = self
        else {
            return self;
        };
        let must: Vec<Node> = must.into_iter().map(Node::simplify).collect();
        if must.iter().any(|n| matches!(n, Node::Nothing)) {
            return Node::Nothing;
        }
        let must_not = merge_sets(simplified(must_not));
        if must_not.iter().any(|n| matches!(n, Node::All)) {
            return Node::Nothing;
        }
        let should = if must.is_empty() {
            merge_sets(simplified(should))
        } else {
            Vec::new()
        };
        if must.is_empty() && should.iter().any(|n| matches!(n, Node::All)) && must_not.is_empty() {
            return Node::All;
        }
        match (must.len(), should.len(), must_not.len()) {
            (0, 0, _) => Node::Nothing,
            (1, 0, 0) => must.into_iter().next().unwrap(),
            (0, 1, 0) => should.into_iter().next().unwrap(),
            _ => Node::Bool {
                must,
                should,
                must_not,
            },
        }
    }
}

fn simplified(nodes: Vec<Node>) -> Vec<Node> {
    nodes
        .into_iter()
        .map(Node::simplify)
        .filter(|n| !matches!(n, Node::Nothing))
        .collect()
}

/// Equalities on the same field, among optional or among forbidden clauses,
/// mean "any of these values": `f:(a OR b OR ...)` becomes one set lookup.
fn merge_sets(nodes: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::new();
    let mut groups: HashMap<Box<str>, Vec<Pred>> = HashMap::new();
    for n in nodes {
        match n {
            Node::Field { name, pred } if pred.is_equality() => {
                groups.entry(name).or_default().push(pred)
            }
            n => out.push(n),
        }
    }
    for (name, preds) in groups {
        if preds.len() < SET_THRESHOLD {
            out.extend(preds.into_iter().map(|pred| Node::Field {
                name: name.clone(),
                pred,
            }));
        } else {
            out.push(Node::Field {
                name,
                pred: Pred::set_of(preds),
            });
        }
    }
    out
}

impl Pred {
    fn is_equality(&self) -> bool {
        match self {
            Pred::StrEq(_) => true,
            Pred::Int(lo, hi) | Pred::Date(lo, hi) => lo == hi,
            _ => false,
        }
    }

    /// `preds` are equalities on one field, hence of one type.
    fn set_of(preds: Vec<Pred>) -> Pred {
        match preds[0] {
            Pred::StrEq(_) => Pred::StrSet(
                preds
                    .into_iter()
                    .filter_map(|p| {
                        if let Pred::StrEq(s) = p {
                            Some(s)
                        } else {
                            None
                        }
                    })
                    .collect(),
            ),
            Pred::Int(..) => Pred::IntSet(
                preds
                    .into_iter()
                    .filter_map(|p| {
                        if let Pred::Int(i, _) = p {
                            Some(i as i32)
                        } else {
                            None
                        }
                    })
                    .collect(),
            ),
            _ => Pred::DateSet(
                preds
                    .into_iter()
                    .filter_map(|p| {
                        if let Pred::Date(d, _) = p {
                            Some(d)
                        } else {
                            None
                        }
                    })
                    .collect(),
            ),
        }
    }
}
