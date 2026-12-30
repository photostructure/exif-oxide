//! Value comparison logic for ExifTool compatibility
//!
//! A value matches only when it equals ExifTool's exactly, number text
//! included. Both tools' JSON is parsed with [`parse_json_exact`], which keeps
//! each number token's text, so `1.00` and `1.0` differ and a number differs
//! from a string with the same text. [`same_data_different_format`] only
//! labels a difference for the report; every difference still fails.

use serde_json::Value;

/// True when the (normalized) values are identical.
pub fn values_match_semantically(expected: &Value, actual: &Value) -> bool {
    expected == actual
}

/// Label a difference: true when both values are the same number written
/// differently (`0.820` vs `0.82`, `8.0` vs `8`), or one is a number and the
/// other a string of the same number (`4` vs `"4"`). The report calls these
/// ValueFormatMismatch; the label never turns a difference into a match.
pub fn same_data_different_format(expected: &Value, actual: &Value) -> bool {
    let same_number =
        |a: &str, b: &str| matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(x), Ok(y)) if x == y);
    match (number_text(expected), number_text(actual)) {
        (Some(a), Some(b)) => same_number(a, b),
        (Some(n), None) => actual.as_str().is_some_and(|s| same_number(n, s)),
        (None, Some(n)) => expected.as_str().is_some_and(|s| same_number(s, n)),
        (None, None) => false,
    }
}

// parse_json_exact encodes a number token `1.00` as the string "\0" + "1.00".
// JSON forbids a raw NUL inside a string, so a real string can only begin with
// one through the escape `\u0000`; such strings get "\0S" + their text, which
// no number's encoding starts with (a number starts with '-' or a digit).
const NUL: char = '\u{0}';
const REAL_STRING_MARK: char = 'S';

/// The token text of a number parsed by [`parse_json_exact`].
pub fn number_text(value: &Value) -> Option<&str> {
    let text = value.as_str()?.strip_prefix(NUL)?;
    (!text.starts_with(REAL_STRING_MARK)).then_some(text)
}

/// The text of a string parsed by [`parse_json_exact`] (undoing its marking of
/// strings that begin with NUL).
fn string_text(encoded: &str) -> &str {
    encoded
        .strip_prefix(NUL)
        .and_then(|rest| rest.strip_prefix(REAL_STRING_MARK))
        .unwrap_or(encoded)
}

/// Parse JSON, keeping each number token's text (see the encoding note above).
/// Plain serde_json parses `1.00` and `1.0` to the same f64, which would hide a
/// rendering difference from the comparison. Errors on invalid JSON, including
/// a malformed number such as `14e` or an unquoted key such as `{1:2}`: the
/// text is validated as printed, before numbers are re-encoded.
pub fn parse_json_exact(text: &str) -> Result<Value, String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).map_err(|e| e.to_string())?;
    let mut out = String::with_capacity(text.len() + 64);
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '"' {
            out.push('"');
            if text[i + 1..].starts_with("\\u0000") {
                out.push_str("\\u0000");
                out.push(REAL_STRING_MARK);
            }
            // Copy the string body and its closing quote.
            while let Some((_, s)) = chars.next() {
                out.push(s);
                match s {
                    '\\' => {
                        if let Some((_, escaped)) = chars.next() {
                            out.push(escaped);
                        }
                    }
                    '"' => break,
                    _ => {}
                }
            }
        } else if c == '-' || c.is_ascii_digit() {
            let mut end = i + c.len_utf8();
            while let Some(&(j, next)) = chars.peek() {
                if next.is_ascii_digit() || matches!(next, '.' | 'e' | 'E' | '+' | '-') {
                    end = j + next.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            out.push_str("\"\\u0000");
            out.push_str(&text[i..end]);
            out.push('"');
        } else {
            out.push(c);
        }
    }
    serde_json::from_str(&out).map_err(|e| e.to_string())
}

/// Render a value parsed by [`parse_json_exact`] back to the JSON its tool
/// printed: numbers as their token text, strings quoted. Object keys come out
/// sorted (serde_json's map order), not in the tool's order.
pub fn exact_json_text(value: &Value) -> String {
    match value {
        Value::String(s) => match number_text(value) {
            Some(number) => number.to_string(),
            None => Value::String(string_text(s).to_string()).to_string(),
        },
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(exact_json_text).collect();
            format!("[{}]", items.join(","))
        }
        Value::Object(map) => {
            let fields: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    let key = Value::String(string_text(k).to_string()).to_string();
                    format!("{key}:{}", exact_json_text(v))
                })
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Value {
        parse_json_exact(text).unwrap()
    }

    #[test]
    fn number_text_survives_parsing() {
        let a = parse(r#"{"x": 1.00, "y": [0.820, -3e5], "s": "1.00"}"#);
        let b = parse(r#"{"x": 1.0, "y": [0.82, -3e5], "s": "1.00"}"#);
        assert_ne!(a["x"], b["x"]);
        assert_ne!(a["y"][0], b["y"][0]);
        assert_eq!(a["y"][1], b["y"][1]);
        assert_eq!(number_text(&a["x"]), Some("1.00"));
        assert_eq!(number_text(&a["s"]), None);
    }

    #[test]
    fn number_and_numeric_string_differ() {
        assert_ne!(parse(r#"{"x": 1}"#)["x"], parse(r#"{"x": "1"}"#)["x"]);
    }

    /// A real string that begins with NUL must not collide with a number's
    /// encoding: "\u0000160" (a string) vs 160 (a number).
    #[test]
    fn nul_prefixed_string_and_number_differ() {
        let string = parse(r#"{"x": "\u0000160"}"#);
        let number = parse(r#"{"x": 160}"#);
        assert_ne!(string["x"], number["x"]);
        assert_eq!(number_text(&string["x"]), None);
        assert_eq!(exact_json_text(&string["x"]), r#""\u0000160""#);
    }

    #[test]
    fn escaped_quotes_and_digits_inside_strings_are_left_alone() {
        let v = parse(r#"{"x": "a\"1\\", "y": 2}"#);
        assert_eq!(v["x"], Value::String("a\"1\\".to_string()));
        assert_eq!(number_text(&v["y"]), Some("2"));
    }

    #[test]
    fn unquoted_keys_are_rejected() {
        assert!(parse_json_exact("{1:2}").is_err());
        assert!(parse_json_exact(r#"{"SourceFile": "x", 1: 2}"#).is_err());
    }

    #[test]
    fn malformed_numbers_are_rejected() {
        for bad in ["14e", "01", "1.", "-", "1e+", ".5", "1.2.3", "--1"] {
            assert!(
                parse_json_exact(&format!(r#"{{"x": {bad}}}"#)).is_err(),
                "{bad} must not parse"
            );
        }
        for good in ["0", "-0", "14", "1.00", "-3e5", "2.5E-3", "1e+2"] {
            assert!(
                parse_json_exact(&format!(r#"{{"x": {good}}}"#)).is_ok(),
                "{good} must parse"
            );
        }
    }

    #[test]
    fn exact_json_text_round_trips() {
        let text = r#"{"a":1.00,"b":"x","c":[0.820,true,null],"d":{"e":-3e5}}"#;
        assert_eq!(exact_json_text(&parse(text)), text);
    }

    #[test]
    fn labels_same_number_written_differently() {
        let v = parse(r#"{"a": 0.820, "b": 0.82, "c": "0.82", "d": 0.83, "e": "x"}"#);
        assert!(same_data_different_format(&v["a"], &v["b"]));
        assert!(same_data_different_format(&v["a"], &v["c"]));
        assert!(same_data_different_format(&v["c"], &v["a"]));
        assert!(!same_data_different_format(&v["a"], &v["d"]));
        assert!(!same_data_different_format(&v["a"], &v["e"]));
    }
}
