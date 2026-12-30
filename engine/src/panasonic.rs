//! Ports of subs from `lib/Image/ExifTool/Panasonic.pm`, in source order.

use crate::exiftool::{
    get_int, get_tag_table, options_get, process_directory, toggle_byte_order, warn,
};
use crate::expr::port::{arg, numeric_use};
use crate::expr::EvalEnv;
use crate::makernotes::get_value_blocks;
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, new_data_pt, DirInfo, ExifTool};
use crate::regex;

/// `WhiteBalanceConv($val, $inv)`: a Leica Kelvin white balance, or undef.
pub(crate) fn white_balance_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 1).is_true() {
        return Err(PerlError::Unsupported("inverse conversion".into()));
    }
    let val = arg(args, 0);
    numeric_use(env, &val, "$val", "numeric gt (>)")?;
    if val.num_gt(&Scalar::Int(0x8000)) {
        let kelvin = val.sub(&Scalar::Int(0x8000));
        return Ok(kelvin.concat(&Scalar::from(" Kelvin")));
    }
    Ok(Scalar::Undef)
}

/// `ProcessLeicaTrailer($et)`: the maker notes that `$$et{LeicaTrailer}`
/// (from ProcessExif) says are outside the Exif segment. ProcessJPEG calls
/// this at SOS, then at EOI, with the position of the JPEG trailer, if
/// LeicaTrailer is still set. Leaves the file position unchanged.
pub(crate) fn process_leica_trailer(et: &mut ExifTool) -> Result<(), PerlError> {
    let trail = et.member(b"LeicaTrailer");
    let or = |a: &[u8], b: &[u8]| {
        Some(hget(&trail, a))
            .filter(Scalar::is_true)
            .unwrap_or(hget(&trail, b))
            .to_iv()
    };
    let trail_pos = hget(&trail, b"TrailPos").is_true();
    let pos = or(b"TrailPos", b"Offset");
    let len = or(b"TrailLen", b"Size");
    if trail_pos {
        et.delete_member(b"LeicaTrailer"); // done after this
    }
    if len <= 0 {
        if trail_pos {
            warn(et, b"Missing Leica MakerNote trailer", 1)?;
        }
        et.delete_member(b"LeicaTrailer");
        return Ok(());
    }
    let raf = et.raf.as_mut().expect("open file");
    let old_pos = raf.tell() as i64;
    let mut buff = Vec::new();
    let ok = raf.seek(pos, 0) && raf.read(&mut buff, len) as i64 == len;
    raf.seek(old_pos, 0);
    if !ok {
        if trail_pos {
            warn(et, b"Error reading Leica MakerNote trailer", 1)?;
        }
        return Ok(());
    }
    // look for Leica MakerNote header (should be at start of
    // trailer, but allow up to 256 bytes of garbage just in case)
    let Some(m) = regex::find_at(br"^(.{0,256})LEICA\0....", "s", &buff, 0)? else {
        let what = if trail_pos { "trailer" } else { "offset" };
        warn(et, format!("Invalid Leica MakerNote {what}").as_bytes(), 1)?;
        return Ok(());
    };
    let start = m.end as i64 - 10;
    if start != 0 && !trail_pos {
        warn(et, b"Invalid Leica MakerNote offset", 1)?;
        return Ok(());
    }
    // all checks passed -- go ahead and process the trailer now
    let dir_start = start + 8;
    let tag_info = hget(&trail, b"TagInfo");
    // delete LeicaTrailer member so we don't try to process it again
    // ($$et{LeicaTrailerPos} is only for verbose and HTML dumps)
    et.delete_member(b"LeicaTrailer");

    let old_order = (et.byte_order, et.byte_order_set);
    let num = get_int(et, &buff, dir_start, 2)?; // get entry count
    if num >> 8 > num & 0xff {
        toggle_byte_order(et); // set byte order
    }

    // use specialized algorithm to automatically fix offsets
    let val_start = dir_start + 2 + 12 * num + 4;
    let mut fix = 0;
    if val_start < len {
        let (.., tag_ptr) = get_value_blocks(et, &buff, dir_start)?;
        // find the minimum offset (excluding the PreviewImage tag 0x300 and 0x301)
        let min_ptr = tag_ptr
            .iter()
            .filter(|&(tag, ptr)| !matches!(tag, 0x300 | 0x301) && !matches!(ptr, 0 | 0xffff_ffff))
            .map(|(_, ptr)| *ptr)
            .min();
        if let Some(min_ptr) = min_ptr {
            let diff = min_ptr - (val_start + pos);
            let mut expect = None;
            let from = val_start as usize;
            if et.member(b"Model").to_bytes().as_ref() == b"S2" {
                // scan value data for the first non-zero byte
                // (S2 writes 282 bytes of zeros, exiftool writes none)
                if let Some(n) = buff[from..].iter().position(|b| *b != 0) {
                    expect = Some(if n >= 282 { 282 } else { 0 });
                }
            } else {
                // M (Type 240)
                // scan for the lens type (M writes 114 bytes of garbage first)
                let m = regex::find_at(br"\G.{114}([\x20-\x7e]*\0*)", "s", &buff, from)?;
                if m.and_then(|m| m.groups[0])
                    .is_some_and(|(a, b)| b - a >= 50)
                {
                    expect = Some(114);
                }
            }
            if options_get(et, "FixBase").is_defined() {
                return Err(PerlError::Unsupported("FixBase option".into()));
            }
            match expect {
                None => {
                    warn(et, b"Unrecognized Leica trailer structure", 0)?;
                }
                Some(expect) if diff != expect => {
                    fix = expect - diff;
                    let msg = format!("Possibly incorrect maker notes offsets (fixed by {fix})");
                    warn(et, msg.as_bytes(), 1)?;
                }
                Some(_) => {}
            }
        }
    }
    // generate dirInfo for Leica MakerNote directory
    let mut dir_info = DirInfo {
        name: Some(hget(&tag_info, b"Name").to_bytes().into_owned()),
        base: Some(fix),
        data_pt: Some(new_data_pt(buff)),
        data_pos: Some(pos - fix),
        data_len: Some(len),
        dir_start: Some(dir_start),
        dir_len: Some(len - dir_start),
        dir_name: Some(b"MakerNotes".to_vec()),
        parent: Some(b"ExifIFD".to_vec()),
        tag_info: Some(tag_info.clone()),
        ..DirInfo::default()
    };
    let table = hget(&hget(&tag_info, b"SubDirectory"), b"TagTable");
    let table = get_tag_table(&table.to_bytes())?.expect("Panasonic::Leica6");
    // extract information
    process_directory(et, &mut dir_info, &table, None)?;
    // also extract as a block if necessary
    let name = hget(&tag_info, b"Name").to_bytes().to_ascii_lowercase();
    if options_get(et, "MakerNotes").is_true()
        || hget(&et.member(b"REQ_TAG_LOOKUP"), &name).is_true()
    {
        return Err(PerlError::Unsupported(
            "extracting a SubDirectory as a block".into(),
        ));
    }
    (et.byte_order, et.byte_order_set) = old_order;
    Ok(())
}
