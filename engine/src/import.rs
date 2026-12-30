//! Ports of subs from `lib/Image/ExifTool/Import.pm`, in source order: JSON
//! in memory. CSV isn't ported.

use std::collections::BTreeMap;

use crate::charset::recompose;
use crate::exiftool::{options_get, require_module, substr_bytes};
use crate::expr::port::{group, substitute};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{aitems, apush, hget, hset, package_var, ExifTool};
use crate::regex;
use crate::xmp::decode_base64;

fn unsupported<T>(why: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// `ToUTF8($)`: the character with this code point in `$charset`.
fn to_utf8(code: i64, charset: &[u8]) -> Result<Vec<u8>, PerlError> {
    if charset.is_empty() {
        // (only ReadJSON sets $charset: that of an earlier file is used, or
        //  Perl warns on stderr)
        return unsupported("a \\u escape in JSON that isn't in a file");
    }
    require_module("Image::ExifTool::Charset")?;
    recompose(&[code], charset)
}

/// ReadJSONObject's `$raf` and `$$buffPt`, which its calls share.
struct JsonReader {
    raf: Option<RandomAccess>,
    buff: Vec<u8>,
    /// `pos $$buffPt`
    pos: Option<usize>,
    /// `$charset`
    charset: Vec<u8>,
    /// How many calls are running. Perl warns on stderr at the 100th ("Deep
    /// recursion on subroutine").
    depth: usize,
}

impl JsonReader {
    /// `$$buffPt =~ /(\S)/g`: the next character that isn't white space.
    fn next_char(&mut self) -> Option<u8> {
        let from = self.pos.unwrap_or(0);
        let found = self.buff[from..]
            .iter()
            .position(|&b| !perl::is_space(b))
            .map(|i| from + i);
        self.pos = found.map(|i| i + 1);
        found.map(|i| self.buff[i])
    }

    /// `ReadJSONObject($raf, $buffPt)`: a string, a hash or an array; undef
    /// at the end of the file, or for an empty object or array.
    fn read_json_object(&mut self) -> Result<Scalar, PerlError> {
        self.depth += 1;
        if self.depth >= 100 {
            return unsupported("deep recursion in JSON (a Perl warning)");
        }
        let val = self.read_object();
        self.depth -= 1;
        val
    }

    /// ReadJSONObject's body.
    fn read_object(&mut self) -> Result<Scalar, PerlError> {
        // initialize buffer if necessary
        let mut pos = Some(*self.pos.get_or_insert(0));
        let mut read_more = false;
        let mut did_bom = false;
        let mut rtn_val = Scalar::Undef;
        let mut tok = None;
        let mut key: Option<Vec<u8>> = None;
        'tok: while let Some(start) = pos {
            if start >= self.buff.len() || read_more {
                let Some(raf) = &mut self.raf else {
                    break;
                };
                // read another 64kB and add to unparsed data
                let mut more = Vec::new();
                if raf.read(&mut more, 65536) == 0 {
                    self.buff.clear();
                    self.pos = None;
                    break;
                }
                self.buff.drain(..start.min(self.buff.len()));
                self.buff.extend(more);
                if !did_bom {
                    if self.buff.starts_with(b"\xef\xbb\xbf") {
                        self.buff.drain(..3); // remove UTF-8 BOM if it exists
                    }
                    did_bom = true;
                }
                pos = Some(0);
                self.pos = Some(0);
                read_more = false;
            }
            // (unless $tok, which "0" is too)
            if tok.is_none_or(|t| t == b'0') {
                // skip white space and find next character
                let Some(c) = self.next_char() else {
                    pos = Some(self.buff.len());
                    continue;
                };
                tok = Some(c);
                pos = self.pos;
            }
            let start = pos.expect("set above");
            // see what type of object this is
            match tok.expect("set above") {
                b'{' => {
                    // object (hash)
                    if !rtn_val.is_defined() {
                        let mut hash = PerlHash::new();
                        hash.insert(b"_ordered_keys_".to_vec(), Scalar::new_array(Vec::new()));
                        rtn_val = Scalar::new_hash(hash);
                    }
                    loop {
                        // read "KEY":"VALUE" pairs
                        if key.is_none() {
                            let k = self.read_json_object()?;
                            pos = self.pos;
                            if k.ref_type().is_some() {
                                return unsupported(
                                    "the address of a Perl reference as a JSON key",
                                );
                            }
                            // (undef for empty JSON object)
                            key = k.is_defined().then(|| k.to_bytes().into_owned());
                        }
                        if let Some(k) = &key {
                            // scan to delimiting ':'
                            let Some(c) = self.next_char() else {
                                read_more = true;
                                continue 'tok;
                            };
                            if c != b':' {
                                return Ok(Scalar::Undef); // error if not a colon
                            }
                            let val = self.read_json_object()?;
                            pos = self.pos;
                            if !val.is_defined() {
                                return Ok(Scalar::Undef);
                            }
                            if k == b"_ordered_keys_" {
                                return unsupported("a JSON key named _ordered_keys_");
                            }
                            hset(&rtn_val, k, val);
                            let keys = hget(&rtn_val, b"_ordered_keys_");
                            apush(&keys, Scalar::Str(k.clone()));
                            key = None;
                        }
                        // scan to delimiting ',' or bounding '}'
                        match self.next_char() {
                            None => {
                                read_more = true;
                                continue 'tok;
                            }
                            Some(b'}') => break, // check for end of object
                            Some(b',') => {}
                            Some(_) => return Ok(Scalar::Undef), // error if not a comma
                        }
                    }
                }
                b'[' => {
                    // array
                    if !rtn_val.is_defined() {
                        rtn_val = Scalar::new_array(Vec::new());
                    }
                    loop {
                        let item = self.read_json_object()?;
                        pos = self.pos;
                        // ($item may be undef for empty array)
                        if item.is_defined() {
                            apush(&rtn_val, item);
                        }
                        // scan to delimiting ',' or bounding ']'
                        match self.next_char() {
                            None => {
                                read_more = true;
                                continue 'tok;
                            }
                            Some(b']') => break, // check for end of array
                            Some(b',') => {}
                            Some(_) => return Ok(Scalar::Undef), // error if not a comma
                        }
                    }
                }
                b'"' => {
                    // quoted string
                    let mut from = self.pos.unwrap_or(0);
                    loop {
                        // $$buffPt =~ /(\\*)"/g
                        let Some(i) = self.buff[from..].iter().position(|&b| b == b'"') else {
                            self.pos = None;
                            read_more = true;
                            continue 'tok;
                        };
                        let before = &self.buff[from..from + i];
                        let slashes = before.iter().rev().take_while(|&&b| b == b'\\').count();
                        from += i + 1;
                        self.pos = Some(from);
                        if slashes & 1 == 0 {
                            break; // check for escaped quote
                        }
                    }
                    rtn_val = self.unescape(&self.buff[start..from - 1])?;
                }
                b']' | b'}' | b',' => {
                    // return undef for empty object, array, or list item
                    // (empty list item actually not valid JSON)
                    self.pos = self.pos.map(|p| p - 1);
                }
                tok => {
                    // number, 'true', 'false', 'null'
                    let from = self.pos.unwrap_or(0);
                    let ends =
                        |&b: &u8| perl::is_space(b) || matches!(b, b':' | b',' | b'}' | b']');
                    let Some(i) = self.buff[from..].iter().position(ends) else {
                        self.pos = None;
                        read_more = true;
                        continue;
                    };
                    self.pos = Some(from + i);
                    let mut text = vec![tok];
                    text.extend(substr_bytes(
                        &self.buff,
                        start as i64,
                        (from + i) as i64 - start as i64,
                    ));
                    rtn_val = Scalar::Str(text);
                }
            }
            break;
        }
        Ok(rtn_val)
    }

    /// ReadJSONObject on a quoted string: unescape characters, and decode a
    /// base64 value.
    fn unescape(&self, text: &[u8]) -> Result<Scalar, PerlError> {
        let (text, _) = substitute(br"\\u([0-9a-f]{4})", "i", true, text, &mut |s, m| {
            to_utf8(perl::hex(&group(s, m, 1)).to_iv(), &self.charset)
        })?;
        let unescape = package_var("my %Image::ExifTool::Import::unescapeJSON")?;
        let (text, _) = substitute(br"\\(.)", "s", true, &text, &mut |s, m| {
            let c = group(s, m, 1);
            let to = hget(&unescape, &c.to_bytes());
            let to = if to.is_true() { to } else { c };
            Ok(to.to_bytes().into_owned())
        })?;
        // decode base64 (binary data) values
        if text.len() % 4 == 3 && regex::is_match_at(br"^base64:[A-Za-z0-9+\/]*={0,2}$", "", &text)?
        {
            require_module("Image::ExifTool::XMP")?;
            return Ok(Scalar::Str(decode_base64(&text[7..])?));
        }
        Ok(Scalar::Str(text))
    }
}

/// `ReadJSONObject(undef, \$buff)`: the JSON object in this text.
pub(crate) fn read_json_object(text: &[u8]) -> Result<Scalar, PerlError> {
    let mut reader = JsonReader {
        raf: None,
        buff: text.to_vec(),
        pos: None,
        charset: Vec::new(),
        depth: 0,
    };
    reader.read_json_object()
}

/// `ReadJSON($raf, \%database, $missingValue, $chset)`: the database, or
/// `None` on error.
pub(crate) fn read_json(
    et: &ExifTool,
    raf: RandomAccess,
) -> Result<Option<BTreeMap<Vec<u8>, Scalar>>, PerlError> {
    if options_get(et, "MissingTagValue").is_defined() {
        return unsupported("MissingTagValue option");
    }
    // initialize character set for converting "\uHHHH" chars
    let charset = options_get(et, "Charset");
    let charset = if charset.is_true() {
        charset.to_bytes().into_owned()
    } else {
        b"UTF8".to_vec()
    };
    let mut reader = JsonReader {
        raf: Some(raf),
        buff: Vec::new(),
        pos: None,
        charset,
        depth: 0,
    };
    let obj = reader.read_json_object()?;
    let obj = match obj.ref_type() {
        Some("ARRAY") => aitems(&obj),
        Some("HASH") => vec![obj],
        _ => return Ok(None),
    };
    let mut database = BTreeMap::new();
    for info in obj {
        let Scalar::HashRef(hash) = &info else {
            continue;
        };
        // fix "SourceFile" case, or assume '*' if SourceFile not specified
        let mut hash = hash.borrow_mut();
        if !hash.contains_key(b"SourceFile".as_slice()) {
            let mut keys = Vec::new();
            for key in hash.keys() {
                if regex::is_match_at(b"^SourceFile$", "i", key)? {
                    keys.push(key.clone());
                }
            }
            let source = match &keys[..] {
                [] => Scalar::from("*"),
                [key] => hash.remove(key).expect("a key of the hash"),
                _ => {
                    return unsupported("two SourceFile keys (Perl takes the first in hash order)")
                }
            };
            hash.insert(b"SourceFile".to_vec(), source);
        }
        let source = hash[b"SourceFile".as_slice()].clone();
        drop(hash);
        if source.ref_type().is_some() {
            return unsupported("the address of a Perl reference as a SourceFile");
        }
        database.insert(source.to_bytes().into_owned(), info);
    }
    Ok((!database.is_empty()).then_some(database))
}
