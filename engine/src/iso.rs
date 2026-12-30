//! Ports of subs from `lib/Image/ExifTool/ISO.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;
use crate::regex;

/// `ProcessISO($et, $dirInfo)`: whether this is an ISO 9660 disk image.
/// ExtractInfo tries it for every file that its own type's reader refuses. (A
/// file that is one is Unsupported.)
pub(crate) fn process_iso(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    // verify this is a valid ISO file
    let raf = et.raf.as_mut().expect("open file");
    if !raf.seek(32768, 0)
        || raf.read(&mut buff, 2048) != 2048
        || !regex::is_match_at(br"^[\0-\x03\xff]CD001", "", &buff)?
    {
        return Ok(0);
    }
    Err(PerlError::Unsupported("ISO disk image".into()))
}
