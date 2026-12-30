//! Ports of subs from `lib/Image/ExifTool/KyoceraRaw.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::ExifTool;

/// `ProcessRAW($et, $dirInfo)`: whether the file is a Contax N Digital raw
/// file. ExtractInfo tries it for every .RAW file before TIFF. (The module's
/// table isn't extracted, so a file that is one is Unsupported.)
pub(crate) fn process_raw(et: &mut ExifTool) -> Result<i64, PerlError> {
    let size = 156; // size of header
    let mut buff = Vec::new();
    let raf = et.raf.as_mut().expect("open file");
    if raf.read(&mut buff, size) as i64 != size {
        return Ok(0);
    }
    // validate Make string ('KYOCERA' reversed)
    if &buff[0x19..0x20] != b"ARECOYK" {
        return Ok(0);
    }
    Err(PerlError::Unsupported("Kyocera RAW".into()))
}
