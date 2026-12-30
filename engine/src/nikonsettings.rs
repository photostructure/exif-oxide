//! Ports of subs from `lib/Image/ExifTool/NikonSettings.pm`.

use crate::exiftool::{get_int, handle_tag, warn, HandleParms};
use crate::perl::{PerlError, Scalar};
use crate::reader::{DirInfo, ExifTool};

/// `ProcessNikonSettings($et, $dirInfo, $tagTablePtr)`: a 24-byte header,
/// then 8 bytes per setting.
pub fn process_nikon_settings(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let dir_len = dir_info.dir_len.expect("DirLen");
    if dir_len < 24 {
        return Ok(0); // sanity check
    }
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let start = dir_info.dir_start.expect("DirStart");
    let mut num = get_int(et, &data, start + 0x14, 4)?;
    let n = (dir_len - 0x18) / 8;
    if n < num {
        let missing = format!("Missing {} NikonSettings entries", num - n);
        warn(et, missing.as_bytes(), 1)?;
        num = n;
    } else if n > num {
        warn(et, b"Unused space in NikonSettings directory", 1)?;
    }
    for i in 0..num {
        let entry = start + 0x18 + i * 8;
        let tag = get_int(et, &data, entry, 2)?;
        // this is odd, but either the format is 16-bit and always big-endian,
        // or it is 8-bit and we have an unknown byte in the entry...
        let fmt = get_int(et, &data, entry + 3, 1)?;
        let val = get_int(et, &data, entry + 4, 4)?;
        // abort if the tag has a format that we haven't yet seen
        // (assuming this is a size/format code.  So far we have only seen a code of 4)
        if fmt != 4 {
            // (Perl's string is in single quotes, so $fmt isn't interpolated)
            let unknown = format!("Unknown format $fmt for NikonSettings tag 0x{tag:04x}");
            warn(et, unknown.as_bytes(), 0)?;
            break;
        }
        handle_tag(
            et,
            table,
            tag.to_string().as_bytes(),
            Some(Scalar::Int(val)),
            HandleParms {
                data_pt: Some(data_pt.clone()),
                data_pos: dir_info.data_pos,
                base: dir_info.base,
                start: Some(entry + 4),
                size: Some(4),
                format: Some(b"int32u".to_vec()),
                index: Some(i),
                ..HandleParms::default()
            },
        )?;
    }
    Ok(1)
}
