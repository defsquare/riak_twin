//! Fields of an object stored as an Erlang term.
//!
//! Stock Riak extracts nothing from `application/x-erlang-binary`: a cluster
//! that searches such objects runs an extractor of its own, and there is no
//! standard one. These are the twin's rules; the README explains how to compare
//! them with those of a cluster. Only this file should need changes.
//!
//! - A map is a list of `{key, value}` pairs, with atom, binary or integer keys.
//! - Keys of nested maps are joined with `_`: `detail.depot.id` is searched as
//!   `detail_depot_id`.
//! - Atoms are indexed as their name: `detail_process:spray` finds `spray`.
//! - A list of maps gives each field once per element, under the same name. Two
//!   values for a single-valued field keep the document out of the index.
//! - Atoms that stand for "no value" are not indexed, so that `*:* -field:*`
//!   finds the objects without one: `nil`, or those of `--erlang-null`.
//! - Floats print as in JSON. Binaries that are not UTF-8 and tuples that are not
//!   pairs are left out. Values keep the order of the term.

use crate::extract::{ExtractError, Extractor, mochinum_digits};
use eetf::Term;

/// The content type of objects stored with `term_to_binary`.
pub const ERLANG_TERM: &str = "application/x-erlang-binary";

/// Extracts the fields of an Erlang term with the rules above.
pub struct FlatErlangExtractor {
    /// Atoms that mean "no value".
    null_atoms: Vec<String>,
}

impl FlatErlangExtractor {
    pub fn new(null_atoms: Vec<String>) -> Self {
        Self { null_atoms }
    }
}

impl FlatErlangExtractor {
    /// `name` is empty at the top, where plain values have no field to go to.
    fn walk(&self, name: &str, term: &Term, fields: &mut Vec<(String, String)>) {
        match term {
            // A map: Riak's Erlang has only lists of pairs.
            Term::List(list) => {
                for element in &list.elements {
                    match as_pair(element) {
                        Some((key, value)) if name.is_empty() => self.walk(&key, value, fields),
                        Some((key, value)) => self.walk(&format!("{name}_{key}"), value, fields),
                        None => self.walk(name, element, fields),
                    }
                }
            }
            // How a list of integers below 256 is encoded.
            Term::ByteList(list) if !name.is_empty() => {
                fields.extend(list.bytes.iter().map(|b| (name.to_owned(), b.to_string())));
            }
            _ if name.is_empty() => {}
            _ => fields.extend(self.scalar(term).map(|value| (name.to_owned(), value))),
        }
    }

    fn scalar(&self, term: &Term) -> Option<String> {
        match term {
            Term::Atom(atom) if self.null_atoms.contains(&atom.name) => None,
            Term::Atom(atom) => Some(atom.name.clone()),
            Term::Binary(binary) => String::from_utf8(binary.bytes.clone()).ok(),
            Term::FixInteger(n) => Some(n.value.to_string()),
            Term::BigInteger(n) => Some(n.value.to_string()),
            Term::Float(f) => Some(mochinum_digits(f.value)),
            _ => None,
        }
    }
}

impl Default for FlatErlangExtractor {
    fn default() -> Self {
        Self::new(vec!["nil".into()])
    }
}

impl Extractor for FlatErlangExtractor {
    fn extract(&self, _: &str, body: &[u8]) -> Result<Vec<(String, String)>, ExtractError> {
        let term = Term::decode(body)
            .map_err(|e| ExtractError::Failed(format!("not an Erlang term: {e}")))?;
        let mut fields = Vec::new();
        self.walk("", &term, &mut fields);
        Ok(fields)
    }
}

fn as_pair(term: &Term) -> Option<(String, &Term)> {
    let Term::Tuple(tuple) = term else {
        return None;
    };
    let [key, value] = tuple.elements.as_slice() else {
        return None;
    };
    let key = match key {
        Term::Atom(atom) => atom.name.clone(),
        Term::Binary(binary) => String::from_utf8(binary.bytes.clone()).ok()?,
        Term::FixInteger(n) => n.value.to_string(),
        _ => return None,
    };
    (!key.is_empty()).then_some((key, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eetf::{Atom, BigInteger, Binary, FixInteger, Float, List, Tuple};

    fn atom(name: &str) -> Term {
        Atom::from(name).into()
    }

    fn bin(text: &str) -> Term {
        Binary::from(text.as_bytes()).into()
    }

    fn int(n: i32) -> Term {
        FixInteger::from(n).into()
    }

    fn list(elements: Vec<Term>) -> Term {
        List::from(elements).into()
    }

    fn tuple(elements: Vec<Term>) -> Term {
        Tuple::from(elements).into()
    }

    fn map(pairs: Vec<(Term, Term)>) -> Term {
        list(pairs.into_iter().map(|(k, v)| tuple(vec![k, v])).collect())
    }

    fn fields(term: &Term) -> Vec<(String, String)> {
        let mut body = Vec::new();
        term.encode(&mut body).unwrap();
        FlatErlangExtractor::default()
            .extract(ERLANG_TERM, &body)
            .unwrap()
    }

    #[track_caller]
    fn check(term: Term, expected: &[(&str, &str)]) {
        let got = fields(&term);
        let got: Vec<_> = got.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn nested_keys_join_with_underscores() {
        // Atom keys outside, binary keys inside.
        let frame = map(vec![
            (atom("type"), bin("bike_frame_order")),
            (atom("received_date_int"), int(1_765_843_200)),
            (atom("repair"), map(vec![(atom("stage"), atom("pending"))])),
            (
                atom("detail"),
                map(vec![
                    (bin("depot"), map(vec![(bin("id"), bin("100"))])),
                    (bin("public_status"), map(vec![(atom("id"), bin("stage1"))])),
                    (
                        bin("frame"),
                        map(vec![
                            (bin("paints"), list(vec![bin("red"), bin("gold")])),
                            (bin("accepts_variant"), atom("true")),
                            (bin("grade"), atom("nil")),
                        ]),
                    ),
                    (bin("papers"), list(vec![])),
                    (bin("options"), list(vec![])),
                ]),
            ),
        ]);
        check(
            frame,
            &[
                ("type", "bike_frame_order"),
                ("received_date_int", "1765843200"),
                ("repair_stage", "pending"),
                ("detail_depot_id", "100"),
                ("detail_public_status_id", "stage1"),
                ("detail_frame_paints", "red"),
                ("detail_frame_paints", "gold"),
                ("detail_frame_accepts_variant", "true"),
            ],
        );
    }

    #[test]
    fn a_list_of_maps_repeats_the_field() {
        let log = |from: &str, id: &str| {
            map(vec![
                (atom("from"), atom(from)),
                (atom("params"), map(vec![(bin("user_id"), bin(id))])),
            ])
        };
        check(
            map(vec![(
                atom("step_log"),
                list(vec![log("init", "u1"), log("pending", "u2")]),
            )]),
            &[
                ("step_log_from", "init"),
                ("step_log_params_user_id", "u1"),
                ("step_log_from", "pending"),
                ("step_log_params_user_id", "u2"),
            ],
        );
    }

    #[test]
    fn scalars() {
        check(
            map(vec![
                (bin("a"), atom("false")),
                (bin("b"), int(-5)),
                (
                    bin("c"),
                    BigInteger::from(12_345_678_901_234_567_890_u64).into(),
                ),
                (bin("d"), Float::try_from(1.5).unwrap().into()),
                (bin("e"), bin("")),
                (bin("f"), bin("été")),
                (bin("g"), Binary::from(vec![0xff, 0xfe]).into()),
                (bin("h"), tuple(vec![bin("x"), bin("y"), bin("z")])),
                (int(7), bin("seven")),
                // One byte each: Erlang encodes this list as a string.
                (
                    bin("i"),
                    Term::ByteList(eetf::ByteList::from(vec![100, 200])),
                ),
                (bin("j"), list(vec![int(100), int(2000)])),
            ]),
            &[
                ("a", "false"),
                ("b", "-5"),
                ("c", "12345678901234567890"),
                ("d", "1.5"),
                ("e", ""),
                ("f", "été"),
                ("7", "seven"),
                ("i", "100"),
                ("i", "200"),
                ("j", "100"),
                ("j", "2000"),
            ],
        );
    }

    #[test]
    fn null_atoms_are_chosen() {
        let term = map(vec![(bin("a"), atom("nil")), (bin("b"), atom("none"))]);
        check(term.clone(), &[("b", "none")]);
        let mut body = Vec::new();
        term.encode(&mut body).unwrap();
        let extractor = FlatErlangExtractor::new(vec!["none".into()]);
        assert_eq!(
            extractor.extract(ERLANG_TERM, &body).unwrap(),
            [("a".to_owned(), "nil".to_owned())]
        );
    }

    #[test]
    fn values_without_a_name_give_nothing() {
        for term in [int(3), bin("x"), atom("y"), list(vec![bin("id1")])] {
            check(term, &[]);
        }
    }

    #[test]
    fn not_a_term() {
        for body in [&b""[..], b"{}", b"\x83", b"\x83h\x02a\x01"] {
            assert!(matches!(
                FlatErlangExtractor::default().extract(ERLANG_TERM, body),
                Err(ExtractError::Failed(_))
            ));
        }
    }
}
