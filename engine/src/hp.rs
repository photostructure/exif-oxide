//! Ports of subs from `lib/Image/ExifTool/HP.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, get_int, handle_tag, options_get, process_directory, set_byte_order,
    substr_bytes, tag_table_keys, HandleParms,
};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};
use crate::regex;

/// `ProcessTDHD($et, $dirInfo, $tagTablePtr)`: the APP6 "TDHD" segment of
/// the Photosmart R837, a list of tags with a 4-byte ID, a type and a size.
pub(crate) fn process_tdhd(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let data_pos = dir_info.data_pos;
    let mut pos = dir_info.dir_start.expect("DirStart");
    let dir_end = pos + dir_info.dir_len.expect("DirLen");
    let unknown = options_get(et, "Unknown").is_true();
    if options_get(et, "Verbose").is_true() {
        return Err(PerlError::Unsupported("Verbose option (VerboseDir)".into()));
    }
    set_byte_order(et, b"II");
    while pos + 12 < dir_end {
        let tag = substr_bytes(&data, pos, 4);
        let type_ = get_int(et, &data, pos + 4, 4)?;
        let size = get_int(et, &data, pos + 8, 4)?;
        pos += 12;
        if pos + size > dir_end {
            // (Perl also tests for a negative size, which Get32u can't return)
            break;
        }
        if type_ == 0x10001 {
            // this is a subdirectory containing more tags
            let mut sub_info = DirInfo {
                data_pt: Some(data_pt.clone()),
                data_pos,
                dir_start: Some(pos),
                dir_len: Some(size),
                ..DirInfo::default()
            };
            process_directory(et, &mut sub_info, table, None)?;
        } else {
            if !hget(table, &tag).is_true() && unknown {
                // (remove invalid characters)
                let name = tag
                    .iter()
                    .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
                let name = b"HP_TDHD_".iter().chain(name).copied().collect();
                let mut tag_info = PerlHash::new();
                tag_info.insert(b"Name".to_vec(), Scalar::Str(name));
                tag_info.insert(b"Unknown".to_vec(), Scalar::Int(1));
                // guess format based on data size
                let format = match size {
                    1 => Some("int8u"),
                    2 => Some("int16u"),
                    4 => Some("int32s"),
                    _ => None,
                };
                if let Some(format) = format {
                    tag_info.insert(b"Format".to_vec(), Scalar::from(format));
                } else if size > 80 {
                    tag_info.insert(b"Binary".to_vec(), Scalar::Int(1));
                }
                add_tag_to_table(table, &tag, Scalar::new_hash(tag_info), false)?;
            }
            let parms = HandleParms {
                data_pt: Some(data_pt.clone()),
                data_pos,
                start: Some(pos),
                size: Some(size),
                ..HandleParms::default()
            };
            handle_tag(et, table, &tag, None, parms)?;
        }
        pos += size;
    }
    Ok(1)
}

/// `ProcessHP($et, $dirInfo, $tagTablePtr)`: maker notes of "name: value"
/// text, with a preview image somewhere in them.
pub(crate) fn process_hp(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => dir_info.data_len.expect("DataLen") - dir_start,
    };

    // look for known text-type tags
    if dir_start != 0 || dir_len != data.len() as i64 {
        data = substr_bytes(&data, dir_start, dir_len);
    }
    // brute-force scan for PreviewImage
    if hget(table, b"PreviewImage").is_true() {
        if let Some(m) = regex::find_at(br"(\xff\xd8\xff\xdb.*\xff\xd9)", "s", &data, 0)? {
            let preview = Scalar::Str(data[m.start..m.end].to_vec());
            let parms = HandleParms::default();
            handle_tag(et, table, b"PreviewImage", Some(preview), parms)?;
            // truncate preview to speed subsequent tag scans
            data.truncate(m.start);
        }
    }
    // scan for other tag ID's
    let mut tag_ids = tag_table_keys(table);
    tag_ids.sort();
    for tag_id in tag_ids {
        if tag_id == b"PreviewImage" {
            continue;
        }
        let pattern = [&tag_id[..], br":\s*([\x20-\x7e]+)"].concat();
        let Some(m) = regex::find_at(&pattern, "i", &data, 0)? else {
            continue;
        };
        let val = regex::group(&data, &m, 1).expect("group 1");
        let parms = HandleParms::default();
        handle_tag(et, table, &tag_id, Some(Scalar::from(val)), parms)?;
    }
    Ok(1)
}
