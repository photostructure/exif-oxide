//! Ports of subs from `lib/Image/ExifTool/FotoStation.pm`.

use crate::exiftool::{
    get_tag_table, handle_tag, options_get, set_byte_order, the_raf, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{new_data_pt, DirInfo, ExifTool};

/// `ProcessFotoStation($et, $dirInfo)`, reading: the records of the
/// FotoStation trailer that ends `$$dirInfo{Offset}` bytes before the end of
/// the file, from the last to the first. Returns 1, or 0 for no trailer. Sets
/// DataPos and DirLen. `data` is the `$raf` that isn't `$$self{RAF}`, if any.
pub(crate) fn process_foto_station(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
        return Err(PerlError::Unsupported("DumpTrailer".into()));
    }
    let offset = dir_info.offset.unwrap_or(0);
    let (mut buff, mut footer) = (Vec::new(), Vec::new());
    let mut table = None;
    let mut dir_len = 0; // initialize returned trailer length
    the_raf(et, data).seek(-offset, 2); // seek to specified offset from end of file

    // loop through FotoStation records
    loop {
        let raf = the_raf(et, data);
        // look for trailer signature
        if !(raf.seek(-10, 1) && raf.read(&mut footer, 10) == 10) {
            break;
        }
        // my ($tag, $size, $sig) = unpack('nNN', $footer);
        let tag = u16::from_be_bytes([footer[0], footer[1]]);
        let size = u32::from_be_bytes([footer[2], footer[3], footer[4], footer[5]]);
        let size = i64::from(size);
        if !(footer[6..] == *b"\xa1\xb2\xc3\xd4" && size >= 10 && raf.seek(-size, 1)) {
            break;
        }
        let size = size - 10; // size of data only
        if raf.read(&mut buff, size) as i64 != size {
            break;
        }
        raf.seek(-size, 1);
        // set variables returned in dirInfo hash
        let data_pos = raf.tell() as i64;
        dir_info.data_pos = Some(data_pos);
        dir_len += size + 10;

        if table.is_none() {
            table = get_tag_table(b"Image::ExifTool::FotoStation::Main")?;
            set_byte_order(et, b"MM"); // necessary for the binary data
        }
        // extract information for this tag
        let parms = HandleParms {
            data_pt: Some(new_data_pt(buff.clone())),
            start: Some(0),
            size: Some(size),
            data_pos: Some(data_pos),
            ..HandleParms::default()
        };
        let main = table.as_ref().expect("FotoStation::Main");
        let val = Some(Scalar::Str(std::mem::take(&mut buff)));
        handle_tag(et, main, tag.to_string().as_bytes(), val, parms)?;
    }
    dir_info.dir_len = Some(dir_len);
    // (a valid FotoStation trailer has at least one record)
    Ok(i64::from(table.is_some()))
}
