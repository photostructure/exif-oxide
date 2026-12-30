//! Ports of subs from `lib/Image/ExifTool/ASF.pm`, in source order.

use crate::charset::utf16_to_latin;
use crate::exiftool::{
    decode_in_order, get16u, get32u, get64, get_tag_info, get_tag_table, handle_tag, options_get,
    process_directory, read_value, set_byte_order, set_file_type, warn, HandleParms,
};
use crate::expr::port::arg;
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, new_data_pt, same_ref, DataPt, DirInfo, ExifTool};
use crate::regex;

/// `unpack("x${pos}v", $$dataPt)`, inside the data
fn le16(data: &[u8], pos: usize) -> usize {
    u16::from_le_bytes([data[pos], data[pos + 1]]).into()
}

/// `unpack("x${pos}V", $$dataPt)`, inside the data
fn le32(data: &[u8], pos: usize) -> usize {
    u32::from_le_bytes(data[pos..pos + 4].try_into().expect("four bytes")) as usize
}

/// `$et->Decode($val, 'UTF16', 'II')`
fn decode_utf16(et: &mut ExifTool, val: &[u8]) -> Result<Scalar, PerlError> {
    decode_in_order(et, Scalar::from(val), b"UTF16", b"II")
}

/// `$et->HandleTag($tagTablePtr, $tag, $val)`
fn tag(et: &mut ExifTool, table: &Scalar, tag: &str, val: Scalar) -> Result<(), PerlError> {
    let parms = HandleParms::default();
    handle_tag(et, table, tag.as_bytes(), Some(val), parms)?;
    Ok(())
}

/// `$$dirInfo{DataPt}`. ProcessASF gives every sub here but ProcessPicture an
/// object's whole data, so `$$dirInfo{DirLen}` is its length.
fn data_of(dir_info: &DirInfo) -> DataPt {
    dir_info.data_pt.clone().expect("DataPt")
}

/// `GetGUID($val)`: a 16-byte GUID as text; a value of another length is
/// returned unchanged.
pub fn get_guid(val: &[u8]) -> Scalar {
    let Ok(mut b) = <[u8; 16]>::try_from(val) else {
        return Scalar::Str(val.to_vec());
    };
    // must do some byte swapping
    b[0..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    let hex: String = b.iter().map(|b| format!("{b:02X}")).collect();
    Scalar::from(
        format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        )
        .as_str(),
    )
}

fn get_guid_helper(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    Ok(get_guid(&arg(args, 0).to_bytes()))
}

/// `ProcessContentDescription($et, $dirInfo, $tagTablePtr)`
pub(crate) fn process_content_description(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = data_of(dir_info);
    let data = &data_pt.borrow()[..];
    if data.len() < 10 {
        return Ok(0);
    }
    let mut pos = 10;
    for (i, name) in ["0", "1", "2", "3", "4"].into_iter().enumerate() {
        let len = le16(data, 2 * i);
        if len == 0 {
            continue;
        }
        let Some(val) = data.get(pos..pos + len) else {
            return Ok(0);
        };
        let val = decode_utf16(et, val)?;
        tag(et, table, name, val)?;
        pos += len;
    }
    Ok(1)
}

/// `ProcessContentBranding($et, $dirInfo, $tagTablePtr)`
pub(crate) fn process_content_branding(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = data_of(dir_info);
    let data = &data_pt.borrow()[..];
    if data.len() < 40 {
        return Ok(0);
    }
    // decode banner image type
    tag(et, table, "0", Scalar::Int(le32(data, 0) as i64))?;
    // decode banner image, banner URL and copyright URL
    let mut pos = 4;
    for name in ["1", "2", "3"] {
        if pos + 4 > data.len() {
            return Ok(0);
        }
        let size = le32(data, pos);
        pos += 4;
        if size == 0 {
            continue;
        }
        let Some(val) = data.get(pos..pos + size) else {
            return Ok(0);
        };
        tag(et, table, name, Scalar::from(val))?;
        pos += size;
    }
    Ok(1)
}

/// `ReadASF($et, $dataPt, $pos, $format, $size)`: a value inside the data.
fn read_asf(
    et: &mut ExifTool,
    data: &[u8],
    pos: usize,
    format: usize,
    size: usize,
) -> Result<Scalar, PerlError> {
    let read = |et: &ExifTool, format: &[u8]| -> Result<Scalar, PerlError> {
        Ok(read_value(et, data, pos as i64, format, None, Some(size as i64), false)?.0)
    };
    match format {
        // unicode string
        0 => decode_utf16(et, &data[pos..pos + size]),
        // 4-byte boolean (ReadValue gives an empty string for fewer bytes)
        2 => {
            let vals = read(et, b"int32u")?;
            let vals = vals.to_bytes();
            let vals = vals.split(|&b| b == b' ').map(|val| match val {
                b"" | b"0" => "False",
                _ => "True",
            });
            Ok(Scalar::from(vals.collect::<Vec<_>>().join(" ").as_str()))
        }
        3 => read(et, b"int32u"),
        4 => read(et, b"int64u"),
        5 => read(et, b"int16u"),
        // any other format (including 1, byte array): return raw data
        _ => Ok(Scalar::from(&data[pos..pos + size])),
    }
}

/// What ProcessExtendedContentDescription and ProcessMetadata do with an
/// entry: `name` is UTF-16, and `value` the position, format and size.
fn handle_entry(
    et: &mut ExifTool,
    table: &Scalar,
    data_pt: &DataPt,
    name: &[u8],
    value: (usize, usize, usize),
) -> Result<(), PerlError> {
    let (pos, format, size) = value;
    let tag = utf16_to_latin(et, name)?;
    let tag = tag.strip_prefix(b"WM/").unwrap_or(&tag); // remove leading "WM/"
    let val = read_asf(et, &data_pt.borrow(), pos, format, size)?;
    let parms = HandleParms {
        data_pt: Some(data_pt.clone()),
        start: Some(pos as i64),
        size: Some(size as i64),
        ..HandleParms::default()
    };
    handle_tag(et, table, tag, Some(val), parms)?;
    Ok(())
}

/// `ProcessExtendedContentDescription($et, $dirInfo, $tagTablePtr)`
pub(crate) fn process_extended_content_description(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = data_of(dir_info);
    let data = &data_pt.borrow()[..];
    if data.len() < 2 {
        return Ok(0);
    }
    let count = get16u(et, data, 0)?.to_iv();
    let mut pos = 2;
    for _ in 0..count {
        if pos + 6 > data.len() {
            return Ok(0);
        }
        let name_len = le16(data, pos);
        pos += 2;
        if pos + name_len + 4 > data.len() {
            return Ok(0);
        }
        let name = &data[pos..pos + name_len];
        pos += name_len;
        let (d_type, d_len) = (le16(data, pos), le16(data, pos + 2));
        pos += 4;
        if pos + d_len > data.len() {
            return Ok(0);
        }
        handle_entry(et, table, &data_pt, name, (pos, d_type, d_len))?;
        pos += d_len;
    }
    Ok(1)
}

/// `ProcessMetadata($et, $dirInfo, $tagTablePtr)`: the metadata library.
pub(crate) fn process_metadata(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = data_of(dir_info);
    let data = &data_pt.borrow()[..];
    if data.len() < 2 {
        return Ok(0);
    }
    let count = get16u(et, data, 0)?.to_iv();
    let mut pos = 2;
    for _ in 0..count {
        if pos + 12 > data.len() {
            return Ok(0);
        }
        // (after the index and the stream, which aren't used)
        let (name_len, d_type) = (le16(data, pos + 4), le16(data, pos + 6));
        let d_len = le32(data, pos + 8);
        pos += 12;
        if pos + name_len + d_len > data.len() {
            return Ok(0);
        }
        let name = &data[pos..pos + name_len];
        pos += name_len;
        handle_entry(et, table, &data_pt, name, (pos, d_type, d_len))?;
        pos += d_len;
    }
    Ok(1)
}

/// `ProcessPicture($et, $dirInfo, $tagTablePtr)`: the WM/Picture preview.
pub(crate) fn process_picture(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = data_of(dir_info);
    let start = dir_info.dir_start.expect("DirStart") as usize;
    let len = dir_info.dir_len.expect("DirLen") as usize;
    if len <= 9 {
        return Ok(0);
    }
    let data = &data_pt.borrow()[start..start + len];
    // extract picture type and length
    let pic_len = le32(data, 1);
    tag(et, table, "0", Scalar::Int(data[0].into()))?;
    // extract mime type and description strings (null-terminated unicode strings)
    let Some(n) = (len - 5).checked_sub(pic_len) else {
        return Ok(0);
    };
    if n & 1 != 0 || n < 4 {
        return Ok(0);
    }
    let (text, picture) = data[5..].split_at(n);
    if let Some(m) = regex::find_at(br"^((?:..)*?)\0\0((?:..)*?)\0\0", "s", text, 0)? {
        let group = |n| regex::group(text, &m, n).expect("a group that always matches");
        let mime = decode_utf16(et, group(1))?;
        tag(et, table, "1", mime)?;
        if !group(2).is_empty() {
            let desc = decode_utf16(et, group(2))?;
            tag(et, table, "2", desc)?;
        }
    }
    tag(et, table, "3", Scalar::from(picture))?;
    Ok(1)
}

/// `ProcessCodecList($et, $dirInfo, $tagTablePtr)`
pub(crate) fn process_codec_list(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = data_of(dir_info);
    let data = &data_pt.borrow()[..];
    if data.len() < 20 {
        return Ok(0);
    }
    let int16 = |et: &ExifTool, pos: usize| -> Result<usize, PerlError> {
        Ok(get16u(et, data, pos as i64)?.to_iv() as usize)
    };
    let count = get32u(et, data, 16)?.to_iv();
    let mut pos = 20;
    for _ in 0..count {
        if pos + 8 > data.len() {
            return Ok(0);
        }
        let type_ = match int16(et, pos)? {
            1 => "VideoCodec",
            2 => "AudioCodec",
            _ => "OtherCodec",
        };
        // stupid Windows programmers: these lengths are in characters (others are in bytes)
        let name_len = int16(et, pos + 2)? * 2;
        pos += 4;
        if pos + name_len + 2 > data.len() {
            return Ok(0);
        }
        let name = decode_utf16(et, &data[pos..pos + name_len])?;
        tag(et, table, &format!("{type_}Name"), name)?;
        let desc_len = int16(et, pos + name_len)? * 2;
        pos += name_len + 2;
        if pos + desc_len + 2 > data.len() {
            return Ok(0);
        }
        let desc = decode_utf16(et, &data[pos..pos + desc_len])?;
        tag(et, table, &format!("{type_}Description"), desc)?;
        let info_len = int16(et, pos + desc_len)?;
        pos += desc_len + 2 + info_len;
    }
    Ok(1)
}

/// `ProcessASF($et, $dirInfo)`: 1 on success, 0 if this isn't an ASF file.
/// (Header objects, whose table names this sub too, are read in the same loop.)
pub(crate) fn process_asf(et: &mut ExifTool) -> Result<i64, PerlError> {
    if options_get(et, "Verbose").is_true() {
        return Err(PerlError::Unsupported("Verbose option".into()));
    }
    let mut tag_table: Option<Scalar> = None;
    let mut parent_table = Vec::new();
    let mut child_end = Vec::new();
    let mut pos = 0;
    let mut buff = Vec::new();
    let err: Option<&[u8]> = loop {
        if et.raf.as_mut().expect("open file").read(&mut buff, 24) != 24 {
            break None;
        }
        pos += 24;
        let tag = get_guid(&buff[..16]).to_bytes().into_owned();
        let mut table = match &tag_table {
            Some(table) => table.clone(),
            None => {
                // verify this is a valid ASF file
                if tag != b"75B22630-668E-11CF-A6D9-00AA0062CE6C" {
                    break None;
                }
                let ext = et.member(b"FILE_EXT").to_bytes().into_owned();
                let known = regex::is_match_at(b"^(ASF|WMV|WMA|DIVX)$", "", &ext)?;
                let file_type = if known { &ext[..] } else { b"ASF" };
                set_file_type(et, Some(file_type), None, None)?;
                set_byte_order(et, b"II");
                let main = get_tag_table(b"Image::ExifTool::ASF::Main")?;
                tag_table.insert(main.expect("ASF::Main")).clone()
            }
        };
        let size = get64(et, &buff, 16, false)?.sub(&Scalar::Int(24));
        if size.num_lt(&Scalar::Int(0)) || size.num_gt(&Scalar::Int(0x7fff_ffff * 4_294_967_296)) {
            break Some(b"Invalid ASF object size");
        }
        let size = size.to_iv();
        if size > 0x7fff_ffff {
            // (LargeFileSupport is 1, its default. A size that would take $pos past
            // the highest position is one that the file can't seek by.)
            if et.raf.as_mut().expect("open file").seek(size, 1) {
                pos += size;
                continue;
            }
            break Some(b"Error seeking past large ASF object");
        }
        // go back to parent tag table if done with previous children
        if child_end.last().is_some_and(|&end| pos >= end) {
            child_end.pop();
            table = parent_table.pop().expect("a parent for each child");
            tag_table = Some(table.clone());
        }
        let tag_info = get_tag_info(et, &table, &tag, None)?.info().cloned();
        let subdir = tag_info.as_ref().map(|info| hget(info, b"SubDirectory"));
        if let (Some(tag_info), Some(subdir @ Scalar::HashRef(_))) = (tag_info, subdir) {
            let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?;
            let sub_table = sub_table.expect("a table of the slice");
            let raf = et.raf.as_mut().expect("open file");
            let process_proc = hget(&sub_table, b"PROCESS_PROC");
            let process_asf = Scalar::CodeRef("Image::ExifTool::ASF::ProcessASF".into());
            if same_ref(&process_proc, &process_asf) {
                // (every such directory has a Size)
                let skip = hget(&subdir, b"Size").to_iv();
                if !raf.seek(skip, 1) {
                    break Some(b"Seek error");
                }
                // continue processing linearly using subTable
                parent_table.push(table);
                child_end.push(pos + size);
                tag_table = Some(sub_table);
                pos += skip;
                continue;
            }
            if raf.read(&mut buff, size) as i64 != size {
                break Some(b"Unexpected end of file");
            }
            let name = hget(&tag_info, b"Name").to_bytes().into_owned();
            let mut subdir_info = DirInfo {
                data_pt: Some(new_data_pt(std::mem::take(&mut buff))),
                dir_start: Some(0),
                dir_len: Some(size),
                dir_name: Some(name.clone()),
                ..DirInfo::default()
            };
            let proc_ = hget(&subdir, b"ProcessProc");
            if process_directory(et, &mut subdir_info, &sub_table, Some(&proc_))? == 0 {
                let msg = [b"Error processing ", &name[..], b" directory"].concat();
                warn(et, &msg, 0)?;
            }
            pos += size;
            continue;
        }
        // skip the block
        if !et.raf.as_mut().expect("open file").seek(size, 1) {
            break Some(b"Seek error");
        }
        pos += size;
    };
    if let Some(err) = err {
        warn(et, err, 0)?;
    }
    Ok(tag_table.is_some().into())
}

pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::ASF::GetGUID",
    port: get_guid_helper,
    takes_reader: false,
    one_value: true,
}];
