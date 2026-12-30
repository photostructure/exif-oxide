//! Ports of subs from `lib/Image/ExifTool/JPEG.pm`, which hold the tables of
//! the uncommon JPEG segments.

use crate::exiftool::{add_tag_to_table, handle_tag, warn, HandleParms};
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};
use crate::regex;

/// `ProcessOcad($et, $dirInfo, $tagTablePtr)`: the `$Name: value` pairs of
/// an APP0 "Ocad" segment. Returns 1.
pub fn process_ocad(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    for m in regex::find_all(br"\$(\w+):([^\0\$]+)", "", &data)? {
        let tag = regex::group(&data, &m, 1).expect("group 1");
        let val = regex::group(&data, &m, 2).expect("group 2");
        // remove leading/trailing spaces
        let (val, _) = regex::replace_all(br"^\s+", "", val, |_, _| Ok(Vec::new()))?;
        let val = match regex::find_at(br"\s+$", "", &val, 0)? {
            Some(m) => [&val[..m.start], &val[m.end..]].concat(),
            None => val,
        };
        if !hget(table, tag).is_true() {
            add_tag_to_table(table, tag, Scalar::Undef, false)?;
        }
        handle_tag(
            et,
            table,
            tag,
            Some(Scalar::Str(val)),
            HandleParms::default(),
        )?;
    }
    Ok(1)
}

/// `ProcessJPEG_HDR($et, $dirInfo, $tagTablePtr)`: the `name=value` pairs of
/// the APP11 "HDR_RI" segments, and the ratio image after them. Returns 1, or
/// 0 for data without the mark that ends the pairs.
pub fn process_jpeg_hdr(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let Some(mark) = regex::find_at(br"~\0", "", &data, 0)? else {
        warn(et, b"Unrecognized JPEG-HDR format", 0)?;
        return Ok(0);
    };
    let pos = mark.end;
    // my $meta = substr($$dataPt, 7, $pos-9);
    let len = Scalar::Int(pos as i64 - 9);
    let meta = perl::substr(&Scalar::Str(data.clone()), &Scalar::Int(7), Some(&len));
    if !meta.is_defined() {
        // (data that began in another kind of segment)
        return Err(PerlError::Unsupported(
            "JPEG-HDR data without its header (a Perl warning)".into(),
        ));
    }
    let meta = meta.to_bytes();
    for m in regex::find_all(br"(\w+)=([^,\s]*)", "", &meta)? {
        let tag = regex::group(&meta, &m, 1).expect("group 1");
        let val = regex::group(&meta, &m, 2).expect("group 2");
        if !hget(table, tag).is_true() {
            add_tag_to_table(table, tag, Scalar::Undef, false)?;
        }
        let val = Some(Scalar::from(val));
        handle_tag(et, table, tag, val, HandleParms::default())?;
    }
    let image = Some(Scalar::from(&data[pos..]));
    handle_tag(et, table, b"RatioImage", image, HandleParms::default())?;
    Ok(1)
}
