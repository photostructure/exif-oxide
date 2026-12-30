//! Perl data as the extractor dumped it, and its JSON decoding.
//!
//! These are the values Perl holds in ExifTool's tables, not the engine's
//! runtime scalar (`crate::perl`, task T2): ported code converts a `PerlData`
//! into a runtime scalar when it reads one. The JSON encoding is described at
//! the top of `engine/extract/extract_tables.pl`.

use std::cmp::Ordering;
use std::fmt;

use serde_json::Value;

/// A Perl string: the bytes Perl stores and its UTF-8 flag.
///
/// Without the flag each byte is one character (0-255). With it, `bytes` is
/// the UTF-8 encoding of the characters, as Perl stores them internally.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PerlStr {
    bytes: Box<[u8]>,
    utf8: bool,
}

impl PerlStr {
    /// A byte string (no UTF-8 flag).
    pub fn from_bytes(bytes: &[u8]) -> Self {
        PerlStr {
            bytes: bytes.into(),
            utf8: false,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Whether Perl's UTF-8 flag is set.
    pub fn is_utf8(&self) -> bool {
        self.utf8
    }

    /// The text, when it is UTF-8 flagged or plain ASCII.
    pub fn to_str(&self) -> Option<&str> {
        if self.utf8 || self.bytes.is_ascii() {
            // UTF-8 flagged strings are built from Rust strings, so they are valid.
            std::str::from_utf8(&self.bytes).ok()
        } else {
            None
        }
    }

    /// The string's characters, as Perl sees them.
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        let (latin1, utf8) = if self.utf8 {
            (
                None,
                Some(
                    std::str::from_utf8(&self.bytes)
                        .expect("UTF-8 flagged string")
                        .chars(),
                ),
            )
        } else {
            (Some(self.bytes.iter().map(|&b| char::from(b))), None)
        };
        latin1
            .into_iter()
            .flatten()
            .chain(utf8.into_iter().flatten())
    }

    /// Perl's `cmp`: compares characters by code point.
    pub fn perl_cmp(&self, other: &PerlStr) -> Ordering {
        if !self.utf8 && !other.utf8 {
            return self.bytes.cmp(&other.bytes);
        }
        self.chars().cmp(other.chars())
    }

    /// A hash key: Perl hash keys are character strings, stored without the
    /// UTF-8 flag when every character fits in a byte.
    fn key_from_json(text: &str) -> Self {
        match latin1_bytes(text) {
            Some(bytes) => PerlStr {
                bytes: bytes.into(),
                utf8: false,
            },
            None => PerlStr {
                bytes: text.as_bytes().into(),
                utf8: true,
            },
        }
    }
}

impl fmt::Debug for PerlStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text: String = self.chars().collect();
        if self.utf8 {
            write!(f, "utf8{text:?}")
        } else {
            write!(f, "{text:?}")
        }
    }
}

/// A Perl code reference: a named sub, or an anonymous sub identified by the
/// file (relative to ExifTool's `lib`) and the line of its first statement.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CodeRef {
    Named(Box<str>),
    Anon { file: Box<str>, line: u32 },
}

/// A Perl hash, keys sorted by code point (Perl's `sort keys` order; Perl
/// itself keeps no order).
#[derive(Debug, PartialEq)]
pub struct PerlHash(Box<[(PerlStr, PerlData)]>);

impl PerlHash {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value under a byte-string key.
    pub fn get(&self, key: &[u8]) -> Option<&PerlData> {
        self.get_key(&PerlStr::from_bytes(key))
    }

    /// The value under a key. A UTF-8 flagged key whose characters all fit in
    /// a byte finds the same entry as its byte-string form, as in Perl.
    pub fn get_key(&self, key: &PerlStr) -> Option<&PerlData> {
        let canonical;
        let key = if key.utf8 {
            canonical = PerlStr::key_from_json(key.to_str().expect("UTF-8 flagged string"));
            &canonical
        } else {
            key
        };
        self.0
            .binary_search_by(|(k, _)| k.perl_cmp(key))
            .ok()
            .map(|i| &self.0[i].1)
    }

    /// Entries in Perl's `sort keys` order.
    pub fn iter(&self) -> impl Iterator<Item = (&PerlStr, &PerlData)> {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

/// A Perl array.
#[derive(Debug, PartialEq)]
pub struct PerlArray(Box<[PerlData]>);

impl PerlArray {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&PerlData> {
        self.0.get(index)
    }

    pub fn iter(&self) -> impl Iterator<Item = &PerlData> {
        self.0.iter()
    }
}

/// A value from ExifTool's tables.
///
/// `Array` and `Hash` are anonymous array and hash references (`[...]`,
/// `{...}`), or a package variable's contents. `Ref` is a reference to a
/// package variable or to a hash or array that more than one place refers
/// to; [`PerlData::follow`] returns the referenced value, and the same id
/// always yields the same `&'static` value, so pointer identity matches Perl's
/// reference identity.
#[derive(Debug, PartialEq)]
pub enum PerlData {
    Undef,
    Int(i64),
    Float(f64),
    Str(PerlStr),
    Array(PerlArray),
    Hash(PerlHash),
    ScalarRef(Box<PerlData>),
    Code(CodeRef),
    Regexp {
        pattern: PerlStr,
        flags: Box<str>,
    },
    /// A glob value, such as `*main::STDOUT`.
    Glob(Box<str>),
    /// A reference to a glob, such as `\*STDOUT`.
    GlobRef(Box<str>),
    Ref(Box<str>),
}

impl PerlData {
    /// This value, or for a `Ref`, the value it refers to.
    pub fn follow(&self) -> &PerlData {
        match self {
            PerlData::Ref(id) => super::resolve(id),
            other => other,
        }
    }

    pub fn as_str(&self) -> Option<&PerlStr> {
        match self {
            PerlData::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            PerlData::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_code(&self) -> Option<&CodeRef> {
        match self {
            PerlData::Code(c) => Some(c),
            _ => None,
        }
    }

    /// The hash, following a `Ref`.
    pub fn as_hash(&self) -> Option<&PerlHash> {
        match self.follow() {
            PerlData::Hash(h) => Some(h),
            _ => None,
        }
    }

    /// The array, following a `Ref`.
    pub fn as_array(&self) -> Option<&PerlArray> {
        match self.follow() {
            PerlData::Array(a) => Some(a),
            _ => None,
        }
    }

    /// Decode one value from the extractor's JSON encoding.
    pub(super) fn from_json(value: &Value) -> Result<PerlData, String> {
        Ok(match value {
            Value::Null => PerlData::Undef,
            Value::Bool(b) => return Err(format!("JSON boolean {b} has no Perl encoding")),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    PerlData::Int(i)
                } else if n.is_f64() {
                    PerlData::Float(n.as_f64().expect("f64"))
                } else {
                    return Err(format!("integer {n} is outside the signed 64-bit range"));
                }
            }
            Value::String(s) => PerlData::Str(byte_string(s)?),
            Value::Array(items) => PerlData::Array(PerlArray(
                items
                    .iter()
                    .map(PerlData::from_json)
                    .collect::<Result<_, _>>()?,
            )),
            Value::Object(map) => {
                if let Some((tag, inner)) = special_tag(map) {
                    return special_from_json(tag, inner);
                }
                let mut pairs = Vec::with_capacity(map.len());
                for (key, v) in map {
                    // A Perl key starting with "@" is written with one more "@".
                    let key = match key.strip_prefix('@') {
                        Some(rest) if rest.starts_with('@') => rest,
                        Some(_) => {
                            return Err(format!(
                                "hash key {key:?} is neither escaped nor a special value"
                            ))
                        }
                        None => key.as_str(),
                    };
                    pairs.push((PerlStr::key_from_json(key), PerlData::from_json(v)?));
                }
                pairs.sort_by(|a, b| a.0.perl_cmp(&b.0));
                PerlData::Hash(PerlHash(pairs.into()))
            }
        })
    }
}

/// `{"@tag": value}`: one key starting with a single "@".
fn special_tag(map: &serde_json::Map<String, Value>) -> Option<(&str, &Value)> {
    if map.len() != 1 {
        return None;
    }
    let (key, value) = map.iter().next()?;
    (key.starts_with('@') && !key.starts_with("@@")).then_some((key.as_str(), value))
}

fn special_from_json(tag: &str, inner: &Value) -> Result<PerlData, String> {
    let text = |v: &Value| {
        v.as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("{tag} needs a string"))
    };
    Ok(match tag {
        "@utf8" => {
            let s = text(inner)?;
            PerlData::Str(PerlStr {
                bytes: s.into_bytes().into(),
                utf8: true,
            })
        }
        "@sub" => PerlData::Code(CodeRef::Named(text(inner)?.into())),
        "@anon_sub" => {
            let loc = text(inner)?;
            let (file, line) = loc
                .rsplit_once(':')
                .ok_or_else(|| format!("bad location {loc}"))?;
            let line = line.parse().map_err(|_| format!("bad line in {loc}"))?;
            PerlData::Code(CodeRef::Anon {
                file: file.into(),
                line,
            })
        }
        "@ref" => PerlData::Ref(text(inner)?.into()),
        "@scalar_ref" => PerlData::ScalarRef(Box::new(PerlData::from_json(inner)?)),
        "@glob" => PerlData::Glob(text(inner)?.into()),
        "@glob_ref" => PerlData::GlobRef(text(inner)?.into()),
        "@regexp" => {
            let parts = inner
                .as_array()
                .filter(|p| p.len() == 2)
                .ok_or("@regexp needs [pattern, flags]")?;
            let pattern = match PerlData::from_json(&parts[0])? {
                PerlData::Str(s) => s,
                other => return Err(format!("@regexp pattern is {other:?}")),
            };
            PerlData::Regexp {
                pattern,
                flags: text(&parts[1])?.into(),
            }
        }
        _ => return Err(format!("unknown special value {tag}")),
    })
}

/// A JSON string as a Perl byte string: each character is one byte.
fn byte_string(text: &str) -> Result<PerlStr, String> {
    latin1_bytes(text)
        .map(|bytes| PerlStr {
            bytes: bytes.into(),
            utf8: false,
        })
        .ok_or_else(|| format!("byte string {text:?} has a character above U+00FF"))
}

fn latin1_bytes(text: &str) -> Option<Vec<u8>> {
    if text.is_ascii() {
        return Some(text.as_bytes().to_vec());
    }
    text.chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(json: &str) -> PerlData {
        PerlData::from_json(&serde_json::from_str(json).unwrap()).unwrap()
    }

    #[test]
    fn strings_are_bytes_unless_flagged() {
        assert_eq!(
            decode(r#""©day""#),
            PerlData::Str(PerlStr::from_bytes(b"\xa9day"))
        );
        let PerlData::Str(flagged) = decode(r#"{"@utf8": "é‰"}"#) else {
            panic!()
        };
        assert!(flagged.is_utf8());
        assert_eq!(flagged.as_bytes(), "\u{e9}\u{2030}".as_bytes());
        let err = PerlData::from_json(&serde_json::from_str(r#""‰""#).unwrap()).unwrap_err();
        assert!(err.contains("above U+00FF"), "{err}");
    }

    #[test]
    fn hash_keys_unescape_and_sort_by_code_point() {
        let PerlData::Hash(h) = decode(r#"{"@@at": 1, "b": 2, "é": 3, "Ā": 4}"#) else {
            panic!()
        };
        let keys: Vec<String> = h.iter().map(|(k, _)| k.chars().collect()).collect();
        assert_eq!(keys, ["@at", "b", "\u{e9}", "\u{100}"]);
        assert_eq!(h.get(b"@at"), Some(&PerlData::Int(1)));
        assert_eq!(h.get(b"\xe9"), Some(&PerlData::Int(3)));
        // A UTF-8 flagged key finds the byte-string entry with the same characters.
        let flagged = PerlStr {
            bytes: "\u{e9}".as_bytes().into(),
            utf8: true,
        };
        assert_eq!(h.get_key(&flagged), Some(&PerlData::Int(3)));
        assert!(
            PerlData::from_json(&serde_json::from_str(r#"{"@x": 1, "y": 2}"#).unwrap()).is_err()
        );
    }

    #[test]
    fn numbers_keep_integer_or_float() {
        assert_eq!(decode("4"), PerlData::Int(4));
        assert_eq!(decode("2.0"), PerlData::Float(2.0));
        assert_eq!(decode("1e-05"), PerlData::Float(1e-05));
    }

    #[test]
    fn special_values() {
        assert_eq!(
            decode(r#"{"@anon_sub": "Image/ExifTool/GPS.pm:27"}"#),
            PerlData::Code(CodeRef::Anon {
                file: "Image/ExifTool/GPS.pm".into(),
                line: 27
            })
        );
        assert_eq!(
            decode(r#"{"@scalar_ref": "x"}"#),
            PerlData::ScalarRef(Box::new(PerlData::Str(PerlStr::from_bytes(b"x"))))
        );
        assert_eq!(
            decode(r#"{"@regexp": ["^a", "i"]}"#),
            PerlData::Regexp {
                pattern: PerlStr::from_bytes(b"^a"),
                flags: "i".into()
            }
        );
        assert!(PerlData::from_json(&serde_json::from_str(r#"{"@nope": 1}"#).unwrap()).is_err());
    }
}
