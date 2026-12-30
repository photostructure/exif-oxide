//! Ports of subs from `lib/Image/ExifTool/PhaseOne.pm`, in source order.
//! (HtmlDump and WritePhaseOne aren't on the read path.)

use md5::Digest;

use crate::exiftool::{
    format_size, get_int, get_tag_info, handle_tag, options_get, read_value, set_byte_order,
    substr_bytes, warn, HandleParms,
};
use crate::perl::{split_awk, PerlError, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};
use crate::regex;

/// `@formatName`: default formats based on PhaseOne format size.
fn format_name(format_size: i64) -> Option<&'static [u8]> {
    match format_size {
        1 => Some(b"string"),
        2 => Some(b"int16s"),
        4 => Some(b"int32s"),
        _ => None,
    }
}

/// `ProcessPhaseOne($et, $dirInfo, $tagTablePtr)`: the main PhaseOne IFD
/// (with 16 bytes per entry), or the SensorCalibration IFD (12 bytes per
/// entry).
pub(crate) fn process_phase_one(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data_pos = dir_info.data_pos.unwrap_or(0) + dir_info.base.unwrap_or(0);
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => dir_info.data_len.expect("DataLen") - dir_start,
    };
    let binary = options_get(et, "Binary").is_true();
    if options_get(et, "Verbose").is_true() {
        return Err(PerlError::Unsupported("Verbose option".into()));
    }
    if et.member(b"HTML_DUMP").is_true() {
        return Err(PerlError::Unsupported("HtmlDump option".into()));
    }

    if dir_len < 12 {
        return Ok(0);
    }
    // (both tables that have this PROCESS_PROC have an ENTRY_SIZE)
    let entry_size = hget(&hget(table, b"VARS"), b"ENTRY_SIZE").to_iv();
    // (GetTagTable has set the prefix, to "PhaseOne" for the main table)
    let prefix = hget(table, b"TAG_PREFIX").to_bytes().into_owned();
    let ifd_type = String::from_utf8(prefix).expect("a table's TAG_PREFIX");

    let hdr = substr_bytes(&data_pt.borrow(), dir_start, 12);
    if entry_size == 16 {
        if !regex::is_match("/^(IIII.waR|MMMMRaw.)/s", &hdr)? {
            return Ok(0);
        }
    } else if !regex::is_match(r"/^(IIII\x01\0\0\0|MMMM\0\0\0\x01)/s", &hdr)? {
        let msg = format!("Unrecognized {ifd_type} directory version");
        warn(et, msg.as_bytes(), 0)?;
        return Ok(0);
    }
    set_byte_order(et, &hdr[..2]);
    // get offset to start of PhaseOne directory
    let ifd_start = get_int(et, &hdr, 8, 4)?;
    if ifd_start + 8 > dir_len {
        return Ok(0);
    }
    // get number of entries in PhaseOne directory
    let num_entries = get_int(et, &data_pt.borrow(), dir_start + ifd_start, 4)?;
    let ifd_end = ifd_start + 8 + entry_size * num_entries;
    if !(2..=300).contains(&num_entries) || ifd_end > dir_len {
        return Ok(0);
    }
    for index in 0..num_entries {
        let entry = dir_start + ifd_start + 8 + entry_size * index;
        let tag_id = get_int(et, &data_pt.borrow(), entry, 4)?;
        let size = get_int(et, &data_pt.borrow(), entry + entry_size - 8, 4)?;
        let mut value_ptr = entry + entry_size - 4;
        let mut format_str: Vec<u8>;
        if entry_size == 16 {
            // (format code only for the 16-byte IFD entry)
            let format_size = get_int(et, &data_pt.borrow(), entry + 4, 4)?;
            if let Some(name) = format_name(format_size) {
                format_str = name.to_vec();
            } else {
                let msg = format!("Unrecognized {ifd_type} format size {format_size}");
                warn(et, msg.as_bytes(), 1)?;
                format_str = b"undef".to_vec();
            }
        } else if size % 4 != 0 {
            format_str = b"undef".to_vec();
        } else {
            format_str = b"int32s".to_vec();
        }
        if size > 4 {
            if size > 0x7fffffff {
                let msg = format!("Invalid size for {ifd_type} IFD entry {index}");
                warn(et, msg.as_bytes(), 0)?;
                return Ok(0);
            }
            value_ptr = get_int(et, &data_pt.borrow(), value_ptr, 4)?;
            if value_ptr + size > dir_len {
                let msg =
                    format!("Invalid offset 0x{value_ptr:04x} for {ifd_type} IFD entry {index}");
                warn(et, msg.as_bytes(), 0)?;
                return Ok(0);
            }
            value_ptr += dir_start;
        }
        let tag = tag_id.to_string().into_bytes();
        let Some(tag_info) = get_tag_info(et, table, &tag, None)?.info().cloned() else {
            continue;
        };
        let format = hget(&tag_info, b"Format");
        if format.is_true() {
            format_str = format.to_bytes().into_owned();
        }
        let count = size / format_size(&format_str).expect("a format of these tables");
        let mut value;
        if count > 100000 && !binary {
            let text = format!("Binary data {size} bytes");
            value = Scalar::new_scalar_ref(Scalar::from(text.as_str()));
        } else {
            let read = |et: &ExifTool, format: &[u8]| -> Result<Scalar, PerlError> {
                let data = data_pt.borrow();
                let (count, size) = (Some(count), Some(size));
                Ok(read_value(et, &data, value_ptr, format, count, size, false)?.0)
            };
            value = read(et, &format_str)?;
            // try to distinguish between the various format types
            if format_str == b"int32s" {
                if let Some(val) = split_awk(&value, 2).first() {
                    // get floating point exponent (has bias of 127)
                    let exp = (val.to_iv() & 0x7f800000) >> 23;
                    if exp > 120 && exp < 140 {
                        format_str = b"float".to_vec();
                        value = read(et, &format_str)?;
                    }
                }
            }
        }
        if hget(&tag_info, b"IsImageData").is_true() {
            if let Some(hash) = et.image_data_hash.as_mut() {
                hash.update(&data_pt.borrow()[value_ptr as usize..(value_ptr + size) as usize]);
            }
        }
        let parms = HandleParms {
            index: Some(index),
            data_pt: Some(data_pt.clone()),
            data_pos: Some(data_pos),
            size: Some(size),
            start: Some(value_ptr),
            format: Some(format_str),
            count: Some(Scalar::Int(count)),
            ..HandleParms::default()
        };
        handle_tag(et, table, &tag, Some(value), parms)?;
    }
    Ok(1)
}
