//! Ports of subs from `lib/Image/ExifTool/BMP.pm`, in source order.

use crate::exiftool::{
    decode, extract_binary, get32u, get_tag_table, handle_tag, process_directory, set_byte_order,
    set_file_type, warn, HandleParms,
};
use crate::expr::port::substitute;
use crate::perl::{PerlError, Scalar};
use crate::reader::{as_offset, new_data_pt, DirInfo, ExifTool};

/// `ProcessBMP($et, $dirInfo)`: 1, or 0 if this isn't a BMP file.
pub(crate) fn process_bmp(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    // verify this is a valid BMP file
    let raf = et.raf.as_mut().expect("open file");
    if raf.read(&mut buff, 18) != 18 || !buff.starts_with(b"BM") {
        return Ok(0);
    }
    set_byte_order(et, b"II");
    let len = get32u(et, &buff, 14)?.to_iv();
    // len = v1:12, v4:108, v5:124
    if !(len == 12 || len == 16 || (40..1000000).contains(&len)) {
        return Ok(0);
    }
    let raf = et.raf.as_mut().expect("open file");
    if !raf.seek(-4, 1) || raf.read(&mut buff, len) as i64 != len {
        return Ok(0);
    }
    // set the FileType tag
    set_file_type(et, None, None, None)?;
    //
    // process the BMP header
    //
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(buff.clone())),
        dir_start: Some(0),
        dir_len: Some(len),
        ..DirInfo::default()
    };
    // old OS/2 format BMP
    let name: &[u8] = if matches!(len, 12 | 16 | 64) {
        b"Image::ExifTool::BMP::OS2"
    } else {
        b"Image::ExifTool::BMP::Main"
    };
    let table = get_tag_table(name)?.expect("BMP.pm table");
    process_directory(et, &mut dir_info, &table, None)?;
    //
    // extract any embedded images
    //
    let extra_table = get_tag_table(b"Image::ExifTool::BMP::Extra")?.expect("BMP::Extra");
    let compression = et.member(b"BMPCompression");
    let image_length = et.member(b"BMPImageLength");
    if matches!(compression.to_iv(), 4 | 5) && image_length.is_true() {
        let tag: &[u8] = if compression.to_iv() == 4 {
            b"EmbeddedJPG"
        } else {
            b"EmbeddedPNG"
        };
        let pos = Scalar::Int(et.raf.as_ref().expect("open file").tell() as i64);
        let val = extract_binary(et, &pos, &image_length, Some(tag))?;
        if val.is_true() {
            handle_tag(et, &extra_table, tag, Some(val), HandleParms::default())?;
        }
    }
    //
    // process profile data if it exists (v5 header only)
    //
    let offset = et.member(b"BMPProfileOffset");
    if len == 124 && offset.is_true() {
        let pos = as_offset(&offset)? + 14; // (note the 14-byte shift!)
        let size = as_offset(&et.member(b"BMPProfileSize"))?;
        let raf = et.raf.as_mut().expect("open file");
        if raf.seek(pos, 0) && raf.read(&mut buff, size) as i64 == size {
            let mut val = Scalar::Str(buff);
            let mut tag = &b"ICC_Profile"[..];
            if et.member(b"BMPColorSpace").to_bytes().as_ref() == b"LINK" {
                // remove null terminator(s)
                let (text, _) = substitute(br"\0+$", "", false, &val.to_bytes(), &mut |_, _| {
                    Ok(Vec::new())
                })?;
                val = decode(et, Scalar::Str(text), b"Latin")?; // convert from Latin
                tag = b"LinkedProfileName";
            }
            let parms = HandleParms {
                size: Some(size),
                data_pos: Some(pos),
                ..HandleParms::default()
            };
            handle_tag(et, &extra_table, tag, Some(val), parms)?;
        } else {
            warn(et, b"Error loading profile data", 1)?;
        }
    }
    Ok(1)
}
