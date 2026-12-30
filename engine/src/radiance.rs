//! Ports of subs from `lib/Image/ExifTool/Radiance.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, found_tag, get_tag_info, get_tag_table, handle_tag, set_file_type,
    HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::ExifTool;
use crate::regex;

/// `ProcessHDR($et, $dirInfo)`: 1, or 0 if this isn't an RGBE image.
///
/// It adds the variables that aren't in its table. Such a tag depends only on
/// its ID, so a later file reads the same whether or not it is there.
pub(crate) fn process_hdr(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    // local $/ = "\x0a";  # set newline character for reading
    let read_line = |et: &mut ExifTool, buff: &mut Vec<u8>| {
        et.raf.as_mut().expect("open file").read_line(buff, b"\n") != 0
    };
    // verify this is a valid RIFF file
    if !read_line(et, &mut buff) || !regex::is_match_at(br"^#\?(RADIANCE|RGBE)\x0a", "s", &buff)? {
        return Ok(0);
    }
    set_file_type(et, None, None, None)?;
    let table = get_tag_table(b"Image::ExifTool::Radiance::Main")?.expect("Radiance::Main");
    let handle = |et: &mut ExifTool, tag: &[u8], val: Scalar| {
        handle_tag(et, &table, tag, Some(val), HandleParms::default())
    };

    while read_line(et, &mut buff) {
        if buff.ends_with(b"\n") {
            buff.pop(); // chomp $buff
        }
        if buff.is_empty() || buff.len() >= 4096 {
            break;
        }
        if buff[0] == b'#' {
            let nothing = &mut |_: &[u8], _: &_| Ok(Vec::new());
            let (comment, _) = substitute(br"^#\s*", "", false, &buff, nothing)?;
            if !comment.is_empty() {
                handle(et, b"_comment", Scalar::Str(comment))?;
            }
            continue;
        }
        let Some(m) = regex::find_at(br"^(.*)?\s*=\s*(.*)", "", &buff, 0)? else {
            handle(et, b"_command", Scalar::Str(buff.clone()))?;
            continue;
        };
        // use lower-case tag names to avoid conflicts with reserved tag table entries
        let tag = perl::lc(&group(&buff, &m, 1)).to_bytes().into_owned();
        let val = group(&buff, &m, 2);
        let tag_info = match get_tag_info(et, &table, &tag, None)?.info() {
            Some(tag_info) => tag_info.clone(),
            None => {
                let name: Vec<u8> = tag
                    .iter()
                    .copied()
                    .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                    .collect();
                if name.len() <= 1 {
                    continue;
                }
                let name = perl::ucfirst(&Scalar::Str(name));
                let info = PerlHash::from_iter([(b"Name".to_vec(), name)]);
                add_tag_to_table(&table, &tag, Scalar::new_hash(info), false)?
            }
        };
        found_tag(et, &tag_info, val, &[])?;
    }
    // get image dimensions
    if read_line(et, &mut buff) {
        let size = br"([-+][XY])\s*(\d+)\s*([-+][XY])\s*(\d+)";
        if let Some(m) = regex::find_at(size, "", &buff, 0)? {
            let orient = group(&buff, &m, 1).concat(&Scalar::from(" "));
            handle(et, b"_orient", orient.concat(&group(&buff, &m, 3)))?;
            found_tag(et, &Scalar::from("ImageHeight"), group(&buff, &m, 2), &[])?;
            found_tag(et, &Scalar::from("ImageWidth"), group(&buff, &m, 4), &[])?;
        }
    }
    Ok(1)
}
