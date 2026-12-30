//! Ports of subs from `lib/Image/ExifTool/DNG.pm`, in source order.

use crate::canonraw::known_raw_conv;
use crate::exif::format_entry;
use crate::exiftool::{
    found_tag, get32u, get_int, get_tag_info, get_tag_table, handle_tag, options_get,
    process_directory, read_value, set_byte_order, substr_bytes, warn, HandleParms,
};
use crate::makernotes::locate_ifd;
use crate::minoltaraw::process_mrw;
use crate::perl::{sprintf, PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{as_offset, hget, new_data_pt, package_var, DataPt, DirInfo, ExifTool};

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `DataPt`, `DirStart` and `DirLen`.
fn block(dir_info: &DirInfo) -> (DataPt, i64, i64) {
    let data = dir_info.data_pt.clone().expect("DataPt");
    let start = dir_info.dir_start.expect("DirStart");
    (data, start, dir_info.dir_len.expect("DirLen"))
}

/// `$$et{REQ_TAG_LOOKUP}{lc $name}`
fn is_requested(et: &ExifTool, name: &[u8]) -> bool {
    hget(&et.member(b"REQ_TAG_LOOKUP"), &name.to_ascii_lowercase()).is_true()
}

/// `ProcessOriginalRaw($et, $dirInfo, $tagTablePtr)`: the parts of the raw file
/// that a DNG embeds. (Extracting one needs an unpacker.)
pub(crate) fn process_original_raw(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let (data, start, len) = block(dir_info);
    let end = start + len;
    let mut pos = start;
    let mut err: Option<Vec<u8>> = None;

    set_byte_order(et, b"MM"); // pointers are always big-endian in this structure
    for index in 0..8 {
        if pos + 4 > end {
            break;
        }
        let val = get_int(et, &data.borrow(), pos, 4)?;
        if val == 0 {
            pos += 4;
            continue; // ignore zero values
        }
        let tag_info = get_tag_info(et, table, index.to_string().as_bytes(), None)?;
        let Some(tag_info) = tag_info.info() else {
            err = Some(format!("Missing DNG tag {index}").into_bytes());
            break;
        };
        let val = if index & 0x02 != 0 {
            // extract a simple file type (tags 2, 3, 6 and 7)
            pos += 4;
            substr_bytes(&data.borrow(), pos - 4, 4)
        } else {
            // extract a compressed data block (tags 0, 1, 4 and 5)
            let n = (val + 65535) / 65536;
            let hdr_len = 4 * (n + 2);
            if pos + hdr_len > end {
                err = Some(Vec::new());
                break;
            }
            // only extract this information if requested (because it takes time)
            let tag = hget(tag_info, b"Name").to_bytes().to_ascii_lowercase();
            let excluded = hget(&et.member(b"EXCL_TAG_LOOKUP"), &tag).is_true();
            if (options_get(et, "Binary").is_true() && !excluded) || is_requested(et, &tag) {
                return unsupported("compressed OriginalRawFileData");
            }
            let len = get_int(et, &data.borrow(), pos + hdr_len - 4, 4)?;
            if pos + len > end {
                err = Some(Vec::new());
                break;
            }
            pos += len; // skip over this block
            format!("Binary data {len} bytes").into_bytes()
        };
        found_tag(et, tag_info, Scalar::Str(val), &[])?;
    }
    if let Some(err) = err {
        let msg = if err.is_empty() {
            &b"Bad OriginalRawFileData"[..]
        } else {
            &err
        };
        warn(et, msg, 0)?;
    }
    Ok(1)
}

/// `ProcessAdobeData($et, $dirInfo, $tagTablePtr)`: the records of an Adobe
/// DNGPrivateData block.
pub(crate) fn process_adobe_data(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let (data, mut pos, len) = block(dir_info);
    let end = len + pos;

    if !data.borrow().starts_with(b"Adobe\0") {
        return Ok(0);
    }
    // don't parse makernotes if FastScan > 1
    if options_get(et, "FastScan").num_gt(&Scalar::Int(1)) {
        return Ok(1);
    }
    set_byte_order(et, b"MM"); // always big endian
    pos += 6;
    while pos + 8 <= end {
        let tag = substr_bytes(&data.borrow(), pos, 4);
        // (big-endian, even after a record that changes the byte order)
        let size = substr_bytes(&data.borrow(), pos + 4, 4)
            .iter()
            .fold(0, |n, &b| n << 8 | i64::from(b));
        pos += 8;
        if pos + size > end {
            break;
        }
        let tag_info = hget(table, &tag);
        if tag_info.is_true() {
            // (every record but MakN has a SubDirectory)
            let (sub_table, sub_name, process_proc) = if let Scalar::HashRef(_) = &tag_info {
                let subdir = hget(&tag_info, b"SubDirectory");
                let name = hget(&subdir, b"TagTable").to_bytes().into_owned();
                (
                    get_tag_table(&name)?.expect("a table for Adobe data"),
                    hget(&tag_info, b"Name").to_bytes().into_owned(),
                    hget(&subdir, b"ProcessProc"),
                )
            } else {
                (
                    table.clone(),
                    b"AdobeMakN".to_vec(),
                    Scalar::CodeRef("Image::ExifTool::DNG::ProcessAdobeMakN".into()),
                )
            };
            let mut sub_info = DirInfo {
                base: dir_info.base,
                data_pt: dir_info.data_pt.clone(),
                data_pos: dir_info.data_pos,
                data_len: dir_info.data_len,
                dir_start: Some(pos),
                dir_len: Some(size),
                dir_name: Some(sub_name),
                ..DirInfo::default()
            };
            // override process proc for MakN
            process_directory(et, &mut sub_info, &sub_table, Some(&process_proc))?;
        }
        pos += size;
        if size & 0x01 != 0 {
            pos += 1; // (darn padding)
        }
    }
    if pos != end {
        let msg = format!("{pos} {end} Adobe private data is corrupt");
        warn(et, msg.as_bytes(), 0)?;
    }
    Ok(1)
}

/// `ProcessAdobeCRW($et, $dirInfo, $tagTablePtr)`: the CRW information that
/// Adobe rearranges: a byte order, a count, then each tag's ID, size and value.
pub(crate) fn process_adobe_crw(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let (data, start, len) = block(dir_info);
    let end = start + len;

    set_byte_order(et, b"MM"); // always big endian
    if len < 4 {
        return Ok(0);
    }
    let byte_order = substr_bytes(&data.borrow(), start, 2);
    if byte_order != b"II" && byte_order != b"MM" {
        return Ok(0);
    }
    if options_get(et, "MakerNotes").is_true() {
        return unsupported("MakerNotes option on Adobe CRW data");
    }
    let entries = get_int(et, &data.borrow(), start + 2, 2)?;
    let mut pos = start + 4;
    let formats = package_var("%Image::ExifTool::CanonRaw::crwTagFormat")?;
    // loop through entries in Adobe CRW information
    let mut index = 0;
    while index < entries {
        if pos + 6 > end {
            break;
        }
        let tag = get_int(et, &data.borrow(), pos, 2)?;
        let size = get_int(et, &data.borrow(), pos + 2, 4)?;
        pos += 6;
        if pos + size > end {
            break;
        }
        let value = substr_bytes(&data.borrow(), pos, size);
        let tag_id = tag & 0x3fff;
        let tag_type = (tag >> 8) & 0x38; // get tag type
        let mut format = hget(&formats, tag_type.to_string().as_bytes());
        let mut count = Scalar::Undef;
        let val_pt = Scalar::new_scalar_ref(Scalar::Str(value.clone()));
        let id = tag_id.to_string().into_bytes();
        let args = Some((val_pt, Scalar::Undef, Scalar::Undef));
        let tag_info = get_tag_info(et, table, &id, args)?.info().cloned();
        if let Some(tag_info) = &tag_info {
            known_raw_conv(tag_info)?;
            if hget(tag_info, b"Format").is_true() {
                format = hget(tag_info, b"Format");
            }
            count = hget(tag_info, b"Count");
        }
        // set count to 1 by default for values that were in the directory entry
        if !count.is_defined()
            && tag & 0x4000 != 0
            && format.is_true()
            && format.to_bytes().as_ref() != b"string"
        {
            count = Scalar::Int(1);
        }
        // set count from tagInfo count if necessary
        if format.is_true() && !count.is_true() {
            // set count according to format and size
            let numbers = package_var("%Image::ExifTool::Exif::formatNumber")?;
            let fnum = hget(&numbers, &format.to_bytes()).to_iv();
            count = Scalar::Int(size / format_entry("@formatSize", fnum).to_iv());
        }
        if !format.is_true() {
            format = Scalar::from("undef");
        }
        set_byte_order(et, &byte_order);
        let count = if count.is_defined() {
            Some(as_offset(&count)?)
        } else {
            None
        };
        let (val, _) = read_value(et, &value, 0, &format.to_bytes(), count, Some(size), false)?;
        let parms = HandleParms {
            index: Some(index),
            data_pt: dir_info.data_pt.clone(),
            data_pos: dir_info.data_pos,
            start: Some(pos),
            size: Some(size),
            tag_info,
            ..HandleParms::default()
        };
        let val = Some(val).filter(Scalar::is_defined);
        handle_tag(et, table, &id, val, parms)?;
        // (we lost the directory structure, but the second tag 0x0805
        // should be in the ImageDescription directory)
        if tag_id == 0x0805 {
            et.set_member(b"DIR_NAME", Scalar::from("ImageDescription"));
        }
        set_byte_order(et, b"MM");
        pos += size;
        index += 1;
    }
    if index != entries {
        warn(et, b"Truncated CRW notes", 0)?;
    } else if pos < end {
        let msg = format!("{} extra bytes at end of CRW notes", end - pos);
        warn(et, msg.as_bytes(), 0)?;
    }
    Ok(1)
}

/// `ProcessAdobeMRW($et, $dirInfo, $tagTablePtr)`: MRW information, read as
/// the MRW file it came from.
pub(crate) fn process_adobe_mrw(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    let (data, start, len) = block(dir_info);
    if len < 4 {
        return unsupported("Adobe MRW data without a header");
    }
    // construct fake MRW file
    let mut buff = b"\0MRM".to_vec();
    buff.extend((len as u32 - 4).to_be_bytes());
    // ignore leading byte order and directory count words
    buff.extend(substr_bytes(&data.borrow(), start + 4, len - 4));
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(buff)),
        ..DirInfo::default()
    };
    process_mrw(et, &mut dir_info)
}

/// `ProcessAdobeRAF($et, $dirInfo, $tagTablePtr)`: the directories of a RAF
/// file.
pub(crate) fn process_adobe_raf(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let (data, mut pos, len) = block(dir_info);
    let dir_end = len + pos;
    let (mut read_it, mut corrupt) = (false, false);

    // set byte order according to first 2 bytes of Adobe RAF data
    if pos + 2 <= dir_end && set_byte_order(et, &substr_bytes(&data.borrow(), pos, 2)) {
        pos += 2;
    } else {
        warn(et, b"Invalid DNG RAF data", 0)?;
        return Ok(0);
    }
    // make fake RAF object for processing (same acronym, different meaning)
    let file = et.raf.replace(RandomAccess::from_data_pt(data.clone()));
    let mut num = 0;
    // loop through all records in Adobe RAF data:
    // 0 - RAF table (not processed)
    // 1 - first RAF directory
    // 2 - second RAF directory (if available)
    while pos + 4 <= dir_end {
        let len = get_int(et, &data.borrow(), pos, 4)?;
        pos += 4 + len; // step to next entry in Adobe RAF record
        if len == 0 {
            break; // ends with an empty entry
        }
        if !read_it {
            read_it = true;
            continue; // ignore first entry (RAF table)
        }
        let mut raf_info = DirInfo {
            raf: true,
            dir_start: Some(pos - len),
            ..DirInfo::default()
        };
        let group = match num {
            0 => "RAF".to_string(),
            n => format!("RAF{n}"),
        };
        et.set_member(b"SET_GROUP1", Scalar::Str(group.into_bytes()));
        if process_directory(et, &mut raf_info, table, None)? == 0 {
            corrupt = true;
        }
        et.delete_member(b"SET_GROUP1");
        num = num.max(1) + 1;
    }
    et.raf = file;
    if corrupt {
        warn(et, b"Possibly corrupt RAF information", 0)?;
    }
    Ok(1)
}

/// `ProcessAdobeSR2($et, $dirInfo, $tagTablePtr)`: Sony's SR2 directory, after
/// its byte order and the offset it had in the original file.
pub(crate) fn process_adobe_sr2(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let (data, start, len) = block(dir_info);
    if len < 6 {
        return Ok(0);
    }
    set_byte_order(et, b"MM");
    let original_pos = get_int(et, &data.borrow(), start + 2, 4)?;
    if !set_byte_order(et, &substr_bytes(&data.borrow(), start, 2)) {
        return Ok(0);
    }
    let data_pos = dir_info.data_pos.unwrap_or(0);
    let dir_start = start + 6; // pointer to maker note directory
    let dir_len = len - 6;

    // initialize subdirectory information
    let fix = data_pos + dir_start - original_pos;
    let mut subdir_info = DirInfo {
        dir_name: Some(b"AdobeSR2".to_vec()),
        base: Some(dir_info.base.unwrap_or(0) + fix),
        data_pt: dir_info.data_pt.clone(),
        data_pos: Some(data_pos - fix),
        data_len: dir_info.data_len,
        dir_start: Some(dir_start),
        dir_len: Some(dir_len),
        parent: dir_info.dir_name.clone(),
        ..DirInfo::default()
    };
    // parse the SR2 directory
    process_directory(et, &mut subdir_info, table, None)?;
    Ok(1)
}

/// `ProcessAdobeIFD($et, $dirInfo, $tagTablePtr)`: an IFD whose values follow
/// their entries. The entries are big-endian, and the values in the byte order
/// the data starts with.
pub(crate) fn process_adobe_ifd(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let (data, mut pos, len) = block(dir_info);
    if len < 4 {
        return Ok(0);
    }
    let data_order = substr_bytes(&data.borrow(), pos, 2);
    if !set_byte_order(et, &data_order) {
        return Ok(0); // validate byte order of data
    }
    set_byte_order(et, b"MM"); // IFD structure is always big-endian
    let entries = get_int(et, &data.borrow(), pos + 2, 2)?;
    pos += 4;

    let name = dir_info.dir_name.clone().unwrap_or_default();
    let end = pos + len;
    let mut index = 0;
    while index < entries {
        if pos + 8 > end {
            break;
        }
        set_byte_order(et, b"MM"); // directory entries always big-endian (doh!)
        let tag_id = get_int(et, &data.borrow(), pos, 2)?;
        let format = get_int(et, &data.borrow(), pos + 2, 2)?;
        // ($end is 4 bytes past the directory's)
        let count = get32u(et, &data.borrow(), pos + 4)?;
        if !(1..=13).contains(&format) {
            // warn unless the IFD was just padded with zeros
            if format != 0 {
                let msg = [
                    format!("Unknown format ({format}) for ").as_bytes(),
                    &name,
                    &sprintf(b" tag 0x%x", &[Scalar::Int(tag_id)])?,
                ]
                .concat();
                warn(et, &msg, 0)?;
            }
            return Ok(0); // must be corrupted
        }
        if !count.is_defined() {
            return unsupported("Adobe IFD entry cut short (Perl warns)");
        }
        let count = count.to_iv();
        let size = format_entry("@formatSize", format).to_iv() * count;
        if pos + 8 + size > end {
            break;
        }
        let format = format_entry("@formatName", format);
        set_byte_order(et, &data_order); // data stored in native order
        let format = format.to_bytes();
        let (val, _) = read_value(
            et,
            &data.borrow(),
            pos + 8,
            &format,
            Some(count),
            Some(size),
            false,
        )?;
        let parms = HandleParms {
            index: Some(index),
            data_pt: dir_info.data_pt.clone(),
            data_pos: dir_info.data_pos,
            start: Some(pos + 8),
            size: Some(size),
            ..HandleParms::default()
        };
        let val = Some(val).filter(Scalar::is_defined);
        handle_tag(et, table, tag_id.to_string().as_bytes(), val, parms)?;
        pos += 8 + size;
        index += 1;
    }
    if index < entries {
        warn(et, &[b"Truncated ", &name[..], b" directory"].concat(), 0)?;
        return Ok(0);
    }
    Ok(1)
}

/// `ProcessAdobeMakN($et, $dirInfo, $tagTablePtr)`: maker notes, after their
/// byte order and the offset they had in the original file.
pub(crate) fn process_adobe_makn(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let (data, start, len) = block(dir_info);
    if len < 6 {
        return Ok(0);
    }
    set_byte_order(et, b"MM");
    let original_pos = get_int(et, &data.borrow(), start + 2, 4)?;
    if !set_byte_order(et, &substr_bytes(&data.borrow(), start, 2)) {
        return Ok(0);
    }
    let data_pos = dir_info.data_pos.unwrap_or(0);
    let mut hdr_len = 6;
    // hack for extra 12 bytes in MakN header of JPEG converted to DNG
    // by Adobe Camera Raw (4 bytes "00 00 00 01" followed by 8 unknown bytes)
    if len >= 18 && substr_bytes(&data.borrow(), start + 6, 4) == b"\0\0\0\x01" {
        hdr_len += 12;
    }
    let dir_start = start + hdr_len; // pointer to maker note directory
    let dir_len = len - hdr_len;

    let hdr = substr_bytes(&data.borrow(), dir_start, dir_len.min(48));
    let val_pt = Scalar::new_scalar_ref(Scalar::Str(hdr));
    let args = Some((val_pt, Scalar::Undef, Scalar::Undef));
    let Some(tag_info) = get_tag_info(et, table, b"MakN", args)?.info().cloned() else {
        return Ok(0);
    };
    let subdir = hget(&tag_info, b"SubDirectory");
    if !subdir.is_true() {
        return Ok(0);
    }
    let sub_table =
        get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?.expect("a maker's table");
    let option = |key: &[u8]| Some(hget(&subdir, key)).filter(Scalar::is_defined);
    // initialize subdirectory information
    let name = hget(&tag_info, b"Name").to_bytes().into_owned();
    let mut subdir_info = DirInfo {
        dir_name: Some(b"MakerNotes".to_vec()),
        name: Some(name.clone()), // needed for maker notes verbose dump
        base: dir_info.base,
        data_pt: dir_info.data_pt.clone(),
        data_pos: Some(data_pos),
        data_len: dir_info.data_len,
        dir_start: Some(dir_start),
        dir_len: Some(dir_len),
        tag_info: Some(tag_info.clone()),
        fix_base: option(b"FixBase"),
        entry_based: option(b"EntryBased"),
        parent: dir_info.dir_name.clone(),
        ..DirInfo::default()
    };
    // look for start of maker notes IFD
    if locate_ifd(et, &mut subdir_info)?.is_none() {
        warn(et, b"Maker notes could not be parsed", 0)?;
        return Ok(0);
    }
    if !hget(&subdir, b"Base").is_true() {
        // adjust base offset for current maker note position
        let fix = data_pos + dir_start - original_pos;
        subdir_info.base = Some(subdir_info.base.unwrap_or(0) + fix);
        subdir_info.data_pos = Some(subdir_info.data_pos.unwrap_or(0) - fix);
    }
    // parse the maker notes directory
    let process_proc = hget(&subdir, b"ProcessProc");
    process_directory(et, &mut subdir_info, &sub_table, Some(&process_proc))?;
    // extract maker notes as a block if specified
    if options_get(et, "MakerNotes").is_true() || is_requested(et, &name) {
        return unsupported("Adobe maker notes requested as a block");
    }
    Ok(1)
}
