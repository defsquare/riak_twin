//! Extractors: from an object body to flat `(field name, text)` pairs.

use std::sync::Arc;

/// Turns an object body into flat `(field name, raw value)` pairs, in the
/// order Riak sends them to Solr: a field given several values keeps them in
/// that order.
pub trait Extractor: Send + Sync {
    fn extract(
        &self,
        content_type: &str,
        body: &[u8],
    ) -> Result<Vec<(String, String)>, ExtractError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExtractError {
    /// Riak's extractor failed: Riak still indexes the object, with only its
    /// `_yz_*` fields and `_yz_err=1`.
    #[error("extraction failed: {0}")]
    Failed(String),
    /// The extracted document is one Solr refuses: the object is not indexed.
    #[error("{0}")]
    Refused(String),
    /// Riak would index fields the twin cannot extract.
    #[error("not supported by the twin: {0}")]
    Unsupported(String),
}

/// The media type of a `Content-Type` header, without its parameters.
pub fn media_type(content_type: &str) -> &str {
    content_type.split(';').next().unwrap_or_default().trim()
}

/// The types stock Riak 2.2.3 has an extractor for.
const STOCK_TYPES: &[&str] = &[
    "application/json",
    "application/riak_counter",
    "application/riak_hll",
    "application/riak_map",
    "application/riak_set",
    "application/xml",
    "text/plain",
    "text/xml",
];

/// Behaves like stock Riak 2.2.3, which picks an extractor by media type:
/// - `application/json`: see [`extract_json`];
/// - `text/plain`: the whole body in a field named `text`;
/// - XML and CRDT types: Riak extracts them, the twin does not;
/// - anything else, `application/x-erlang-binary` included: no field.
pub struct StockExtractor;

impl Extractor for StockExtractor {
    fn extract(
        &self,
        content_type: &str,
        body: &[u8],
    ) -> Result<Vec<(String, String)>, ExtractError> {
        match media_type(content_type) {
            "application/json" => extract_json(body),
            "text/plain" => match std::str::from_utf8(body) {
                Ok(text) => Ok(vec![("text".to_owned(), text.to_owned())]),
                Err(_) => Err(ExtractError::Refused(
                    "text/plain body is not UTF-8".to_owned(),
                )),
            },
            t @ ("application/xml"
            | "text/xml"
            | "application/riak_counter"
            | "application/riak_hll"
            | "application/riak_map"
            | "application/riak_set") => {
                Err(ExtractError::Unsupported(format!("extraction of {t}")))
            }
            _ => Ok(Vec::new()),
        }
    }
}

/// Extractors by media type, the stock extractor for the others. This is how
/// a custom extractor is installed, as in Riak's `yz_extractor` map:
/// `Extractors::stock().with("application/x-erlang-binary", Arc::new(MyExtractor))`.
pub struct Extractors {
    by_type: Vec<(String, Arc<dyn Extractor>)>,
}

impl Extractors {
    pub fn stock() -> Self {
        Extractors {
            by_type: Vec::new(),
        }
    }

    pub fn with(mut self, media_type: &str, extractor: Arc<dyn Extractor>) -> Self {
        self.by_type.retain(|(t, _)| t != media_type);
        self.by_type.push((media_type.to_owned(), extractor));
        self
    }

    /// Whether Riak would list an extractor for exactly this content type;
    /// objects of any other type are indexed with their `_yz_*` fields only.
    pub fn is_registered(&self, content_type: &str) -> bool {
        self.by_type.iter().any(|(t, _)| t == content_type) || STOCK_TYPES.contains(&content_type)
    }
}

impl Extractor for Extractors {
    fn extract(
        &self,
        content_type: &str,
        body: &[u8],
    ) -> Result<Vec<(String, String)>, ExtractError> {
        let media = media_type(content_type);
        match self.by_type.iter().find(|(t, _)| t == media) {
            Some((_, extractor)) => extractor.extract(content_type, body),
            None => StockExtractor.extract(content_type, body),
        }
    }
}

/// Riak's `yz_json_extractor` (mochijson2):
/// - keys of nested objects are joined with `.`; a scalar outside any object
///   is named `undefined`;
/// - an array gives one value per element, nested arrays included;
/// - `null` is dropped, booleans become `true`/`false`, integers keep all
///   their digits, other numbers are printed as Erlang's `mochinum:digits`;
/// - duplicate keys are all kept;
/// - pairs come out in the reverse of document order: Riak prepends each one.
///
/// The decoder is mochijson2's: one trailing comma is allowed in arrays and
/// objects, raw control characters in strings too, and an unknown escape such
/// as `\x` is kept as is. Invalid UTF-8 or JSON is [`ExtractError::Failed`].
pub fn extract_json(body: &[u8]) -> Result<Vec<(String, String)>, ExtractError> {
    let text = std::str::from_utf8(body)
        .map_err(|_| ExtractError::Failed("JSON body is not UTF-8".to_owned()))?;
    let mut parser = JsonParser {
        s: text.as_bytes(),
        pos: 0,
        text,
        out: Vec::new(),
    };
    parser.ws();
    parser.value(None).map_err(ExtractError::Failed)?;
    parser.ws();
    if parser.pos != parser.s.len() {
        return Err(parser.error("trailing characters"));
    }
    let mut out = parser.out;
    out.reverse();
    Ok(out)
}

struct JsonParser<'a> {
    s: &'a [u8],
    text: &'a str,
    pos: usize,
    out: Vec<(String, String)>,
}

impl JsonParser<'_> {
    fn error(&self, what: &str) -> ExtractError {
        ExtractError::Failed(format!("invalid JSON at byte {}: {what}", self.pos))
    }

    fn fail<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("invalid JSON at byte {}: {what}", self.pos))
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn emit(&mut self, name: Option<&str>, value: String) {
        self.out
            .push((name.unwrap_or("undefined").to_owned(), value));
    }

    fn value(&mut self, name: Option<&str>) -> Result<(), String> {
        match self.peek() {
            Some(b'{') => self.object(name),
            Some(b'[') => self.array(name),
            Some(b'"') => {
                let s = self.string()?;
                self.emit(name, s);
                Ok(())
            }
            Some(b'-' | b'0'..=b'9') => {
                let n = self.number()?;
                self.emit(name, n);
                Ok(())
            }
            _ => {
                for (word, value) in [
                    ("true", Some("true")),
                    ("false", Some("false")),
                    ("null", None),
                ] {
                    if self.s[self.pos..].starts_with(word.as_bytes()) {
                        self.pos += word.len();
                        if let Some(v) = value {
                            self.emit(name, v.to_owned());
                        }
                        return Ok(());
                    }
                }
                self.fail("unexpected character")
            }
        }
    }

    fn object(&mut self, name: Option<&str>) -> Result<(), String> {
        self.pos += 1;
        self.ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            if self.peek() != Some(b'"') {
                return self.fail("expected a key");
            }
            let key = self.string()?;
            self.ws();
            if self.peek() != Some(b':') {
                return self.fail("expected ':'");
            }
            self.pos += 1;
            self.ws();
            let field = match name {
                Some(prefix) => format!("{prefix}.{key}"),
                None => key,
            };
            self.value(Some(&field))?;
            self.ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.ws();
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        return Ok(());
                    }
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return self.fail("expected ',' or '}'"),
            }
        }
    }

    fn array(&mut self, name: Option<&str>) -> Result<(), String> {
        self.pos += 1;
        self.ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.value(name)?;
            self.ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.ws();
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        return Ok(());
                    }
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return self.fail("expected ',' or ']'"),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let start = self.pos;
            while !matches!(self.peek(), Some(b'"' | b'\\') | None) {
                self.pos += 1;
            }
            out.push_str(&self.text[start..self.pos]);
            match self.peek() {
                None => return self.fail("unterminated string"),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                _ => {}
            }
            self.pos += 1;
            let Some(c) = self.peek() else {
                return self.fail("unterminated string");
            };
            self.pos += 1;
            match c {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{8}'),
                b'f' => out.push('\u{c}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => out.push(self.unicode_escape()?),
                _ => {
                    // Kept with its backslash; the escaped character may be multi-byte.
                    self.pos -= 1;
                    out.push('\\');
                }
            }
        }
    }

    /// After `\u`: four hex digits, a surrogate pair taking two escapes.
    fn unicode_escape(&mut self) -> Result<char, String> {
        let unit = self.hex4()?;
        let code = match unit {
            0xD800..=0xDBFF => {
                if !self.s[self.pos..].starts_with(b"\\u") {
                    return self.fail("lone surrogate");
                }
                self.pos += 2;
                let low = self.hex4()?;
                if !(0xDC00..=0xDFFF).contains(&low) {
                    return self.fail("lone surrogate");
                }
                0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
            }
            0xDC00..=0xDFFF => return self.fail("lone surrogate"),
            _ => unit,
        };
        char::from_u32(code).map_or_else(|| self.fail("invalid escape"), Ok)
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let hex = self
            .text
            .get(self.pos..self.pos + 4)
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
        let Some(hex) = hex else {
            return self.fail("invalid \\u escape");
        };
        self.pos += 4;
        Ok(u32::from_str_radix(hex, 16).expect("checked hex digits"))
    }

    /// JSON's number grammar, strictly: no leading zeros, `+`, or bare `.`.
    fn number(&mut self) -> Result<String, String> {
        let start = self.pos;
        let digits = |p: &mut Self| {
            let from = p.pos;
            while matches!(p.peek(), Some(b'0'..=b'9')) {
                p.pos += 1;
            }
            p.pos - from
        };
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let int_start = self.pos;
        let int_digits = digits(self);
        if int_digits == 0 || (int_digits > 1 && self.s[int_start] == b'0') {
            return self.fail("invalid number");
        }
        let mut float = false;
        if self.peek() == Some(b'.') {
            self.pos += 1;
            float = true;
            if digits(self) == 0 {
                return self.fail("invalid number");
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            float = true;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if digits(self) == 0 {
                return self.fail("invalid number");
            }
        }
        let text = &self.text[start..self.pos];
        if !float {
            let magnitude = &self.text[int_start..self.pos];
            return Ok(if magnitude == "0" {
                "0".to_owned()
            } else {
                text.to_owned()
            });
        }
        match text.parse::<f64>() {
            Ok(f) if f.is_finite() => Ok(mochinum_digits(f)),
            _ => self.fail("number out of range"),
        }
    }
}

/// Erlang's `mochinum:digits/1`: the shortest digits that read back as the
/// same float, as `100000.0`, `0.00001` or `1.0e+21`.
pub(crate) fn mochinum_digits(f: f64) -> String {
    if f == 0.0 {
        return "0.0".to_owned();
    }
    let sci = format!("{:e}", f.abs());
    let (mantissa, exponent) = sci.split_once('e').expect("LowerExp has an exponent");
    let digits = mantissa.replace('.', "");
    let place = exponent.parse::<i32>().expect("LowerExp exponent") + 1;
    let len = digits.len() as i32;
    let body = if place > 0 {
        match place - len {
            0 => format!("{digits}.0"),
            n if n < 0 => {
                let (int, frac) = digits.split_at(place as usize);
                format!("{int}.{frac}")
            }
            n if n < 6 => format!("{digits}{}.0", "0".repeat(n as usize)),
            _ => exponent_form(place, &digits),
        }
    } else if place > -6 {
        format!("0.{}{digits}", "0".repeat(place.unsigned_abs() as usize))
    } else {
        exponent_form(place, &digits)
    };
    if f < 0.0 { format!("-{body}") } else { body }
}

fn exponent_form(place: i32, digits: &str) -> String {
    let (first, rest) = digits.split_at(1);
    let rest = if rest.is_empty() { "0" } else { rest };
    let sign = if place < 1 { '-' } else { '+' };
    format!("{first}.{rest}e{sign}{}", (place - 1).unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(body: &str) -> Vec<(String, String)> {
        extract_json(body.as_bytes()).unwrap_or_else(|e| panic!("{body}: {e}"))
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    fn failed(body: &[u8]) -> bool {
        matches!(extract_json(body), Err(ExtractError::Failed(_)))
    }

    // Expected values: what Solr stored for each body, `fl=*` on a catch-all
    // multi-valued string field (Riak 2.2.3).
    #[test]
    fn nested_objects_join_keys_with_dots_in_reverse_order() {
        assert_eq!(
            json(r#"{"a":{"b":{"c":"x"},"d":1},"e":2}"#),
            pairs(&[("e", "2"), ("a.d", "1"), ("a.b.c", "x")])
        );
        assert_eq!(
            json(r#"{"a":{"b":{"c":{"d":{"e":"deep"}}}}}"#),
            pairs(&[("a.b.c.d.e", "deep")])
        );
        assert_eq!(
            json(r#"{"a.b":"1","a":{"b":"2"}}"#),
            pairs(&[("a.b", "2"), ("a.b", "1")])
        );
    }

    #[test]
    fn arrays_give_values_in_reverse_order() {
        assert_eq!(
            json(r#"{"l":["1","2","3"],"m":"z"}"#),
            pairs(&[("m", "z"), ("l", "3"), ("l", "2"), ("l", "1")])
        );
        assert_eq!(
            json(r#"{"l":[{"x":"1","y":"a"},{"x":"2","y":"b"}],"x":"top"}"#),
            pairs(&[
                ("x", "top"),
                ("l.y", "b"),
                ("l.x", "2"),
                ("l.y", "a"),
                ("l.x", "1")
            ])
        );
        assert_eq!(
            json(r#"{"l":[["1","2"],["3"]],"k":["a",["b","c"],"d"]}"#),
            pairs(&[
                ("k", "d"),
                ("k", "c"),
                ("k", "b"),
                ("k", "a"),
                ("l", "3"),
                ("l", "2"),
                ("l", "1")
            ])
        );
        assert_eq!(
            json(r#"{"f":"1","g":{"f":"no"},"h":["x","y"],"f2":["p",{"q":"r"},"s"]}"#),
            pairs(&[
                ("f2", "s"),
                ("f2.q", "r"),
                ("f2", "p"),
                ("h", "y"),
                ("h", "x"),
                ("g.f", "no"),
                ("f", "1")
            ])
        );
        assert_eq!(
            json(r#"{"a":[{"b":[{"c":"1"},{"c":"2"}]},{"b":{"c":"3"}}],"z":"0"}"#),
            pairs(&[("z", "0"), ("a.b.c", "3"), ("a.b.c", "2"), ("a.b.c", "1")])
        );
    }

    #[test]
    fn duplicate_keys_are_kept() {
        assert_eq!(
            json(r#"{"a":"1","b":"2","a":"3"}"#),
            pairs(&[("a", "3"), ("b", "2"), ("a", "1")])
        );
        assert_eq!(
            json(r#"{"a":{"b":"1"},"a":{"b":"2"}}"#),
            pairs(&[("a.b", "2"), ("a.b", "1")])
        );
    }

    #[test]
    fn nulls_and_empty_containers_give_nothing() {
        assert_eq!(
            json(r#"{"n":null,"l":[null,"a",null],"o":{"p":null}}"#),
            pairs(&[("l", "a")])
        );
        assert_eq!(json("{}"), pairs(&[]));
        assert_eq!(json(r#"{"a":[],"o":{}}"#), pairs(&[]));
        assert_eq!(json("null"), pairs(&[]));
    }

    #[test]
    fn scalars_outside_objects_are_named_undefined() {
        assert_eq!(
            json(r#"["a","b"]"#),
            pairs(&[("undefined", "b"), ("undefined", "a")])
        );
        assert_eq!(json(r#""hello""#), pairs(&[("undefined", "hello")]));
        assert_eq!(json("42"), pairs(&[("undefined", "42")]));
        assert_eq!(json("true"), pairs(&[("undefined", "true")]));
        assert_eq!(json("1.5"), pairs(&[("undefined", "1.5")]));
        assert_eq!(
            json(r#"[{"a":"1"},"x",["y"]]"#),
            pairs(&[("undefined", "y"), ("undefined", "x"), ("a", "1")])
        );
        assert_eq!(
            json(r#"{"undefined":"u","x":"y"}"#),
            pairs(&[("x", "y"), ("undefined", "u")])
        );
    }

    #[test]
    fn empty_keys() {
        assert_eq!(
            json(r#"{"a\u0041":"k","":"emptykey","o":{"":"inner"}}"#),
            pairs(&[("o.", "inner"), ("", "emptykey"), ("aA", "k")])
        );
    }

    #[test]
    fn booleans_and_numbers_as_riak_prints_them() {
        let body = r#"{"t":true,"f":false,"i":3,"neg":-7,"z":0,"f1":1.5,"f0":3.0,"e":1e5,
            "e2":1.5E-7,"e3":2.5e300,"big":123456789012345678901234567890,"nz":-0.0,
            "small":0.1,"third":0.3333333333333333,"e4":1E2,"f5":100000.0,"f6":1234567.0,
            "f7":0.0001,"f8":1e21,"f9":1e22,"a":1e6,"b":1.5e6,"c":1.23e-6,"d":123e-8,
            "e5":5e-324,"fm":1.7976931348623157e308,"g":-2.5e-10,"h":0.0,"i2":-1.5,
            "j":12345678901234567890.0,"k":0.1e1,"l":-0,"m":1E+2,"n":9007199254740993.0,
            "u":1e-400,"c2":-0.0e0,"d2":0e5,"e6":-1E-2}"#;
        let mut got = json(body);
        got.reverse();
        let expected = [
            ("t", "true"),
            ("f", "false"),
            ("i", "3"),
            ("neg", "-7"),
            ("z", "0"),
            ("f1", "1.5"),
            ("f0", "3.0"),
            ("e", "100000.0"),
            ("e2", "1.5e-7"),
            ("e3", "2.5e+300"),
            ("big", "123456789012345678901234567890"),
            ("nz", "0.0"),
            ("small", "0.1"),
            ("third", "0.3333333333333333"),
            ("e4", "100.0"),
            ("f5", "100000.0"),
            ("f6", "1234567.0"),
            ("f7", "0.0001"),
            ("f8", "1.0e+21"),
            ("f9", "1.0e+22"),
            ("a", "1.0e+6"),
            ("b", "1500000.0"),
            ("c", "0.00000123"),
            ("d", "0.00000123"),
            ("e5", "5.0e-324"),
            ("fm", "1.7976931348623157e+308"),
            ("g", "-2.5e-10"),
            ("h", "0.0"),
            ("i2", "-1.5"),
            ("j", "12345678901234567000.0"),
            ("k", "1.0"),
            ("l", "0"),
            ("m", "100.0"),
            ("n", "9007199254740992.0"),
            ("u", "0.0"),
            ("c2", "0.0"),
            ("d2", "0.0"),
            ("e6", "-0.01"),
        ];
        assert_eq!(got, pairs(&expected));
    }

    #[test]
    fn strings_and_escapes() {
        let mut got = json(
            "{\"u\":\"\\u00e9t\\u00e9\",\"s\":\"\\ud83d\\ude00\",\"esc\":\"a\\\"b\\\\c\\n\\/d\",\
             \"raw\":\"été\",\"empty\":\"\",\"x\":\"\\x\",\"ctrl\":\"x\ty\",\"nul\":\"x\\u0000y\"}",
        );
        got.reverse();
        let expected = [
            ("u", "été"),
            ("s", "😀"),
            ("esc", "a\"b\\c\n/d"),
            ("raw", "été"),
            ("empty", ""),
            ("x", "\\x"),
            ("ctrl", "x\ty"),
            ("nul", "x\0y"),
        ];
        assert_eq!(got, pairs(&expected));
    }

    #[test]
    fn mochijson2_leniency() {
        assert_eq!(json(r#"{"a":["1",]}"#), pairs(&[("a", "1")]));
        assert_eq!(json(r#"{"a":"1",}"#), pairs(&[("a", "1")]));
        assert_eq!(json(r#"{"a":["1",]  ,}"#), pairs(&[("a", "1")]));
        assert_eq!(json("  \n {\"a\" : \"ws\" } \n "), pairs(&[("a", "ws")]));
    }

    #[test]
    fn invalid_json_fails() {
        let bad: &[&[u8]] = &[
            br#"{"a":"#,
            br#"{"a":"1"} x"#,
            br#"{"a":01}"#,
            br#"{"a":-}"#,
            br#"{"a":1.}"#,
            br#"{"a":2.}"#,
            br#"{"a":.5}"#,
            br#"{"a":+1}"#,
            br#"{"a":1e}"#,
            b"{'a':'1'}",
            br#"[,]"#,
            br#"{,}"#,
            br#"["1",,"2"]"#,
            br#"{"a":"1",,"b":"2"}"#,
            br#"{"a":"1" "b":"2"}"#,
            br#"["1" "2"]"#,
            br#"{"a" "b"}"#,
            br#"{"a":"\u00e"}"#,
            br#"{"a":"\ud800x"}"#,
            br#"{"a":"\udc00"}"#,
            "\u{feff}{\"a\":\"bom\"}".as_bytes(),
            br#"{"a":NaN}"#,
            br#"{"a":tru}"#,
            br#"{"a":TRUE}"#,
            br#"{"a":1e400}"#,
            br#"{"a":1.0E400}"#,
            b"",
            b"\t\r\n{\"a\":\"ws2\"}\x0b",
            br#"{"a":"1"}{"b":"2"}"#,
            b"{\"a\":\"x\xff\xfey\"}",
            b"{\"a\":\"\xe9t\xe9\"}",
            b"{\"\xff\":\"v\"}",
        ];
        for body in bad {
            assert!(failed(body), "{}", String::from_utf8_lossy(body));
        }
    }

    #[test]
    fn stock_extractor_by_media_type() {
        let e = StockExtractor;
        let text = |name: &str, v: &str| vec![(name.to_owned(), v.to_owned())];
        assert_eq!(
            e.extract("application/json; charset=utf-8", br#"{"a":"p"}"#),
            Ok(text("a", "p"))
        );
        assert_eq!(
            e.extract("application/json;charset=utf-8", br#"{"a":"p"}"#),
            Ok(text("a", "p"))
        );
        assert_eq!(
            e.extract("text/plain", b"hello world"),
            Ok(text("text", "hello world"))
        );
        assert_eq!(
            e.extract("text/plain; charset=utf-8", "héllo".as_bytes()),
            Ok(text("text", "héllo"))
        );
        assert_eq!(e.extract("text/plain", b""), Ok(text("text", "")));
        assert_eq!(
            e.extract("text/plain", b"a\nb  "),
            Ok(text("text", "a\nb  "))
        );
        assert_eq!(e.extract("text/plain", b"x\0y"), Ok(text("text", "x\0y")));
        assert!(matches!(
            e.extract("text/plain", b"x\xffy"),
            Err(ExtractError::Refused(_))
        ));
        for noop in [
            "application/x-erlang-binary",
            "application/octet-stream",
            "foo/bar",
            "text/json",
        ] {
            assert_eq!(e.extract(noop, br#"{"a":"1"}"#), Ok(Vec::new()), "{noop}");
        }
        for unsupported in ["application/xml", "text/xml", "application/riak_counter"] {
            assert!(matches!(
                e.extract(unsupported, b"<a/>"),
                Err(ExtractError::Unsupported(_))
            ));
        }
        assert!(matches!(
            e.extract("application/json", b"{"),
            Err(ExtractError::Failed(_))
        ));
    }

    struct Fixed;

    impl Extractor for Fixed {
        fn extract(&self, _: &str, _: &[u8]) -> Result<Vec<(String, String)>, ExtractError> {
            Ok(vec![("detail".to_owned(), "1".to_owned())])
        }
    }

    #[test]
    fn extractors_override_one_media_type() {
        assert!(!Extractors::stock().is_registered("application/x-erlang-binary"));
        let e = Extractors::stock().with("application/x-erlang-binary", Arc::new(Fixed));
        assert!(e.is_registered("application/x-erlang-binary"));
        assert!(e.is_registered("application/json"));
        assert!(!e.is_registered("application/json; charset=utf-8"));
        assert_eq!(
            e.extract("application/x-erlang-binary", b"\x83"),
            Ok(vec![("detail".into(), "1".into())])
        );
        assert_eq!(
            e.extract("text/plain", b"t"),
            Ok(vec![("text".into(), "t".into())])
        );
    }
}
