//! The request parameters: which names are accepted, first-value-wins lookup,
//! and Solr's own parse errors for numbers and booleans.

use crate::{bad_request, not_implemented, server_error};
use serde_json::{Map, Value};
use twin_query::SearchError;

/// Every parameter the twin implements. Any other name with a value is refused.
const KNOWN: &[&str] = &[
    "q",
    "wt",
    "rows",
    "start",
    "sort",
    "fl",
    "cursorMark",
    "group",
    "group.field",
    "group.main",
    "group.limit",
    "facet",
    "facet.field",
    "facet.mincount",
    "facet.limit",
    "facet.sort",
    "facet.pivot",
    "facet.pivot.mincount",
];

/// The decoded query parameters, in the order received.
pub struct Params<'a> {
    list: &'a [(String, String)],
}

impl<'a> Params<'a> {
    /// Checks the names and `wt`. A parameter without a value arrives as an
    /// empty string: Solr ignores it when it does not know the name, so does the
    /// twin, but a known name with an empty value is parsed like any other value
    /// (`rows=` is a 500 in Solr).
    pub fn new(list: &'a [(String, String)]) -> Result<Self, SearchError> {
        for (name, value) in list {
            if name.is_empty() {
                if !value.is_empty() {
                    return Err(bad_request(
                        "application/x-www-form-urlencoded invalid: missing key",
                    ));
                }
            } else if !value.is_empty() && name != "_" && !KNOWN.contains(&name.as_str()) {
                return Err(not_implemented(format!("parameter {name}")));
            }
        }
        let params = Params { list };
        match params.first("wt") {
            Some("json") => Ok(params),
            Some(wt) => Err(not_implemented(format!("wt={wt}, only wt=json"))),
            None => Err(not_implemented("a request without wt=json")),
        }
    }

    /// Solr reads the first value of a repeated single-valued parameter.
    pub fn first(&self, name: &str) -> Option<&'a str> {
        self.all(name).next()
    }

    pub fn all<'n>(&self, name: &'n str) -> impl Iterator<Item = &'a str> + use<'a, 'n> {
        self.list
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// `Integer.parseInt`. `rows` and `start` fail with 500 in Solr, the facet
    /// and group numbers with 400.
    pub fn int(&self, name: &str, default: i32) -> Result<i32, SearchError> {
        match self.first(name) {
            None => Ok(default),
            Some(text) => text.parse().map_err(|_| {
                let msg = format!("For input string: \"{text}\"");
                if name == "rows" || name == "start" {
                    server_error(msg)
                } else {
                    bad_request(msg)
                }
            }),
        }
    }

    /// `StrUtils.parseBool`: case-sensitive.
    pub fn bool(&self, name: &str, default: bool) -> Result<bool, SearchError> {
        match self.first(name) {
            None => Ok(default),
            Some("true" | "on" | "yes") => Ok(true),
            Some("false" | "off" | "no") => Ok(false),
            Some(other) => Err(bad_request(format!("invalid boolean value: {other}"))),
        }
    }

    /// `responseHeader.params`: every named parameter, an array when repeated.
    pub fn echo(&self) -> Value {
        let mut map = Map::new();
        for (name, value) in self.list.iter().filter(|(n, _)| !n.is_empty()) {
            match map.get_mut(name) {
                None => {
                    map.insert(name.clone(), Value::from(value.as_str()));
                }
                Some(Value::Array(values)) => values.push(Value::from(value.as_str())),
                Some(first) => {
                    *first = Value::Array(vec![first.take(), Value::from(value.as_str())])
                }
            }
        }
        Value::Object(map)
    }
}

/// Echo of parameters that were never validated, for [`crate::error_body`].
pub fn echo_raw(list: &[(String, String)]) -> Value {
    Params { list }.echo()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn unknown_names_need_a_value_to_be_refused() {
        let ok = list(&[
            ("wt", "json"),
            ("repair_stage", ""),
            ("", ""),
            ("_", "123"),
            ("q", "*:*"),
        ]);
        assert!(Params::new(&ok).is_ok());
        let err = Params::new(&list(&[("wt", "json"), ("indent", "true")]))
            .err()
            .unwrap();
        assert_eq!(
            (err.status, err.msg.as_str()),
            (400, "not implemented by the twin: parameter indent")
        );
        let err = Params::new(&list(&[("wt", "json"), ("", "x")]))
            .err()
            .unwrap();
        assert_eq!(
            err.msg,
            "application/x-www-form-urlencoded invalid: missing key"
        );
        assert_eq!(
            Params::new(&list(&[("wt", "JSON")])).err().unwrap().status,
            400
        );
        assert_eq!(
            Params::new(&list(&[("q", "*:*")])).err().unwrap().status,
            400
        );
    }

    #[test]
    fn numbers_and_booleans_as_solr() {
        let l = list(&[
            ("wt", "json"),
            ("rows", "2"),
            ("rows", "3"),
            ("start", ""),
            ("facet.limit", "x"),
            ("facet", "on"),
            ("group", "TRUE"),
        ]);
        let p = Params::new(&l).unwrap();
        assert_eq!(p.int("rows", 10).unwrap(), 2);
        let e = p.int("start", 0).unwrap_err();
        assert_eq!((e.status, e.msg.as_str()), (500, "For input string: \"\""));
        assert_eq!(p.int("facet.limit", 100).unwrap_err().status, 400);
        assert!(p.bool("facet", false).unwrap());
        assert_eq!(
            p.bool("group", false).unwrap_err().msg,
            "invalid boolean value: TRUE"
        );
        assert_eq!(
            p.echo(),
            serde_json::json!({"wt":"json","rows":["2","3"],"start":"","facet.limit":"x","facet":"on","group":"TRUE"})
        );
    }
}
