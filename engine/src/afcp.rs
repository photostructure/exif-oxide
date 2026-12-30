//! Ports of subs from `lib/Image/ExifTool/AFCP.pm`.

use crate::exiftool::{
    error, get_int, get_tag_table, handle_tag, options_get, set_byte_order, the_raf, warn,
    HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{new_data_pt, DirInfo, ExifTool};
use crate::regex;

/// `ProcessAFCP($et, $dirInfo)`, reading: the AFCP trailer that ends
/// `$$dirInfo{Offset}` bytes before the end of the file. Returns 1, 0 for no
/// trailer, or -1 when it doesn't start where it says. With `scan`
/// (`$$dirInfo{ScanForTrailer}`), it then looks for the start from the current
/// file position on. Sets DataPos and DirLen. `data` is the `$raf` that isn't
/// `$$self{RAF}`, if any.
///
/// (Fixup.pm, which the Perl sub loads to shift the offsets, is only for
/// writing. Reading adds the shift to each offset as it goes.)
pub(crate) fn process_afcp(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
    scan: bool,
) -> Result<i64, PerlError> {
    if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
        return Err(PerlError::Unsupported("DumpTrailer".into()));
    }
    let raf = the_raf(et, data);
    let cur_pos = raf.tell() as i64;
    let offset = dir_info.offset.unwrap_or(0); // offset from end of file
    let mut buff = Vec::new();
    // look for AXS trailer
    if !(raf.seek(-12 - offset, 2) && raf.read(&mut buff, 12) == 12) {
        return Ok(0);
    }
    let hdr: &[u8] = match &buff[..4] {
        b"AXS!" => b"AXS!",
        b"AXS*" => b"AXS*",
        _ => return Ok(0),
    };
    let end_pos = raf.tell() as i64;
    set_byte_order(et, if hdr == b"AXS!" { b"MM" } else { b"II" });
    let start_pos = get_int(et, &buff, 4, 4)?;
    // ($hdr is a pattern: "AXS*" matches "AX" and any number of "S"s)
    let at_start = [b"^", hdr].concat();
    let raf = the_raf(et, data);
    let mut fix = 0;
    if !(raf.seek(start_pos, 0)
        && raf.read(&mut buff, 12) == 12
        && regex::is_match_at(&at_start, "", &buff)?)
    {
        // look for start of AXS trailer if 'ScanForTrailer'
        if !(scan && raf.seek(cur_pos, 0)) {
            return Ok(-1);
        }
        let Some(actual_pos) = find_start(raf, hdr, cur_pos, &mut buff)? else {
            return Ok(-1);
        };
        // calculate shift for fixing AFCP offsets
        fix = actual_pos - start_pos;
    }
    // set variables returned in dirInfo hash
    dir_info.data_pos = Some(start_pos + fix); // actual start position
    dir_info.dir_len = Some(end_pos - (start_pos + fix));

    // read AFCP directory data
    let num_entries = get_int(et, &buff, 6, 2)?;
    let mut dir = Vec::new();
    if the_raf(et, data).read(&mut dir, 12 * num_entries) as i64 != 12 * num_entries {
        error(et, b"Error reading AFCP directory", true)?;
        return Ok(1);
    }
    if fix != 0 {
        warn(et, format!("Adjusted AFCP offsets by {fix}").as_bytes(), 1)?;
    }
    // process AFCP directory
    let table = get_tag_table(b"Image::ExifTool::AFCP::Main")?.expect("AFCP::Main");
    for (index, entry) in dir.chunks(12).enumerate() {
        let tag = &entry[..4];
        let size = get_int(et, entry, 4, 4)?;
        let offset = get_int(et, entry, 8, 4)?;
        let raf = the_raf(et, data);
        if !(size < 0x8000_0000
            && raf.seek(offset + fix, 0)
            && raf.read(&mut buff, size) as i64 == size)
        {
            warn(et, b"Bad AFCP directory", 0)?;
            break;
        }
        // extract information
        let parms = HandleParms {
            data_pt: Some(new_data_pt(buff.clone())),
            size: Some(size),
            index: Some(index as i64),
            data_pos: Some(offset + fix),
            ..HandleParms::default()
        };
        handle_tag(et, &table, tag, Some(Scalar::Str(buff.clone())), parms)?;
    }
    Ok(1)
}

/// ProcessAFCP's scan for the start of the trailer from `cur_pos`, where `raf`
/// is. Returns its position and leaves its first 12 bytes in `buff`, or `None`
/// when there isn't one.
fn find_start(
    raf: &mut RandomAccess,
    hdr: &[u8],
    cur_pos: i64,
    buff: &mut Vec<u8>,
) -> Result<Option<i64>, PerlError> {
    let at_start = [b"^", hdr].concat();
    let mut actual_pos = cur_pos;
    // first look for header right at current position
    loop {
        if raf.read(buff, 12) == 12 && regex::is_match_at(&at_start, "", buff)? {
            return Ok(Some(actual_pos));
        }
        if actual_pos != cur_pos {
            return Ok(None);
        }
        // scan for AXS header (could be after preview image)
        loop {
            let mut buf2 = Vec::new();
            if raf.read(&mut buf2, 65536) == 0 {
                return Ok(None);
            }
            buff.extend_from_slice(&buf2);
            if let Some(m) = regex::find_at(hdr, "", buff, 0)? {
                // (for "AXS*" this is a byte or two before the match)
                actual_pos += m.end as i64 - hdr.len() as i64;
                break; // ok, now go back and re-read header
            }
            // only need last 3 bytes for next test
            let keep = buf2.len().min(3);
            actual_pos += (buff.len() - keep) as i64;
            *buff = buf2.split_off(buf2.len() - keep);
        }
        if actual_pos == cur_pos {
            // (it would read the same bytes again, for ever)
            return Err(PerlError::Unsupported(
                "AFCP trailer that Perl searches for without end".into(),
            ));
        }
        if !raf.seek(actual_pos, 0) {
            // seek to start of AFCP
            return Err(PerlError::Unsupported(
                "AFCP trailer that starts before the file".into(),
            ));
        }
    }
}
