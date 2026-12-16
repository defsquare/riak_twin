//! Solr 4.10's own copy of Lucene's classic query parser (`QueryParser.jj`),
//! with the default operator `OR` and no default field. Each clause is compiled
//! as soon as it is read, so type errors come in the same order as in Solr.

use crate::SearchError;
use crate::node::{Node, Pred};
use crate::wildcard::Wildcard;
use std::ops::Bound;
use twin_model::{FieldType, Schema};

/// Parentheses deeper than this are refused (Solr would overflow its stack).
const MAX_DEPTH: usize = 100;

pub struct Parser<'a> {
    q: &'a str,
    lex: Lexer<'a>,
    schema: &'a Schema,
    now_ms: i64,
    max_clauses: usize,
    depth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok<'a> {
    And,
    Or,
    Not,
    Plus,
    Minus,
    /// `+`, `-` or `!` followed by a space: a term of its own.
    BareOper(&'a str),
    LParen,
    RParen,
    Colon,
    Star,
    Carat,
    /// Between the quotes, escapes kept.
    Quoted(&'a str),
    Term(&'a str),
    /// With its final `*`.
    Prefix(&'a str),
    Wild(&'a str),
    Regex,
    Fuzzy,
    RangeStart {
        inclusive: bool,
    },
    LocalParams,
    Eof,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RangeTok<'a> {
    To,
    End { inclusive: bool },
    Quoted(&'a str),
    Goop(&'a str),
    Eof,
}

#[derive(Clone, Copy)]
struct Lexer<'a> {
    src: &'a str,
    pos: usize,
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{3000}')
}

/// Characters that may start a term (besides an escape).
fn is_term_start(c: char) -> bool {
    !is_space(c)
        && !matches!(
            c,
            '+' | '-'
                | '!'
                | '('
                | ')'
                | ':'
                | '^'
                | '['
                | ']'
                | '"'
                | '{'
                | '}'
                | '~'
                | '*'
                | '?'
                | '\\'
                | '/'
        )
}

/// Characters allowed after the first one. Solr's grammar adds `/` and `!` to
/// Lucene's `-` and `+`.
fn is_term_char(c: char) -> bool {
    is_term_start(c) || matches!(c, '-' | '+' | '/' | '!')
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek_char(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn lexical_error(&self) -> SearchError {
        let found = match self.peek_char() {
            Some(c) => format!("\"{c}\""),
            None => "<EOF>".into(),
        };
        SearchError::bad_request(format!(
            "Lexical error at line 1, column {}.  Encountered: {found}",
            self.src[..self.pos].chars().count() + 1
        ))
    }

    fn skip_spaces(&mut self) {
        let skipped = self.rest().len() - self.rest().trim_start_matches(is_space).len();
        self.pos += skipped;
    }

    /// Length in bytes of the longest word starting here (a `TERM`,
    /// `PREFIXTERM` or `WILDTERM`), and whether it holds an unescaped wildcard.
    fn word_len(&self) -> Result<(usize, bool), SearchError> {
        let rest = self.rest();
        let mut chars = rest.char_indices().peekable();
        let mut wild = false;
        let mut first = true;
        while let Some(&(i, c)) = chars.peek() {
            let ok = match c {
                '\\' => {
                    chars.next();
                    if chars.peek().is_none() {
                        return Err(Lexer {
                            pos: self.pos + rest.len(),
                            ..*self
                        }
                        .lexical_error());
                    }
                    true
                }
                '*' | '?' => {
                    wild = true;
                    true
                }
                c if first => is_term_start(c),
                c => is_term_char(c),
            };
            if !ok {
                return Ok((i, wild));
            }
            chars.next();
            first = false;
        }
        Ok((rest.len(), wild))
    }

    fn next(&mut self) -> Result<Tok<'a>, SearchError> {
        self.skip_spaces();
        let rest = self.rest();
        let Some(c) = rest.chars().next() else {
            return Ok(Tok::Eof);
        };
        let one = |lex: &mut Self, t| {
            lex.pos += c.len_utf8();
            Ok(t)
        };
        match c {
            '+' | '-' | '!' => {
                if rest[1..].starts_with(is_space) {
                    let n = 1 + rest[1..].chars().next().unwrap().len_utf8();
                    self.pos += n;
                    return Ok(Tok::BareOper(&rest[..1]));
                }
                return one(
                    self,
                    [Tok::Plus, Tok::Minus, Tok::Not]["+-!".find(c).unwrap()],
                );
            }
            '(' => return one(self, Tok::LParen),
            ')' => return one(self, Tok::RParen),
            ':' => return one(self, Tok::Colon),
            '^' => return one(self, Tok::Carat),
            '[' => return one(self, Tok::RangeStart { inclusive: true }),
            '{' if rest.starts_with("{!") => return Ok(Tok::LocalParams),
            '{' => return one(self, Tok::RangeStart { inclusive: false }),
            '~' => return Ok(Tok::Fuzzy),
            '"' => {
                let mut chars = rest.char_indices().skip(1);
                while let Some((i, c)) = chars.next() {
                    match c {
                        '"' => {
                            self.pos += i + 1;
                            return Ok(Tok::Quoted(&rest[1..i]));
                        }
                        '\\' => {
                            chars.next();
                        }
                        _ => {}
                    }
                }
                self.pos += rest.len();
                return Err(self.lexical_error());
            }
            '/' => {
                let mut chars = rest.char_indices().skip(1);
                while let Some((i, c)) = chars.next() {
                    match c {
                        '/' => {
                            self.pos += i + 1;
                            return Ok(Tok::Regex);
                        }
                        '\\' => {
                            chars.next();
                        }
                        _ => {}
                    }
                }
                self.pos += rest.len();
                return Err(self.lexical_error());
            }
            _ => {}
        }
        let (len, wild) = self.word_len()?;
        if len == 0 {
            return Err(self.lexical_error());
        }
        let word = &rest[..len];
        self.pos += len;
        Ok(match word {
            "AND" | "&&" => Tok::And,
            "OR" | "||" => Tok::Or,
            "NOT" => Tok::Not,
            "*" => Tok::Star,
            _ if !wild => Tok::Term(word),
            _ if !word.starts_with(['*', '?'])
                && first_wildcard(word) == Some(len - 1)
                && word.ends_with('*') =>
            {
                Tok::Prefix(word)
            }
            _ => Tok::Wild(word),
        })
    }

    fn next_range(&mut self) -> Result<RangeTok<'a>, SearchError> {
        // Only a space ends a bound; other white space is part of it unless alone.
        loop {
            let rest = self.rest();
            let goop = rest.find([' ', ']', '}']).unwrap_or(rest.len());
            match rest.chars().next() {
                None => return Ok(RangeTok::Eof),
                Some(c) if is_space(c) && (c == ' ' || goop == c.len_utf8()) => {
                    self.pos += c.len_utf8();
                }
                Some(']') => {
                    self.pos += 1;
                    return Ok(RangeTok::End { inclusive: true });
                }
                Some('}') => {
                    self.pos += 1;
                    return Ok(RangeTok::End { inclusive: false });
                }
                Some(_) if goop == 2 && rest.starts_with("TO") => {
                    self.pos += 2;
                    return Ok(RangeTok::To);
                }
                Some('"') if quoted_range_len(rest).is_some_and(|q| q >= goop) => {
                    let q = quoted_range_len(rest).unwrap();
                    self.pos += q;
                    return Ok(RangeTok::Quoted(&rest[1..q - 1]));
                }
                Some(_) => {
                    self.pos += goop;
                    return Ok(RangeTok::Goop(&rest[..goop]));
                }
            }
        }
    }

    /// The `NUMBER` after `^`, with nothing in between.
    fn boost(&mut self) -> Result<(), SearchError> {
        let rest = self.rest();
        let int = rest.bytes().take_while(u8::is_ascii_digit).count();
        if int == 0 {
            return Err(self.lexical_error());
        }
        let mut len = int;
        if rest[int..].starts_with('.') {
            let frac = rest[int + 1..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            if frac > 0 {
                len += 1 + frac;
            }
        }
        self.pos += len;
        Ok(())
    }
}

/// Byte index of the first unescaped `*` or `?`.
fn first_wildcard(word: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in word.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '*' | '?' => return Some(i),
            _ => {}
        }
    }
    None
}

/// `RANGE_QUOTED: "\"" (~["\""] | "\\\"")+ "\""`, longest match: an escaped
/// quote may close the token or continue it.
fn quoted_range_len(rest: &str) -> Option<usize> {
    let b = rest.as_bytes();
    let mut end = None;
    for i in 1..b.len() {
        if b[i] == b'"' {
            if i >= 2 {
                end = Some(i + 1);
            }
            if !(i >= 2 && b[i - 1] == b'\\') {
                break;
            }
        }
    }
    end
}

/// Lucene's `discardEscapeChar`: drops backslashes, reads `\uXXXX`.
fn unescape(s: &str) -> Result<String, SearchError> {
    let syntax =
        |m: &str| SearchError::bad_request(format!("org.apache.solr.search.SyntaxError: {m}"));
    if !s.contains('\\') {
        return Ok(s.to_owned());
    }
    let mut units: Vec<u16> = Vec::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u16; 2];
            units.extend_from_slice(c.encode_utf16(&mut buf));
            continue;
        }
        match chars.next() {
            None => return Err(syntax("Term can not end with escape character.")),
            Some('u') => {
                let mut code = 0u16;
                for _ in 0..4 {
                    let h = chars
                        .next()
                        .ok_or_else(|| syntax("Truncated unicode escape sequence."))?;
                    let d = h.to_digit(16).ok_or_else(|| {
                        syntax(&format!(
                            "Non-hex character in Unicode escape sequence: {h}"
                        ))
                    })?;
                    code = code * 16 + d as u16;
                }
                units.push(code);
            }
            Some(c) => {
                let mut buf = [0u16; 2];
                units.extend_from_slice(c.encode_utf16(&mut buf));
            }
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

#[derive(Clone, Copy, PartialEq)]
enum Conj {
    None,
    And,
    Or,
}

#[derive(Clone, Copy, PartialEq)]
enum Modifier {
    None,
    Required,
    Forbidden,
}

#[derive(Clone, Copy, PartialEq)]
enum Occur {
    Must,
    Should,
    MustNot,
}

fn not_implemented(what: &str) -> SearchError {
    SearchError::bad_request(format!("not implemented by the twin: {what}"))
}

fn no_field() -> SearchError {
    SearchError::bad_request(
        "no field name specified in query and no default specified via 'df' param",
    )
}

impl<'a> Parser<'a> {
    pub fn new(q: &'a str, schema: &'a Schema, now_ms: i64, max_clauses: usize) -> Self {
        Parser {
            q,
            lex: Lexer { src: q, pos: 0 },
            schema,
            now_ms,
            max_clauses,
            depth: 0,
        }
    }

    /// `TopLevelQuery`. A query of forbidden clauses only is Solr's special
    /// case: it matches every document but those.
    pub fn parse(mut self) -> Result<Node, SearchError> {
        let mut node = self.query(None)?;
        if self.peek()? != Tok::Eof {
            return Err(self.unexpected());
        }
        if let Node::Bool {
            must,
            should,
            must_not,
        } = &mut node
            && must.is_empty()
            && should.is_empty()
            && !must_not.is_empty()
        {
            must.push(Node::All);
        }
        Ok(node.simplify())
    }

    fn syntax(&self, detail: &str) -> SearchError {
        SearchError::bad_request(format!(
            "org.apache.solr.search.SyntaxError: Cannot parse '{}': {detail}",
            self.q
        ))
    }

    fn unexpected(&self) -> SearchError {
        let mut lex = self.lex;
        lex.skip_spaces();
        let start = lex.pos;
        let col = self.q[..start].chars().count();
        match lex.next() {
            Ok(Tok::Eof) => self.syntax(&format!("Encountered \"<EOF>\" at line 1, column {col}.")),
            Ok(_) => self.syntax(&format!(
                "Encountered \"{}\" at line 1, column {col}.",
                &self.q[start..lex.pos]
            )),
            Err(e) => self.syntax(&e.msg),
        }
    }

    fn peek(&self) -> Result<Tok<'a>, SearchError> {
        {
            let mut lex = self.lex;
            lex.next()
        }
        .map_err(|e| self.syntax(&e.msg))
    }

    fn bump(&mut self) -> Result<Tok<'a>, SearchError> {
        let mut lex = self.lex;
        let tok = lex.next().map_err(|e| self.syntax(&e.msg))?;
        self.lex = lex;
        Ok(tok)
    }

    fn modifier(&mut self) -> Result<Modifier, SearchError> {
        let modifier = match self.peek()? {
            Tok::Plus => Modifier::Required,
            Tok::Minus | Tok::Not => Modifier::Forbidden,
            _ => return Ok(Modifier::None),
        };
        self.bump()?;
        Ok(modifier)
    }

    /// `Query`: clauses joined by conjunctions, made required, optional or
    /// forbidden by `addClause` with the default operator `OR`.
    fn query(&mut self, field: Option<&str>) -> Result<Node, SearchError> {
        let mut clauses: Vec<(Occur, Node)> = Vec::new();
        let mut conj = Conj::None;
        let mut first_unmodified = false;
        loop {
            let modifier = self.modifier()?;
            let node = self.clause(field)?;
            if clauses.is_empty() {
                first_unmodified = modifier == Modifier::None;
            }
            if conj == Conj::And
                && let Some(last) = clauses.last_mut()
                && last.0 != Occur::MustNot
            {
                last.0 = Occur::Must;
            }
            let occur = match modifier {
                Modifier::Forbidden => Occur::MustNot,
                Modifier::Required => Occur::Must,
                Modifier::None if conj == Conj::And => Occur::Must,
                Modifier::None => Occur::Should,
            };
            clauses.push((occur, node));
            conj = match self.peek()? {
                Tok::And => Conj::And,
                Tok::Or => Conj::Or,
                Tok::Plus
                | Tok::Minus
                | Tok::Not
                | Tok::BareOper(_)
                | Tok::LParen
                | Tok::Star
                | Tok::Quoted(_)
                | Tok::Term(_)
                | Tok::Prefix(_)
                | Tok::Wild(_)
                | Tok::Regex
                | Tok::RangeStart { .. }
                | Tok::LocalParams => Conj::None,
                _ => break,
            };
            if conj != Conj::None {
                self.bump()?;
            }
        }
        if clauses.len() == 1 && first_unmodified {
            return Ok(clauses.pop().unwrap().1);
        }
        if clauses.len() > self.max_clauses {
            return Err(self.syntax("too many boolean clauses"));
        }
        let (mut must, mut should, mut must_not) = (Vec::new(), Vec::new(), Vec::new());
        for (occur, node) in clauses {
            match occur {
                Occur::Must => must.push(node),
                Occur::Should => should.push(node),
                Occur::MustNot => must_not.push(node),
            }
        }
        Ok(Node::Bool {
            must,
            should,
            must_not,
        })
    }

    /// `Clause`: an optional `field:`, then a term or a parenthesised query.
    fn clause(&mut self, field: Option<&str>) -> Result<Node, SearchError> {
        let mut own_field = None;
        let mut ahead = self.lex;
        let first = ahead.next();
        if let Ok(tok @ (Tok::Term(_) | Tok::Star)) = first
            && ahead.next() == Ok(Tok::Colon)
        {
            own_field = Some(match tok {
                Tok::Term(name) => unescape(name)?,
                _ => "*".to_owned(),
            });
            self.lex = ahead;
        }
        let field = own_field.as_deref().or(field);
        match self.peek()? {
            Tok::LParen => {
                self.bump()?;
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return Err(not_implemented(&format!(
                        "parentheses nested deeper than {MAX_DEPTH}"
                    )));
                }
                let node = self.query(field)?;
                self.depth -= 1;
                if self.peek()? != Tok::RParen {
                    return Err(self.unexpected());
                }
                self.bump()?;
                self.optional_boost()?;
                Ok(node)
            }
            Tok::LocalParams => Err(not_implemented("local parameters {!...}")),
            _ => self.term(field),
        }
    }

    fn optional_boost(&mut self) -> Result<(), SearchError> {
        if self.peek()? == Tok::Carat {
            self.bump()?;
            self.lex.boost().map_err(|e| self.syntax(&e.msg))?;
        }
        Ok(())
    }

    fn fuzzy_and_boost(&mut self) -> Result<(), SearchError> {
        if self.peek()? == Tok::Fuzzy {
            return Err(not_implemented("fuzzy and proximity searches (~)"));
        }
        self.optional_boost()?;
        if self.peek()? == Tok::Fuzzy {
            return Err(not_implemented("fuzzy and proximity searches (~)"));
        }
        Ok(())
    }

    /// `Term`: a word, a quoted value or a range, with an optional boost.
    fn term(&mut self, field: Option<&str>) -> Result<Node, SearchError> {
        let tok = self.peek()?;
        match tok {
            Tok::Term(_)
            | Tok::Star
            | Tok::Prefix(_)
            | Tok::Wild(_)
            | Tok::Regex
            | Tok::BareOper(_) => {
                self.bump()?;
                self.fuzzy_and_boost()?;
                match tok {
                    Tok::Term(t) | Tok::BareOper(t) => self.field_query(field, &unescape(t)?),
                    Tok::Star => self.wildcard_query(field, "*"),
                    Tok::Wild(w) => self.wildcard_query(field, w),
                    Tok::Prefix(p) => self.prefix_query(field, &unescape(&p[..p.len() - 1])?),
                    _ => Err(not_implemented("regular expressions (/.../)")),
                }
            }
            Tok::Quoted(text) => {
                self.bump()?;
                self.fuzzy_and_boost()?;
                self.field_query(field, &unescape(text)?)
            }
            Tok::RangeStart { inclusive: lo_inc } => {
                self.bump()?;
                let lo = self.range_bound()?;
                let mut next = self.lex.next_range().map_err(|e| self.syntax(&e.msg))?;
                if next == RangeTok::To {
                    next = self.lex.next_range().map_err(|e| self.syntax(&e.msg))?;
                }
                let hi = self.bound_of(next)?;
                let RangeTok::End { inclusive: hi_inc } =
                    self.lex.next_range().map_err(|e| self.syntax(&e.msg))?
                else {
                    return Err(self.syntax(
                        "Encountered unexpected token in range: expecting \"]\" or \"}\".",
                    ));
                };
                self.optional_boost()?;
                self.range_query(field, lo, hi, lo_inc, hi_inc)
            }
            _ => Err(self.unexpected()),
        }
    }

    fn range_bound(&mut self) -> Result<Option<String>, SearchError> {
        let tok = self.lex.next_range().map_err(|e| self.syntax(&e.msg))?;
        self.bound_of(tok)
    }

    /// `None` is an open end: a bare `*`, not a quoted one.
    fn bound_of(&self, tok: RangeTok<'a>) -> Result<Option<String>, SearchError> {
        match tok {
            RangeTok::Goop("*") => Ok(None),
            RangeTok::Goop(g) | RangeTok::Quoted(g) => unescape(g).map(Some),
            _ => Err(self.syntax("Encountered unexpected token in range: expecting a bound.")),
        }
    }

    /// The type of a field, `None` if the schema does not define it. Fields
    /// that are not indexed never match, like `ignored` ones.
    fn resolve(&self, field: Option<&str>) -> Result<Option<FieldType>, SearchError> {
        let field = field.ok_or_else(no_field)?;
        if field == "_query_" || field == "_val_" {
            return Err(not_implemented(&format!("the magic field {field}")));
        }
        Ok(self
            .schema
            .field(field)
            .map(|d| if d.indexed { d.ty } else { FieldType::Ignored }))
    }

    fn node(field: &str, pred: Pred) -> Node {
        Node::Field {
            name: field.into(),
            pred,
        }
    }

    /// A term or quoted value: `getFieldQuery`.
    fn field_query(&self, field: Option<&str>, text: &str) -> Result<Node, SearchError> {
        let ty = self.resolve(field)?;
        let field = field.unwrap();
        let pred = match ty {
            None | Some(FieldType::Ignored) => return Ok(Node::Nothing),
            Some(FieldType::Str) => Pred::StrEq(text.into()),
            Some(FieldType::Int) => {
                let i = twin_index::parse_int(text)
                    .ok_or_else(|| SearchError::bad_request(format!("Invalid Number: {text}")))?;
                Pred::Int(i.into(), i.into())
            }
            Some(FieldType::Date) => {
                let d = parse_date(text, self.now_ms)?;
                Pred::Date(d, d)
            }
            Some(FieldType::Bool) => {
                let t = twin_index::parse_bool(text);
                Pred::Bool { t, f: !t }
            }
        };
        Ok(Self::node(field, pred))
    }

    fn wildcard_query(&self, field: Option<&str>, raw: &str) -> Result<Node, SearchError> {
        if field.ok_or_else(no_field)? == "*" && raw == "*" {
            return Ok(Node::All);
        }
        let ty = self.typed(field)?;
        let field = field.unwrap();
        let w = Wildcard::new(raw);
        let pred = match ty {
            FieldType::Ignored => return Ok(Node::Nothing),
            _ if w.matches_everything() => Pred::Exists,
            FieldType::Str => Pred::StrWildcard(w),
            FieldType::Bool => Pred::Bool {
                t: w.matches("T"),
                f: w.matches("F"),
            },
            FieldType::Int | FieldType::Date => {
                return Err(not_implemented(&format!(
                    "wildcard {raw} on the non-string field {field}"
                )));
            }
        };
        Ok(Self::node(field, pred))
    }

    fn prefix_query(&self, field: Option<&str>, prefix: &str) -> Result<Node, SearchError> {
        let ty = self.typed(field)?;
        let field = field.unwrap();
        let pred = match ty {
            FieldType::Ignored => return Ok(Node::Nothing),
            _ if prefix.is_empty() => Pred::Exists,
            FieldType::Str => Pred::StrPrefix(prefix.into()),
            FieldType::Bool => Pred::Bool {
                t: "T".starts_with(prefix),
                f: "F".starts_with(prefix),
            },
            FieldType::Int | FieldType::Date => {
                return Err(not_implemented(&format!(
                    "prefix {prefix}* on the non-string field {field}"
                )));
            }
        };
        Ok(Self::node(field, pred))
    }

    /// Ranges and wildcards need a field the schema knows.
    fn typed(&self, field: Option<&str>) -> Result<FieldType, SearchError> {
        let ty = self.resolve(field)?;
        ty.ok_or_else(|| SearchError::bad_request(format!("undefined field {}", field.unwrap())))
    }

    fn range_query(
        &self,
        field: Option<&str>,
        lo: Option<String>,
        hi: Option<String>,
        lo_inc: bool,
        hi_inc: bool,
    ) -> Result<Node, SearchError> {
        let ty = self.typed(field)?;
        let field = field.unwrap();
        let pred = match ty {
            FieldType::Ignored => return Ok(Node::Nothing),
            FieldType::Str if lo.is_none() && hi.is_none() => Pred::Exists,
            FieldType::Str => {
                let bound = |b: Option<String>, inc: bool| match b {
                    None => Bound::Unbounded,
                    Some(s) if inc => Bound::Included(s.into_boxed_str()),
                    Some(s) => Bound::Excluded(s.into_boxed_str()),
                };
                Pred::StrRange(bound(lo, lo_inc), bound(hi, hi_inc))
            }
            FieldType::Int => {
                // A bad bound escapes Solr as a NumberFormatException: status 500.
                let parse = |b: &Option<String>| -> Result<Option<i64>, SearchError> {
                    b.as_deref()
                        .map(|s| {
                            twin_index::parse_int(s)
                                .map(i64::from)
                                .ok_or_else(|| SearchError {
                                    status: 500,
                                    msg: format!("For input string: \"{s}\""),
                                })
                        })
                        .transpose()
                };
                let (lo, hi) = (parse(&lo)?, parse(&hi)?);
                Pred::Int(
                    lo.map_or(i64::MIN, |l| if lo_inc { l } else { l + 1 }),
                    hi.map_or(i64::MAX, |h| if hi_inc { h } else { h - 1 }),
                )
            }
            FieldType::Date => {
                let parse = |b: &Option<String>| {
                    b.as_deref().map(|s| parse_date(s, self.now_ms)).transpose()
                };
                let (lo, hi) = (parse(&lo)?, parse(&hi)?);
                Pred::Date(
                    lo.map_or(i64::MIN, |l| if lo_inc { l } else { l + 1 }),
                    hi.map_or(i64::MAX, |h| if hi_inc { h } else { h - 1 }),
                )
            }
            FieldType::Bool => {
                let lo = lo.map(|s| if twin_index::parse_bool(&s) { "T" } else { "F" });
                let hi = hi.map(|s| if twin_index::parse_bool(&s) { "T" } else { "F" });
                let within = |term: &str| {
                    lo.is_none_or(|l| if lo_inc { term >= l } else { term > l })
                        && hi.is_none_or(|h| if hi_inc { term <= h } else { term < h })
                };
                Pred::Bool {
                    t: within("T"),
                    f: within("F"),
                }
            }
        };
        Ok(Self::node(field, pred))
    }
}

/// Solr's date or date math (`NOW-7DAY`), with Solr's messages, all 400.
pub(crate) fn parse_date(text: &str, now_ms: i64) -> Result<i64, SearchError> {
    twin_index::parse_date(text, now_ms).map_err(|e| SearchError::bad_request(e.0))
}
