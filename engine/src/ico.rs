//! Ports of subs from `lib/Image/ExifTool/ICO.pm`, in source order.

use crate::exiftool::{
    get16u, get_tag_table, handle_tag, set_byte_order, set_file_type, warn, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::reader::ExifTool;
use crate::regex;

/// `ProcessICO($et, $dirInfo)`: 1, or 0 if this isn't an ICO or CUR file.
pub(crate) fn process_ico(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    // verify this is a valid ICO/CUR file
    if et.raf.as_mut().expect("open file").read(&mut buff, 6) != 6
        || !regex::is_match_at(br"^\0\0([\x01\x02])\0[^0]\0", "s", &buff)?
    {
        return Ok(0);
    }
    // (note: have seen cursor files in the wild with an 0x01 here,
    // but SetFileType will use the .cur extension to identify these)
    let file_type: &[u8] = if buff[2] == 1 { b"ICO" } else { b"CUR" };
    set_file_type(et, Some(file_type), None, None)?;
    set_byte_order(et, b"II");
    let table = get_tag_table(b"Image::ExifTool::ICO::Main")?.expect("ICO::Main");
    let num = get16u(et, &buff, 4)?;
    handle_tag(et, &table, b"4", Some(num.clone()), HandleParms::default())?;
    for _ in 0..num.to_iv() {
        if et.raf.as_mut().expect("open file").read(&mut buff, 16) != 16 {
            warn(et, b"Truncated file", 0)?;
            break;
        }
        let doc = et.member(b"DOC_COUNT").add(&Scalar::Int(1));
        et.set_member(b"DOC_COUNT", doc.clone());
        et.set_member(b"DOC_NUM", doc);
        let entry = Some(Scalar::Str(buff.clone()));
        handle_tag(et, &table, b"6", entry, HandleParms::default())?;
    }
    et.delete_member(b"DOC_NUM");
    Ok(1)
}
