//! Ports of subs from `lib/Image/ExifTool/PPM.pm`, in source order.

use crate::exiftool::{found_tag, get_tag_table, process_directory, set_file_type};
use crate::expr::port::substitute;
use crate::perl::{PerlError, Scalar};
use crate::reader::{new_data_pt, DirInfo, ExifTool};
use crate::regex;

/// The comments from `pos`, which is after a `#`: `/\G ?(.*[\n\r]+(#.*[\n\r]+)*)\s*/`
/// with `$1` and the position after the match, or `None` in the middle of one.
fn comments(buff: &[u8], pos: usize) -> Result<Option<(&[u8], usize)>, PerlError> {
    let lines = br"\G ?(.*[\n\r]+(#.*[\n\r]+)*)\s*";
    let Some(m) = regex::find_at(lines, "", buff, pos)? else {
        return Ok(None);
    };
    let text = regex::group(buff, &m, 1).expect("a group that always matches");
    Ok(Some((text, m.end)))
}

/// `ProcessPPM($et, $dirInfo)`, reading: 1, or 0 if this isn't a PPM, PGM or
/// PBM image.
pub(crate) fn process_ppm(et: &mut ExifTool) -> Result<i64, PerlError> {
    let (mut buff, mut tmp) = (Vec::new(), Vec::new());
    //
    // read as much of the image as necessary to extract the header and comments
    //
    // ($info{Comment}, ImageWidth, ImageHeight and MaxVal, and `pos $buff`.
    //  Each pass sets the first three again, or ends before they are used.)
    let (file_type, mut comment, width, height, max_val) = loop {
        // need to read some more data
        if et.raf.as_mut().expect("open file").read(&mut tmp, 1024) == 0 {
            return Ok(0);
        }
        buff.extend_from_slice(&tmp);
        let text = |m: &crate::perl::Match, n| regex::group(&buff, m, n).expect("a group").to_vec();
        // verify this is a valid PPM file
        let Some(m) = regex::find_at(br"^P([1-6])\s+", "", &buff, 0)? else {
            return Ok(0);
        };
        let num = text(&m, 1)[0] - b'0';
        let mut pos = m.end;
        let mut comment = None;
        // note: may contain comments starting with '#'
        if buff.get(pos) == Some(&b'#') {
            // must read more if we are in the middle of a comment
            let Some((lines, end)) = comments(&buff, pos + 1)? else {
                continue;
            };
            comment = Some(lines.to_vec());
            pos = end;
            if buff.get(pos) == Some(&b'#') {
                continue;
            }
        }
        let Some(m) = regex::find_at(br"\G(\S+)\s+(\S+)\s+", "", &buff, pos)? else {
            continue;
        };
        let (width, height) = (text(&m, 1), text(&m, 2));
        pos = m.end;
        let file_type = ["PPM", "PBM", "PGM"][usize::from(num % 3)];
        if file_type == "PBM" {
            break (file_type, comment, width, height, None); // (no MaxVal for PBM images)
        }
        // ($buff =~ /\G\s*#/gc: the white space is already behind `pos`)
        if buff.get(pos) == Some(&b'#') {
            let Some((lines, end)) = comments(&buff, pos + 1)? else {
                continue;
            };
            comment.get_or_insert_default().extend_from_slice(lines);
            pos = end;
            if buff.get(pos) == Some(&b'#') {
                continue;
            }
        }
        let Some(m) = regex::find_at(br"\G(\S+)\s", "", &buff, pos)? else {
            continue;
        };
        let max_val = text(&m, 1);
        break (file_type, comment, width, height, Some(max_val));
    };
    // validate numerical values
    for value in [Some(&width), Some(&height), max_val.as_ref()] {
        if !value.is_none_or(|v| v.iter().all(u8::is_ascii_digit)) {
            return Ok(0);
        }
    }
    let mut seal = false;
    if let Some(comment) = &mut comment {
        let mut remove = |pattern: &[u8], flags, global| -> Result<(), PerlError> {
            let nothing = &mut |_: &[u8], _: &_| Ok(Vec::new());
            *comment = substitute(pattern, flags, global, comment, nothing)?.0;
            Ok(())
        };
        remove(b"^# ?", "m", true)?; // remove "# " at the start of each line
        remove(br"[\n\r]+$", "", false)?; // remove trailing newline
        seal = comment.starts_with(b"<seal seal=");
    }
    set_file_type(et, Some(file_type.as_bytes()), None, None)?;
    //
    // save extracted information
    //
    if seal {
        let data = comment.take().expect("the comment is a SEAL record");
        let table = get_tag_table(b"Image::ExifTool::XMP::SEAL")?.expect("XMP::SEAL");
        let mut dir_info = DirInfo {
            data_pt: Some(new_data_pt(data)),
            ..DirInfo::default()
        };
        process_directory(et, &mut dir_info, &table, None)?;
    }
    for (tag, value) in [
        ("Comment", comment),
        ("ImageWidth", Some(width)),
        ("ImageHeight", Some(height)),
        ("MaxVal", max_val),
    ] {
        if let Some(value) = value {
            found_tag(et, &Scalar::from(tag), Scalar::Str(value), &[])?;
        }
    }
    Ok(1)
}
