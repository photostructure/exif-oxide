//! Port of `lib/Image/ExifTool/Scalado.pm`: the APP4 "SCALADO" segments of
//! HTC, LG and Samsung phones.

use crate::exiftool::{add_tag_to_table, get_int, handle_tag, set_byte_order, HandleParms};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};

/// `ProcessScalado($et, $dirInfo, $tagTablePtr)`: a directory of 12-byte
/// entries (tag, version, value). Returns 1.
pub fn process_scalado(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let mut pos: i64 = 0;
    let mut end = data.len() as i64;
    let unknown = et.option("Unknown");
    set_byte_order(et, b"MM");
    while pos + 12 <= end {
        if pos + 12 > data.len() as i64 {
            return Err(PerlError::Unsupported(
                "SCALADO directory longer than its data".into(),
            ));
        }
        let ver = get_int(et, &data, pos + 4, 4)?; // (looks like a version for some tags)
        let tag = &data[pos as usize..pos as usize + 4];
        if !hget(table, tag).is_true() && unknown.is_true() {
            let mut name = tag.to_vec();
            name.retain(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
            if name.is_empty() {
                break; // stop if tag is garbage
            }
            let mut info = PerlHash::new();
            let prefixed = |prefix: &[u8]| Scalar::Str([prefix, &name].concat());
            info.insert(b"Name".to_vec(), prefixed(b"Scalado_"));
            info.insert(b"Description".to_vec(), prefixed(b"Scalado "));
            info.insert(b"Unknown".to_vec(), Scalar::Int(1));
            add_tag_to_table(table, tag, Scalar::new_hash(info), false)?;
        }
        handle_tag(
            et,
            table,
            tag,
            None,
            HandleParms {
                data_pt: Some(data_pt.clone()),
                start: Some(pos + 8),
                size: Some(4),
                ..HandleParms::default()
            },
        )?;
        if tag == b"SPMO" {
            let val = get_int(et, &data, pos + 8, 4)?;
            // (I don't have samples for version 3 or 4, so I'm not sure about these)
            if ver < 5 {
                end -= val; // SPMO gives trailer data length
            } else {
                end = val + 12; // SPMO gives length of Scalado directory (excepting this entry)
            }
        }
        pos += 12;
    }
    Ok(1)
}
