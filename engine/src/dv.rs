//! Ports of subs from `lib/Image/ExifTool/DV.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;
use crate::regex;

/// `ProcessDV($et, $dirInfo)`: whether this is a DV file. ExtractInfo tries it
/// for every file with a known extension that its own type's reader refuses.
/// (The module's table isn't extracted, so a file that is one is Unsupported.)
pub(crate) fn process_dv(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    et.raf.as_mut().expect("open file").read(&mut buff, 12000);
    let mut start = regex::find_at(br"\x1f\x07\0[\x3f\xbf]", "s", &buff, 0)?.map(|m| m.start);
    if start.is_none() {
        let pattern = br"[\0\xff]\x3f\x07\0.{76}\xff\x3f\x07\x01";
        let mut pos = 0;
        while let Some(m) = regex::find_at(pattern, "s", &buff, pos)? {
            pos = m.end;
            start = m.end.checked_sub(163);
            if start.is_some() {
                break;
            }
        }
    }
    // must at least have a full DIF header
    if start.is_none_or(|start| start + 80 * 6 > buff.len()) {
        return Ok(0);
    }
    Err(PerlError::Unsupported("DV file".into()))
}
