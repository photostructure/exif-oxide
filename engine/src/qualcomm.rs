//! Ports of subs from `lib/Image/ExifTool/Qualcomm.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, get_int, handle_tag, is_special_tag, read_value, set_byte_order,
    substr_bytes, HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};
use crate::regex;

/// `@qualcommFormat`, from the file scope of Qualcomm.pm.
fn qualcomm_format(fmt: i64) -> Result<Scalar, PerlError> {
    let formats = crate::reader::package_var("my @Image::ExifTool::Qualcomm::qualcommFormat")?;
    let Scalar::ArrayRef(formats) = formats else {
        unreachable!("an array");
    };
    let format = formats.borrow()[fmt as usize].clone();
    Ok(format)
}

/// `MakeNameAndDesc($tag, \%tagInfo)`: the tag information for a tag ID, or
/// `None` if no character of it can be in a tag name.
fn make_name_and_desc(tag: &[u8]) -> Result<Option<PerlHash>, PerlError> {
    // capitalize various leading acronyms or just first letter...
    let pattern = b"^(asf|awb|aec|afr|af_|la_|r2_tl|tl)";
    let (mut name, n) = substitute(pattern, "", false, tag, &mut |s, m| {
        Ok(group(s, m, 1).to_bytes().to_ascii_uppercase())
    })?;
    if n == 0 {
        name = perl::ucfirst(&Scalar::Str(name)).to_bytes().into_owned();
    }
    // capitalize first letter of each word
    (name, _) = substitute(b"_([a-z])", "", true, &name, &mut |s, m| {
        Ok([b"_", &group(s, m, 1).to_bytes().to_ascii_uppercase()[..]].concat())
    })?;
    // use 2-digit subscripts (and remove brackets)
    (name, _) = substitute(br"\[(\d+)\]$", "", false, &name, &mut |s, m| {
        perl::sprintf(b"_%.2d", &[group(s, m, 1)])
    })?;
    // delete invalid characters: tr/-_a-zA-Z0-9//dc
    name.retain(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    // convert underlines to spaces in description
    let desc: Vec<u8> = name
        .iter()
        .map(|&b| if b == b'_' { b' ' } else { b })
        .collect();
    if desc != name {
        // remove unnecessary underlines from tag name...
        for pattern in [
            &b"_([A-Z][a-z])"[..],
            b"([a-z0-9])_([A-Z])",
            br"([A-Za-z])_(\d)",
        ] {
            (name, _) = substitute(pattern, "", true, &name, &mut |s, m| {
                Ok((1..=m.groups.len())
                    .flat_map(|n| group(s, m, n).to_bytes().into_owned())
                    .collect())
            })?;
        }
    }
    if name.is_empty() {
        return Ok(None);
    }
    Ok(Some(PerlHash::from([
        (b"Name".to_vec(), Scalar::Str(name)),
        (b"Description".to_vec(), Scalar::Str(desc)),
    ])))
}

/// `ProcessDualCamera($et, $dirInfo, $tagTablePtr)`: the text lines of an
/// APP4 segment. The tags it adds to the table stay for the rest of the
/// session.
pub(crate) fn process_dual_camera(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let mut pos = dir_info.dir_start.expect("DirStart") as usize;
    let mut next = pos;
    while let Some(m) = regex::find_at(br"\x0a", "", &data, next)? {
        next = m.end;
        let line = &data[pos..next - 1];
        let Some(m) = regex::find_at(br"^(.*?)\s*=\s*(.*)", "", line, 0)? else {
            continue;
        };
        let tag = group(line, &m, 1).to_bytes().into_owned();
        let parms = HandleParms {
            make_tag_info: true,
            ..HandleParms::default()
        };
        handle_tag(et, table, &tag, Some(group(line, &m, 2)), parms)?;
        pos = next;
    }
    Ok(1)
}

/// `ProcessQualcomm($et, $dirInfo, $tagTablePtr)`: the named values of an
/// APP7 segment. The tags it adds to the table stay for the rest of the
/// session.
pub(crate) fn process_qualcomm(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let mut pos = dir_info.dir_start.expect("DirStart");
    let dir_end = pos + dir_info.dir_len.expect("DirLen");

    set_byte_order(et, b"II");

    while pos + 3 < dir_end {
        let val_len = get_int(et, &data, pos, 2)?;
        let tag_len = get_int(et, &data, pos + 2, 1)?;
        if pos + 8 + tag_len + val_len > dir_end {
            break;
        }
        let tag = substr_bytes(&data, pos + 3, tag_len);
        pos += 3 + tag_len; // point to format byte
        let fmt = get_int(et, &data, pos, 1)?;
        pos += 5; // point to start of value data
        let (val, format) = if fmt <= 7 {
            let format = qualcomm_format(fmt)?.to_bytes().into_owned();
            let (val, _) = read_value(et, &data, pos, &format, None, Some(val_len), false)?;
            (val, format)
        } else {
            let value = Scalar::Str(substr_bytes(&data, pos, val_len));
            let format = format!("format {fmt}").into_bytes();
            (Scalar::new_scalar_ref(value), format)
        };
        if !hget(table, &tag).is_defined() && !is_special_tag(&tag) {
            if let Some(tag_info) = make_name_and_desc(&tag)? {
                add_tag_to_table(table, &tag, Scalar::new_hash(tag_info), false)?;
            }
        }
        let parms = HandleParms {
            data_pt: Some(data_pt.clone()),
            data_pos: dir_info.data_pos,
            start: Some(pos),
            size: Some(val_len),
            format: Some(format),
            ..HandleParms::default()
        };
        handle_tag(et, table, &tag, Some(val).filter(Scalar::is_defined), parms)?;
        pos += val_len; // point to start of next entry
    }
    Ok(1)
}
