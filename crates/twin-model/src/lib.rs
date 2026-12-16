//! Types shared by the index and the query engine.

use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    /// `solr.StrField`: exact, case-sensitive, never split into words.
    Str,
    /// `solr.TrieIntField`: 32-bit signed.
    Int,
    /// `solr.TrieDateField`: UTC, millisecond precision.
    Date,
    Bool,
    /// Neither indexed nor stored: values are dropped at indexing time.
    Ignored,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDef {
    /// A field name, or a `*_suffix` / `prefix_*` / `*` pattern for a dynamic field.
    pub name: Arc<str>,
    pub ty: FieldType,
    pub multi_valued: bool,
    pub indexed: bool,
    pub stored: bool,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Schema {
    pub name: String,
    /// Declared fields, by exact name.
    pub fields: Vec<FieldDef>,
    /// Dynamic fields, longest pattern first (see [`Schema::new`]).
    pub dynamic: Vec<FieldDef>,
    pub unique_key: String,
}

impl Schema {
    /// `dynamic` may be in any order. Solr tries the longest pattern first, and
    /// keeps the declaration order between patterns of the same length.
    pub fn new(
        name: String,
        mut fields: Vec<FieldDef>,
        mut dynamic: Vec<FieldDef>,
        unique_key: String,
    ) -> Self {
        fields.sort_by(|a, b| a.name.cmp(&b.name));
        dynamic.sort_by_key(|d| std::cmp::Reverse(d.name.len()));
        Schema {
            name,
            fields,
            dynamic,
            unique_key,
        }
    }

    /// The definition that applies to a field name: a declared field, else the
    /// longest matching dynamic field. `None` if nothing matches.
    pub fn field(&self, name: &str) -> Option<&FieldDef> {
        if let Ok(i) = self.fields.binary_search_by(|f| (*f.name).cmp(name)) {
            return Some(&self.fields[i]);
        }
        self.dynamic.iter().find(|d| pattern_matches(&d.name, name))
    }
}

fn pattern_matches(pattern: &str, name: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix('*') {
        name.ends_with(suffix)
    } else if let Some(prefix) = pattern.strip_suffix('*') {
        name.starts_with(prefix)
    } else {
        pattern == name
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(Arc<str>),
    Int(i32),
    /// Milliseconds since 1970-01-01T00:00:00Z.
    Date(i64),
    Bool(bool),
}

/// One indexed document. It holds only the fields the schema keeps, including
/// `_yz_id`, `_yz_rk`, `_yz_rt` and `_yz_rb`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Doc {
    /// Sorted by name; a name appears once, with at least one value.
    fields: Vec<(Arc<str>, Vec<Value>)>,
}

impl Doc {
    /// Adds a value; allocates the name if the document lacks the field.
    /// Prefer [`Doc::push_shared`] for documents kept in a table.
    pub fn push(&mut self, name: &str, value: Value) {
        match self.fields.binary_search_by(|(n, _)| (**n).cmp(name)) {
            Ok(i) => self.fields[i].1.push(value),
            Err(i) => self.fields.insert(i, (name.into(), vec![value])),
        }
    }

    /// Adds a value under a name shared with other documents.
    pub fn push_shared(&mut self, name: Arc<str>, value: Value) {
        match self.fields.binary_search_by(|(n, _)| (**n).cmp(&*name)) {
            Ok(i) => self.fields[i].1.push(value),
            Err(i) => self.fields.insert(i, (name, vec![value])),
        }
    }

    /// Replaces each field name by `shared(name)`, which must be equal to it.
    /// Documents sharing their names keep lookups in cache over a scan.
    pub fn share_names(&mut self, mut shared: impl FnMut(&str) -> Arc<str>) {
        for (name, _) in &mut self.fields {
            let new = shared(name);
            debug_assert_eq!(*new, **name);
            *name = new;
        }
    }

    /// The values of a field; empty if the document does not have it.
    pub fn values(&self, name: &str) -> &[Value] {
        match self.fields.binary_search_by(|(n, _)| (**n).cmp(name)) {
            Ok(i) => &self.fields[i].1,
            Err(_) => &[],
        }
    }

    pub fn fields(&self) -> impl Iterator<Item = (&str, &[Value])> {
        self.fields.iter().map(|(n, v)| (&**n, v.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(name: &str, ty: FieldType) -> FieldDef {
        FieldDef {
            name: name.into(),
            ty,
            multi_valued: false,
            indexed: true,
            stored: true,
            required: false,
        }
    }

    #[test]
    fn declared_then_longest_dynamic_then_catch_all() {
        let s = Schema::new(
            "s".into(),
            vec![def("type", FieldType::Str), def("a_dt", FieldType::Str)],
            vec![
                def("*", FieldType::Ignored),
                def("*_id", FieldType::Str),
                def("*_dt", FieldType::Date),
                def("detail_step_log_*", FieldType::Ignored),
            ],
            "_yz_id".into(),
        );
        assert_eq!(s.field("a_dt").unwrap().ty, FieldType::Str);
        assert_eq!(s.field("b_dt").unwrap().ty, FieldType::Date);
        assert_eq!(
            s.field("detail_step_log_x_id").unwrap().ty,
            FieldType::Ignored
        );
        assert_eq!(s.field("x_id").unwrap().ty, FieldType::Str);
        assert_eq!(s.field("other").unwrap().ty, FieldType::Ignored);
    }

    #[test]
    fn shared_names() {
        let name: Arc<str> = "a".into();
        let mut d = Doc::default();
        d.push_shared(name.clone(), Value::Int(1));
        d.push("b", Value::Int(2));
        d.push_shared(name.clone(), Value::Int(3));
        assert_eq!(d.values("a"), [Value::Int(1), Value::Int(3)]);
        let b: Arc<str> = "b".into();
        d.share_names(|n| if n == "a" { name.clone() } else { b.clone() });
        let ptrs: Vec<_> = d.fields().map(|(n, _)| n.as_ptr()).collect();
        assert_eq!(ptrs, [name.as_ptr(), b.as_ptr()]);
    }
}
