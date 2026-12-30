//! Ports of subs from `lib/Image/ExifTool/WavPack.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;
use crate::regex;

/// `ProcessWV($et, $dirInfo)`: whether this is a WavPack file. ExtractInfo
/// tries it for every file that its own type's reader refuses. (The module's
/// table isn't extracted, so a file that is one is Unsupported.)
pub(crate) fn process_wv(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    // verify this is a valid WavPack file
    if et.raf.as_mut().expect("open file").read(&mut buff, 32) != 32
        || !regex::is_match_at(br"^wvpk.{4}[\x02\x10]\x04", "s", &buff)?
    {
        return Ok(0);
    }
    Err(PerlError::Unsupported("WavPack file".into()))
}
