//! Ports of subs from `lib/Image/ExifTool/CBOR.pm`, in source order.

use crate::exiftool::{
    convert_unix_time, decode, get16u, get8u, get_double, get_float, is_float, is_int, read_value,
    require_module, set_byte_order, substr_bytes, warn,
};
use crate::expr::{EvalEnv, Vars};
use crate::jsonpm::{process_tag, TagFlags};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{aitems, hget, package_var, DirInfo, ExifTool};
use crate::xmp::convert_xmp_date;

fn unsupported<T>(why: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// A value and the position after it, or the error string. The value is
/// undef for a "break".
type CborValue = Result<(Scalar, i64), Vec<u8>>;

/// `ReadCBORValue($et, $dataPt, $pos, $end)`, for data that ends at `$end`.
/// `depth` counts the calls that are running: Perl warns on stderr at the
/// 100th ("Deep recursion on subroutine").
fn read_cbor_value(
    et: &mut ExifTool,
    data: &[u8],
    pos: i64,
    depth: usize,
) -> Result<CborValue, PerlError> {
    if depth >= 100 {
        return unsupported("deep recursion in CBOR (a Perl warning)");
    }
    let end = data.len() as i64;
    let mut pos = pos;
    if pos >= end {
        return Ok(Err(b"Truncated CBOR data".to_vec()));
    }
    let fmt = get8u(data, pos)?.to_iv();
    pos += 1;
    let dat = fmt & 0x1f;
    let fmt = fmt >> 5;
    let mut size = 0;
    let num = if dat < 24 {
        Scalar::Int(dat)
    } else if dat == 31 {
        // indefinite count (not used in C2PA)
        Scalar::Int(-1) // (flag for indefinite count)
    } else {
        let format: &[u8] = match dat {
            24 => b"int8u",
            25 => b"int16u",
            26 => b"int32u",
            27 => b"int64u",
            _ => return Ok(Err(format!("Invalid CBOR integer type {dat}").into_bytes())),
        };
        size = 1 << (dat - 24);
        if pos + size > end {
            return Ok(Err(b"Truncated CBOR integer value".to_vec()));
        }
        let num = read_value(et, data, pos, format, Some(1), Some(size), false)?.0;
        pos += size;
        num
    };
    let val = match fmt {
        // positive integer
        0 => num,
        // negative integer
        1 => Scalar::Int(-1).mul(&num),
        // byte/UTF8 string
        2 | 3 => {
            // ($pos + $num > $end)
            if num.num_gt(&Scalar::Int(end - pos)) {
                return Ok(Err(b"Truncated CBOR string value".to_vec()));
            }
            let num = num.to_iv();
            if num < 0 {
                // (should not happen in C2PA)
                let mut string = Vec::new();
                loop {
                    let val = match read_cbor_value(et, data, pos, depth + 1)? {
                        Ok((val, next)) => {
                            pos = next;
                            val
                        }
                        Err(err) => return Ok(Err(err)),
                    };
                    if !val.is_defined() {
                        break; // hit the break?
                    }
                    if val.ref_type().is_some() {
                        return unsupported("the address of a Perl reference in a CBOR string");
                    }
                    string.extend_from_slice(&val.to_bytes());
                }
                return Ok(Ok((Scalar::Str(string), pos))); // return concatenated byte/text string
            }
            let val = Scalar::Str(substr_bytes(data, pos, num));
            pos += num;
            if fmt == 2 {
                Scalar::new_scalar_ref(val) // use scalar reference for binary data
            } else {
                decode(et, val, b"UTF8")?
            }
        }
        // list/hash
        4 | 5 => match read_cbor_items(et, data, pos, fmt, &num, depth)? {
            Ok((val, next)) => {
                pos = next;
                val
            }
            Err(err) => return Ok(Err(err)),
        },
        // optional tag
        6 => {
            // read next value (note: in the case of multiple tags,
            // this nesting will apply the tags in the correct order)
            match read_cbor_value(et, data, pos, depth + 1)? {
                Ok((val, next)) => {
                    pos = next;
                    convert_tagged(et, num.to_iv(), val)?
                }
                Err(err) => return Ok(Err(err)),
            }
        }
        _ => match dat {
            31 => Scalar::Undef, // "break" = end of indefinite array/hash (not used in C2PA)
            0..=23 => {
                let types = package_var("my %Image::ExifTool::CBOR::cborType7")?;
                let val = hget(&types, &num.to_bytes());
                if !val.is_defined() {
                    return unsupported("unknown CBOR simple value (a Perl warning)");
                }
                val
            }
            // half-precision float
            25 => {
                let num = get16u(et, data, pos - size)?.to_iv();
                let exp = (num >> 10) & 0x1f;
                let mant = Scalar::Int(num & 0x3ff);
                if exp != 0 {
                    // (ReadCBORValue tests `exp`, the function, on an undef $_)
                    return unsupported("CBOR half-precision float (a Perl warning)");
                }
                let val = mant.pow(&Scalar::Int(-24));
                if num & 0x8000 != 0 {
                    val.mul(&Scalar::Int(-1))
                } else {
                    val
                }
            }
            26 => get_float(et, data, pos - size)?,
            27 => get_double(et, data, pos - size)?,
            _ => {
                let mut err = b"Invalid CBOR type 7 variant ".to_vec();
                err.extend_from_slice(&num.to_bytes());
                return Ok(Err(err));
            }
        },
    };
    Ok(Ok((val, pos)))
}

/// ReadCBORValue's list (`fmt` 4) and hash (5) branch, from the first item.
fn read_cbor_items(
    et: &mut ExifTool,
    data: &[u8],
    pos: i64,
    fmt: i64,
    num: &Scalar,
    depth: usize,
) -> Result<CborValue, PerlError> {
    let mut pos = pos;
    // (each item takes a byte at least, so a count that doesn't fit in an i64
    //  never gets to 0)
    let mut num = if num.num_gt(&Scalar::Int(i64::MAX / 2)) {
        i64::MAX / 2
    } else {
        num.to_iv()
    };
    if fmt == 5 {
        num *= 2;
    }
    let mut list = Vec::new();
    while num != 0 {
        let val = match read_cbor_value(et, data, pos, depth + 1)? {
            Ok((val, next)) => {
                pos = next;
                val
            }
            Err(err) => return Ok(Err(err)),
        };
        if !val.is_defined() {
            if num >= 0 {
                return Ok(Err(b"Unexpected list terminator".to_vec()));
            }
            break;
        }
        list.push(val);
        num -= 1;
    }
    if fmt == 4 {
        return Ok(Ok((Scalar::new_array(list), pos)));
    }
    let mut hash = PerlHash::new();
    let mut keys = Vec::new(); // save ordered list of keys
    for pair in list.chunks_exact(2) {
        if pair[0].ref_type().is_some() {
            return unsupported("the address of a Perl reference as a CBOR key");
        }
        let key = pair[0].to_bytes().into_owned();
        if key == b"_ordered_keys_" {
            return unsupported("a CBOR key named _ordered_keys_");
        }
        hash.insert(key, pair[1].clone());
        keys.push(pair[0].clone());
    }
    hash.insert(b"_ordered_keys_".to_vec(), Scalar::new_array(keys));
    Ok(Ok((Scalar::new_hash(hash), pos)))
}

/// ReadCBORValue: convert some values according to the optional tag number.
fn convert_tagged(et: &mut ExifTool, num: i64, val: Scalar) -> Result<Scalar, PerlError> {
    let is_ref = val.ref_type();
    if (num == 0 || num == 1) && !val.is_defined() {
        return unsupported("CBOR date that is a break (a Perl warning)");
    }
    if num == 0 && is_ref.is_none() {
        // date/time string
        require_module("Image::ExifTool::XMP")?;
        return Ok(convert_xmp_date(&val, false)?.0);
    }
    if num == 1 && is_ref.is_none() {
        // epoch-based date/time
        // (ConvertUnixTime takes its reader from an evaluation's environment)
        let vars = Vars::ValuePtr {
            value_ptr: Scalar::Undef,
        };
        let mut env = EvalEnv { reader: et, vars };
        let mut val = val;
        if is_float(&mut env, &mut val)? {
            let dec = if val.num_eq(&val.int()) {
                Scalar::Undef
            } else {
                Scalar::Int(6)
            };
            val = convert_unix_time(&mut env, &val, &Scalar::Int(1), &dec)?;
        }
        return Ok(val);
    }
    if let (2 | 3, Scalar::ScalarRef(bytes)) = (num, &val) {
        // pos/neg bignum
        let mut big = Scalar::Int(0);
        for &b in bytes.borrow().to_bytes().iter() {
            big = Scalar::Int(256).mul(&big).add(&Scalar::Int(i64::from(b)));
        }
        return Ok(if num == 2 { big } else { big.neg() });
    }
    if matches!(num, 4 | 5) && is_ref == Some("ARRAY") {
        // decimal fraction or bigfloat
        if let [exp, mant] = &aitems(&val)[..] {
            let int = |v: &Scalar| v.ref_type().is_none() && is_int(&v.to_bytes());
            if int(exp) && int(mant) {
                let base = Scalar::Int(if num == 4 { 10 } else { 2 });
                return Ok(mant.mul(&base.pow(exp)));
            }
        }
    }
    Ok(val)
}

/// `ProcessCBOR($et, $dirInfo, $tagTablePtr)`: 1 on success.
pub(crate) fn process_cbor(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let (Some(start), Some(len)) = (dir_info.dir_start, dir_info.dir_len) else {
        return unsupported("CBOR without a start and a length (a Perl warning)");
    };
    if dir_info.data_pos.is_none() || dir_info.base.is_none() {
        return unsupported("CBOR without a position in the file (a Perl warning)");
    }
    set_byte_order(et, b"MM");
    let data = substr_bytes(&data_pt.borrow(), start, len);
    if data.len() as i64 != len {
        return unsupported("CBOR that runs past the end of its data");
    }

    let mut pos = 0;
    while pos < len {
        let val = match read_cbor_value(et, &data, pos, 1)? {
            Ok((val, next)) => {
                pos = next;
                val
            }
            Err(err) => {
                warn(et, &err, 0)?;
                break;
            }
        };
        match val.ref_type() {
            Some("HASH") => {
                for tag in aitems(&hget(&val, b"_ordered_keys_")) {
                    let tag = tag.to_bytes().into_owned();
                    process_tag(et, table, &tag, &hget(&val, &tag), TagFlags::default())?;
                }
            }
            Some("ARRAY") => {
                for (i, item) in aitems(&val).iter().enumerate() {
                    let tag = format!("Item{i}").into_bytes();
                    process_tag(et, table, &tag, item, TagFlags::default())?;
                }
            }
            Some(_) => {}
            None if !val.is_defined() => {
                return unsupported("CBOR that starts with a break (a Perl warning)");
            }
            None => {
                if val.to_bytes().as_ref() == b"0" {
                    break; // (treat as padding)
                }
            }
        }
    }
    Ok(1)
}
