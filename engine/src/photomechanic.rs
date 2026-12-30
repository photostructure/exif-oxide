//! Ports of subs from `lib/Image/ExifTool/PhotoMechanic.pm`.

use crate::exiftool::{get_tag_table, options_get, process_directory, the_raf, warn};
use crate::perl::PerlError;
use crate::random_access::RandomAccess;
use crate::reader::{new_data_pt, DirInfo, ExifTool};
use crate::regex;

/// `ProcessPhotoMechanic($et, $dirInfo)`, reading: the IPTC-format trailer
/// that ends `$$dirInfo{Offset}` bytes before the end of the file. Sets
/// DataPos and DirLen. `data` is the `$raf` that isn't `$$self{RAF}`, if any.
pub(crate) fn process_photo_mechanic(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    let offset = dir_info.offset.unwrap_or(0);
    if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
        return Err(PerlError::Unsupported("DumpTrailer".into()));
    }
    let raf = the_raf(et, data);
    let (mut buff, mut footer) = (Vec::new(), Vec::new());
    // read and validate trailer footer (last 12 bytes)
    if !(raf.seek(-12 - offset, 2) && raf.read(&mut footer, 12) == 12) {
        return Ok(0);
    }
    if !regex::is_match_at(b"cbipcbbl$", "", &footer)? {
        return Ok(0);
    }
    let size = i64::from(u32::from_be_bytes([
        footer[0], footer[1], footer[2], footer[3],
    ]));
    if size & 0x8000_0000 != 0 || !raf.seek(-size - 12, 1) {
        warn(et, b"Bad PhotoMechanic trailer", 0)?;
        return Ok(0);
    }
    if raf.read(&mut buff, size) as i64 != size {
        warn(et, b"Error reading PhotoMechanic trailer", 0)?;
        return Ok(0);
    }
    // set variables returned in dirInfo hash
    let data_pos = raf.tell() as i64 - size;
    dir_info.data_pos = Some(data_pos);
    dir_info.dir_len = Some(size + 12);

    let mut info = DirInfo {
        data_pt: Some(new_data_pt(buff)),
        data_pos: Some(data_pos),
        dir_start: Some(0),
        dir_len: Some(size),
        parent: Some(b"PhotoMechanic".to_vec()),
        ..DirInfo::default()
    };
    let table = get_tag_table(b"Image::ExifTool::PhotoMechanic::Main")?.expect("Main");
    // extract trailer information
    process_directory(et, &mut info, &table, None)?;
    Ok(1) // we read the trailer successfully
}
