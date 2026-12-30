//! Ports of subs from `lib/Image/ExifTool/CanonCustom.pm`, in source order.

use crate::exiftool::{get_int, handle_tag, options_get, read_value, warn, HandleParms};
use crate::expr::port::{arg, numeric_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{PerlError, Scalar};
use crate::reader::{DirInfo, ExifTool};

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}
/// CanonCustom.pm `ConvertPfn`: "Off", "On", or "On (N)". A PrintConv code
/// reference.
pub(crate) fn convert_pfn(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    if !val.is_true() {
        return Ok(Scalar::from("Off"));
    }
    numeric_use(env, &val, "$val", "numeric eq (==)")?;
    if val.num_eq(&Scalar::Int(1)) {
        return Ok(Scalar::from("On"));
    }
    let mut s = b"On (".to_vec();
    s.extend_from_slice(&val.to_bytes());
    s.push(b')');
    Ok(Scalar::Str(s))
}

/// `ProcessCanonCustom2($et, $dirInfo, $tagTablePtr)` for reading: groups
/// of int32s records, each a tag ID, a count and the values.
pub fn process_canon_custom2(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let offset = dir_info.dir_start.expect("DirStart");
    let size = dir_info.dir_len.expect("DirLen");
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option");
    }
    if size < 2 {
        return Ok(0);
    }
    let data = data_pt.borrow().clone();
    // first entry in array must be the size
    let len = get_int(et, &data, offset, 2)?;
    if !(len == size && len >= 8) {
        warn(et, b"Invalid CanonCustom2 data", 0)?;
        return Ok(0);
    }
    let mut pos = offset + 8;
    let end = offset + size;
    // loop through group records
    while pos < end {
        if pos + 12 > end {
            break;
        }
        let rec_num = get_int(et, &data, pos, 4)?;
        let rec_len = get_int(et, &data, pos + 4, 4)?;
        let rec_count = get_int(et, &data, pos + 8, 4)?;
        if rec_len < 8 {
            break; // must be at least 8 bytes for recNum and recLen
        }
        pos += 12;
        let mut rec_pos = pos;
        let rec_end = pos + rec_len - 8;
        if rec_end > end {
            warn(
                et,
                format!("Corrupted CanonCustom2 group {rec_num}").as_bytes(),
                0,
            )?;
            return Ok(0);
        }
        let mut i = 0;
        while rec_pos + 8 < rec_end {
            let tag = get_int(et, &data, rec_pos, 4)?;
            let mut num = get_int(et, &data, rec_pos + 4, 4)?;
            let next_rec = rec_pos + 8 + num * 4;
            if next_rec > rec_end {
                break;
            }
            // patch for EOS-1DXmkIII firmware 1.0.0 bug:
            if tag == 0x70c
                && num == 0x66
                && next_rec + 8 < rec_end
                && get_int(et, &data, next_rec + 4, 4)? == 0x70f
            {
                warn(et, b"Fixed incorrect CanonCustom tag 0x70c size", 1)?;
                num += 1; // (count should be one greater)
            }
            rec_pos += 8;
            let (val, _) = read_value(
                et,
                &data,
                rec_pos,
                b"int32s",
                Some(num),
                Some(num * 4),
                false,
            )?;
            // save extracted tag
            handle_tag(
                et,
                table,
                tag.to_string().as_bytes(),
                Some(val),
                HandleParms {
                    index: Some(i),
                    format: Some(b"int32u".to_vec()),
                    count: Some(Scalar::Int(num)),
                    size: Some(num * 4),
                    ..HandleParms::default()
                },
            )?;
            // (a tag HandleTag adds to the table gets a Description; only the
            //  Unknown option adds tags here, and GetTagInfo refuses that)
            i += 1;
            rec_pos += 4 * num;
        }
        if i != rec_count {
            let msg = format!(
                "Missing {} entries in CanonCustom2 group {rec_num} directory",
                rec_count - i
            );
            warn(et, msg.as_bytes(), 1)?;
        }
        pos = rec_end;
    }
    if pos != end {
        warn(et, b"Possibly corrupted CanonCustom2 data", 0)?;
        return Ok(0);
    }
    Ok(1)
}

/// `ProcessCanonCustom($et, $dirInfo, $tagTablePtr)`: int16u entries, the
/// high byte the tag ID and the low byte the value.
pub fn process_canon_custom(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let offset = dir_info.dir_start.expect("DirStart");
    let size = dir_info.dir_len.expect("DirLen");
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option");
    }
    let data = data_pt.borrow().clone();
    // first entry in array must be the size
    let len = get_int(et, &data, offset, 2)?;
    let model = et.member(b"Model").to_bytes().into_owned();
    if !(len == size || (crate::regex::is_match("/\\bD60\\b/", &model)? && len + 2 == size)) {
        warn(et, b"Invalid CanonCustom data", 0)?;
        return Ok(0);
    }
    let mut pos = 2;
    while pos < size {
        // ($pos is position within custom directory)
        let val = get_int(et, &data, offset + pos, 2)?;
        let tag = val >> 8;
        let val = val & 0xff;
        handle_tag(
            et,
            table,
            tag.to_string().as_bytes(),
            Some(Scalar::Int(val)),
            HandleParms {
                index: Some(pos / 2 - 1),
                format: Some(b"int8u".to_vec()),
                count: Some(Scalar::Int(1)),
                size: Some(1),
                ..HandleParms::default()
            },
        )?;
        pos += 2;
    }
    Ok(1)
}

/// The CanonCustom.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[];
