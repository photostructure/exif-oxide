//! Ports of subs from `lib/Image/ExifTool/SigmaRaw.pm`, in source order.

use crate::exiftool::{
    decode_in_order, found_tag, get_tag_info, get_tag_table, handle_tag, options_get,
    process_binary_data, process_directory, process_jpeg, set_byte_order, set_file_type,
    substr_bytes, warn, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hget, new_data_pt, DirInfo, ExifTool};
use crate::writer::image_data_hash;

/// `Get32u` of little-endian data that is known to be long enough
/// (`unpack('V', ...)`).
fn le32(data: &[u8], at: usize) -> i64 {
    let bytes = data[at..at + 4].try_into().expect("four bytes");
    i64::from(u32::from_le_bytes(bytes))
}

/// `$$dirInfo{RAF}` of the X3F subs: the open file.
fn file(et: &mut ExifTool) -> &mut RandomAccess {
    et.raf.as_mut().expect("open file")
}

/// `ExtractUnicodeString($et, $chars, $pos)`: the null-terminated text at a
/// position in a list of characters.
fn extract_unicode_string(
    et: &mut ExifTool,
    chars: &[u16],
    pos: usize,
) -> Result<Scalar, PerlError> {
    let text = chars[pos..].iter().take_while(|&&c| c != 0);
    let buff = text.flat_map(|c| c.to_le_bytes()).collect();
    decode_in_order(et, Scalar::Str(buff), b"UTF16", b"II")
}

/// `ProcessX3FHeader($et, $dirInfo, $tagTablePtr)`: the header, then the
/// extended one of versions 2.1 to 2.3: 32 tag numbers and their values.
pub fn process_x3f_header(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let hdr_len = dir_info.dir_len.expect("DirLen");

    // process the static header structure first
    process_binary_data(et, dir_info, table)?;

    // process extended data if available
    if data_pt.borrow().len() as i64 - hdr_len >= 160 {
        let table =
            get_tag_table(b"Image::ExifTool::SigmaRaw::HeaderExt")?.expect("SigmaRaw::HeaderExt");
        let tags = substr_bytes(&data_pt.borrow(), hdr_len, 32);
        for (i, tag) in (0..).zip(tags) {
            if tag == 0 {
                continue;
            }
            let parms = HandleParms {
                index: Some(i),
                data_pt: Some(data_pt.clone()),
                start: Some(hdr_len + 32 + i * 4),
                size: Some(4),
                ..HandleParms::default()
            };
            handle_tag(et, &table, tag.to_string().as_bytes(), None, parms)?;
        }
    }
    Ok(1)
}

/// `ProcessX3FProperties($et, $dirInfo, $tagTablePtr)`: pairs of positions
/// in a list of UTF-16 characters, of a tag's name and its value.
pub fn process_x3f_properties(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    if options_get(et, "Unknown").is_true() {
        // (Perl adds the tags it doesn't know to the table)
        return Err(PerlError::Unsupported("unknown X3F properties".into()));
    }
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let size = data.len() as i64;

    if !(size >= 24 && data.starts_with(b"SECp")) {
        warn(et, b"Bad properties header", 0)?;
        return Ok(0);
    }
    let (entries, fmt, len) = (le32(&data, 8), le32(&data, 12), le32(&data, 20));
    if size < 24 + 8 * entries + len {
        warn(et, b"Truncated Property directory", 0)?;
        return Ok(0);
    }
    if fmt != 0 {
        let msg = format!("Unsupported character format {fmt}");
        warn(et, msg.as_bytes(), 0)?;
        return Ok(0);
    }
    let char_pos = 24 + 8 * entries;
    let chars: Vec<u16> = substr_bytes(&data, char_pos, len * 2)
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    for index in 0..entries {
        let at = (index * 8 + 24) as usize;
        let (name_pos, val_pos) = (le32(&data, at), le32(&data, at + 4));
        if name_pos as usize >= chars.len() || val_pos as usize >= chars.len() {
            warn(et, b"Bad Property pointer", 0)?;
            return Ok(0);
        }
        let tag = extract_unicode_string(et, &chars, name_pos as usize)?;
        let val = extract_unicode_string(et, &chars, val_pos as usize)?;
        let parms = HandleParms {
            index: Some(index),
            data_pt: Some(data_pt.clone()),
            start: Some(char_pos + 2 * val_pos),
            size: Some(2 * (val.to_bytes().len() as i64 + 1)),
            ..HandleParms::default()
        };
        handle_tag(et, table, &tag.to_bytes(), Some(val), parms)?;
    }
    Ok(1)
}

/// `ProcessX3FDirectory($et, $dirInfo, $tagTablePtr)`: the X3F directory and
/// the sections it lists. The error string Perl returns is left in `Value`.
pub fn process_x3f_directory(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let start = dir_info.dir_start.expect("DirStart");
    dir_info.value = read_x3f_directory(et, start, table)?.map(|err| Scalar::from(err.as_str()));
    Ok(1)
}

/// The body of `ProcessX3FDirectory`: its error string, if any.
fn read_x3f_directory(
    et: &mut ExifTool,
    dir_start: i64,
    table: &Scalar,
) -> Result<Option<String>, PerlError> {
    if !file(et).seek(dir_start, 0) {
        return Ok(Some("Error seeking to directory start".into()));
    }
    // parse the X3F directory structure
    let mut buff = Vec::new();
    if file(et).read(&mut buff, 12) != 12 {
        return Ok(Some("Truncated X3F image".into()));
    }
    if !buff.starts_with(b"SECd") {
        return Ok(Some("Bad section header".into()));
    }
    let entries = le32(&buff, 8);
    if entries * 12 > i64::from(u32::MAX) {
        // (File::RandomAccess may ask Perl for all of it at once)
        return Err(PerlError::Unsupported("X3F directory over 4 GB".into()));
    }
    let mut dir = Vec::new();
    if file(et).read(&mut dir, entries * 12) as i64 != entries * 12 {
        return Ok(Some("Truncated X3F directory".into()));
    }
    for entry in dir.chunks_exact(12) {
        let (mut offset, mut len, tag) = (le32(entry, 0), le32(entry, 4), &entry[8..]);
        let Some(mut tag_info) = get_tag_info(et, table, tag, None)?.info().cloned() else {
            continue;
        };
        let name = |tag_info: &Scalar| {
            let name = hget(tag_info, b"Name").to_bytes().into_owned();
            String::from_utf8(name).expect("the name of a SigmaRaw::Main tag")
        };
        if !file(et).seek(offset, 0) {
            return Ok(Some(format!("Error seeking for {}", name(&tag_info))));
        }
        if name(&tag_info) == "PreviewImage" {
            // check image header to see if this is a JPEG preview image
            if file(et).read(&mut buff, 28) != 28 {
                return Ok(Some("Error reading PreviewImage header".into()));
            }
            offset += 28;
            len -= 28;
            // ignore all image data but JPEG compressed (version 2.0, type 2, format 18)
            if !buff.starts_with(b"SECi\0\0\x02\0\x02\0\0\0\x12\0\0\0") {
                // do hash on non-preview data if requested
                // (reading a negative length fails)
                if et.image_data_hash.is_some()
                    && buff[8] != 2
                    && (len < 0 || !image_data_hash(et, len as u64))
                {
                    warn(et, b"Error reading SigmaRaw IMAG data", 0)?;
                }
                continue;
            }
            if file(et).read(&mut buff, len) as i64 != len {
                return Ok(Some("Error reading PreviewImage data".into()));
            }
            // check fore EXIF segment, and extract this image as the JpgFromRaw
            if buff.starts_with(b"\xff\xd8\xff\xe1") {
                et.set_member(b"IsJpgFromRaw", Scalar::Int(1));
                let found = get_tag_info(et, table, tag, None)?;
                tag_info = found.info().expect("a tag for JpgFromRaw").clone();
                et.delete_member(b"IsJpgFromRaw");
            }
        } else if file(et).read(&mut buff, len) as i64 != len {
            return Ok(Some(format!("Error reading {} data", name(&tag_info))));
        }
        let subdir = hget(&tag_info, b"SubDirectory");
        if subdir.is_true() {
            let mut info = DirInfo {
                data_pt: Some(new_data_pt(buff.clone())),
                ..DirInfo::default()
            };
            let sub_table =
                get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?.expect("a SigmaRaw table");
            process_directory(et, &mut info, &sub_table, None)?;
        } else {
            // extract metadata from JpgFromRaw
            if name(&tag_info) == "JpgFromRaw" {
                let mut info = DirInfo {
                    parent: Some(b"X3F".to_vec()),
                    raf_data: Some(buff.clone()),
                    ..DirInfo::default()
                };
                let add_to_base = |et: &mut ExifTool, n| {
                    let base = et.member(b"BASE").add(&Scalar::Int(n));
                    et.set_member(b"BASE", base);
                };
                add_to_base(et, offset);
                process_jpeg(et, &mut info)?;
                add_to_base(et, -offset);
                set_byte_order(et, b"II");
            }
            found_tag(et, &tag_info, Scalar::Str(buff.clone()), &[])?;
        }
    }
    Ok(None)
}

/// `ProcessX3F($et, $dirInfo)`, reading: an X3F file: its header, then the
/// sections its directory lists. Version 2.0 and earlier is Unsupported: Perl
/// warns on stderr there about the header length it hasn't set.
pub fn process_x3f(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    if file(et).read(&mut buff, 40) != 40 || !buff.starts_with(b"FOVb") {
        return Ok(0);
    }
    set_byte_order(et, b"II");
    set_file_type(et, None, None, None)?;

    // check version number
    let ver = le32(&buff, 4);
    let text = format!("{}.{}", ver >> 16, ver & 0xffff);
    let ver: f64 = text.parse().expect("a version number");
    if ver > 5.0 {
        let msg = format!("Untested X3F version ({text}). Please submit sample for testing");
        warn(et, msg.as_bytes(), 1)?;
    }
    if ver <= 2.0 {
        return Err(PerlError::Unsupported(format!("X3F version {text}")));
    }
    // read version 2.1/2.2/2.3 extended header
    let (hdr_len, extra) = if ver >= 4.0 {
        (0x300, 0)
    } else {
        // SceneCaptureType string added in 2.3
        // (extended header is 160 bytes)
        (if ver > 2.2 { 104 } else { 72 }, 160)
    };
    let more = hdr_len - buff.len() as i64 + extra;
    let mut buf2 = Vec::new();
    if file(et).read(&mut buf2, more) as i64 != more {
        warn(et, b"Error reading X3F header", 0)?;
        return Ok(1);
    }
    buff.extend(buf2);
    let hdr_type: &[u8] = if ver < 4.0 { b"Header" } else { b"Header4" };
    // process header information
    let table = get_tag_table(b"Image::ExifTool::SigmaRaw::Main")?.expect("SigmaRaw::Main");
    let parms = HandleParms {
        data_pt: Some(new_data_pt(buff.clone())),
        size: Some(hdr_len),
        ..HandleParms::default()
    };
    handle_tag(et, &table, hdr_type, Some(Scalar::Str(buff)), parms)?;
    // read the directory pointer
    if !file(et).seek(-4, 2) {
        warn(et, b"Seek error", 0)?;
        return Ok(1);
    }
    let mut buff = Vec::new();
    if file(et).read(&mut buff, 4) != 4 {
        warn(et, b"Error reading X3F dir pointer", 0)?;
        return Ok(1);
    }
    let mut dir_info = DirInfo {
        raf: true,
        dir_start: Some(le32(&buff, 0)),
        ..DirInfo::default()
    };
    // process the X3F subsections
    process_directory(et, &mut dir_info, &table, None)?;
    if let Some(err) = dir_info.value {
        warn(et, &err.to_bytes(), 0)?;
    }
    Ok(1)
}
