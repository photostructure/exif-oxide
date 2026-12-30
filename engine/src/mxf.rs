//! Ports of subs from `lib/Image/ExifTool/MXF.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;

/// `ProcessMXF($et, $dirInfo)`: whether this is an MXF file. ExtractInfo tries
/// it for every file with a known extension that its own type's reader
/// refuses. (The module's table isn't extracted, so a file that is one is
/// Unsupported.)
pub(crate) fn process_mxf(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    // read enough to allow skipping over run-in if it exists
    et.raf.as_mut().expect("open file").read(&mut buff, 65547);
    let key = b"\x06\x0e\x2b\x34\x02\x05\x01\x01\x0d\x01\x02";
    if !buff.windows(key.len()).any(|bytes| bytes == key) {
        return Ok(0);
    }
    Err(PerlError::Unsupported("MXF file".into()))
}
