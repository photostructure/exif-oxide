//! Ports of subs from `lib/Image/ExifTool/Text.pm`, in source order.

use crate::perl::PerlError;
use crate::reader::{package_var, DirInfo, ExifTool};
use crate::regex;

/// `ProcessTXT($et, $dirInfo)`: whether this is a text file. ExtractInfo tries
/// it for every file that its own type's reader refuses. (The module's table
/// isn't extracted, so a file that may be one is Unsupported.)
pub(crate) fn process_txt(et: &mut ExifTool, dir_info: &DirInfo) -> Result<i64, PerlError> {
    let mut data = dir_info.test_buff.clone().expect("TestBuff");
    if data.is_empty() {
        return Ok(0); // can't call it a text file if it has no text
    }
    // read more from the file if necessary
    let test_len = package_var("$Image::ExifTool::testLen")?.to_iv();
    if data.len() as i64 == test_len
        && et.raf.as_mut().expect("open file").read(&mut data, 65536) == 0
    {
        return Ok(0);
    }
    if regex::is_match_at(br"[\0-\x06\x0e-\x1a\x1c-\x1f\x7f]", "", &data)?
        && !regex::is_match_at(br"^(\xff\xfe|\xfe\xff|\0\0\xfe\xff)", "", &data)?
    {
        return Ok(0); // probably not a text file
    }
    Err(PerlError::Unsupported("text file".into()))
}
