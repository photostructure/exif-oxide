//! Ports of subs from `lib/Image/ExifTool/FlashPix.pm`, in source order: what
//! the FPXR segments of JPEG files reach. FPX files, and the documents that
//! share their format, are not ported.

use crate::asf::get_guid;
use crate::charset;
use crate::exiftool::{
    convert_unix_time, decode, format_size, found_tag, get16u, get64, get_int, get_tag_info,
    get_tag_table, handle_tag, read_value, substr_bytes, toggle_byte_order, truncate_at_null, warn,
    Found, HandleParms,
};
use crate::expr::{EvalEnv, Vars};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{
    hdelete, hget, hkeys, hset, needs_known_tables, new_data_pt, package_var, DirInfo, ExifTool,
};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `VT_VECTOR`
const VT_VECTOR: i64 = 0x1000;

/// `$oleFormat{$format}`, `$oleFlags{$flags}` or `$oleFormatSize{$format}`:
/// an entry of a file-scoped hash of FlashPix.pm.
fn ole(hash: &str, key: &[u8]) -> Result<Scalar, PerlError> {
    let table = package_var(&format!("my %Image::ExifTool::FlashPix::{hash}"))?;
    Ok(hget(&table, key))
}

/// `ReadFPXValue($et, $dataPt, $valPos, $type, $dirEnd, $noPad, $codePage)` in
/// list context: the values, and the offset of the end of them, for the types
/// FPXR segments hold: integers, wide strings, class IDs, file times, and
/// vectors of these.
fn read_fpx_value(
    et: &mut ExifTool,
    data: &[u8],
    val_pos: i64,
    type_: i64,
    dir_end: i64,
) -> Result<(Vec<Scalar>, i64), PerlError> {
    let mut vals = Vec::new();
    let mut val_pos = val_pos;
    let mut no_pad = false;

    let format = ole("oleFormat", (type_ & 0x0fff).to_string().as_bytes())?;
    if format.is_true() {
        let format = format.to_bytes().into_owned();
        let name = String::from_utf8_lossy(&format).into_owned();
        let mut count = 1;
        // handle VT_VECTOR types
        let flags = type_ & 0xf000;
        if flags != 0 {
            if flags != VT_VECTOR {
                return unsupported(format!("FlashPix property flags 0x{flags:x}"));
            }
            no_pad = true; // values sometimes aren't padded inside vectors!!
            let size = ole("oleFormatSize", b"VT_VECTOR")?.to_iv();
            if val_pos + size > dir_end {
                warn(et, b"Incorrect FPX VT_VECTOR size", 0)?;
                return Ok((vals, val_pos));
            }
            count = get_int(et, data, val_pos, 4)?;
            if count == 0 {
                vals.push(Scalar::from("")); // allow zero-element vector
            }
            val_pos += 4;
        }
        if !format.starts_with(b"VT_") {
            let len = format_size(&format).expect("a %formatSize format");
            let size = len * count;
            if val_pos + size > dir_end {
                warn(et, format!("Incorrect FPX {name} size").as_bytes(), 0)?;
                return Ok((vals, val_pos));
            }
            for i in 0..count {
                let at = val_pos + i * len;
                vals.push(read_value(et, data, at, &format, Some(1), Some(len), false)?.0);
            }
            // update position to end of value plus padding
            val_pos += (count * size + 3) & 0xffff_fffc;
            return Ok((vals, val_pos));
        }
        if !matches!(&format[..], b"VT_LPWSTR" | b"VT_FILETIME" | b"VT_CLSID") {
            return unsupported(format!("FlashPix {name} value"));
        }
        let size = ole("oleFormatSize", &format)?.to_iv();
        let mut last_len = None;
        for _ in 0..count {
            if val_pos + size > dir_end {
                warn(et, format!("Truncated FPX {name} value").as_bytes(), 0)?;
                break;
            }
            // sometimes VT_VECTOR items are padded to even 4-byte boundaries, and sometimes they aren't
            if let Some(len) = last_len.take().filter(|len| no_pad && len & 0x03 != 0) {
                let pad: i64 = 4 - (len & 0x03);
                if val_pos + pad + size <= dir_end {
                    // skip padding if all zeros
                    if substr_bytes(data, val_pos, pad).iter().all(|&b| b == 0) {
                        val_pos += pad;
                    }
                }
            }
            let val = match &format[..] {
                b"VT_FILETIME" => file_time(et, data, val_pos)?,
                b"VT_LPWSTR" => {
                    // (convert to byte count)
                    let len = get_int(et, data, val_pos, 4)? * 2;
                    if val_pos + len + 4 > dir_end {
                        warn(et, format!("Truncated {name} value").as_bytes(), 0)?;
                        break;
                    }
                    // convert wide string from Unicode
                    let text = Scalar::Str(substr_bytes(data, val_pos + 4, len));
                    let mut text = decode(et, text, b"UTF16")?.to_bytes().into_owned();
                    truncate_at_null(&mut text);
                    // update position for string length
                    val_pos += if no_pad { len } else { (len + 3) & 0xffff_fffc };
                    last_len = Some(len);
                    Scalar::Str(text)
                }
                _ => get_guid(&substr_bytes(data, val_pos, size)),
            };
            val_pos += size; // update value pointer to end of value
            vals.push(val);
        }
    }
    if type_ == 0 {
        vals.push(Scalar::from("")); // (VT_EMPTY)
    }
    Ok((vals, val_pos))
}

/// The VT_FILETIME branch of ReadFPXValue: a date and time, or the seconds of
/// a time of less than a year.
fn file_time(et: &mut ExifTool, data: &[u8], val_pos: i64) -> Result<Scalar, PerlError> {
    let tick = Scalar::Float(1e-7);
    // convert from time in 100 ns increments to time in seconds
    let mut val = tick.mul(&get64(et, data, val_pos, false)?);
    // print as date/time if value is greater than one year (PH hack)
    let sec_day = 24 * 3600;
    if val.num_gt(&Scalar::Int(365 * sec_day)) {
        // shift from Jan 1, 1601 to Jan 1, 1970
        let unix_time_zero = Scalar::Int(134_774 * sec_day);
        val = val.sub(&unix_time_zero);
        // there are a lot of bad programmers out there...
        let (zero, sec_100yr) = (Scalar::Int(0), Scalar::Int(100 * 365 * sec_day));
        if val.num_lt(&zero) || val.num_gt(&sec_100yr) {
            // some software writes the wrong byte order (but the proper word order)
            let w = |at: i64| {
                let b = substr_bytes(data, at, 4);
                Scalar::Int(u32::from_be_bytes(b.try_into().expect("4 bytes")).into())
            };
            let v2 = w(val_pos)
                .add(&w(val_pos + 4).mul(&Scalar::Int(4_294_967_296)))
                .mul(&tick)
                .sub(&unix_time_zero);
            if v2.num_gt(&zero) && v2.num_lt(&sec_100yr) {
                val = v2;
            // also check for wrong time base
            } else if val.num_lt(&zero) && val.add(&unix_time_zero).num_gt(&zero) {
                val = val.add(&unix_time_zero);
            }
        }
        // (ConvertUnixTime takes its reader from an evaluation's environment)
        let vars = Vars::ValuePtr {
            value_ptr: Scalar::Undef,
        };
        let mut env = EvalEnv { reader: et, vars };
        val = convert_unix_time(&mut env, &val, &Scalar::Undef, &Scalar::Undef)?;
    }
    Ok(val)
}

/// `CheckBOM($dataPt, $pos)`: set the byte order from the byte order mark.
fn check_bom(et: &mut ExifTool, data: &[u8], pos: i64) -> Result<bool, PerlError> {
    let bom = get16u(et, data, pos)?.to_iv();
    if bom == 0xfffe {
        return Ok(true);
    }
    if bom != 0xfeff {
        return Ok(false);
    }
    toggle_byte_order(et);
    Ok(true)
}

/// `ProcessProperties($et, $dirInfo, $tagTablePtr)`: a property set. One with
/// a dictionary, which adds tags to the table, is Unsupported.
pub fn process_properties(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let mut pos = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(n) if n != 0 => n,
        _ => data.len() as i64 - pos,
    };
    let dir_end = pos + dir_len;

    if dir_len < 48 {
        warn(et, b"Truncated FPX properties", 0)?;
        return Ok(0);
    }
    // check and set our byte order if necessary
    if !check_bom(et, &data, pos)? {
        warn(et, b"Bad FPX property byte order mark", 0)?;
        return Ok(0);
    }
    // get position of start of section
    pos = get_int(et, &data, pos + 44, 4)?;
    if pos < 48 {
        warn(et, b"Bad FPX property section offset", 0)?;
        return Ok(0);
    }
    for _ in 0..2 {
        if pos + 8 > dir_end {
            break;
        }
        // read property section header
        let size = get_int(et, &data, pos, 4)?;
        if size == 0 {
            break;
        }
        let num_entries = get_int(et, &data, pos + 4, 4)?;
        if pos + 8 + 8 * num_entries > dir_end {
            warn(et, b"Truncated property list", 0)?;
            break;
        }
        let mut index = 0;
        while index < num_entries {
            let entry = pos + 8 + 8 * index;
            let tag = get_int(et, &data, entry, 4)?;
            let offset = get_int(et, &data, entry + 4, 4)?;
            let val_start = pos + 4 + offset;
            if val_start >= dir_end {
                break;
            }
            let type_ = get_int(et, &data, pos + offset, 4)?;
            if tag == 0 {
                return unsupported("FlashPix property dictionary");
            }
            let (vals, val_pos) = read_fpx_value(et, &data, val_start, type_, dir_end)?;
            if vals.is_empty() {
                warn(et, b"Error reading property value", 0)?;
            }
            let mut val = match vals.len() {
                0 => None,
                1 => vals.into_iter().next(),
                _ => Some(Scalar::new_array(vals)),
            };
            let mut format = match ole("oleFormat", (type_ & 0x0fff).to_string().as_bytes())? {
                f if f.is_true() => f.to_bytes().into_owned(),
                _ => format!("Type {}", type_ & 0x0fff).into_bytes(),
            };
            let flags = type_ & 0xf000;
            if flags != 0 {
                format.push(b'|');
                match ole("oleFlags", flags.to_string().as_bytes())? {
                    f if f.is_true() => format.extend_from_slice(&f.to_bytes()),
                    _ => format.extend_from_slice(format!("0x{flags:x}").as_bytes()),
                }
            }
            let mut tag_info = None;
            // check for common tag ID's: Dictionary, CodePage and LocaleIndicator
            // (must be done before masking because masked tags may overlap these ID's)
            let tag_id = tag.to_string();
            if tag == 1 || tag == 0x8000_0000 {
                // get tagInfo from SummaryInfo table
                let summary =
                    get_tag_table(b"Image::ExifTool::FlashPix::SummaryInfo")?.expect("SummaryInfo");
                tag_info = info(get_tag_info(et, &summary, tag_id.as_bytes(), None)?);
                if tag == 1 {
                    // (the code page: only VT_LPSTR values need it)
                    let Some(Scalar::Int(page)) = val else {
                        return unsupported("FlashPix code page that is not an integer");
                    };
                    // (may be incorrectly stored as int16s)
                    val = Some(Scalar::Int(if page < 0 { page + 0x10000 } else { page }));
                }
            } else if hget(table, tag_id.as_bytes()).is_true() {
                tag_info = info(get_tag_info(et, table, tag_id.as_bytes(), None)?);
            } else {
                // (a name in a document's dictionary can be this number)
                needs_known_tables("a FlashPix property that isn't in the table")?;
                if let vars @ Scalar::HashRef(_) = hget(table, b"VARS") {
                    // mask off insignificant bits of tag ID if necessary
                    // (no ID is listed under more than one mask)
                    for mask in hkeys(&vars) {
                        let listed = hget(&vars, &mask);
                        let mask = Scalar::Str(mask).to_iv();
                        let masked = (tag & mask).to_string();
                        if hget(&listed, masked.as_bytes()).is_true() {
                            tag_info = info(get_tag_info(et, table, masked.as_bytes(), None)?);
                            break;
                        }
                    }
                }
            }
            let parms = HandleParms {
                data_pt: Some(data_pt.clone()),
                start: Some(val_start),
                size: Some(val_pos - val_start),
                format: Some(format),
                index: Some(index),
                tag_info,
                ..HandleParms::default()
            };
            handle_tag(et, table, tag_id.as_bytes(), val, parms)?;
            index += 1;
        }
        // issue warning if we hit end of property section prematurely
        if index < num_entries {
            warn(et, b"Truncated property data", 0)?;
        }
        if !dir_info.multi.as_ref().is_some_and(Scalar::is_true) {
            break;
        }
        pos += size;
    }
    Ok(1)
}

/// What `GetTagInfo` returned, as a value to test and store.
fn info(found: Found) -> Option<Scalar> {
    found.info().cloned()
}

/// `ProcessFPXR($et, $dirInfo, $tagTablePtr)`: one FPXR segment, a list of
/// streams or part of a stream's data. `$$et{FPXR}`, the list with the data
/// read so far, is kept from one segment to the next.
pub fn process_fpxr(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.clone().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.expect("DirStart");
    let dir_len = dir_info.dir_len.expect("DirLen");
    let from = |at: i64| substr_bytes(&data, at, data.len() as i64);
    let be16 = |at: usize| i64::from(u16::from_be_bytes([data[at], data[at + 1]]));
    let be32 = |at: usize| i64::from(u32::from_be_bytes(data[at..at + 4].try_into().expect("4")));

    if dir_len < 13 {
        warn(et, b"FPXR segment too small", 0)?;
        return Ok(0);
    }

    // get version and segment type (version is 0 in all my samples)
    let (vers, type_) = (data[5], data[6]);

    if type_ == 1 {
        // a "Contents List" segment
        if vers != 0 {
            warn(et, format!("Untested FPXR version {vers}").as_bytes(), 0)?;
        }
        if et.member(b"FPXR").is_true() {
            warn(et, b"Multiple FPXR contents lists", 0)?;
            et.delete_member(b"FPXR");
        }
        let num_entries = be16(7);
        let mut contents = Vec::new();
        let mut pos = 9;
        for _ in 0..num_entries {
            if pos as i64 + 4 > dir_len {
                warn(et, b"Truncated FPXR contents", 0)?;
                return Ok(0);
            }
            let size = be32(pos);
            // according to the spec, this string is little-endian
            // (very odd, since the size word is big-endian),
            // and the first char must be '/'
            let at = (pos + 5).min(data.len());
            let Some(m) = regex::find_at(br"\G(/\0(..)*?)\0\0", "s", &data, at)? else {
                warn(et, b"Invalid FPXR stream name", 0)?;
                return Ok(0);
            };
            pos = m.end;
            // convert stream pathname to ascii
            let name = regex::group(&data, &m, 1).expect("group 1").to_vec();
            let name = charset::decompose(et, &name, b"UTF16", b"II")?;
            if name.iter().any(|&c| c >= 0x80) {
                return unsupported("FPXR stream name that is not ASCII");
            }
            let name: Vec<u8> = name.iter().map(|&c| c as u8).collect();
            // remove directory specification
            let slash = name.iter().rposition(|&b| b == b'/');
            let name = name[slash.map_or(0, |i| i + 1)..].to_vec();
            // read storage class ID if necessary
            if size == 0xffff_ffff {
                let Some(m) = regex::find_at(br"(.{16})", "s", &data, pos)? else {
                    warn(et, b"Truncated FPXR storage class ID", 0)?;
                    return Ok(0);
                };
                // (Perl keeps the class ID, but nothing uses it)
                pos = m.end;
            }
            // find the tagInfo if available
            let mut tag_info = None;
            if !hget(table, &name).is_true() {
                // remove instance number or class ID from tag if necessary
                for pattern in [br"(.*) \d{6}$".as_slice(), br"(.*)_[0-9a-f]{16}$"] {
                    let Some(m) = regex::find_at(pattern, "s", &name, 0)? else {
                        continue;
                    };
                    let tag = regex::group(&name, &m, 1).expect("group 1");
                    if hget(table, tag).is_true() {
                        tag_info = info(get_tag_info(et, table, tag, None)?);
                        break;
                    }
                }
            }
            // add to our contents list
            let mut obj = PerlHash::new();
            obj.insert(b"Name".to_vec(), Scalar::Str(name));
            obj.insert(b"Size".to_vec(), Scalar::Int(size));
            obj.insert(b"TagInfo".to_vec(), tag_info.unwrap_or_default());
            contents.push(Scalar::new_hash(obj));
        }
        // save contents list as $et member variable
        // (must do this last so we don't save list on error)
        et.set_member(b"FPXR", Scalar::new_array(contents));
    } else if type_ == 2 {
        // a "Stream Data" segment

        // get the contents list index and stream data offset
        let (index, offset) = (be16(7), be32(9));
        let obj = match et.member(b"FPXR") {
            Scalar::ArrayRef(list) => list.borrow().get(index as usize).cloned(),
            _ => None,
        };
        let preview = et.member(b"FujiPreview");
        if let Some(obj) = obj {
            // extract stream data (after 13-byte header)
            let mut start = dir_start + 13;
            let mut stream = match hget(&obj, b"Stream") {
                // ignore offset for first segment of this type
                // (in my sample images, this isn't always zero as one would expect)
                Scalar::Undef => Vec::new(),
                stream => {
                    // add data at the proper offset to the stream
                    let stream = stream.to_bytes().into_owned();
                    let overlap = stream.len() as i64 - offset;
                    if overlap < 0 || dir_len - overlap < 13 {
                        warn(et, format!("Bad FPXR stream {index} offset").as_bytes(), 1)?;
                    } else {
                        // ignore any overlapping data in this segment
                        // (this seems to be the convention)
                        start += overlap;
                    }
                    stream
                }
            };
            // concatenate data with this stream
            stream.extend(from(start));
            hset(&obj, b"Stream", Scalar::Str(stream));
            // save value for this tag if stream is complete
            let size = hget(&obj, b"Size").to_iv();
            let mut stream = hget(&obj, b"Stream").to_bytes().into_owned();
            if stream.len() as i64 >= size {
                if stream.len() as i64 > size {
                    warn(et, b"Extra data in FPXR segment (truncated)", 0)?;
                    stream.truncate(size as usize);
                }
                // handle this tag
                handle_stream(et, table, &obj, stream)?;
                hdelete(&obj, b"Stream"); // done with this stream
            }
        // hack for improperly stored FujiFilm PreviewImage (stored with no contents list)
        } else if index == 512
            && dir_len > 60
            && (preview.is_true()
                || (dir_len > 64 && substr_bytes(&data, dir_start + 60, 4) == b"\xff\xd8\xff\xdb"))
        {
            // recombine PreviewImage, skipping 13-byte FPXR header + 47-byte Fuji header
            let mut preview = preview.to_bytes().into_owned();
            preview.extend(from(dir_start + 60));
            et.set_member(b"FujiPreview", Scalar::Str(preview));
        } else if index != 255 {
            // (Kodak uses index 255 for a free segment in images from some cameras)
            warn(
                et,
                format!("Unlisted FPXR segment (index {index})").as_bytes(),
                0,
            )?;
        }
    } else if type_ != 3 {
        // not a "Reserved" segment
        warn(
            et,
            format!("Unknown FPXR segment (type {type_})").as_bytes(),
            0,
        )?;
    }

    // clean up if this was the last FPXR segment
    if dir_info.last_fpxr {
        if let Scalar::ArrayRef(list) = et.member(b"FPXR") {
            let list = list.borrow().clone();
            for obj in &list {
                let stream = hget(obj, b"Stream").to_bytes().into_owned();
                if stream.is_empty() {
                    continue;
                }
                // parse it even though it isn't the proper length
                handle_stream(et, table, obj, stream)?;
            }
            et.delete_member(b"FPXR"); // delete our temporary variables
        }
        let preview = et.member(b"FujiPreview");
        if preview.is_true() {
            found_tag(et, &Scalar::from("PreviewImage"), preview, &[])?;
            et.delete_member(b"FujiPreview");
        }
    }
    Ok(1)
}

/// ProcessFPXR's HandleTag call for a stream of its contents list.
fn handle_stream(
    et: &mut ExifTool,
    table: &Scalar,
    obj: &Scalar,
    stream: Vec<u8>,
) -> Result<(), PerlError> {
    let parms = HandleParms {
        data_pt: Some(new_data_pt(stream.clone())),
        tag_info: Some(hget(obj, b"TagInfo")),
        ..HandleParms::default()
    };
    let name = hget(obj, b"Name").to_bytes().into_owned();
    handle_tag(et, table, &name, Some(Scalar::Str(stream)), parms)?;
    Ok(())
}
