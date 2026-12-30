//! Ports of subs from `lib/Image/ExifTool/GIF.pm`, in source order.

use crate::exiftool::{
    found_tag, get16u, get_tag_table, handle_tag, options_get, process_directory, set_byte_order,
    set_file_type, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hget, new_data_pt, DirInfo, ExifTool};
use crate::regex;

fn raf(et: &mut ExifTool) -> &mut RandomAccess {
    et.raf.as_mut().expect("open file")
}

/// `$raf->Read($buff, $len) == $len`
fn read_all(et: &mut ExifTool, buff: &mut Vec<u8>, len: i64) -> bool {
    raf(et).read(buff, len) as i64 == len
}

/// `$raf->Read($ch, 1)`, then `ord($ch)`
fn read_byte(et: &mut ExifTool) -> Option<u8> {
    let mut ch = Vec::new();
    raf(et).read(&mut ch, 1);
    ch.first().copied()
}

/// `$length = 3 * (2 << ($flags & 0x07))`: the size of a color table
fn color_table_size(flags: u8) -> i64 {
    3 * (2 << (flags & 0x07))
}

/// `ProcessGIF($et, $dirInfo)`: 1 for a GIF with a comment, or read to a byte
/// that starts neither an image nor an extension (`;` ends a GIF), else 0.
pub(crate) fn process_gif(et: &mut ExifTool) -> Result<i64, PerlError> {
    let (mut buff, mut s) = (Vec::new(), Vec::new());
    let (mut frame_count, mut delay_time) = (0, 0);
    // verify this is a valid GIF file
    if !read_all(et, &mut buff, 6)
        || !regex::is_match_at(b"^GIF(8[79]a)$", "", &buff)?
        || !read_all(et, &mut s, 7)
    {
        return Ok(0);
    }
    let ver = Scalar::Str(buff[3..].to_vec());
    let mut rtn_val = 0;
    let table = get_tag_table(b"Image::ExifTool::GIF::Main")?.expect("GIF::Main");
    let ext_table = get_tag_table(b"Image::ExifTool::GIF::Extensions")?.expect("GIF::Extensions");
    set_byte_order(et, b"II");
    let main_tag = |et: &mut ExifTool, tag: &[u8], val: Scalar| {
        handle_tag(et, &table, tag, Some(val), HandleParms::default())
    };

    set_file_type(et, None, None, None)?; // set file type
    let flags = s[4];
    main_tag(et, b"GIFVersion", ver)?;
    main_tag(et, b"ScreenDescriptor", Scalar::Str(s.clone()))?;
    // does this image contain a color table?
    if flags & 0x80 != 0 && !read_all(et, &mut buff, color_table_size(flags)) {
        return Ok(0); // skip color table
    }
    //
    // loop through GIF blocks
    //
    'block: while let Some(ch) = read_byte(et) {
        if ch == 0x2c {
            frame_count += 1;
            // image descriptor
            if !read_all(et, &mut buff, 8) {
                break;
            }
            let Some(ch) = read_byte(et) else { break };
            // does color table exist?
            if ch & 0x80 != 0 && !read_all(et, &mut buff, color_table_size(ch)) {
                break; // skip the color table
            }
            // skip "LZW Minimum Code Size" byte
            if read_byte(et).is_none() {
                break;
            }
            // skip image blocks
            while let Some(size) = read_byte(et).filter(|&size| size != 0) {
                if raf(et).read(&mut buff, size.into()) == 0 {
                    break;
                }
            }
            continue; // continue with next field
        }
        if ch != 0x21 {
            rtn_val = 1;
            break;
        }
        // get extension block type/size
        if !read_all(et, &mut s, 2) {
            break;
        }
        // get marker and block size
        let (a, mut length) = (s[0], i64::from(s[1]));

        if a == 0xfe {
            // comment extension
            let mut comment = Vec::new();
            while length != 0 {
                if !read_all(et, &mut buff, length) {
                    break;
                }
                // add buffer to comment string
                comment.extend_from_slice(&buff);
                // read next block header
                let Some(size) = read_byte(et) else { break };
                length = size.into(); // get next block size
            }
            if length != 0 {
                break; // was a read error if length isn't zero
            }
            rtn_val = 1;
            let comment = Scalar::Str(comment);
            if comment.is_true() {
                found_tag(et, &Scalar::from("Comment"), comment, &[])?;
            }
            // assume no more than one comment in FastScan mode
            if options_get(et, "FastScan").is_true() {
                break;
            }
            continue;
        } else if a == 0xff && length == 0x0b {
            // application extension
            if !read_all(et, &mut buff, length) {
                break;
            }
            // add "/" for readability
            let mut tag = [&buff[..8], b"/", &buff[8..]].concat();
            tag.retain(|&b| b > 0x1f); // remove nulls and control characters
            let ext_info = hget(&ext_table, &tag);
            let info = |key: &[u8]| match &ext_info {
                Scalar::HashRef(_) => hget(&ext_info, key),
                _ => Scalar::Undef,
            };
            let subdir = info(b"SubDirectory");
            let incl_len = info(b"IncludeLengthBytes").is_true();
            // read the extension data
            let mut dat = Vec::new();
            loop {
                // read next block header
                let Some(ch) = read_byte(et) else {
                    break 'block;
                };
                if ch == 0 {
                    break;
                }
                if !read_all(et, &mut buff, ch.into()) {
                    break 'block;
                }
                if incl_len {
                    dat.push(ch);
                }
                dat.extend_from_slice(&buff);
            }
            if incl_len {
                // remove landing zone or padding
                let terminator = info(b"Terminator");
                let end = if terminator.is_true() {
                    regex::find_at(&terminator.to_bytes(), "", &dat, 0)?
                } else {
                    None
                };
                if let Some(m) = end {
                    dat.truncate(m.end);
                } else if let Some(null) = dat.iter().position(|&b| b == 0) {
                    dat.truncate(null);
                }
            }
            if subdir.is_true() {
                let len = dat.len() as i64;
                let mut dir_info = DirInfo {
                    data_pt: Some(new_data_pt(dat)),
                    data_len: Some(len),
                    dir_len: Some(len),
                    dir_name: Some(info(b"Name").to_bytes().into_owned()),
                    parent: Some(b"GIF".to_vec()),
                    ..DirInfo::default()
                };
                let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?
                    .expect("GetTagTable gives a table or is Unsupported");
                process_directory(et, &mut dir_info, &sub_table, None)?;
            } else {
                let val = Some(Scalar::Str(dat));
                handle_tag(et, &ext_table, &tag, val, HandleParms::default())?;
            }
            continue;
        } else if a == 0xf9 && length == 4 {
            // graphic control extension
            if !read_all(et, &mut buff, length) {
                break;
            }
            // sum the individual delay times
            delay_time += get16u(et, &buff, 1)?.to_iv();
            // get transparent colour
            if buff[0] & 0x01 != 0 {
                main_tag(et, b"TransparentColor", Scalar::Int(buff[3].into()))?;
            }
            if !raf(et).seek(-length, 1) {
                break;
            }
        } else if a == 0x01 && length == 12 {
            // plain text extension
            if !read_all(et, &mut buff, length) {
                break;
            }
            let mut text = Vec::new();
            while let Some(size) = read_byte(et).filter(|&size| size != 0) {
                if !read_all(et, &mut buff, size.into()) {
                    break;
                }
                text.extend_from_slice(&buff);
            }
            main_tag(et, b"Text", Scalar::Str(text))?;
            continue;
        }
        // skip the block
        while length != 0 {
            if !read_all(et, &mut buff, length) {
                break;
            }
            // read next block header
            let Some(size) = read_byte(et) else { break };
            length = size.into(); // get next block size
        }
    }
    if frame_count > 1 {
        main_tag(et, b"FrameCount", Scalar::Int(frame_count))?;
    }
    if delay_time != 0 {
        let duration = Scalar::Int(delay_time).div(&Scalar::Int(100))?;
        main_tag(et, b"Duration", duration)?;
    }
    Ok(rtn_val)
}
