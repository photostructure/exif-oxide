//! Port of `lib/Image/ExifTool/PrintIM.pm`: Epson's Print Image Matching
//! data, in an IFD0 or maker-note tag.

use crate::exiftool::{get_int, handle_tag, toggle_byte_order, warn, HandleParms};
use crate::perl::{PerlError, Scalar};
use crate::reader::{DirInfo, ExifTool};

/// `ProcessPrintIM($et, $dirInfo, $tagTablePtr)`: 1 on success.
pub fn process_print_im(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let offset = dir_info.dir_start.unwrap_or(0);
    let size = dir_info.dir_len.unwrap_or(0);

    if size == 0 {
        warn(et, b"Empty PrintIM data", 1)?;
        return Ok(0);
    }
    if size <= 15 {
        warn(et, b"Bad PrintIM data", 0)?;
        return Ok(0);
    }
    let data = data_pt.borrow().clone();
    let header = data.get(offset as usize..).unwrap_or_default();
    if !header.starts_with(b"PrintIM") {
        warn(et, b"Invalid PrintIM header", 0)?;
        return Ok(0);
    }
    // check size of PrintIM block
    let mut num = get_int(et, &data, offset + 14, 2)?;
    if size < 16 + num * 6 {
        // size is too big, maybe byte ordering is wrong
        toggle_byte_order(et);
        num = get_int(et, &data, offset + 14, 2)?;
        if size < 16 + num * 6 {
            warn(et, b"Bad PrintIM size", 0)?;
            return Ok(0);
        }
    }
    let version = header.iter().skip(8).take(4).copied().collect();
    handle_tag(
        et,
        table,
        b"PrintIMVersion",
        Some(Scalar::Str(version)),
        HandleParms {
            data_pt: Some(data_pt.clone()),
            start: Some(offset + 8),
            size: Some(4),
            ..HandleParms::default()
        },
    )?;
    for n in 0..num {
        let pos = offset + 16 + n * 6;
        let tag = get_int(et, &data, pos, 2)?;
        let val = get_int(et, &data, pos + 2, 4)?;
        handle_tag(
            et,
            table,
            tag.to_string().as_bytes(),
            Some(Scalar::Int(val)),
            HandleParms {
                index: Some(n),
                data_pt: Some(data_pt.clone()),
                start: Some(pos + 2),
                size: Some(4),
                ..HandleParms::default()
            },
        )?;
    }
    Ok(1)
}
