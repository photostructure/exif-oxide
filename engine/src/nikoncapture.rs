//! Ports of subs from `lib/Image/ExifTool/NikonCapture.pm`.

use crate::exiftool::{get_int, get_tag_info, handle_tag, read_value, set_byte_order, HandleParms};
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};

/// `ProcessNikonCapture($et, $dirInfo, $tagTablePtr)`: a 22-byte header, then
/// each value after a 22-byte header with its tag ID and size.
pub fn process_nikon_capture(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let dir_start = dir_info.dir_start.expect("DirStart");
    let dir_end = dir_start + dir_info.dir_len.expect("DirLen");
    let mut success = 0;
    set_byte_order(et, b"II");
    let mut pos = dir_start + 22;
    while pos + 22 < dir_end {
        let tag_id = get_int(et, &data, pos, 4)?.to_string().into_bytes();
        let mut size = get_int(et, &data, pos + 18, 4)? - 4;
        pos += 22;
        if size < 0 || pos + size > dir_end {
            break;
        }
        if let Some(tag_info) = get_tag_info(et, table, &tag_id, None)?.info() {
            // (note that Writable will be 0 for Unknown tags)
            let mut format = hget(tag_info, b"Format");
            if !format.is_true() {
                format = hget(tag_info, b"Writable");
            }
            // generate a reasonable default format type for short values
            if !format.is_true() && matches!(size, 1 | 2 | 4) {
                format = Scalar::Str(format!("int{}u", size * 8).into());
            }
            let mut value = Scalar::Undef;
            if format.is_true() {
                let format = format.to_bytes();
                let mut count = 1;
                if matches!(&format[..], b"string" | b"undef") {
                    // patch Nikon bug in size of some values (HistogramXML)
                    let adjust = hget(tag_info, b"AdjustSize");
                    if adjust.is_true() {
                        size += adjust.to_iv();
                    }
                    count = size;
                }
                value = read_value(et, &data, pos, &format, Some(count), Some(size), false)?.0;
            }
            let found = handle_tag(
                et,
                table,
                &tag_id,
                value.is_defined().then_some(value),
                HandleParms {
                    data_pt: Some(data_pt.clone()),
                    data_pos: dir_info.data_pos,
                    base: dir_info.base,
                    start: Some(pos),
                    size: Some(size),
                    ..HandleParms::default()
                },
            )?;
            if found.is_some() {
                success = 1;
            }
        }
        pos += size;
    }
    Ok(success)
}
