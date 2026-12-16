//! `group=true`: field grouping, in the flat `group.main` form or the `grouped` form.

use crate::sort::Term;
use crate::{Params, bad_request, not_implemented, server_error};
use std::collections::HashMap;
use twin_model::{Doc, FieldType, Schema};
use twin_query::SearchError;

pub struct Grouping {
    pub fields: Vec<GroupField>,
    pub main: bool,
    limit: i32,
}

pub struct GroupField {
    pub name: String,
    /// False for a field that is not indexed: every document then falls in
    /// the group of missing values, as in Solr.
    indexed: bool,
}

/// One group, in the order of its first document. `docs` are indices into the
/// matching documents, at most `group.limit` of them.
pub struct Group<'a> {
    pub value: Option<Term<'a>>,
    pub count: usize,
    pub docs: Vec<usize>,
}

impl Grouping {
    /// `None` without `group=true`. `cursor` tells whether `cursorMark` is set.
    pub fn new(
        params: &Params,
        schema: &Schema,
        cursor: bool,
    ) -> Result<Option<Grouping>, SearchError> {
        if !params.bool("group", false)? {
            return Ok(None);
        }
        let main = params.bool("group.main", false)?;
        let limit = params.int("group.limit", 1)?;
        if cursor {
            return Err(bad_request("Can not use Grouping with cursorMark"));
        }
        let mut fields: Vec<GroupField> = Vec::new();
        for name in params.all("group.field") {
            if fields.iter().any(|f| f.name == name) {
                continue;
            }
            let def = schema
                .field(name)
                .ok_or_else(|| bad_request(format!("undefined field {name}")))?;
            let indexed = def.indexed && def.ty != FieldType::Ignored;
            if indexed && def.multi_valued {
                return Err(not_implemented(format!(
                    "group.field on the multi-valued field {name}"
                )));
            }
            if indexed && matches!(def.ty, FieldType::Int | FieldType::Date) {
                // Solr 4.10 returns groups keyed by trie sub-terms, with no documents.
                return Err(not_implemented(format!(
                    "group.field on the int or date field {name}"
                )));
            }
            fields.push(GroupField {
                name: name.to_string(),
                indexed,
            });
        }
        if main && fields.len() > 1 {
            return Err(not_implemented("group.main=true with several group.field"));
        }
        Ok(Some(Grouping {
            fields,
            main,
            limit,
        }))
    }

    /// Errors Solr raises only while running the query.
    pub fn check(&self) -> Result<(), SearchError> {
        if self.limit <= 0 {
            return Err(server_error(
                "numHits must be > 0; please use TotalHitCountCollector if you just need the total hit count",
            ));
        }
        if self.main && self.fields.is_empty() {
            // ArrayIndexOutOfBoundsException in Solr.
            return Err(server_error("0"));
        }
        Ok(())
    }

    /// The groups of `field`, `ordered` being the matching documents in sort order.
    pub fn groups<'a>(
        &self,
        field: &GroupField,
        docs: &[&'a Doc],
        ordered: &[usize],
    ) -> Vec<Group<'a>> {
        let mut index: HashMap<Option<Term<'a>>, usize> = HashMap::new();
        let mut groups: Vec<Group<'a>> = Vec::new();
        for &i in ordered {
            let value = if field.indexed {
                docs[i].values(&field.name).first().map(Term::from)
            } else {
                None
            };
            let g = *index.entry(value).or_insert_with(|| {
                groups.push(Group {
                    value,
                    count: 0,
                    docs: Vec::new(),
                });
                groups.len() - 1
            });
            let group = &mut groups[g];
            group.count += 1;
            if group.docs.len() < self.limit as usize {
                group.docs.push(i);
            }
        }
        groups
    }
}
