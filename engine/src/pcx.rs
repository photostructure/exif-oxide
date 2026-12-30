//! Ports of subs from `lib/Image/ExifTool/PCX.pm`, in source order.

use crate::exiftool::{get_tag_table, process_binary_data, set_byte_order, set_file_type};
use crate::perl::PerlError;
use crate::reader::{new_data_pt, DirInfo, ExifTool};
use crate::regex;

/// `ProcessPCX($et, $dirInfo)`: 1, or 0 if this isn't a PCX file.
pub(crate) fn process_pcx(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    let header = br"^\x0a[\0-\x05]\x01[\x01\x02\x04\x08].{64}[\0-\x02]";
    if et.raf.as_mut().expect("open file").read(&mut buff, 0x50) != 0x50
        || !regex::is_match_at(header, "s", &buff)?
    {
        return Ok(0);
    }
    set_byte_order(et, b"II");
    set_file_type(et, None, None, None)?;
    let mut dir_info = DirInfo {
        dir_name: Some(b"PCX".to_vec()),
        data_pt: Some(new_data_pt(buff)),
        ..DirInfo::default()
    };
    let table = get_tag_table(b"Image::ExifTool::PCX::Main")?.expect("PCX::Main");
    process_binary_data(et, &mut dir_info, &table)
}
