//! Ports of subs from `lib/Image/ExifTool/OpenEXR.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, format_size, found_tag, get32u, get8u, get_tag_info, get_tag_table,
    handle_tag, options_get, read_value, set_byte_order, set_file_type, warn, HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{hget, new_data_pt, package_var, ExifTool};
use crate::regex;

fn unsupported<T>(why: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// ReadValue for a `%formatType` format such as `float[4]`, whose count is 1
/// if it has none, or the attribute's size for a string.
fn read_format(et: &ExifTool, data: &[u8], format: &[u8], size: i64) -> Result<Scalar, PerlError> {
    let m = regex::find_at(br"^(\w+)\[?(\d*)", "", format, 0)?.expect("a format");
    let fmt = regex::group(format, &m, 1).expect("a group that always matches");
    let count = match group(format, &m, 2) {
        count if count.is_true() => count.to_iv(),
        _ if fmt == b"string" => size,
        _ => 1,
    };
    // (the end of the file cut the value short)
    if fmt != b"string" && (data.len() as i64) < size {
        let len = format_size(fmt).expect("a known format");
        let read = count.min(size / len);
        if (read > 1 || fmt.starts_with(b"rational")) && (data.len() as i64) < read * len {
            return unsupported("OpenEXR value cut short (Perl warns or dies)");
        }
    }
    Ok(read_value(et, data, 0, fmt, Some(count), Some(size), false)?.0)
}

/// The value of a `tiledesc` attribute: undef for one that is too short.
fn tile_description(et: &ExifTool, data: &[u8], size: i64) -> Result<Scalar, PerlError> {
    if size < 9 {
        return Ok(Scalar::Undef);
    }
    if data.len() < 9 {
        return unsupported("OpenEXR value cut short (Perl warns or dies)");
    }
    let (x, y) = (get32u(et, data, 0)?, get32u(et, data, 4)?);
    let mode = get8u(data, 8)?.to_iv();
    let lvl = match mode & 0x0f {
        0 => "One Level".to_owned(),
        1 => "MIMAP Levels".to_owned(),
        2 => "RIPMAP Levels".to_owned(),
        other => format!("Unknown Levels ({other})"),
    };
    let rnd = match mode >> 4 {
        0 => "Round Down".to_owned(),
        1 => "Round Up".to_owned(),
        other => format!("Unknown Rounding ({other})"),
    };
    let (x, y) = (x.to_iv(), y.to_iv());
    Ok(Scalar::Str(format!("{x}x{y}; {lvl}; {rnd}").into_bytes()))
}

/// The value of a `chlist` attribute: a text for each channel.
fn channel_list(data: &[u8]) -> Result<Scalar, PerlError> {
    let mut val = Vec::new();
    let mut pos = 0;
    while let Some(m) = regex::find_at(br"\G([^\0]{1,31})\0(.{16})", "s", data, pos)? {
        pos = m.end;
        let dat = regex::group(data, &m, 2).expect("a group that always matches");
        let int32u = |at: usize| u32::from_le_bytes(dat[at..at + 4].try_into().expect("4 bytes"));
        let (pix, lin, x, y) = (int32u(0), dat[4], int32u(8), int32u(12));
        let pix = match pix {
            0 => "int8u".to_owned(),
            1 => "half".to_owned(),
            2 => "float".to_owned(),
            other => format!("unknown({other})"),
        };
        let linear = if lin != 0 { " linear" } else { "" };
        let text = format!(" {pix}{linear} {x} {y}").into_bytes();
        val.push(group(data, &m, 1).concat(&Scalar::Str(text)));
    }
    Ok(Scalar::new_array(val))
}

/// The value of a `stringvector` attribute.
fn string_vector(et: &ExifTool, data: &[u8]) -> Result<Scalar, PerlError> {
    let mut val = Vec::new();
    let mut pos = 0;
    while pos + 4 <= data.len() {
        let len = get32u(et, data, pos as i64)?.to_iv() as usize;
        if pos + 4 + len > data.len() {
            break;
        }
        val.push(Scalar::from(&data[pos + 4..pos + 4 + len]));
        pos += 4 + len;
    }
    Ok(Scalar::new_array(val))
}

/// The name of an attribute that isn't in the table.
fn attribute_name(tag: &[u8]) -> Result<Vec<u8>, PerlError> {
    let name = perl::ucfirst(&Scalar::from(tag));
    // capitalize first letter of each word
    let (name, _) = substitute(
        b"([^a-zA-Z])([a-z])",
        "",
        true,
        &name.to_bytes(),
        &mut |s, m| {
            let word = perl::uc(&group(s, m, 2));
            Ok(group(s, m, 1).concat(&word).to_bytes().into_owned())
        },
    )?;
    let name: Vec<u8> = name
        .into_iter()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .collect();
    Ok(match name.len() {
        0 => b"Invalid".to_vec(),
        1 => [b"Tag", &name[..]].concat(),
        _ => name,
    })
}

/// `ProcessEXR($et, $dirInfo)`: 1, or 0 if this isn't an OpenEXR file.
///
/// It adds the attributes that aren't in its table. Such a tag depends only on
/// its ID, so a later file reads the same whether or not it is there.
pub(crate) fn process_exr(et: &mut ExifTool) -> Result<i64, PerlError> {
    let binary = options_get(et, "Binary").is_true();
    let format_type = package_var("my %Image::ExifTool::OpenEXR::formatType")?;
    let mut buff = Vec::new();
    let mut dim: Option<[Scalar; 2]> = None;

    // verify this is a valid RIFF file
    if et.raf.as_mut().expect("open file").read(&mut buff, 8) != 8
        || !buff.starts_with(b"\x76\x2f\x31\x01")
    {
        return Ok(0);
    }
    set_file_type(et, None, None, None)?;
    set_byte_order(et, b"II");
    let table = get_tag_table(b"Image::ExifTool::OpenEXR::Main")?.expect("OpenEXR::Main");

    // extract information from header
    let flags = i64::from(u32::from_le_bytes(buff[4..].try_into().expect("4 bytes")));
    for (tag, bits) in [("_ver", 0xff), ("_flags", 0xffffff00)] {
        let val = Some(Scalar::Int(flags & bits));
        handle_tag(et, &table, tag.as_bytes(), val, HandleParms::default())?;
    }
    let max_len = if flags & 0x400 != 0 { 255 } else { 31 };
    let multi = flags & 0x1000 != 0;
    let attribute = format!(r"^([^\0]{{1,{max_len}}})\0([^\0]{{1,{max_len}}})\0(.{{4}})");

    // extract attributes
    loop {
        let raf = et.raf.as_mut().expect("open file");
        if raf.read(&mut buff, (max_len + 1) * 2 + 5) == 0 {
            break;
        }
        if buff[0] == 0 {
            if multi && options_get(et, "ExtractEmbedded").is_true() {
                return unsupported("OpenEXR images after the first (ExtractEmbedded)");
            }
            break;
        }
        let Some(m) = regex::find_at(attribute.as_bytes(), "s", &buff, 0)? else {
            warn(et, b"EXR format error", 0)?;
            break;
        };
        let part = |n| regex::group(&buff, &m, n).expect("a group that always matches");
        let (tag, type_) = (part(1), part(2));
        let size = i64::from(u32::from_le_bytes(part(3).try_into().expect("4 bytes")));
        if !raf.seek(m.end as i64 - buff.len() as i64, 1) {
            warn(et, b"Seek error", 0)?;
            break;
        }
        let tag_info = match get_tag_info(et, &table, tag, None)?.info() {
            Some(tag_info) => tag_info.clone(),
            None => {
                let name = Scalar::Str(attribute_name(tag)?);
                let info = PerlHash::from_iter([(b"Name".to_vec(), name)]);
                add_tag_to_table(&table, tag, Scalar::new_hash(info), false)?
            }
        };
        let mut val = Scalar::Undef;
        let success;
        let format = hget(&format_type, type_);
        let subdir = hget(&tag_info, b"SubDirectory").is_true();
        let raf = et.raf.as_mut().expect("open file");
        if format.is_true() || binary || subdir {
            let mut buf2 = Vec::new();
            success = raf.read(&mut buf2, size) as i64 == size;
            if subdir {
                let data_pos = raf.tell() as i64 - buf2.len() as i64;
                let parms = HandleParms {
                    data_pt: Some(new_data_pt(buf2)),
                    data_pos: Some(data_pos),
                    ..HandleParms::default()
                };
                handle_tag(et, &table, tag, None, parms)?;
                if success {
                    continue;
                }
            } else if !format.is_true() {
                val = Scalar::new_scalar_ref(Scalar::Str(buf2)); // treat as undef binary data
            } else if !format.str_eq(&Scalar::from("1")) {
                // handle formats which map nicely into ExifTool format codes
                val = read_format(et, &buf2, &format.to_bytes(), size)?;
            // handle other format types
            } else if type_ == b"tiledesc" {
                val = tile_description(et, &buf2, size)?;
            } else if type_ == b"chlist" {
                val = channel_list(&buf2)?;
            } else {
                val = string_vector(et, &buf2)?;
            }
        } else {
            // avoid loading binary data
            let text = format!("Binary data {size} bytes");
            val = Scalar::new_scalar_ref(Scalar::Str(text.into_bytes()));
            success = raf.seek(size, 1);
        }
        if !success {
            warn(et, b"Truncated or corrupted EXR file", 0)?;
            break;
        }
        if !val.is_defined() {
            val = Scalar::from("<bad>");
        }

        // take image dimensions from dataWindow (with displayWindow as backup)
        if tag == b"dataWindow" || (dim.is_none() && tag == b"displayWindow") {
            let window = val.to_bytes();
            let corners = br"^(-?\d+) (-?\d+) (-?\d+) (-?\d+)$";
            if let Some(m) = regex::find_at(corners, "", &window, 0)? {
                let length = |from, to| {
                    let (from, to) = (group(&window, &m, from), group(&window, &m, to));
                    to.sub(&from).add(&Scalar::Int(1))
                };
                dim = Some([length(1, 3), length(2, 4)]);
            }
        }
        found_tag(et, &tag_info, val, &[])?;
    }
    if let Some([width, height]) = dim {
        found_tag(et, &Scalar::from("ImageWidth"), width, &[])?;
        found_tag(et, &Scalar::from("ImageHeight"), height, &[])?;
    }
    Ok(1)
}
