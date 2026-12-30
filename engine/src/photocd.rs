//! Ports of subs from `lib/Image/ExifTool/PhotoCD.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;

/// `ProcessPCD($et, $dirInfo)`: whether this is a Kodak Photo CD image.
/// ExtractInfo tries it for every file that its own type's reader refuses.
/// (The module's table isn't extracted, so a file that is one is Unsupported.)
pub(crate) fn process_pcd(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    let raf = et.raf.as_mut().expect("open file");
    if !raf.seek(2048, 0) || raf.read(&mut buff, 2048) != 2048 || !buff.starts_with(b"PCD_IPI") {
        return Ok(0);
    }
    Err(PerlError::Unsupported("Photo CD image".into()))
}
