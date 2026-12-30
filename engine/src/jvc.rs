//! Ports of subs from `lib/Image/ExifTool/JVC.pm`, in source order.

use crate::exiftool::{found_tag, get_tag_info, options_get, substr_bytes, warn};
use crate::expr::port::group;
use crate::perl::{PerlError, Scalar};
use crate::reader::{DirInfo, ExifTool};
use crate::regex;

/// `ProcessJVCText($et, $dirInfo, $tagTablePtr)`: maker notes of
/// "TAG:value" text.
pub(crate) fn process_jvc_text(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    if options_get(et, "Unknown").is_true() {
        // (Perl adds the tags it doesn't know to the table)
        return Err(PerlError::Unsupported("unknown JVC text tags".into()));
    }
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => dir_info.data_len.expect("DataLen") - dir_start,
    };

    let data = substr_bytes(&data, dir_start, dir_len);
    // validate text maker notes
    if !data.starts_with(b"VER:") {
        warn(et, b"Bad JVC text maker notes", 0)?;
        return Ok(0);
    }
    for m in regex::find_all(br"([A-Z]+):(.{3,4})", "s", &data)? {
        let (tag, val) = (group(&data, &m, 1), group(&data, &m, 2));
        if let Some(tag_info) = get_tag_info(et, table, &tag.to_bytes(), None)?.info() {
            found_tag(et, tag_info, val, &[])?;
        }
    }
    Ok(1)
}
