//! Ports of subs from `lib/Image/ExifTool/Other.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;
use crate::regex;

/// `ProcessPFM2($et, $dirInfo)`: whether this is a Portable FloatMap image.
/// ExtractInfo tries it for every file that its own type's reader refuses.
/// (The module's table isn't extracted, so a file that is one is Unsupported.)
pub(crate) fn process_pfm2(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    et.raf.as_mut().expect("open file").read(&mut buff, 256);
    let header = br"^(P[Ff])\x0a(\d+) (\d+)\x0a([-+0-9.]+)\x0a";
    if !regex::is_match_at(header, "", &buff)? {
        return Ok(0);
    }
    Err(PerlError::Unsupported("Portable FloatMap image".into()))
}
