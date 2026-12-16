//! Field values as Solr 4.10 parses them, at index time and in queries.
//!
//! Dates follow Java's lenient `SimpleDateFormat` in UTC with the proleptic
//! Gregorian calendar. Solr switches to the Julian calendar before 1582-10-15,
//! so dates earlier than that differ from Solr's by a few days.

use twin_model::{FieldType, Value};

/// The message Solr gives for a value it cannot parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ValueError(pub String);

/// Parses `text` as a value of type `ty`. `now_ms` is what `NOW` means in a date.
/// An `Ignored` field keeps the text: it is never stored or searched.
pub fn parse_value(text: &str, ty: FieldType, now_ms: i64) -> Result<Value, ValueError> {
    Ok(match ty {
        FieldType::Str | FieldType::Ignored => Value::Str(text.into()),
        FieldType::Bool => Value::Bool(parse_bool(text)),
        FieldType::Int => Value::Int(
            parse_int(text).ok_or_else(|| ValueError(format!("For input string: \"{text}\"")))?,
        ),
        FieldType::Date => Value::Date(parse_date(text, now_ms)?),
    })
}

/// `solr.BoolField`: true if the text starts with `t`, `T` or `1`, false
/// otherwise, the empty string included. Never an error.
pub fn parse_bool(text: &str) -> bool {
    matches!(text.chars().next(), Some('t' | 'T' | '1'))
}

/// Java's `Integer.parseInt`: an optional `+` or `-`, then decimal digits of
/// any script of the Basic Multilingual Plane. No spaces, no fraction.
pub fn parse_int(text: &str) -> Option<i32> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut n: i64 = 0;
    for c in digits.chars() {
        n = n * 10 + i64::from(java_digit(c)?);
        if n > 1 << 31 {
            return None;
        }
    }
    i32::try_from(if negative { -n } else { n }).ok()
}

/// Java's `Character.digit(c, 10)` for a UTF-16 unit: the `Nd` characters of
/// Unicode 6.2 (Java 8) in the Basic Multilingual Plane.
fn java_digit(c: char) -> Option<u32> {
    const ZEROS: [u32; 35] = [
        0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66,
        0x0CE6, 0x0D66, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0,
        0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xAA50,
        0xABF0, 0xFF10,
    ];
    let c = c as u32;
    let i = ZEROS.partition_point(|&z| z <= c).checked_sub(1)?;
    let d = c - ZEROS[i];
    (d < 10).then_some(d)
}

/// Solr's `DateField.parseMath`: `NOW` or a date ending with `Z`, followed
/// by optional date math (`+1DAY`, `/HOUR`, `-7DAYS/DAY`...). Returns
/// milliseconds since the epoch.
pub fn parse_date(text: &str, now_ms: i64) -> Result<i64, ValueError> {
    let (base, math) = if let Some(math) = text.strip_prefix("NOW") {
        (now_ms, math)
    } else {
        match text.find('Z') {
            Some(z) if z > 0 => {
                let base = parse_iso(&text[..=z]).ok_or_else(|| {
                    ValueError(format!("Invalid Date in Date Math String:'{text}'"))
                })?;
                (base, &text[z + 1..])
            }
            _ => return Err(ValueError(format!("Invalid Date String:'{text}'"))),
        }
    };
    if math.is_empty() {
        return Ok(base);
    }
    apply_math(base, math).ok_or_else(|| ValueError(format!("Invalid Date Math String:'{text}'")))
}

/// `yyyy-MM-dd'T'HH:mm:ss` parsed leniently, then optional milliseconds after
/// a `.`. Anything after the seconds or the milliseconds is ignored.
fn parse_iso(text: &str) -> Option<i64> {
    let mut p = Cursor {
        chars: text.chars().collect(),
        pos: 0,
    };
    let year = p.date_number()?;
    p.literal('-')?;
    let month = p.date_number()?;
    p.literal('-')?;
    let day = p.date_number()?;
    p.literal('T')?;
    let hour = p.date_number()?;
    p.literal(':')?;
    let minute = p.date_number()?;
    p.literal(':')?;
    let second = p.date_number()?;
    let millis = p.millis();

    let year = year.checked_add((month - 1).div_euclid(12))?;
    let month = (month - 1).rem_euclid(12) + 1;
    let days = days_from_civil(year, month, 1).checked_add(day - 1)?;
    let seconds = ((days.checked_mul(24)? + hour) * 60 + minute) * 60 + second;
    seconds.checked_mul(1000)?.checked_add(millis)
}

struct Cursor {
    chars: Vec<char>,
    pos: usize,
}

impl Cursor {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn literal(&mut self, c: char) -> Option<()> {
        (self.peek()? == c).then(|| self.pos += 1)
    }

    /// A numeric field of `SimpleDateFormat`: spaces and tabs skipped, an
    /// optional `-`, then as many digits as there are.
    fn date_number(&mut self) -> Option<i64> {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.pos += 1;
        }
        let negative = self.peek() == Some('-');
        if negative {
            self.pos += 1;
        }
        let start = self.pos;
        let mut n: i64 = 0;
        while let Some(d) = self.peek().and_then(java_digit) {
            // Larger values are meaningless in a date; Java would wrap them.
            n = n
                .checked_mul(10)?
                .checked_add(i64::from(d))
                .filter(|n| *n < 1 << 31)?;
            self.pos += 1;
        }
        (self.pos > start).then_some(if negative { -n } else { n })
    }

    /// Solr's `ISO8601CanonicalDateFormat`: after a `.` that is not the last
    /// character, an integer with an optional `-` and `,` grouping, scaled by
    /// the number of characters read and truncated. Zero if there is none.
    fn millis(&mut self) -> i64 {
        if self.peek() != Some('.') || self.pos + 2 > self.chars.len() {
            return 0;
        }
        let start = self.pos + 1;
        let mut i = start;
        let negative = self.chars.get(i) == Some(&'-');
        if negative {
            i += 1;
        }
        let mut n = 0f64;
        let mut digits = 0;
        while let Some(&c) = self.chars.get(i) {
            if let Some(d) = java_digit(c) {
                n = n * 10.0 + f64::from(d);
                digits += 1;
            } else if c != ',' || digits == 0 {
                break;
            }
            i += 1;
        }
        if digits == 0 {
            return 0;
        }
        // A trailing `,` is not part of the number.
        while self.chars[i - 1] == ',' {
            i -= 1;
        }
        let n = if negative { -n } else { n };
        let scale = 3 - (i - start) as i32;
        (n * 10f64.powi(scale)) as i64
    }
}

/// Solr's `DateMathParser`: commands `+N UNIT`, `-N UNIT` and `/UNIT`, units
/// in upper case only.
fn apply_math(ms: i64, math: &str) -> Option<i64> {
    let tokens = math_tokens(math);
    let mut t = DateTime::from_ms(ms);
    let mut i = 0;
    while i < tokens.len() {
        let mut command = tokens[i].chars();
        let (Some(command), None) = (command.next(), command.next()) else {
            return None;
        };
        i += 1;
        match command {
            '/' => {
                t.round(unit(tokens.get(i)?)?)?;
                i += 1;
            }
            '+' | '-' => {
                let n = i64::from(parse_int(tokens.get(i)?)?);
                let unit = unit(tokens.get(i + 1)?)?;
                t.add(if command == '-' { -n } else { n }, unit)?;
                i += 2;
            }
            _ => return None,
        }
    }
    t.to_ms()
}

/// Java's `math.split("\\b|(?<=\\d)(?=\\D)")`.
fn math_tokens(math: &str) -> Vec<&str> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (i, c) in math.char_indices() {
        if let Some(p) = prev
            && (is_word(p) != is_word(c) || (p.is_ascii_digit() && !c.is_ascii_digit()))
        {
            tokens.push(&math[start..i]);
            start = i;
        }
        prev = Some(c);
    }
    tokens.push(&math[start..]);
    tokens
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Unit {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Milli,
}

fn unit(name: &str) -> Option<Unit> {
    Some(match name {
        "YEAR" | "YEARS" => Unit::Year,
        "MONTH" | "MONTHS" => Unit::Month,
        "DAY" | "DAYS" | "DATE" => Unit::Day,
        "HOUR" | "HOURS" => Unit::Hour,
        "MINUTE" | "MINUTES" => Unit::Minute,
        "SECOND" | "SECONDS" => Unit::Second,
        "MILLI" | "MILLIS" | "MILLISECOND" | "MILLISECONDS" => Unit::Milli,
        _ => return None,
    })
}

/// A UTC date split in calendar fields; the time of day is in milliseconds.
struct DateTime {
    year: i64,
    month: i64,
    day: i64,
    time: i64,
}

const DAY_MS: i64 = 86_400_000;

impl DateTime {
    fn from_ms(ms: i64) -> Self {
        let (year, month, day) = civil_from_days(ms.div_euclid(DAY_MS));
        DateTime {
            year,
            month,
            day,
            time: ms.rem_euclid(DAY_MS),
        }
    }

    fn to_ms(&self) -> Option<i64> {
        days_from_civil(self.year, self.month, self.day)
            .checked_mul(DAY_MS)?
            .checked_add(self.time)
    }

    fn set_ms(&mut self, ms: i64) {
        *self = DateTime::from_ms(ms);
    }

    /// `Calendar.add`: years and months keep the day, clamped to the length
    /// of the new month; smaller units move the instant.
    fn add(&mut self, n: i64, unit: Unit) -> Option<()> {
        let step = match unit {
            Unit::Year => return self.add_months(n.checked_mul(12)?),
            Unit::Month => return self.add_months(n),
            Unit::Day => DAY_MS,
            Unit::Hour => 3_600_000,
            Unit::Minute => 60_000,
            Unit::Second => 1000,
            Unit::Milli => 1,
        };
        let ms = self.to_ms()?.checked_add(n.checked_mul(step)?)?;
        self.set_ms(ms);
        Some(())
    }

    fn add_months(&mut self, n: i64) -> Option<()> {
        let months = self
            .year
            .checked_mul(12)?
            .checked_add(self.month - 1)?
            .checked_add(n)?;
        self.year = months.div_euclid(12);
        self.month = months.rem_euclid(12) + 1;
        self.day = self.day.min(days_in_month(self.year, self.month));
        Some(())
    }

    /// Rounding down to a unit. Solr cannot round to milliseconds.
    fn round(&mut self, unit: Unit) -> Option<()> {
        match unit {
            Unit::Year => (self.month, self.day, self.time) = (1, 1, 0),
            Unit::Month => (self.day, self.time) = (1, 0),
            Unit::Day => self.time = 0,
            Unit::Hour => self.time -= self.time % 3_600_000,
            Unit::Minute => self.time -= self.time % 60_000,
            Unit::Second => self.time -= self.time % 1000,
            Unit::Milli => return None,
        }
        Some(())
    }
}

/// Formats a date as Solr returns it: `2026-01-01T10:00:00Z`, with the
/// milliseconds when not zero, trailing zeros dropped (`...00.5Z`). Years
/// before 1 are printed as Java prints years of the BC era (0 is `0001`).
pub fn format_date(ms: i64) -> String {
    let t = DateTime::from_ms(ms);
    let year = if t.year <= 0 { 1 - t.year } else { t.year };
    let seconds = t.time / 1000;
    let mut s = format!(
        "{year:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        t.month,
        t.day,
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    let millis = t.time % 1000;
    if millis != 0 {
        let fraction = format!(".{millis:03}");
        s.push_str(fraction.trim_end_matches('0'));
    }
    s.push('Z');
    s
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-15T10:23:32.045Z, the time of the measurements.
    const NOW: i64 = 1_797_330_212_045;

    fn date(text: &str) -> Option<String> {
        parse_date(text, NOW).ok().map(format_date)
    }

    #[test]
    fn booleans_by_first_character() {
        for t in ["true", "True", "TRUE", "t", "T", "1", "tomato"] {
            assert!(parse_bool(t), "{t}");
        }
        for f in ["false", "F", "f", "0", "2", "yes", "on", "", " true"] {
            assert!(!parse_bool(f), "{f}");
        }
    }

    #[test]
    fn ints_as_java_parse_int() {
        let ok = [
            ("1", 1),
            ("-1", -1),
            ("+1", 1),
            ("007", 7),
            ("-0", 0),
            ("2147483647", i32::MAX),
            ("-2147483648", i32::MIN),
            ("\u{661}\u{662}", 12),
            ("\u{ff11}\u{ff12}", 12),
            ("\u{966}", 0),
            ("\u{e51}", 1),
            ("00000000000000000001", 1),
        ];
        for (text, n) in ok {
            assert_eq!(parse_int(text), Some(n), "{text}");
        }
        let bad = [
            "",
            " 1",
            "1 ",
            "1.0",
            "1e3",
            "2147483648",
            "-2147483649",
            "0x10",
            "--1",
            "+",
            "-",
            "\u{1d7ce}",
            "\u{19da}",
        ];
        for text in bad {
            assert_eq!(parse_int(text), None, "{text}");
        }
        assert_eq!(
            parse_value("", FieldType::Int, NOW).unwrap_err().0,
            "For input string: \"\""
        );
    }

    #[test]
    fn dates_accepted_by_solr() {
        let cases = [
            ("2026-01-01T00:00:00Z", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00.1Z", "2026-01-01T00:00:00.1Z"),
            ("2026-01-01T00:00:00.123Z", "2026-01-01T00:00:00.123Z"),
            ("2026-01-01T00:00:00.1234Z", "2026-01-01T00:00:00.123Z"),
            ("2026-01-01T00:00:00.9999Z", "2026-01-01T00:00:00.999Z"),
            ("2026-01-01T00:00:00.123456789Z", "2026-01-01T00:00:00.123Z"),
            (
                "2026-01-01T00:00:00.12345678901234567890Z",
                "2026-01-01T00:00:00.123Z",
            ),
            ("2026-01-01T00:00:00.05Z", "2026-01-01T00:00:00.05Z"),
            ("2026-01-01T00:00:00.0005Z", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00.000Z", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00.Z", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00.1,234Z", "2026-01-01T00:00:00.012Z"),
            ("2026-01-01T00:00:00.-5Z", "2025-12-31T23:59:59.95Z"),
            ("2026-01-01T00:00:00.+5Z", "2026-01-01T00:00:00Z"),
            ("NOW", "2026-12-15T10:23:32.045Z"),
            ("NOW/DAY", "2026-12-15T00:00:00Z"),
            ("NOW+1MILLI", "2026-12-15T10:23:32.046Z"),
            ("2026-01-01T00:00:00Z+1DAY", "2026-01-02T00:00:00Z"),
            ("2026-01-01T00:00:00Z/DAY", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00Z+1DAY+2HOURS", "2026-01-02T02:00:00Z"),
            ("2026-01-31T00:00:00Z+1MONTH", "2026-02-28T00:00:00Z"),
            ("2026-01-01T00:00:00Z-1YEARS/MONTH", "2025-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00Z+1DATE", "2026-01-02T00:00:00Z"),
            (
                "2026-01-01T00:00:00Z+1MILLISECONDS",
                "2026-01-01T00:00:00.001Z",
            ),
            ("2026-01-01T00:00:00Z/HOURS", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00.1Z+1SECOND", "2026-01-01T00:00:01.1Z"),
            ("2026-01-01T00:00:00Z+01DAY", "2026-01-02T00:00:00Z"),
            ("2026-01-01T00:00:00Z+0DAY", "2026-01-01T00:00:00Z"),
            // Lenient fields: overflow rolls over, no padding needed.
            ("2026-1-1T0:0:0Z", "2026-01-01T00:00:00Z"),
            ("2026-1-01T00:00:00.000Z", "2026-01-01T00:00:00Z"),
            ("26-01-01T00:00:00Z", "0026-01-01T00:00:00Z"),
            ("002026-01-01T00:00:00Z", "2026-01-01T00:00:00Z"),
            ("10000-01-01T00:00:00Z", "10000-01-01T00:00:00Z"),
            ("2026-02-30T00:00:00Z", "2026-03-02T00:00:00Z"),
            ("2026-13-01T00:00:00Z", "2027-01-01T00:00:00Z"),
            ("2026-00-01T00:00:00Z", "2025-12-01T00:00:00Z"),
            ("2026-01-01T24:00:00Z", "2026-01-02T00:00:00Z"),
            ("2026-01-01T99:00:00Z", "2026-01-05T03:00:00Z"),
            ("2026-01-01T00:00:60Z", "2026-01-01T00:01:00Z"),
            ("2026-01-01T00:00:007Z", "2026-01-01T00:00:07Z"),
            ("2026-01-01T-1:00:00Z", "2025-12-31T23:00:00Z"),
            ("0000-01-01T00:00:00Z", "0001-01-01T00:00:00Z"),
            ("-0001-01-01T00:00:00Z", "0002-01-01T00:00:00Z"),
            ("1000-01-01T00:00:00Z", "1000-01-01T00:00:00Z"),
            ("1970-01-01T00:00:00Z", "1970-01-01T00:00:00Z"),
            ("\u{662}026-01-01T00:00:00Z", "2026-01-01T00:00:00Z"),
            // Leading spaces are skipped, what follows the seconds up to `Z` ignored.
            (" 2026-01-01T00:00:00Z", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00junkZ", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00+01:00Z", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00 Z", "2026-01-01T00:00:00Z"),
            ("2026-01-01T00:00:00:00Z", "2026-01-01T00:00:00Z"),
        ];
        for (text, expected) in cases {
            assert_eq!(date(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn dates_refused_by_solr() {
        let cases = [
            (
                "2026-01-01T00:00:00",
                "Invalid Date String:'2026-01-01T00:00:00'",
            ),
            ("2026-01-01", "Invalid Date String:'2026-01-01'"),
            ("", "Invalid Date String:''"),
            ("Z", "Invalid Date String:'Z'"),
            (
                "2026-01-01T00:00:00z",
                "Invalid Date String:'2026-01-01T00:00:00z'",
            ),
            (
                "2026-01-01T00:00Z",
                "Invalid Date in Date Math String:'2026-01-01T00:00Z'",
            ),
            (
                "2026-01-01t00:00:00Z",
                "Invalid Date in Date Math String:'2026-01-01t00:00:00Z'",
            ),
            (
                "2026-01-01 00:00:00Z",
                "Invalid Date in Date Math String:'2026-01-01 00:00:00Z'",
            ),
            (
                "+2026-01-01T00:00:00Z",
                "Invalid Date in Date Math String:'+2026-01-01T00:00:00Z'",
            ),
            (".-5Z", "Invalid Date in Date Math String:'.-5Z'"),
            ("NOW+1day", "Invalid Date Math String:'NOW+1day'"),
            ("NOW+1WEEK", "Invalid Date Math String:'NOW+1WEEK'"),
            ("NOW/MILLI", "Invalid Date Math String:'NOW/MILLI'"),
            ("NOWJUNK", "Invalid Date Math String:'NOWJUNK'"),
            (
                "2026-01-01T00:00:00ZZ",
                "Invalid Date Math String:'2026-01-01T00:00:00ZZ'",
            ),
            (
                "2026-01-01T00:00:00Zjunk",
                "Invalid Date Math String:'2026-01-01T00:00:00Zjunk'",
            ),
            (
                "2026-01-01T00:00:00Z ",
                "Invalid Date Math String:'2026-01-01T00:00:00Z '",
            ),
            (
                "2026-01-01T00:00:00Z+ 1DAY",
                "Invalid Date Math String:'2026-01-01T00:00:00Z+ 1DAY'",
            ),
            (
                "2026-01-01T00:00:00Z+-1DAY",
                "Invalid Date Math String:'2026-01-01T00:00:00Z+-1DAY'",
            ),
            (
                "2026-01-01T00:00:00Z+1.5DAY",
                "Invalid Date Math String:'2026-01-01T00:00:00Z+1.5DAY'",
            ),
            (
                "2026-01-01T00:00:00Z+99999999999DAY",
                "Invalid Date Math String:'2026-01-01T00:00:00Z+99999999999DAY'",
            ),
            (
                "2026-01-01T00:00:00Z+1DAY/",
                "Invalid Date Math String:'2026-01-01T00:00:00Z+1DAY/'",
            ),
            (
                "2026-01-01T00:00:00Z1DAY",
                "Invalid Date Math String:'2026-01-01T00:00:00Z1DAY'",
            ),
        ];
        for (text, message) in cases {
            assert_eq!(
                parse_date(text, NOW),
                Err(ValueError(message.into())),
                "{text}"
            );
        }
    }

    #[test]
    fn date_math_by_calendar() {
        assert_eq!(
            date("2024-02-29T00:00:00Z+1YEAR").as_deref(),
            Some("2025-02-28T00:00:00Z")
        );
        assert_eq!(
            date("2026-03-31T00:00:00Z-1MONTH").as_deref(),
            Some("2026-02-28T00:00:00Z")
        );
        assert_eq!(
            date("2026-05-17T13:14:15.5Z/YEAR").as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        assert_eq!(
            date("2026-05-17T13:14:15.5Z/MONTH").as_deref(),
            Some("2026-05-01T00:00:00Z")
        );
        assert_eq!(
            date("2026-05-17T13:14:15.5Z/MINUTE").as_deref(),
            Some("2026-05-17T13:14:00Z")
        );
        assert_eq!(
            date("2026-05-17T13:14:15.5Z/SECOND").as_deref(),
            Some("2026-05-17T13:14:15Z")
        );
        assert_eq!(
            date("NOW-7DAY").as_deref(),
            Some("2026-12-08T10:23:32.045Z")
        );
        assert_eq!(
            date("NOW-30MINUTES").as_deref(),
            Some("2026-12-15T09:53:32.045Z")
        );
    }

    #[test]
    fn calendar_round_trip() {
        for days in [-800_000, -719_468, -1, 0, 1, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(format_date(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_date(-1), "1969-12-31T23:59:59.999Z");
    }
}
