//! Ports of subs from `lib/Image/ExifTool/GoPro.pm`, in source order. The
//! records with a GPS, system time or battery table of their own, which
//! ProcessString reads, are timed metadata, so they are not ported.

use crate::exiftool::{
    format_size, get_int, get_tag_info, handle_tag, read_value, substr_bytes, warn, Found,
    HandleParms,
};
use crate::expr::port::{arg, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{aitems, hget, hhash, hset, package_var, DirInfo, ExifTool};

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `$goProFmt{$code}`
fn go_pro_fmt(code: i64) -> Result<Scalar, PerlError> {
    let formats = package_var("my %Image::ExifTool::GoPro::goProFmt")?;
    Ok(hget(&formats, code.to_string().as_bytes()))
}

/// `$goProSize{$code} || Image::ExifTool::FormatSize($format)`
fn go_pro_size(code: i64, format: &[u8]) -> Result<Option<i64>, PerlError> {
    let sizes = package_var("my %Image::ExifTool::GoPro::goProSize")?;
    let size = hget(&sizes, code.to_string().as_bytes());
    Ok(if size.is_true() {
        Some(size.to_iv())
    } else {
        format_size(format)
    })
}

/// `$a / $scale` on text from the file, where Perl warns on stderr about text
/// that isn't a number.
fn divide(value: &Scalar, scale: &Scalar) -> Result<Scalar, PerlError> {
    for v in [value, scale] {
        if !perl::looks_like_number(&v.to_bytes()) {
            return unsupported("GoPro scaling of text that isn't a number (Perl warns)");
        }
    }
    value.div(scale)
}

/// `ScaleValues($val, $scl)`: the value or list of values divided by the
/// scale factors in turn.
fn scale_values(val: Scalar, scl: &Scalar) -> Result<Scalar, PerlError> {
    if !val.is_true() || !scl.is_true() {
        return Ok(val);
    }
    let scl = perl::split_awk(scl, 0);
    if scl.is_empty() {
        return Ok(val);
    }
    let list = match &val {
        Scalar::ArrayRef(_) => aitems(&val),
        _ => vec![val.clone()],
    };
    let mut scaled = Vec::new();
    for val in list {
        let mut a = perl::split_awk(&val, 0);
        for (i, v) in a.iter_mut().enumerate() {
            *v = divide(v, &scl[i % scl.len()])?;
        }
        scaled.push(perl::join(&Scalar::from(" "), &a));
    }
    Ok(if scaled.len() > 1 {
        Scalar::new_array(scaled)
    } else {
        scaled.pop().unwrap_or_default()
    })
}

/// `AddUnits($et, $val, $tag)`: each number followed by its unit, if there are
/// as many units as numbers.
fn add_units(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, tag) = (arg(args, 0), arg(args, 1));
    let extra = env.reader.member(b"TAG_EXTRA").unwrap_or_default();
    let units = hget(&hget(&extra, &tag.to_bytes()), b"Units");
    if !units.is_true() {
        return Ok(val);
    }
    let units = match &units {
        Scalar::ArrayRef(_) => aitems(&units),
        _ => vec![units],
    };
    string_use(env, &val, "$val", "split")?;
    let mut a = perl::split_awk(&val, 0);
    if units.len() != a.len() {
        return Ok(val);
    }
    for (v, unit) in a.iter_mut().zip(&units) {
        if unit.is_true() {
            *v = v.concat(&Scalar::from(" ")).concat(unit);
        }
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// `ProcessGoPro($et, $dirInfo, $tagTablePtr)`: the records of a JPEG's APP6
/// segment, or of a movie's GPMF box.
pub(crate) fn process_gopro(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let mut pos = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len.unwrap_or(0) {
        0 => data.len() as i64 - pos,
        len => len,
    };
    let dir_end = pos + dir_len;
    let unknown = et.option("Unknown");
    let (mut type_, mut unit, mut scal) = (Scalar::Undef, Scalar::Undef, Scalar::Undef);
    let mut set_group0 = false;

    et.set_member(b"FoundEmbedded", Scalar::Int(1));
    if pos != 0 {
        if dir_info.parent.as_deref() == Some(b"APP6") {
            et.set_member(b"SET_GROUP0", Scalar::from("APP6"));
            set_group0 = true;
        }
    } else if !et.member(b"SET_GROUP1").is_true() {
        // set group0 to "QuickTime" unless group1 is being changed (to Track#)
        et.set_member(b"SET_GROUP0", Scalar::from("QuickTime"));
        set_group0 = true;
    }

    while pos + 8 <= dir_end {
        let tag = substr_bytes(&data, pos, 4);
        let fmt = get_int(et, &data, pos + 4, 1)?;
        let len = get_int(et, &data, pos + 5, 1)?;
        let count = substr_bytes(&data, pos + 6, 2)
            .iter()
            .fold(0, |n, &b| n << 8 | i64::from(b));
        // $tag =~ /[^-_a-zA-Z0-9 ]/
        if tag
            .iter()
            .any(|b| !b.is_ascii_alphanumeric() && !b"-_ ".contains(b))
        {
            if tag != b"\0\0\0\0" {
                warn(et, b"Unrecognized GoPro record", 0)?;
            }
            break;
        }
        let size = len * count;
        pos += 8;
        if pos + size > dir_end {
            warn(et, b"Truncated GoPro record", 0)?;
            break;
        }
        let start = pos;
        pos += (size + 3) & 0xffff_fffc;
        let tag_info = get_tag_info(et, table, &tag, None)?;
        if size == 0 {
            continue; // don't save empty values unless verbose
        }
        let format = go_pro_fmt(fmt)?;
        let format = if format.is_true() {
            format.to_bytes().into_owned()
        } else {
            b"undef".to_vec()
        };
        let is_text = format == b"undef" || format == b"string";
        let mut val = if fmt == 0x3f && type_.is_defined() {
            // decode structure with format given by previous 'TYPE'
            let mut v = Vec::new();
            for i in 0..count {
                let (mut s, mut p) = (Vec::new(), 0);
                for &b in type_.to_bytes().iter() {
                    let f = go_pro_fmt(b.into())?;
                    if !f.is_true() {
                        break;
                    }
                    let f = f.to_bytes().into_owned();
                    let Some(l) = go_pro_size(b.into(), &f)?.filter(|&l| l != 0) else {
                        break;
                    };
                    if p + l > len {
                        break;
                    }
                    let at = start + i * len + p;
                    let (value, _) = read_value(et, &data, at, &f, None, Some(l), false)?;
                    if !value.is_defined() {
                        break;
                    }
                    s.push(value);
                    p += l;
                }
                if !s.is_empty() {
                    v.push(perl::join(&Scalar::from(" "), &s));
                }
            }
            if v.len() > 1 {
                Scalar::new_array(v)
            } else {
                v.pop().unwrap_or_default()
            }
        } else if is_text && count > 1 && len > 1 {
            // unpack multiple undef/string values as a list
            let bytes = substr_bytes(&data, start, size);
            let list = bytes.chunks(len as usize).map(|item| {
                // (unpack "A" removes trailing spaces and nulls)
                let trimmed = item
                    .iter()
                    .rposition(|b| !matches!(b, 0 | b' ' | b'\t'..=b'\r'))
                    .map_or(0, |last| last + 1);
                let end = if format == b"undef" {
                    item.len()
                } else {
                    trimmed
                };
                Scalar::from(&item[..end])
            });
            Scalar::new_array(list.collect())
        } else {
            read_value(et, &data, start, &format, None, Some(size), false)?.0
        };
        // save TYPE, UNIT/SIUN and SCAL values for later
        match tag.as_slice() {
            b"TYPE" => type_ = val.clone(),
            b"UNIT" | b"SIUN" => unit = val.clone(),
            b"SCAL" => scal = val.clone(),
            _ => {}
        }
        let Found::Info(tag_info) = tag_info else {
            if unknown.is_true() {
                return unsupported("Unknown option on GoPro records");
            }
            continue;
        };
        // apply scaling if available to last tag in this container
        if scal.is_true() && tag != b"SCAL" && start + size + 3 >= dir_end {
            val = scale_values(val, &scal)?;
        }
        let parms = HandleParms {
            data_pt: Some(data_pt.clone()),
            data_pos: dir_info.data_pos,
            base: dir_info.base,
            start: Some(start),
            size: Some(size),
            tag_info: Some(tag_info.clone()),
            format: Some(format),
            ..HandleParms::default()
        };
        let val = Some(val).filter(Scalar::is_defined);
        let key = handle_tag(et, table, &tag, val, parms)?;
        // save units for adding in print conversion if specified
        if let (true, Some(key)) = (hget(&tag_info, b"AddUnits").is_true(), key) {
            let extra = hhash(&et.member_hash(b"TAG_EXTRA"), &key);
            hset(&extra, b"Units", unit.clone());
        }
    }
    if set_group0 {
        et.delete_member(b"SET_GROUP0");
    }
    Ok(1)
}

pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::GoPro::AddUnits",
    port: add_units,
    takes_reader: true,
    one_value: true,
}];
