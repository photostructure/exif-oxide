//! Ports of subs from `lib/Image/ExifTool/WriteExif.pl` that the read path
//! reaches (Exif.pm autoloads them), in source order.

use std::collections::BTreeMap;

use crate::exiftool::get_int;
use crate::perl::{split_awk, PerlError, Scalar};
use crate::reader::{hget, ExifTool};
use crate::writer::image_data_hash;

/// WriteExif.pl `ValidateIFD(\%dirInfo)` for a directory of the open file:
/// whether `offset` in the file starts an IFD of 2 to 63 entries whose formats
/// and counts are possible, and whose tags are in order unless
/// `allow_out_of_order_tags`.
pub fn validate_ifd(
    et: &mut ExifTool,
    offset: i64,
    allow_out_of_order_tags: bool,
) -> Result<bool, PerlError> {
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    if !(raf.seek(offset, 0) && raf.read(&mut buff, 2) == 2) {
        return Ok(false);
    }
    let num_entries = get_int(et, &buff, 0, 2)?;
    if !(num_entries > 1 && num_entries < 64) {
        return Ok(false);
    }
    let len = 12 * num_entries;
    let raf = et.raf.as_mut().expect("open file");
    if raf.read(&mut buff, len) as i64 != len {
        return Ok(false);
    }
    let mut last_id = -1;
    for entry in buff.chunks_exact(12) {
        let tag_id = get_int(et, entry, 0, 2)?;
        if !(tag_id > last_id || allow_out_of_order_tags) {
            return Ok(false);
        }
        let format = get_int(et, entry, 2, 2)?;
        if !(format > 0 && format <= 13) {
            return Ok(false);
        }
        if get_int(et, entry, 4, 4)? == 0 {
            return Ok(false);
        }
        last_id = tag_id;
    }
    Ok(true)
}

/// WriteExif.pl `AddImageDataHash($et, $dirInfo, \%offsetInfo)`: hash the
/// image data that the offset tags of one IFD point to. `offset_info` holds
/// the tag information and value of each tag with an `OffsetPair`, by tag ID
/// (a BTreeMap iterates as `sort keys` does).
pub fn add_image_data_hash(et: &mut ExifTool, offset_info: &BTreeMap<Vec<u8>, (Scalar, Scalar)>) {
    // the value of /^\d+$/ text (every value past u64 is past the end of
    // the file too)
    let digits = |v: &Scalar| -> Option<u64> {
        let text = v.to_bytes();
        (!text.is_empty() && text.iter().all(u8::is_ascii_digit)).then(|| {
            text.iter().fold(0u64, |n, b| {
                n.saturating_mul(10).saturating_add(u64::from(b - b'0'))
            })
        })
    };
    for (tag_info, val) in offset_info.values() {
        if !hget(tag_info, b"IsImageData").is_true() {
            continue; // only consider image data
        }
        let size_id = hget(tag_info, b"OffsetPair").to_bytes().into_owned();
        let sizes = if hget(tag_info, b"NotRealPair").is_true() {
            // (Panasonic hack: raw data runs to end of file)
            vec![Scalar::Int(999999999)]
        } else if let Some((_, sizes)) = offset_info.get(&size_id) {
            split_awk(sizes, 0)
        } else {
            continue;
        };
        let mut sizes = sizes.iter();
        for offset in split_awk(val, 0) {
            let size = sizes.next().and_then(digits).filter(|&size| size != 0);
            let (Some(offset), Some(size)) = (digits(&offset), size) else {
                continue;
            };
            // (offset is absolute)
            let raf = et.raf.as_mut().expect("open file");
            if raf.seek(i64::try_from(offset).unwrap_or(-1), 0) {
                image_data_hash(et, size);
            }
        }
    }
}
