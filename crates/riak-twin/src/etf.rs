//! Structural check of an Erlang external term, as `binary_to_term/1` of the
//! Erlang release Riak 2.2.3 runs on (R16) would accept it: no maps, no
//! OTP 19+ pid/port/reference tags. Bytes after the term are accepted, as R16 does.

/// True if `bytes` starts with a complete external term.
pub fn is_valid_term(bytes: &[u8]) -> bool {
    match bytes {
        // Compressed: rare enough to let `eetf` inflate and decode it.
        [131, 80, ..] => eetf::Term::decode(bytes).is_ok(),
        [131, rest @ ..] => Reader {
            bytes: rest,
            depth: 0,
        }
        .term()
        .is_some(),
        _ => false,
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    depth: u32,
}

/// Deeper nesting is refused rather than risking the stack. Erlang has no such
/// limit, but `term_to_binary` writes lists flat, so real values stay shallow.
const MAX_DEPTH: u32 = 1_000;

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.bytes.len() < n {
            return None;
        }
        let (head, tail) = self.bytes.split_at(n);
        self.bytes = tail;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<usize> {
        self.take(2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
    }

    fn u32(&mut self) -> Option<usize> {
        self.take(4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    /// Reads one term; `None` if it is cut short or not valid.
    fn term(&mut self) -> Option<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let tag = self.u8()?;
        match tag {
            97 => drop(self.take(1)?), // SMALL_INTEGER
            98 => drop(self.take(4)?), // INTEGER
            70 => drop(self.take(8)?), // NEW_FLOAT
            99 => self.float_ext()?,   // FLOAT (31-byte text)
            100 | 118 | 115 | 119 => self.atom_body(tag)?,
            104 => {
                let arity = self.u8()? as usize; // SMALL_TUPLE
                self.terms(arity)?;
            }
            105 => {
                let arity = self.u32()?; // LARGE_TUPLE
                self.terms(arity)?;
            }
            106 => {} // NIL
            107 => {
                let n = self.u16()?; // STRING (list of bytes)
                self.take(n)?;
            }
            108 => {
                let n = self.u32()?; // LIST, then its tail
                self.terms(n)?;
                self.term()?;
            }
            109 => {
                let n = self.u32()?; // BINARY
                self.take(n)?;
            }
            77 => {
                let n = self.u32()?; // BIT_BINARY
                let bits = self.u8()?;
                if !(1..=8).contains(&bits) || n == 0 {
                    return None;
                }
                self.take(n)?;
            }
            110 => {
                let n = self.u8()? as usize; // SMALL_BIG
                self.take(1 + n)?;
            }
            111 => {
                let n = self.u32()?; // LARGE_BIG
                self.take(1 + n)?;
            }
            103 => {
                self.atom()?; // PID
                self.take(9)?;
            }
            102 => {
                self.atom()?; // PORT
                self.take(5)?;
            }
            101 => {
                self.atom()?; // REFERENCE
                self.take(5)?;
            }
            114 => {
                let n = self.u16()?; // NEW_REFERENCE
                self.atom()?;
                self.take(1 + 4 * n)?;
            }
            113 => {
                self.atom()?; // EXPORT: module, function, arity
                self.atom()?;
                if self.u8()? != 97 {
                    return None;
                }
                self.take(1)?;
            }
            112 => {
                let size = self.u32()?; // NEW_FUN: size counts itself
                self.take(size.checked_sub(4)?)?;
            }
            117 => {
                let free = self.u32()?; // FUN: pid, module, index, uniq, free vars
                self.term()?;
                self.atom()?;
                self.term()?;
                self.term()?;
                self.terms(free)?;
            }
            _ => return None,
        }
        self.depth -= 1;
        Some(())
    }

    fn terms(&mut self, n: usize) -> Option<()> {
        for _ in 0..n {
            self.term()?;
        }
        Some(())
    }

    fn atom(&mut self) -> Option<()> {
        let tag = self.u8()?;
        self.atom_body(tag)
    }

    fn atom_body(&mut self, tag: u8) -> Option<()> {
        let n = match tag {
            100 | 118 => self.u16()?,
            115 | 119 => self.u8()? as usize,
            _ => return None,
        };
        let text = self.take(n)?;
        let chars = if tag == 118 || tag == 119 {
            std::str::from_utf8(text).ok()?.chars().count()
        } else {
            n
        };
        // Erlang's atom length limit.
        (chars <= 255).then_some(())
    }

    fn float_ext(&mut self) -> Option<()> {
        let text = self.take(31)?;
        let end = text.iter().position(|&b| b == 0).unwrap_or(31);
        let text = std::str::from_utf8(&text[..end]).ok()?;
        text.trim().parse::<f64>().ok().map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::is_valid_term;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Measured on Riak 2.2.3 with `PUT` and `application/x-erlang-binary`:
    /// 204 for these.
    #[test]
    fn accepted_by_riak() {
        for t in [
            "836101",
            "83610100",
            "836800",
            "8346400921fb54442d18",
            "83680161016102",
            "836e0100ff",
            "836d0000000361626300",
            "836d00000003616263",
            "836c0000000161016102",
            "836b00026162",
            "8367640003616263000000010000000200",
            "83720001640003616263000000000001",
            "83770161",
            "8376000161",
            "836a",
        ] {
            assert!(is_valid_term(&hex(t)), "{t}");
        }
    }

    /// And 500 for these.
    #[test]
    fn refused_by_riak() {
        for t in [
            "",
            "6101",
            "8368",
            "837601ff",
            "836401ff",
            "837400000000",
            "836c000000016101",
        ] {
            assert!(!is_valid_term(&hex(t)), "{t}");
        }
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let mut t = vec![131];
        t.extend(std::iter::repeat_n([104, 1], 1_000_000).flatten());
        t.push(106);
        assert!(!is_valid_term(&t));
    }
}
