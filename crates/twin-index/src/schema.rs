//! Solr 1.5 schemas, checked first as Riak does on upload, then as Solr does
//! when it creates the index.

use quick_xml::XmlVersion;
use quick_xml::events::Event;
use std::collections::HashMap;
use twin_model::{FieldDef, FieldType, Schema};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SchemaError {
    /// Riak refuses the upload: `PUT /search/schema/{name}` answers 400,
    /// `text/plain`, with the body `Error storing schema: {0}\n`.
    #[error("{0}")]
    Invalid(String),
    /// Riak stores the schema (204) but Solr cannot load it: `PUT
    /// /search/index/{name}` answers 400 with [`SchemaError::solr_body`].
    #[error("{0}")]
    Solr(String),
    /// Valid for Solr, but the twin does not implement it.
    #[error("not supported by the twin: {0}")]
    Unsupported(String),
}

impl SchemaError {
    /// The body of the 400 Riak gives to an index creation whose schema
    /// Solr refuses (`text/plain`, no final newline).
    pub fn solr_body(&self, index: &str, schema: &str) -> String {
        format!(
            "org.apache.solr.common.SolrException:org.apache.solr.common.SolrException: \
             Could not load conf for core {index}: {self}. \
             Schema file is /var/lib/riak/yz/{index}/conf/./{schema}.xml"
        )
    }
}

/// Parses a Solr schema as uploaded to `/search/schema/{name}`.
///
/// Field properties come from the field, then its type, then Solr's defaults
/// (indexed, stored, single-valued, not required). A field neither indexed
/// nor stored gets [`FieldType::Ignored`].
pub fn parse_schema(xml: &[u8]) -> Result<Schema, SchemaError> {
    let root = parse_xml(xml).map_err(|e| SchemaError::Invalid(format!("failed to parse {e}")))?;
    riak_checks(&root)?;
    solr_schema(&root)
}

struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Element>,
    text: String,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// `self/{parent}/{child}`, as an XPath would select them.
    fn grandchildren<'a>(
        &'a self,
        parent: &'a str,
        child: &'a str,
    ) -> impl Iterator<Item = &'a Element> + 'a {
        self.children(parent).flat_map(move |p| p.children(child))
    }
}

fn parse_xml(xml: &[u8]) -> Result<Element, String> {
    let text = std::str::from_utf8(xml).map_err(|e| e.to_string())?;
    let mut reader = quick_xml::Reader::from_str(text);
    let mut stack: Vec<Element> = Vec::new();
    let mut root = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("at byte {}: {e}", reader.error_position()))?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(start) | Event::Empty(start) => {
                if root.is_some() {
                    return Err("content after the root element".to_owned());
                }
                let mut attrs = Vec::new();
                for attr in start.attributes() {
                    let attr = attr.map_err(|e| e.to_string())?;
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|e| e.to_string())?;
                    attrs.push((attr.key.as_ref().to_owned(), value.into_owned()));
                }
                let element = Element {
                    name: start.name().as_ref().to_owned(),
                    attrs,
                    children: Vec::new(),
                    text: String::new(),
                };
                stack.push(element);
                if !empty {
                    continue;
                }
            }
            Event::End(_) => {}
            Event::Text(t) => {
                let t = t.xml10_content();
                match stack.last_mut() {
                    Some(e) => e.text.push_str(&t),
                    None if t.trim().is_empty() => {}
                    None => return Err("text outside the root element".to_owned()),
                }
                continue;
            }
            Event::CData(t) => {
                if let Some(e) = stack.last_mut() {
                    e.text.push_str(&t.xml10_content());
                }
                continue;
            }
            Event::GeneralRef(r) => {
                if let Some(e) = stack.last_mut() {
                    match r.resolve_char_ref().ok().flatten() {
                        Some(c) => e.text.push(c),
                        None => match quick_xml::escape::resolve_predefined_entity(&r) {
                            Some(s) => e.text.push_str(s),
                            None => return Err(format!("unknown entity &{};", &*r)),
                        },
                    }
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        }
        // An element is complete.
        let element = stack.pop().expect("an open element");
        match stack.last_mut() {
            Some(parent) => parent.children.push(element),
            None => root = Some(element),
        }
    }
    if !stack.is_empty() {
        return Err("unclosed element".to_owned());
    }
    root.ok_or_else(|| "no root element".to_owned())
}

/// The fields Riak requires, with the attributes it checks. Its message
/// names them in this order.
const YZ_FIELDS: [(&str, &[(&str, &str)]); 9] = [
    (
        "_yz_id",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("stored", "true"),
            ("required", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_ed",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_fpn",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_vtag",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_pn",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_rk",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("stored", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_rt",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("stored", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_rb",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("stored", "true"),
            ("multiValued", "false"),
        ],
    ),
    (
        "_yz_err",
        &[
            ("type", "_yz_str"),
            ("indexed", "true"),
            ("multiValued", "false"),
        ],
    ),
];

/// `yz_schema:verify`: the unique key, the version, the `_yz_*` fields and
/// the `_yz_str` type, reported in that order, by XPath on exact attributes.
fn riak_checks(root: &Element) -> Result<(), SchemaError> {
    let is_schema = root.name == "schema";
    let mut keys = root.children("uniqueKey").filter(|_| is_schema);
    let unique_key_ok = matches!((keys.next(), keys.next()), (Some(k), None) if k.text == "_yz_id");
    if !unique_key_ok {
        return Err(SchemaError::Invalid("uniqueKey".to_owned()));
    }
    if root.attr("version") != Some("1.5") {
        return Err(SchemaError::Invalid(
            "schema 'version' attribute must be 1.5".to_owned(),
        ));
    }
    let has = |element: &Element, name: &str, attrs: &[(&str, &str)]| {
        element.attr("name") == Some(name) && attrs.iter().all(|(a, v)| element.attr(a) == Some(*v))
    };
    let missing: Vec<String> = YZ_FIELDS
        .iter()
        .filter(|(name, attrs)| {
            !root
                .grandchildren("fields", "field")
                .any(|f| has(f, name, attrs))
        })
        .map(|(name, attrs)| {
            let conditions: String = attrs
                .iter()
                .map(|(a, v)| format!(" and @{a}=\"{v}\""))
                .collect();
            format!("missing field /schema/fields/field[@name=\"{name}\"{conditions}]")
        })
        .collect();
    if !missing.is_empty() {
        return Err(SchemaError::Invalid(missing.join("\n")));
    }
    let yz_str = [("class", "solr.StrField"), ("sortMissingLast", "true")];
    if !root
        .grandchildren("types", "fieldType")
        .any(|t| has(t, "_yz_str", &yz_str))
    {
        return Err(SchemaError::Invalid(
            "missing field type /schema/types/fieldType[@name=\"_yz_str\" and \
             @class=\"solr.StrField\" and @sortMissingLast=\"true\"]"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Solr's field type classes. Only the first four are implemented; using
/// another one is unsupported, naming a class not in the list is a Solr error.
const SOLR_CLASSES: [&str; 33] = [
    "StrField",
    "TrieIntField",
    "TrieDateField",
    "BoolField",
    "BinaryField",
    "CollationField",
    "CurrencyField",
    "DateField",
    "DoubleField",
    "EnumField",
    "ExternalFileField",
    "FloatField",
    "ICUCollationField",
    "IntField",
    "LatLonType",
    "LongField",
    "PointType",
    "PreAnalyzedField",
    "RandomSortField",
    "SortableDoubleField",
    "SortableFloatField",
    "SortableIntField",
    "SortableLongField",
    "SpatialRecursivePrefixTreeFieldType",
    "SpatialTermQueryPrefixTreeFieldType",
    "TextField",
    "TrieDoubleField",
    "TrieField",
    "TrieFloatField",
    "TrieLongField",
    "UUIDField",
    "BBoxField",
    "ShortField",
];

/// The properties Solr knows on a field (`FieldProperties`). Any other
/// attribute but `name`, `type` and `default` is a Solr error.
const FIELD_PROPERTIES: [&str; 16] = [
    "indexed",
    "tokenized",
    "stored",
    "binary",
    "omitNorms",
    "omitTermFreqAndPositions",
    "termVectors",
    "termPositions",
    "termOffsets",
    "multiValued",
    "sortMissingFirst",
    "sortMissingLast",
    "required",
    "omitPositions",
    "storeOffsetsWithPositions",
    "docValues",
];

struct TypeDef<'a> {
    element: &'a Element,
    /// `None` for a class Solr has but the twin does not implement.
    ty: Option<FieldType>,
    class: &'a str,
}

fn solr_schema(root: &Element) -> Result<Schema, SchemaError> {
    for unsupported in [
        "copyField",
        "defaultSearchField",
        "solrQueryParser",
        "similarity",
    ] {
        if root.children(unsupported).next().is_some() {
            return Err(SchemaError::Unsupported(format!("<{unsupported}>")));
        }
    }
    let types = field_types(root)?;
    let mut fields = Vec::new();
    let mut dynamic = Vec::new();
    for parent in root.children("fields") {
        for element in &parent.children {
            let is_dynamic = match element.name.as_str() {
                "field" => false,
                "dynamicField" => true,
                _ => continue,
            };
            let def = field_def(element, is_dynamic, &types)?;
            let (list, kind) = if is_dynamic {
                (&mut dynamic, "DynamicField")
            } else {
                (&mut fields, "field")
            };
            if list.iter().any(|f: &FieldDef| f.name == def.name) {
                return Err(SchemaError::Solr(format!(
                    "[schema.xml] Duplicate {kind} definition for '{}'",
                    def.name
                )));
            }
            list.push(def);
        }
    }
    let unique_key = root
        .children("uniqueKey")
        .next()
        .map(|k| k.text.clone())
        .unwrap_or_default();
    let name = root.attr("name").unwrap_or_default().to_owned();
    Ok(Schema::new(name, fields, dynamic, unique_key))
}

fn field_types(root: &Element) -> Result<HashMap<&str, TypeDef<'_>>, SchemaError> {
    let mut types = HashMap::new();
    for parent in root.children("types") {
        for element in parent
            .children
            .iter()
            .filter(|e| e.name == "fieldType" || e.name == "fieldtype")
        {
            let name = element.attr("name").unwrap_or_default();
            let class = element.attr("class").unwrap_or_default();
            let short = class
                .strip_prefix("solr.")
                .or_else(|| class.strip_prefix("org.apache.solr.schema."));
            let short = short.filter(|c| SOLR_CLASSES.contains(c)).ok_or_else(|| {
                SchemaError::Solr(format!(
                    "Plugin init failure for [schema.xml] fieldType \"{name}\": Error loading class '{class}'"
                ))
            })?;
            let ty = match short {
                "StrField" => Some(FieldType::Str),
                "TrieIntField" => Some(FieldType::Int),
                "TrieDateField" => Some(FieldType::Date),
                "BoolField" => Some(FieldType::Bool),
                _ => None,
            };
            if types.insert(name, TypeDef { element, ty, class }).is_some() {
                return Err(SchemaError::Solr(format!(
                    "Plugin init failure for [schema.xml] fieldType \"{name}\": \
                     Multiple [schema.xml] fieldType registered to the same name: {name}"
                )));
            }
        }
    }
    Ok(types)
}

fn field_def(
    element: &Element,
    is_dynamic: bool,
    types: &HashMap<&str, TypeDef>,
) -> Result<FieldDef, SchemaError> {
    let name = element.attr("name").unwrap_or_default();
    let Some(type_name) = element.attr("type") else {
        return Err(SchemaError::Solr(format!(
            "field {name}: missing mandatory attribute 'type'"
        )));
    };
    let Some(def) = types.get(type_name) else {
        return Err(SchemaError::Solr(format!(
            "Unknown fieldType '{type_name}' specified on field {name}"
        )));
    };
    for (attr, _) in &element.attrs {
        if !matches!(attr.as_str(), "name" | "type" | "default")
            && !FIELD_PROPERTIES.contains(&attr.as_str())
        {
            return Err(SchemaError::Solr(format!(
                "Schema Parsing Failed: Invalid field property: {attr}"
            )));
        }
    }
    if is_dynamic {
        let stars = name.matches('*').count();
        if stars != 1 || !(name.starts_with('*') || name.ends_with('*')) {
            return Err(SchemaError::Solr(format!(
                "Dynamic field name '{name}' should have either a leading or a trailing asterisk, and no others"
            )));
        }
    } else if name.contains('*') {
        return Err(SchemaError::Unsupported(format!(
            "'*' in the name of field {name}"
        )));
    }

    // Java's Boolean.parseBoolean: "true" in any case, anything else is false.
    let property = |prop: &str, default: bool| {
        element
            .attr(prop)
            .or_else(|| def.element.attr(prop))
            .map_or(default, |v| v.eq_ignore_ascii_case("true"))
    };
    let indexed = property("indexed", true);
    let stored = property("stored", true);
    let field = FieldDef {
        name: name.into(),
        ty: FieldType::Ignored,
        multi_valued: property("multiValued", false),
        indexed,
        stored,
        required: property("required", false),
    };
    if !indexed && !stored {
        return Ok(field);
    }

    let unsupported =
        |what: String| Err(SchemaError::Unsupported(format!("{what} (field {name})")));
    let Some(ty) = def.ty else {
        return unsupported(format!("field type class {}", def.class));
    };
    if !def.element.children.is_empty() {
        return unsupported(format!(
            "analyzer or other settings in field type {type_name}"
        ));
    }
    if element.attr("default").is_some() {
        return unsupported("default value".to_owned());
    }
    if field.required && is_dynamic {
        return unsupported("required dynamic field".to_owned());
    }
    for prop in ["sortMissingFirst", "docValues", "tokenized", "binary"] {
        if property(prop, false) {
            return unsupported(format!("{prop}=\"true\""));
        }
    }
    // Without it Solr sorts missing values first, or as 0 for numbers.
    if indexed && !property("sortMissingLast", false) {
        return unsupported("indexed without sortMissingLast=\"true\"".to_owned());
    }
    Ok(FieldDef { ty, ..field })
}

#[cfg(test)]
mod tests {
    use super::*;

    const YZ: &str = r#"
  <field name="_yz_id"   type="_yz_str" indexed="true" stored="true"  multiValued="false" required="true"/>
  <field name="_yz_ed"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_pn"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_fpn"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_vtag" type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_rk"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rt"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rb"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_err"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>"#;

    const TYPES: &str = r#"
  <fieldType name="string" class="solr.StrField" sortMissingLast="true"/>
  <fieldType name="int" class="solr.TrieIntField" sortMissingLast="true"/>
  <fieldType name="date" class="solr.TrieDateField" sortMissingLast="true"/>
  <fieldType name="boolean" class="solr.BoolField" sortMissingLast="true"/>
  <fieldType name="_yz_str" class="solr.StrField" sortMissingLast="true"/>
  <fieldtype name="ignored" stored="false" indexed="false" multiValued="true" class="solr.StrField"/>"#;

    fn schema_xml(fields: &str, types: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n<schema name=\"s\" version=\"1.5\">\n\
             <fields>{YZ}\n{fields}\n</fields>\n<uniqueKey>_yz_id</uniqueKey>\n\
             <types>{TYPES}\n{types}\n</types>\n</schema>"
        )
    }

    fn parse(fields: &str, types: &str) -> Result<Schema, SchemaError> {
        parse_schema(schema_xml(fields, types).as_bytes())
    }

    fn invalid(xml: &str) -> String {
        match parse_schema(xml.as_bytes()) {
            Err(SchemaError::Invalid(m)) => m,
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    fn without(xml: &str, needle: &str) -> String {
        xml.lines()
            .filter(|l| !l.contains(needle))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn properties_from_field_then_type_then_defaults() {
        let s = parse(
            r#"<field name="a" type="mstr"/>
               <field name="b" type="mstr" multiValued="false"/>
               <field name="c" type="string"/>
               <field name="d" type="string" indexed="false"/>
               <field name="e" type="nsstr"/>
               <field name="f" type="string" multiValued="yes"/>
               <field name="g" type="string" multiValued="TRUE"/>
               <field name="r" type="string" required="true"/>
               <dynamicField name="*_ni" type="int" indexed="false" stored="false"/>
               <dynamicField name="*" type="ignored"/>"#,
            r#"<fieldType name="mstr" class="solr.StrField" sortMissingLast="true" multiValued="true"/>
               <fieldType name="nsstr" class="solr.StrField" sortMissingLast="true" stored="false"/>"#,
        )
        .unwrap();
        let f = |name: &str| s.field(name).unwrap();
        assert!(f("a").multi_valued);
        assert!(!f("b").multi_valued);
        assert!(f("c").stored && f("c").indexed && !f("c").multi_valued && !f("c").required);
        assert!(f("d").stored && !f("d").indexed);
        assert!(!f("e").stored && f("e").indexed);
        assert!(
            !f("f").multi_valued,
            "Boolean.parseBoolean(\"yes\") is false"
        );
        assert!(f("g").multi_valued);
        assert!(f("r").required);
        assert_eq!(f("x_ni").ty, FieldType::Ignored);
        assert!(!f("x_ni").multi_valued);
        assert_eq!(f("other").ty, FieldType::Ignored);
        assert!(f("other").multi_valued);
        assert_eq!(f("_yz_id").ty, FieldType::Str);
        assert!(f("_yz_id").required);
        assert!(!f("_yz_err").stored);
        assert_eq!(s.unique_key, "_yz_id");
        assert_eq!(s.name, "s");
    }

    #[test]
    fn types_by_class() {
        let s = parse(
            r#"<dynamicField name="*_i" type="int"/><dynamicField name="*_d" type="date"/>
               <dynamicField name="*_b" type="boolean"/><dynamicField name="*_s" type="string"/>
               <field name="q" type="qualified"/>"#,
            r#"<fieldType name="qualified" class="org.apache.solr.schema.TrieIntField" sortMissingLast="true"/>"#,
        )
        .unwrap();
        let ty = |name: &str| s.field(name).unwrap().ty;
        assert_eq!(ty("x_i"), FieldType::Int);
        assert_eq!(ty("x_d"), FieldType::Date);
        assert_eq!(ty("x_b"), FieldType::Bool);
        assert_eq!(ty("x_s"), FieldType::Str);
        assert_eq!(ty("q"), FieldType::Int);
        assert!(s.field("nothing").is_none(), "no catch-all");
    }

    // The messages of `PUT /search/schema` measured on Riak 2.2.3.
    #[test]
    fn riak_refuses_on_upload() {
        let good = schema_xml("", "");
        assert!(
            invalid("<schema name=\"x\" version=\"1.5\"><fields></schema>")
                .starts_with("failed to parse ")
        );
        assert!(invalid("").starts_with("failed to parse "));
        assert!(invalid("hello").starts_with("failed to parse "));
        assert_eq!(
            invalid(&good.replace("<uniqueKey>_yz_id</uniqueKey>", "")),
            "uniqueKey"
        );
        assert_eq!(
            invalid(&good.replace("<uniqueKey>_yz_id<", "<uniqueKey>_yz_rk<")),
            "uniqueKey"
        );
        assert_eq!(
            invalid(&good.replace("version=\"1.5\"", "version=\"1.50\"")),
            "schema 'version' attribute must be 1.5"
        );
        assert_eq!(
            invalid(&good.replace(" version=\"1.5\"", "")),
            "schema 'version' attribute must be 1.5"
        );
        assert_eq!(
            invalid(&without(&good, "\"_yz_rk\"")),
            "missing field /schema/fields/field[@name=\"_yz_rk\" and @type=\"_yz_str\" and \
             @indexed=\"true\" and @stored=\"true\" and @multiValued=\"false\"]"
        );
        assert_eq!(
            invalid(&without(&good, "\"_yz_id\"")),
            "missing field /schema/fields/field[@name=\"_yz_id\" and @type=\"_yz_str\" and \
             @indexed=\"true\" and @stored=\"true\" and @required=\"true\" and @multiValued=\"false\"]"
        );
        assert_eq!(
            invalid(&without(&good, "\"_yz_err\"")),
            "missing field /schema/fields/field[@name=\"_yz_err\" and @type=\"_yz_str\" and \
             @indexed=\"true\" and @multiValued=\"false\"]"
        );
        assert_eq!(
            invalid(&good.replace(
                "name=\"_yz_rk\"   type=\"_yz_str\"",
                "name=\"_yz_rk\" type=\"int\""
            )),
            "missing field /schema/fields/field[@name=\"_yz_rk\" and @type=\"_yz_str\" and \
             @indexed=\"true\" and @stored=\"true\" and @multiValued=\"false\"]"
        );
        // Fields outside <fields>: every _yz_ field is missing, one per line.
        let lines = invalid(&good.replace("<fields>", "").replace("</fields>", ""));
        let names: Vec<&str> = lines
            .lines()
            .map(|l| l.split('"').nth(1).unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "_yz_id", "_yz_ed", "_yz_fpn", "_yz_vtag", "_yz_pn", "_yz_rk", "_yz_rt", "_yz_rb",
                "_yz_err"
            ]
        );
        let missing_type = "missing field type /schema/types/fieldType[@name=\"_yz_str\" and \
                            @class=\"solr.StrField\" and @sortMissingLast=\"true\"]";
        assert_eq!(invalid(&without(&good, "name=\"_yz_str\"")), missing_type);
        assert_eq!(
            invalid(&good.replace(
                "<fieldType name=\"_yz_str\" class=\"solr.StrField\"",
                "<fieldType name=\"_yz_str\" class=\"solr.TrieIntField\""
            )),
            missing_type
        );
        assert_eq!(
            invalid(&good.replace("<fieldType name=\"_yz_str\"", "<fieldtype name=\"_yz_str\"")),
            missing_type
        );
        // Order: unique key, then version, then fields, then type.
        let all_wrong = without(&without(&good, "\"_yz_rk\""), "name=\"_yz_str\"");
        assert_eq!(
            invalid(
                &all_wrong
                    .replace("<uniqueKey>_yz_id</uniqueKey>", "")
                    .replace("1.5", "1.6")
            ),
            "uniqueKey"
        );
        assert_eq!(
            invalid(&all_wrong.replace("1.5", "1.6")),
            "schema 'version' attribute must be 1.5"
        );
        assert!(
            invalid(&all_wrong).starts_with("missing field /schema/fields/field[@name=\"_yz_rk\"")
        );
    }

    // Accepted by Riak, then refused by Solr at index creation (messages measured).
    #[test]
    fn solr_refuses_at_index_creation() {
        let solr = |fields: &str, types: &str| match parse(fields, types) {
            Err(SchemaError::Solr(m)) => m,
            other => panic!("expected Solr, got {other:?}"),
        };
        assert_eq!(
            solr(r#"<dynamicField name="*" type="nosuchtype"/>"#, ""),
            "Unknown fieldType 'nosuchtype' specified on field *"
        );
        assert_eq!(
            solr(r#"<field name="a" type="string" foo="bar"/>"#, ""),
            "Schema Parsing Failed: Invalid field property: foo"
        );
        assert_eq!(
            solr(
                r#"<field name="a" type="weird"/>"#,
                r#"<fieldType name="weird" class="solr.NoSuchField"/>"#
            ),
            "Plugin init failure for [schema.xml] fieldType \"weird\": Error loading class 'solr.NoSuchField'"
        );
        assert!(
            solr("", r#"<fieldType name="string" class="solr.TrieIntField" sortMissingLast="true"/>"#)
                .starts_with("Plugin init failure for [schema.xml] fieldType \"string\": Multiple [schema.xml] fieldType registered to the same name: string")
        );
        assert_eq!(
            solr(
                r#"<field name="a" type="string"/><field name="a" type="string" multiValued="true"/>"#,
                ""
            ),
            "[schema.xml] Duplicate field definition for 'a'"
        );
        assert_eq!(
            solr(
                r#"<dynamicField name="*_a" type="string"/><dynamicField name="*_a" type="string" multiValued="true"/>"#,
                ""
            ),
            "[schema.xml] Duplicate DynamicField definition for '*_a'"
        );
        assert_eq!(
            solr(r#"<dynamicField name="a*b" type="string"/>"#, ""),
            "Dynamic field name 'a*b' should have either a leading or a trailing asterisk, and no others"
        );
        assert_eq!(
            SchemaError::Solr("Unknown fieldType 'nosuchtype' specified on field *".into())
                .solr_body("idx_unktype", "idx_unktype"),
            "org.apache.solr.common.SolrException:org.apache.solr.common.SolrException: Could not load conf \
             for core idx_unktype: Unknown fieldType 'nosuchtype' specified on field *. Schema file is \
             /var/lib/riak/yz/idx_unktype/conf/./idx_unktype.xml"
        );
    }

    #[test]
    fn unsupported_features_are_named() {
        let unsupported = |fields: &str, types: &str| match parse(fields, types) {
            Err(SchemaError::Unsupported(m)) => m,
            other => panic!("expected Unsupported, got {other:?}"),
        };
        let text = r#"<fieldType name="text" class="solr.TextField"><analyzer><tokenizer class="solr.StandardTokenizerFactory"/></analyzer></fieldType>"#;
        assert!(unsupported(r#"<field name="t" type="text"/>"#, text).contains("solr.TextField"));
        assert!(
            unsupported(
                r#"<field name="l" type="long"/>"#,
                r#"<fieldType name="long" class="solr.TrieLongField" sortMissingLast="true"/>"#
            )
            .contains("TrieLongField")
        );
        assert!(
            unsupported(r#"<field name="a" type="string" default="x"/>"#, "").contains("default")
        );
        assert!(
            unsupported(r#"<field name="a" type="string" docValues="true"/>"#, "")
                .contains("docValues")
        );
        assert!(
            unsupported(
                r#"<field name="a" type="string" sortMissingFirst="true"/>"#,
                ""
            )
            .contains("sortMissingFirst")
        );
        assert!(
            unsupported(
                r#"<field name="a" type="plain"/>"#,
                r#"<fieldType name="plain" class="solr.StrField"/>"#
            )
            .contains("sortMissingLast")
        );
        let copy = schema_xml("", "")
            .replace("</fields>", "</fields><copyField source=\"a\" dest=\"b\"/>");
        assert_eq!(
            parse_schema(copy.as_bytes()),
            Err(SchemaError::Unsupported("<copyField>".into()))
        );
    }

    #[test]
    fn unused_or_ignored_types_may_be_anything() {
        let text = r#"<fieldType name="text" class="solr.TextField"><analyzer><tokenizer class="solr.StandardTokenizerFactory"/></analyzer></fieldType>"#;
        assert!(parse("", text).is_ok());
        let s = parse(
            r#"<field name="t" type="text" indexed="false" stored="false"/>"#,
            text,
        )
        .unwrap();
        assert_eq!(s.field("t").unwrap().ty, FieldType::Ignored);
        assert!(parse(r#"<dynamicField name="*" type="ignored"/>"#, "").is_ok());
    }
}
