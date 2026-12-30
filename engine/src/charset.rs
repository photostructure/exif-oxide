//! Charset.pm: ExifTool's character encoding routines, for the character
//! sets the read path decodes natively so far (2-byte Unicode, Latin and Mac
//! Roman to UTF-8, and UTF-16 to Latin). Every other conversion returns
//! [`PerlError::Unsupported`]; most need the other translation tables under
//! `Charset/`, which are not embedded.

use std::collections::HashSet;

use crate::exiftool::truncate_at_null;
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{hexists, hget, package_var, ExifTool};
use crate::xmp::pack_c0u;

fn unsupported<T>(what: &str, charset: &[u8]) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(format!(
        "{what} character set {}",
        String::from_utf8_lossy(charset)
    )))
}

/// `$csType{$charset}`: the flags that select the algorithm (Charset.pm
/// documents each bit), or undef for an unknown character set.
pub(crate) fn cs_type(charset: &[u8]) -> Result<Scalar, PerlError> {
    let table = package_var("%Image::ExifTool::Charset::csType")?;
    Ok(hget(&table, charset))
}

/// `LoadCharset($charset)`: the code points of a set's characters that differ
/// from Unicode's. Unsupported for the sets that aren't in the slice.
fn load_charset(charset: &[u8]) -> Result<Scalar, PerlError> {
    let name = String::from_utf8_lossy(charset);
    let conv = package_var(&format!("%Image::ExifTool::Charset::{name}"))?;
    if !conv.is_defined() {
        return unsupported("decoding from", charset);
    }
    Ok(conv)
}

/// `Decompose($et, $val, $charset, $byteOrder)`: the code points of a
/// string, read in `byte_order`: `MM`, `II`, empty for the current order, or
/// `Unknown` to start from the current order and guess from the text, which
/// sets the `WrongByteOrder` member when the guess is the other one.
pub(crate) fn decompose(
    et: &mut ExifTool,
    val: &[u8],
    charset: &[u8],
    byte_order: &[u8],
) -> Result<Vec<i64>, PerlError> {
    let flags = cs_type(charset)?.to_iv();
    // 1-byte fixed-width characters with a translation module
    if flags == 0x101 {
        let conv = load_charset(charset)?;
        return Ok(val
            .iter()
            .map(|b| match hget(&conv, b.to_string().as_bytes()) {
                Scalar::Undef => i64::from(*b),
                cp => cp.to_iv(),
            })
            .collect());
    }
    // else only 2-byte fixed-width characters without a translation module
    if flags != 0x200 {
        return unsupported("decoding from", charset);
    }
    let mut unknown = byte_order == b"Unknown";
    let byte_order = if byte_order.is_empty() || unknown {
        &et.byte_order[..]
    } else {
        byte_order
    };
    let mut fmt: &[u8] = if byte_order == b"MM" { b"n*" } else { b"v*" };
    // honour BOM if it exists
    let mut val = val;
    if let Some(rest) = val.strip_prefix(b"\xfe\xff") {
        (val, fmt, unknown) = (rest, b"n*", false);
    } else if let Some(rest) = val.strip_prefix(b"\xff\xfe") {
        (val, fmt, unknown) = (rest, b"v*", false);
    }
    // convert from UCS2
    let unpack = |fmt: &[u8]| -> Result<Vec<i64>, PerlError> {
        Ok(perl::unpack(fmt, val)?.iter().map(Scalar::to_iv).collect())
    };
    let mut uni = unpack(fmt)?;
    if unknown {
        // check the byte order: count the unique values and the zeros in the
        // hi and lo bytes
        let bh = uni.iter().map(|cp| cp >> 8).collect::<HashSet<_>>().len();
        let bl = uni.iter().map(|cp| cp & 0xff).collect::<HashSet<_>>().len();
        let zh = uni.iter().filter(|&cp| cp & 0xff00 == 0).count();
        let zl = uni.iter().filter(|&cp| cp & 0x00ff == 0).count();
        // the byte with the greater number of unique values should be
        // the low-order byte, otherwise the byte which is zero more
        // often is likely the high-order byte
        if bh > bl || (bh == bl && zl > zh) {
            // we guessed wrong, so decode using the other byte order
            uni = unpack(if fmt == b"n*" { b"v*" } else { b"n*" })?;
            et.set_member(b"WrongByteOrder", Scalar::Int(1));
        }
    }
    if charset != b"UTF16" {
        return Ok(uni);
    }
    // handle surrogate pairs of UTF-16
    let mut out = Vec::with_capacity(uni.len());
    let mut i = 0;
    while i < uni.len() {
        let mut cp = uni[i];
        if let Some(&low) = uni.get(i + 1) {
            if cp & 0xfc00 == 0xd800 && low & 0xfc00 == 0xdc00 {
                cp = 0x10000 + ((cp & 0x3ff) << 10) + (low & 0x3ff);
                i += 1;
            }
        }
        out.push(cp);
        i += 1;
    }
    Ok(out)
}

/// `Recompose($et, \@uni, $charset)`: the string for a list of code points,
/// truncated at a null character.
pub(crate) fn recompose(uni: &[i64], charset: &[u8]) -> Result<Vec<u8>, PerlError> {
    if cs_type(charset)?.to_iv() != 0x100 {
        return unsupported("encoding to", charset);
    }
    // UTF8 (also treat ASCII as UTF8): pack('C0U*', @$uni)
    let mut out = Vec::with_capacity(uni.len());
    for &cp in uni {
        out.extend(pack_c0u(&Scalar::Int(cp))?);
    }
    truncate_at_null(&mut out);
    Ok(out)
}

/// `Image::ExifTool::Decode(undef, $val, 'UTF16', 'II', 'Latin')`: Recompose
/// for a set of 1-byte characters, without an ExifTool object to warn on.
pub(crate) fn utf16_to_latin(et: &mut ExifTool, val: &[u8]) -> Result<Vec<u8>, PerlError> {
    // get references to forward and inverse lookup tables
    let conv = load_charset(b"Latin")?;
    let inv = package_var("my %Image::ExifTool::Charset::unicode2byte")?;
    let inv = hget(&inv, b"Latin");
    let uni = decompose(et, val, b"UTF16", b"II")?;
    let mut out = uni
        .into_iter()
        .map(|cp| {
            let key = cp.to_string().into_bytes();
            match (hget(&inv, &key), u8::try_from(cp)) {
                (Scalar::Int(char), _) => char as u8,
                // our tables omit 1-byte characters with the same values as Unicode,
                // so pass them straight through after making sure there isn't a
                // different character with this byte value
                (_, Ok(cp)) if !hexists(&conv, &key) => cp,
                _ => b'?', // set invalid characters to '?'
            }
        })
        .collect();
    truncate_at_null(&mut out);
    Ok(out)
}
