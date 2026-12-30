//! Ports of subs from `lib/Image/ExifTool/PanasonicRaw.pm`, in source order.

use crate::exiftool::{get_int, process_binary_data, process_jpeg, substr_bytes, warn};
use crate::perl::{PerlError, Scalar};
use crate::reader::{DirInfo, ExifTool};

/// `Checksum($dataPt, $start, $num, $inc)`: the checksum of lens distortion
/// correction information.
fn checksum(et: &ExifTool, data: &[u8], start: i64, num: i64, inc: i64) -> Result<i64, PerlError> {
    let mut csum = 0;
    for i in 0..num {
        csum = (73 * csum + get_int(et, data, start + i * inc, 1)?) % 0xffef;
    }
    Ok(csum)
}

/// `ProcessDistortionInfo($et, $dirInfo, $tagTablePtr)`: lens distortion
/// information, a binary table with four checksums.
pub fn process_distortion_info(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let start = dir_info.dir_start.unwrap_or(0);
    let size = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64 - start,
    };
    if size == 32 {
        // verify the checksums (ref 3)
        let res = {
            let data = data_pt.borrow();
            checksum(et, &data, start + 4, 12, 1)?
                ^ get_int(et, &data, start + 2, 2)?
                ^ checksum(et, &data, start + 16, 12, 1)?
                ^ get_int(et, &data, start + 28, 2)?
                ^ checksum(et, &data, start + 2, 14, 2)?
                ^ get_int(et, &data, start, 2)?
                ^ checksum(et, &data, start + 3, 14, 2)?
                ^ get_int(et, &data, start + 30, 2)?
        };
        if res != 0 {
            warn(et, b"Invalid DistortionInfo checksum", 1)?;
        }
    } else {
        warn(et, b"Invalid DistortionInfo", 1)?;
    }
    process_binary_data(et, dir_info, table)
}

/// `ProcessJpgFromRaw($et, $dirInfo, $tagTablePtr)`: the JPEG embedded in a
/// raw file, read as an embedded document because it holds the Exif data.
pub fn process_jpg_from_raw(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    let byte_order = (et.byte_order, et.byte_order_set);
    let file_type = et.member(b"TIFF_TYPE"); // RAW, RW2 or RWL
    if dir_info.tag_info.is_none() {
        warn(et, b"No tag info for Panasonic JpgFromRaw", 0)?;
        return Ok(0);
    }
    let mut data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    if dir_start != 0 {
        // DirStart is non-zero in DNG-converted RW2/RWL
        // (sic: the lengths are or'ed)
        let dir_len = dir_info.dir_len.unwrap_or(0) | (data.len() as i64 - dir_start);
        data = substr_bytes(&data, dir_start, dir_len);
    }
    // ($$et{BASE_FUDGE} is only for HtmlDump)
    let base = dir_info.data_pos.unwrap_or(0) + dir_start;
    et.set_member(b"BASE", Scalar::Int(base));
    et.set_member(b"FILE_TYPE", Scalar::from("JPEG"));
    et.set_member(b"TIFF_TYPE", Scalar::from("JPEG"));
    et.set_member(b"DOC_NUM", Scalar::Int(1));
    // extract information from embedded JPEG
    let mut jpeg_info = DirInfo {
        parent: Some(b"RAF".to_vec()),
        raf_data: Some(data),
        ..DirInfo::default()
    };
    let rtn_val = process_jpeg(et, &mut jpeg_info)?;
    // restore necessary variables for continued RW2/RWL processing
    et.set_member(b"BASE", Scalar::Int(0));
    et.set_member(b"FILE_TYPE", Scalar::from("TIFF"));
    et.set_member(b"TIFF_TYPE", file_type);
    et.delete_member(b"DOC_NUM");
    (et.byte_order, et.byte_order_set) = byte_order;
    Ok(rtn_val)
}
