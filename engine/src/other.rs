//! Ports of subs from `lib/Image/ExifTool/Other.pm`, in source order.

use crate::exiftool::{get_tag_table, handle_tag, set_file_type, HandleParms};
use crate::expr::port::group;
use crate::perl::PerlError;
use crate::reader::ExifTool;
use crate::regex;

/// `ProcessPFM2($et, $dirInfo)`: 1, or 0 if this isn't a Portable FloatMap
/// image. ExtractInfo tries it for every file that its own type's reader
/// refuses.
pub(crate) fn process_pfm2(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    et.raf.as_mut().expect("open file").read(&mut buff, 256);
    let header = br"^(P[Ff])\x0a(\d+) (\d+)\x0a([-+0-9.]+)\x0a";
    let Some(m) = regex::find_at(header, "", &buff, 0)? else {
        return Ok(0);
    };
    set_file_type(et, Some(b"PFM"), Some(b"image/x-pfm"), None)?;
    let table = get_tag_table(b"Image::ExifTool::Other::PFM")?.expect("Other::PFM");
    for (i, tag) in ["ColorSpace", "ImageWidth", "ImageHeight", "ByteOrder"]
        .iter()
        .enumerate()
    {
        let val = Some(group(&buff, &m, i + 1));
        handle_tag(et, &table, tag.as_bytes(), val, HandleParms::default())?;
    }
    // ($static_vars{OverrideFileDescription} is only for GetFileType's
    //  description, which no ported command prints)
    Ok(1)
}
