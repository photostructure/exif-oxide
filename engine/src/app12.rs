//! Ports of subs from `lib/Image/ExifTool/APP12.pm`: the "Picture Info"
//! segment of older cameras and Photoshop's "Ducky" segment.

use crate::exiftool::{
    add_tag_to_table, found_tag, get_int, get_tag_info, handle_tag, set_byte_order, substr_bytes,
    warn, Found, HandleParms,
};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{needs_known_tables, DirInfo, ExifTool};
use crate::regex;

/// `ProcessDucky($et, $dirInfo, $tagTablePtr)`: a list of data blocks, each
/// with a type and a length. Returns 1.
pub fn process_ducky(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let mut pos = dir_info.dir_start.unwrap_or(0);
    let dir_end = pos + dir_info.dir_len.unwrap_or(0);
    set_byte_order(et, b"MM");
    // process all data blocks in Ducky segment
    while pos + 4 <= dir_end {
        let tag = get_int(et, &data, pos, 2)?;
        let len = get_int(et, &data, pos + 2, 2)?;
        pos += 4;
        if pos + len > dir_end {
            warn(et, b"Invalid Ducky block length", 0)?;
            break;
        }
        let val = data[pos as usize..(pos + len) as usize].to_vec();
        handle_tag(
            et,
            table,
            tag.to_string().as_bytes(),
            Some(Scalar::Str(val)),
            HandleParms {
                data_pt: Some(data_pt.clone()),
                data_pos: dir_info.data_pos,
                start: Some(pos),
                size: Some(len),
                ..HandleParms::default()
            },
        )?;
        pos += len;
    }
    Ok(1)
}

/// `ProcessAPP12($et, $dirInfo, $tagTablePtr)`: section headers ("[Camera
/// Info]") and "tag=value" pairs. Returns whether it found any.
pub fn process_app12(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let data_len = data.len() as i64;
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_len - dir_start,
    };
    if dir_len != dir_start + data_len {
        if !(0..=data_len).contains(&dir_start) || dir_len < 0 {
            // (Perl counts from the end of the data, or warns on stderr)
            return Err(PerlError::Unsupported(
                "APP12 Picture Info outside its data".into(),
            ));
        }
        data = substr_bytes(&data, dir_start, dir_len);
    }
    let mut success = 0;
    let mut section: Vec<u8> = Vec::new();
    // this regular expression is a bit complex, but basically we are looking for
    // section headers (eg. "[Camera Info]") and tag/value pairs (eg. "tag=value",
    // where "value" may contain white space), separated by spaces or CR/LF.
    // (APP12 uses CR/LF, but Olympus TextualInfo is similar and uses spaces)
    let tokens = br"(\[.*?\]|[\w#-]+=[\x20-\x7e]+?(?=\s*([\n\r\0]|[\w#-]+=|\[|$)))";
    for m in regex::find_all(tokens, "", &data)? {
        let token = regex::group(&data, &m, 1).expect("group 1");
        success = 1;
        // was this a section name?
        if regex::is_match_at(br"^\[(.*)\]", "", token)? {
            section = regex::find_at(br"\[(\S+) ?Info\]", "i", token, 0)?
                .and_then(|m| regex::group(token, &m, 1).map(<[u8]>::to_vec))
                .unwrap_or_default();
            continue;
        }
        let m = regex::find_at(br"(\S+)=(.+)", "", token, 0)?.expect("a tag=value token");
        let tag = regex::group(token, &m, 1).expect("group 1");
        let val = regex::group(token, &m, 2).expect("group 2");
        let tag_info = match get_tag_info(et, table, tag, None)? {
            Found::Info(info) => info,
            _ => {
                // (the first section with this tag decides its group)
                needs_known_tables("an unknown tag in APP12 text")?;
                // add new tag to table
                let mut info = PerlHash::new();
                info.insert(b"Name".to_vec(), perl::ucfirst(&Scalar::from(tag)));
                // put in Camera group if information in "Camera" section
                if regex::is_match_at(b"camera", "i", &section)? {
                    let mut groups = PerlHash::new();
                    groups.insert(b"2".to_vec(), Scalar::from("Camera"));
                    info.insert(b"Groups".to_vec(), Scalar::new_hash(groups));
                }
                add_tag_to_table(table, tag, Scalar::new_hash(info), false)?
            }
        };
        found_tag(et, &tag_info, Scalar::from(val), &[])?;
    }
    Ok(success)
}
