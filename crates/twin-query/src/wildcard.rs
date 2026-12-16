//! Lucene's `WildcardQuery` patterns: `*` is any run of characters, `?` exactly
//! one character, a backslash makes the next character literal.

/// A pattern cut at its `*`s. With no `*` there is one part, matched whole.
#[derive(Debug)]
pub struct Wildcard {
    parts: Vec<Part>,
}

#[derive(Debug)]
enum Part {
    Literal(String),
    /// Contains `?`, written `None`.
    Mixed(Vec<Option<char>>),
}

impl Part {
    fn from_items(items: Vec<Option<char>>) -> Part {
        if items.iter().all(Option::is_some) {
            Part::Literal(items.into_iter().flatten().collect())
        } else {
            Part::Mixed(items)
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Part::Literal(s) if s.is_empty())
    }

    /// Bytes taken if `s` starts with this part.
    fn match_start(&self, s: &str) -> Option<usize> {
        match self {
            Part::Literal(l) => s.starts_with(l.as_str()).then_some(l.len()),
            Part::Mixed(items) => {
                let mut chars = s.char_indices();
                for item in items {
                    let (_, c) = chars.next()?;
                    if item.is_some_and(|i| i != c) {
                        return None;
                    }
                }
                Some(chars.next().map_or(s.len(), |(i, _)| i))
            }
        }
    }

    /// Bytes taken if `s` ends with this part.
    fn match_end(&self, s: &str) -> Option<usize> {
        match self {
            Part::Literal(l) => s.ends_with(l.as_str()).then_some(l.len()),
            Part::Mixed(items) => {
                let mut chars = s.char_indices().rev();
                let mut start = s.len();
                for item in items.iter().rev() {
                    let (i, c) = chars.next()?;
                    if item.is_some_and(|it| it != c) {
                        return None;
                    }
                    start = i;
                }
                Some(s.len() - start)
            }
        }
    }

    /// End of the leftmost occurrence in `s`, in bytes.
    fn find(&self, s: &str) -> Option<usize> {
        match self {
            Part::Literal(l) => s.find(l.as_str()).map(|i| i + l.len()),
            Part::Mixed(_) => s
                .char_indices()
                .map(|(i, _)| i)
                .chain([s.len()])
                .find_map(|i| self.match_start(&s[i..]).map(|n| i + n)),
        }
    }
}

impl Wildcard {
    pub fn new(raw: &str) -> Wildcard {
        let mut parts = Vec::new();
        let mut items = Vec::new();
        let mut chars = raw.chars();
        while let Some(c) = chars.next() {
            match c {
                '*' => parts.push(Part::from_items(std::mem::take(&mut items))),
                '?' => items.push(None),
                '\\' => items.push(Some(chars.next().unwrap_or('\\'))),
                c => items.push(Some(c)),
            }
        }
        parts.push(Part::from_items(items));
        Wildcard { parts }
    }

    /// True for `*`, `**`...: every term matches.
    pub fn matches_everything(&self) -> bool {
        self.parts.len() > 1 && self.parts.iter().all(Part::is_empty)
    }

    pub fn matches(&self, s: &str) -> bool {
        let (first, rest) = self.parts.split_first().expect("at least one part");
        let Some((last, middle)) = rest.split_last() else {
            return first.match_start(s) == Some(s.len());
        };
        let Some(head) = first.match_start(s) else {
            return false;
        };
        let s = &s[head..];
        let Some(tail) = last.match_end(s) else {
            return false;
        };
        let mut window = &s[..s.len() - tail];
        for part in middle {
            match part.find(window) {
                Some(end) => window = &window[end..],
                None => return false,
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Wildcard;

    #[test]
    fn patterns() {
        let m = |p: &str, s: &str| Wildcard::new(p).matches(s);
        assert!(m("*", ""));
        assert!(m("*k*", "k1"));
        assert!(!m("*k*", "K5"));
        assert!(m("k?", "k1"));
        assert!(!m("k?", "k10"));
        assert!(m("a\\*b*", "a*bc"));
        assert!(!m("a\\*b*", "axbc"));
        assert!(m("*\\?*", "a*b?c"));
        assert!(m("?b", "ab"));
        assert!(m("*Ünï*", "Élodie Ünïcode"));
        assert!(m("É?odie*", "Élodie Ünïcode"));
        assert!(m("a*b*c", "abc"));
        assert!(!m("ab*bc", "abc"));
        assert!(m("ab*bc", "abbc"));
        assert!(m("*a?c*", "xxabyyadcz"));
        assert!(m("sold?out", "sold out"));
        assert!(m("*?", "x"));
        assert!(!m("*?", ""));
        assert!(Wildcard::new("**").matches_everything());
        assert!(!Wildcard::new("*?").matches_everything());
    }
}
