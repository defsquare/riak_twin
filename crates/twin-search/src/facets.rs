//! `facet_counts`: field facets and pivots.

use crate::response::{date, term_json};
use crate::sort::Term;
use crate::{Params, bad_request, not_implemented};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use twin_model::{Doc, FieldType, Schema};
use twin_query::SearchError;

pub struct Facets {
    fields: Vec<Field>,
    pivots: Vec<(String, Vec<Field>)>,
    mincount: i32,
    pivot_mincount: i32,
    /// Negative: no limit.
    limit: i32,
    by_count: bool,
}

/// A field to count on. `indexed` is false for a field Solr cannot facet on
/// (not indexed, or caught by an `ignored` dynamic field): it lists no value.
struct Field {
    name: String,
    indexed: bool,
}

impl Field {
    fn new(name: &str, schema: &Schema) -> Result<Field, SearchError> {
        let def = schema
            .field(name)
            .ok_or_else(|| bad_request(format!("undefined field {name}")))?;
        Ok(Field {
            name: name.to_string(),
            indexed: def.indexed && def.ty != FieldType::Ignored,
        })
    }
}

impl Facets {
    /// `None` without `facet=true`.
    pub fn new(params: &Params, schema: &Schema) -> Result<Option<Facets>, SearchError> {
        if !params.bool("facet", false)? {
            return Ok(None);
        }
        let mut fields: Vec<Field> = Vec::new();
        for name in params.all("facet.field") {
            if !fields.iter().any(|f| f.name == name) {
                fields.push(Field::new(name, schema)?);
            }
        }
        let mut pivots: Vec<(String, Vec<Field>)> = Vec::new();
        for spec in params.all("facet.pivot") {
            if pivots.iter().any(|(s, _)| s == spec) {
                // Solr 4.10 answers an empty list for a repeated pivot.
                return Err(not_implemented(format!("facet.pivot={spec} repeated")));
            }
            let names: Vec<&str> = spec.split(',').filter(|n| !n.is_empty()).collect();
            if names.is_empty() {
                return Err(bad_request(format!(
                    "Pivot Facet needs at least one field name: {spec}"
                )));
            }
            let fields = names
                .into_iter()
                .map(|n| Field::new(n, schema))
                .collect::<Result<_, _>>()?;
            pivots.push((spec.to_string(), fields));
        }
        let mincount = params.int("facet.mincount", 0)?;
        let limit = params.int("facet.limit", 100)?;
        let pivot_mincount = params.int("facet.pivot.mincount", 1)?;
        // Anything but a count order, even `_yz_rk desc`, means by value.
        let by_count = match params.first("facet.sort") {
            Some(sort) => sort == "count" || sort == "true",
            None => limit > 0,
        };
        Ok(Some(Facets {
            fields,
            pivots,
            mincount,
            pivot_mincount,
            limit,
            by_count,
        }))
    }

    /// `matches` are the matching documents, `all` the whole index: with a
    /// mincount of 0 or less, values present only in non-matching documents
    /// are listed with a count of 0. Solr also lists values left by deleted
    /// documents until their segment is merged; the twin cannot.
    /// `found` are the positions in `all` of `matches`.
    pub fn counts(&self, matches: &[&Doc], all: &[Arc<Doc>], found: &[usize]) -> Value {
        let mut matched = Vec::new();
        if self.mincount <= 0 && !self.fields.is_empty() {
            matched = vec![false; all.len()];
            for &i in found {
                matched[i] = true;
            }
        }
        let mut facet_fields = Map::new();
        for field in &self.fields {
            let mut counts: HashMap<Term, usize> = HashMap::new();
            if field.indexed && self.mincount <= 0 {
                // One pass over the index: each field lookup is a cache miss or more.
                for (doc, &hit) in all.iter().zip(&matched) {
                    if hit {
                        each_term(doc, &field.name, |term| {
                            *counts.entry(term).or_default() += 1
                        });
                    } else {
                        for value in doc.values(&field.name) {
                            counts.entry(value.into()).or_default();
                        }
                    }
                }
            } else if field.indexed {
                for doc in matches {
                    each_term(doc, &field.name, |term| {
                        *counts.entry(term).or_default() += 1
                    });
                }
            }
            let mut flat = Vec::new();
            for (term, count) in self.order(counts, |c| *c, self.mincount) {
                flat.push(Value::from(term_text(term)));
                flat.push(Value::from(count));
            }
            facet_fields.insert(field.name.clone(), Value::Array(flat));
        }
        let mut out = json!({
            "facet_queries": {},
            "facet_fields": facet_fields,
            "facet_dates": {},
            "facet_ranges": {},
            "facet_intervals": {},
        });
        if !self.pivots.is_empty() {
            let mut pivots = Map::new();
            for (spec, fields) in &self.pivots {
                let universes: Vec<Vec<Term>> = fields
                    .iter()
                    .map(|f| {
                        if self.pivot_mincount <= 0 {
                            universe(f, all)
                        } else {
                            Vec::new()
                        }
                    })
                    .collect();
                pivots.insert(
                    spec.clone(),
                    Value::Array(self.pivot(fields, &universes, matches)),
                );
            }
            out["facet_pivot"] = Value::Object(pivots);
        }
        out
    }

    /// One level of a pivot over `docs`; `universes` hold the values of the
    /// whole index of each field when the mincount is 0 or less.
    fn pivot(&self, fields: &[Field], universes: &[Vec<Term>], docs: &[&Doc]) -> Vec<Value> {
        let Some((field, rest)) = fields.split_first() else {
            return Vec::new();
        };
        let mut buckets: HashMap<Term, Vec<&Doc>> = HashMap::new();
        if field.indexed {
            for &doc in docs {
                each_term(doc, &field.name, |term| {
                    buckets.entry(term).or_default().push(doc)
                });
            }
            for &term in &universes[0] {
                buckets.entry(term).or_default();
            }
        }
        let mut out = Vec::new();
        for (term, subset) in self.order(buckets, Vec::len, self.pivot_mincount) {
            let mut entry =
                json!({"field": field.name, "value": term_json(term), "count": subset.len()});
            let below = self.pivot(rest, &universes[1..], &subset);
            if !below.is_empty() {
                entry["pivot"] = Value::Array(below);
            }
            out.push(entry);
        }
        out
    }

    /// The values with their count above `mincount`, ordered and cut as
    /// `facet.sort` and `facet.limit` say.
    fn order<'a, B>(
        &self,
        buckets: HashMap<Term<'a>, B>,
        count: impl Fn(&B) -> usize,
        mincount: i32,
    ) -> Vec<(Term<'a>, B)> {
        if self.limit == 0 {
            return Vec::new();
        }
        let mut list: Vec<_> = buckets
            .into_iter()
            .filter(|(_, b)| count(b) as i64 >= i64::from(mincount))
            .collect();
        if self.by_count {
            list.sort_unstable_by(|a, b| count(&b.1).cmp(&count(&a.1)).then(a.0.cmp(&b.0)));
        } else {
            list.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        }
        if self.limit > 0 {
            list.truncate(self.limit as usize);
        }
        list
    }
}

/// Calls `f` once per distinct value of `field` in `doc`: Solr counts documents.
fn each_term<'a>(doc: &'a Doc, field: &str, mut f: impl FnMut(Term<'a>)) {
    let values = doc.values(field);
    for (i, value) in values.iter().enumerate() {
        let term = Term::from(value);
        if values[..i].iter().all(|v| Term::from(v) != term) {
            f(term);
        }
    }
}

/// Every distinct value of `field` in the index.
fn universe<'a>(field: &Field, all: &'a [Arc<Doc>]) -> Vec<Term<'a>> {
    if !field.indexed {
        return Vec::new();
    }
    let mut terms: Vec<Term> = all
        .iter()
        .flat_map(|d| d.values(&field.name))
        .map(Term::from)
        .collect();
    terms.sort_unstable();
    terms.dedup();
    terms
}

/// Field facets give every value as text.
fn term_text(term: Term) -> String {
    match term {
        Term::Str(s) => s.to_string(),
        Term::Int(n) => n.to_string(),
        Term::Date(ms) => date(ms),
        Term::Bool(b) => b.to_string(),
    }
}
