//! Ports of subs from `lib/Image/ExifTool/7Z.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;

/// `Process7Z($et, $dirInfo)`: whether this is a 7z archive. ExtractInfo tries
/// it for every file that its own type's reader refuses. (The module's table
/// isn't extracted, so a file that is one is Unsupported.)
pub(crate) fn process_7z(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    et.raf.as_mut().expect("open file").read(&mut buff, 6);
    if buff != b"7z\xbc\xaf\x27\x1c" {
        return Ok(0);
    }
    Err(PerlError::Unsupported("7z archive".into()))
}
