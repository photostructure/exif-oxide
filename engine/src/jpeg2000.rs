//! Ports of subs from `lib/Image/ExifTool/Jpeg2000.pm`, in source order.
//! ProcessBrotli isn't ported: nothing here unpacks Brotli data.

use md5::Digest;

use crate::exiftool::{
    add_tag_to_table, error, found_tag, get32u, get8u, get_tag_info, get_tag_table, handle_tag,
    hash_copy, make_description, process_directory, process_jpeg, read_value, set_byte_order,
    set_file_type, substr_bytes, warn, Found, HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::expr::{EvalSite, Vars};
use crate::perl::{ucfirst, PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{
    aitems, as_offset, eval_string, hdelete, hget, hhash, hkeys, hset, new_data_pt, package_var,
    same_ref, DirInfo, ExifTool,
};
use crate::regex;
use crate::writer::image_data_hash;

fn unsupported<T>(why: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// `join '-', @{$$et{jumd_level}}`
fn joined(level: &[i64]) -> Scalar {
    let level: Vec<String> = level.iter().map(i64::to_string).collect();
    Scalar::Str(level.join("-").into_bytes())
}

/// `ProcessJUMB($et, $dirInfo, $tagTablePtr)`: read a JUMBF box, keeping
/// track of sub-document numbers.
pub(crate) fn process_jumb(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let level_list =
        |level: &[i64]| Scalar::new_array(level.iter().map(|&n| Scalar::Int(n)).collect());
    let mut level: Vec<i64> = match et.member(b"jumd_level") {
        level if level.is_true() => aitems(&level).iter().map(Scalar::to_iv).collect(),
        _ => Vec::new(),
    };
    if let Some(last) = level.last_mut() {
        *last += 1; // increment current sub-document number
    } else {
        let count = et.member(b"DOC_COUNT").to_iv() + 1;
        et.set_member(b"DOC_COUNT", Scalar::Int(count));
        level.push(count); // new top-level sub-document
        et.set_member(b"SET_GROUP0", Scalar::from("JUMBF"));
    }
    et.set_member(b"DOC_NUM", joined(&level));
    level.push(0);
    et.set_member(b"jumd_level", level_list(&level));
    process_jpeg2000_box(et, dir_info, table)?;
    et.delete_member(b"DOC_NUM");
    et.delete_member(b"JUMBFLabel");
    level.pop();
    if level.len() < 2 {
        et.delete_member(b"jumd_level");
        et.delete_member(b"SET_GROUP0");
    } else {
        et.set_member(b"jumd_level", level_list(&level));
    }
    Ok(1)
}

/// `ProcessJUMD($et, $dirInfo, $tagTablePtr)`: read a JUMBF description box.
pub(crate) fn process_jumd(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let mut pos = dir_info.dir_start.unwrap_or(0);
    let dir_len = dir_info.dir_len.unwrap_or(0);
    let end = pos + dir_len;
    let handle = |et: &mut ExifTool, tag: &[u8], val: Scalar| {
        handle_tag(et, table, tag, Some(val), HandleParms::default())
    };
    et.delete_member(b"JUMBFLabel");
    if dir_len < 17 {
        warn(et, b"Truncated JUMD directory", 0)?;
        return Ok(0);
    }
    let type_ = substr_bytes(&data_pt.borrow(), pos, 16);
    handle(et, b"type", Scalar::Str(type_))?;
    pos += 16;
    let flags = get8u(&data_pt.borrow(), pos)?;
    pos += 1;
    handle(et, b"toggles", flags.clone())?;
    let flags = flags.to_iv();
    if flags & 0x02 != 0 {
        // label exists?
        // (the terminator may be anywhere in the data)
        let name = {
            let data = data_pt.borrow();
            let rest = data.get(pos as usize..).unwrap_or_default();
            let null = rest.iter().position(|&b| b == 0);
            null.map(|i| rest[..=i].to_vec())
        };
        let Some(name) = name else {
            warn(et, b"Missing JUMD label terminator", 0)?;
            return Ok(0);
        };
        pos += name.len() as i64;
        handle(et, b"label", Scalar::Str(name.clone()))?;
        // capitalize characters after illegal characters
        let (mut name, _) = substitute(b"[^-_a-zA-Z0-9]([a-z])", "", true, &name, &mut |s, m| {
            Ok(group(s, m, 1).to_bytes().to_ascii_uppercase())
        })?;
        // remove other illegal characters
        name.retain(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        // collapse double underlines
        let (name, _) = substitute(b"__", "", false, &name, &mut |_, _| Ok(b"_".into()))?;
        // capitalize first letter
        let name = ucfirst(&Scalar::Str(name));
        // capitalize C2PA
        let c2pa = &mut |_: &[u8], _: &_| Ok(b"C2PA".into());
        let (mut name, _) = substitute(b"C2pa", "", false, &name.to_bytes(), c2pa)?;
        if name.len() < 2 {
            name = [b"Tag", &name[..]].concat(); // must at least 2 characters long
        }
        et.set_member(b"JUMBFLabel", Scalar::Str(name));
    }
    if flags & 0x04 != 0 {
        // ID exists?
        if pos + 4 > end {
            warn(et, b"Missing JUMD ID", 0)?;
            return Ok(0);
        }
        if !et.byte_order_set {
            return unsupported("JUMD ID in an earlier file's byte order");
        }
        let id = get32u(et, &data_pt.borrow(), pos)?;
        handle(et, b"id", id)?;
        pos += 4;
    }
    if flags & 0x08 != 0 {
        // signature exists?
        if pos + 32 > end {
            warn(et, b"Missing JUMD signature", 0)?;
            return Ok(0);
        }
        let sig = substr_bytes(&data_pt.borrow(), pos, 32);
        handle(et, b"sig", Scalar::Str(sig))?;
        pos += 32;
    }
    let more = end - pos;
    if more >= 8 {
        // (may find c2sh box hiding after JUMD record)
        let mut private = DirInfo {
            data_pt: Some(data_pt),
            data_len: dir_info.data_len,
            dir_start: Some(pos),
            dir_len: Some(more),
            dir_name: Some(b"JUMDPrivate".to_vec()),
            ..DirInfo::default()
        };
        let main = get_tag_table(b"Image::ExifTool::Jpeg2000::Main")?.expect("Jpeg2000::Main");
        process_directory(et, &mut private, &main, None)?;
    } else if more != 0 {
        let msg = format!("Extra data in JUMD box {more} bytes)");
        warn(et, msg.as_bytes(), 1)?;
    }
    Ok(1)
}

/// `unpack("x$pos N", $$dataPt)`
fn be32(data: &[u8], pos: i64) -> Result<i64, PerlError> {
    match data.get(pos as usize..).and_then(|d| d.first_chunk()) {
        Some(bytes) => Ok(i64::from(u32::from_be_bytes(*bytes))),
        None => unsupported("a JPEG 2000 box past the end of its data"),
    }
}

/// `$$self{RAF}`
fn open_file(et: &mut ExifTool) -> &mut RandomAccess {
    et.raf.as_mut().expect("open file")
}

/// `ProcessJpeg2000Box($et, $dirInfo, $tagTablePtr)`: read the boxes in
/// `$$dirInfo{DataPt}`, or in the file from its position on.
pub(crate) fn process_jpeg2000_box(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let reads_file = dir_info.data_pt.is_none();
    // (from a file, the box that is being read)
    let mut data_pt = dir_info.data_pt.clone().unwrap_or_default();
    let mut data_len = dir_info.data_len;
    let mut data_pos = dir_info.data_pos.unwrap_or(0);
    let dir_len = dir_info.dir_len.unwrap_or(0);
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let base = dir_info.base.unwrap_or(0);
    let mut dir_end = dir_start + dir_len;

    // save C2PA JUMBF as a block if requested
    if !reads_file
        && dir_info.dir_name.as_deref() == Some(b"JUMBF".as_slice())
        && hget(&et.member(b"REQ_TAG_LOOKUP"), b"jumbf").is_true()
        && !dir_info.no_block_save
    {
        let dat = Scalar::Str(substr_bytes(&data_pt.borrow(), dir_start, dir_len));
        found_tag(et, &Scalar::from("JUMBF"), Scalar::new_scalar_ref(dat), &[])?;
    }

    let image_data = package_var("my %Image::ExifTool::Jpeg2000::isImageData")?;
    // loop through all contained boxes
    let mut pos = dir_start;
    let err: Option<&[u8]> = loop {
        let mut hdr_len = 8; // the box header length
        if reads_file {
            let mut buff = Vec::new();
            let n = open_file(et).read(&mut buff, hdr_len);
            if n as i64 != hdr_len {
                break (n != 0).then_some(b"");
            }
            data_pt = new_data_pt(buff);
            dir_end = hdr_len;
            pos = 0;
        } else if pos >= dir_end - hdr_len {
            break (pos != dir_end).then_some(b"");
        }
        let mut box_len = be32(&data_pt.borrow(), pos)?; // (length includes header and data)
        let box_id = substr_bytes(&data_pt.borrow(), pos + 4, 4);
        // do hash if requested, but only for top-level image data
        let is_image_data =
            reads_file && et.image_data_hash.is_some() && hget(&image_data, &box_id).is_true();
        pos += hdr_len; // move to end of box header
        if box_len == 1 {
            // box header contains an additional 8-byte integer for length
            hdr_len += 8;
            if reads_file {
                let mut buf2 = Vec::new();
                if open_file(et).read(&mut buf2, 8) == 8 {
                    data_pt.borrow_mut().extend(buf2);
                    dir_end = hdr_len;
                }
            }
            if pos > dir_end - 8 {
                break Some(b"");
            }
            let hi = be32(&data_pt.borrow(), pos)?;
            let lo = be32(&data_pt.borrow(), pos + 4)?;
            if hi != 0 {
                break Some(b"Can't currently handle JPEG 2000 boxes > 4 GB");
            }
            pos += 8; // move to end of extended-length box header
            box_len = lo - hdr_len; // length of remaining box data
        } else if box_len == 0 {
            if reads_file {
                if is_image_data {
                    image_data_hash(et, u64::MAX); // (to the end of the file)
                }
                break None; // (ignore the rest of the file when reading)
            }
            box_len = dir_end - pos; // data runs to end of file
        } else {
            box_len -= hdr_len; // length of remaining box data
        }
        if box_len < 0 {
            break Some(b"Invalid JPEG 2000 box length");
        }
        let mut found = get_tag_info(et, table, &box_id, None)?;
        if matches!(found, Found::None) {
            // no need to process this box
            if !reads_file {
                pos += box_len;
            } else if is_image_data {
                if !image_data_hash(et, box_len as u64) {
                    warn(et, &[b"Error reading ", &box_id[..], b" data"].concat(), 0)?;
                }
            } else if !open_file(et).seek(box_len, 1) {
                break Some(b"Seek error");
            }
            continue;
        }
        if reads_file {
            // read the box data
            data_pos = open_file(et).tell() as i64 - base;
            let mut buff = Vec::new();
            if open_file(et).read(&mut buff, box_len) as i64 != box_len {
                break Some(b"");
            }
            if is_image_data {
                et.image_data_hash.as_mut().expect("hash").update(&buff);
            }
            data_pt = new_data_pt(buff);
            data_len = Some(box_len);
            pos = 0;
        } else if pos + box_len > dir_end {
            break Some(b"");
        }
        let value_ptr = pos;
        pos += box_len;
        if matches!(found, Found::NeedValue) {
            // GetTagInfo() required the value for a Condition
            let val = substr_bytes(&data_pt.borrow(), value_ptr, box_len.min(128));
            let val_pt = Scalar::new_scalar_ref(Scalar::Str(val));
            let args = (val_pt, Scalar::Undef, Scalar::Undef);
            found = get_tag_info(et, table, &box_id, Some(args))?;
        }
        let Some(mut tag_info) = found.info().cloned() else {
            continue;
        };
        // create new tag for JUMBF data values with name corresponding to JUMBFLabel
        let label = et.member(b"JUMBFLabel");
        if label.is_true()
            && (!hget(&tag_info, b"SubDirectory").is_true()
                || hget(&tag_info, b"BlockExtract").is_true())
        {
            tag_info = hash_copy(&tag_info);
            let suffix = hget(&tag_info, b"JUMBF_Suffix").to_bytes().into_owned();
            let name = [&label.to_bytes()[..], &suffix].concat();
            let desc = make_description(&name, None)?;
            let c2pa = &mut |_: &[u8], _: &_| Ok(b"C2PA".into());
            let (desc, _) = substitute(b"C2 PA", "", false, &desc, c2pa)?;
            hset(&tag_info, b"Name", Scalar::Str(name));
            hset(&tag_info, b"Description", Scalar::Str(desc));
            let id = [b"_JUMBF_", &label.to_bytes()[..]].concat();
            add_tag_to_table(table, &id, tag_info.clone(), false)?;
            hdelete(&tag_info, b"Protected"); // (must do this so -j -b returns JUMBF binary data)
            hset(&tag_info, b"TagID", Scalar::Str(box_id));
        }
        let subdir = hget(&tag_info, b"SubDirectory");
        if subdir.is_true() {
            let mut subdir_start = value_ptr;
            let mut subdir_len = box_len;
            let start = hget(&subdir, b"Start");
            if start.is_defined() {
                //### eval Start ($valuePtr, $dataPt)
                let vars = Vars::Jpeg2000Start {
                    value_ptr: Scalar::Int(value_ptr),
                    data_pt: Scalar::new_scalar_ref(Scalar::Str(data_pt.borrow().clone())),
                };
                let done = eval_string(et, EvalSite::Jpeg2000Start, &start.to_bytes(), vars)?;
                subdir_start = as_offset(&done.result.unwrap_or_default())?;
                subdir_len -= subdir_start - value_ptr;
                if subdir_len < 0 {
                    subdir_start = value_ptr;
                    subdir_len = 0;
                }
            }
            let name = hget(&tag_info, b"Name");
            let dir_name = hget(&subdir, b"DirName");
            let dir_name = if dir_name.is_true() {
                dir_name
            } else {
                name.clone()
            };
            // remove "UUID-" prefix to allow appropriate directories to be written as a block
            let dir_name = dir_name.to_bytes();
            let dir_name = dir_name.strip_prefix(b"UUID-").unwrap_or(&dir_name);
            let mut subdir_info = DirInfo {
                parent: Some(b"JP2".to_vec()),
                data_pt: Some(data_pt.clone()),
                data_pos: Some(-subdir_start), // (relative to Base)
                data_len,
                dir_start: Some(subdir_start),
                dir_len: Some(subdir_len),
                dir_name: Some(dir_name.to_vec()),
                base: Some(base + data_pos + subdir_start),
                // extract as a block if specified
                block_info: hget(&tag_info, b"BlockExtract")
                    .is_true()
                    .then(|| tag_info.clone()),
                ..DirInfo::default()
            };
            let uuid = package_var("my %Image::ExifTool::Jpeg2000::uuid")?;
            let uuid = hget(&uuid, &name.to_bytes());
            // (GetTagTable returns undef without a table name)
            let sub_table = hget(&subdir, b"TagTable");
            let sub_table = if sub_table.is_true() {
                get_tag_table(&sub_table.to_bytes())?
            } else {
                None
            };
            let sub_table = sub_table.unwrap_or_else(|| table.clone());
            let warning = |start: &[u8], end: &[u8]| [start, &name.to_bytes(), end].concat();
            if uuid.is_defined() && uuid.to_bytes().as_ref() == b"0" {
                warn(et, &warning(b"Reading non-standard ", b" box"), 0)?;
            }
            let proc_ = hget(&subdir, b"ProcessProc");
            if process_directory(et, &mut subdir_info, &sub_table, Some(&proc_))? == 0 {
                if same_ref(&sub_table, table) {
                    break Some(b"JPEG 2000 format error");
                }
                warn(et, &warning(b"Unrecognized ", b" box"), 0)?;
            }
            continue;
        }
        let format = hget(&tag_info, b"Format");
        if format.is_true() {
            // only save tag values if Format was specified
            let (val, rational) = read_value(
                et,
                &data_pt.borrow(),
                value_ptr,
                &format.to_bytes(),
                None,
                Some(box_len),
                true,
            )?;
            if val.is_defined() {
                let key = found_tag(et, &tag_info, val, &[])?;
                // save Rational value
                if let (Some(rational), Some(key)) = (rational, key) {
                    let extra = hhash(&et.member_hash(b"TAG_EXTRA"), &key);
                    hset(&extra, b"Rational", Scalar::Str(rational));
                }
            }
        }
    };
    if let Some(err) = err {
        let err = if err.is_empty() {
            b"Truncated JPEG 2000 box"
        } else {
            err
        };
        warn(et, err, 0)?;
    }
    Ok(1)
}

/// `GetBits($a, $n)`: the low `n` bits of the bytes in `a`, which are shifted
/// out.
fn get_bits(a: &mut [u8], n: u32) -> i64 {
    let mut v = 0;
    for bit in 0..n {
        for i in 0..a.len() {
            // consume bits LSB first
            let set = a[i] & 1;
            a[i] >>= 1;
            if i > 0 {
                a[i - 1] |= set << 7;
            } else {
                v |= i64::from(set) << bit;
            }
        }
    }
    v
}

/// `ProcessJXLCodestream($et, $dataPt)`: read the image size.
pub(crate) fn process_jxl_codestream(et: &mut ExifTool, data: &[u8]) -> Result<i64, PerlError> {
    // validate codestream
    // (remove jxlp header word)
    let stream = data.strip_prefix(b"\0\0\0\0").unwrap_or(data);
    let Some(stream) = stream.strip_prefix(b"\xff\x0a") else {
        return Ok(0);
    };
    // ignore if already extracted (ie. subsequent jxlp boxes)
    if et.member(b"ProcessedJXLCodestream").is_true() {
        return Ok(0);
    }
    et.set_member(b"ProcessedJXLCodestream", Scalar::Int(1));
    // (and add padding if necessary to avoid unpacking past end of data)
    let mut a = [0; 12];
    let len = stream.len().min(a.len());
    a[..len].copy_from_slice(&stream[..len]);
    let small = get_bits(&mut a, 1) != 0;
    let size = |a: &mut [u8]| {
        if small {
            (get_bits(a, 5) + 1) * 8
        } else {
            let bits = [9, 13, 18, 30][get_bits(a, 2) as usize];
            get_bits(a, bits) + 1
        }
    };
    let y = size(&mut a);
    let ratio = get_bits(&mut a, 3);
    let x = if ratio == 0 {
        size(&mut a)
    } else {
        let ratios = [(1, 1), (12, 10), (4, 3), (3, 2), (16, 9), (5, 4), (2, 1)];
        let (width, height) = ratios[ratio as usize - 1];
        y * width / height
    };
    found_tag(et, &Scalar::from("ImageWidth"), Scalar::Int(x), &[])?;
    found_tag(et, &Scalar::from("ImageHeight"), Scalar::Int(y), &[])?;
    Ok(1)
}

/// `$et->ProcessDirectory({ RAF => $raf, DirName => $dirName }, $tagTablePtr)`
/// on the main table
fn process_boxes(et: &mut ExifTool, dir_name: &[u8]) -> Result<i64, PerlError> {
    let mut dir_info = DirInfo {
        raf: true,
        dir_name: Some(dir_name.to_vec()),
        ..DirInfo::default()
    };
    let table = get_tag_table(b"Image::ExifTool::Jpeg2000::Main")?.expect("Jpeg2000::Main");
    process_directory(et, &mut dir_info, &table, None)
}

/// `ProcessJUMBF($et, $dirInfo)`: read a file of JUMBF boxes.
pub(crate) fn process_jumbf(et: &mut ExifTool) -> Result<i64, PerlError> {
    let raf = open_file(et);
    let mut hdr = Vec::new();
    // check to be sure this is a valid JPG2000 file
    if raf.read(&mut hdr, 20) != 20 || !raf.seek(0, 0) {
        return Ok(0);
    }
    let Some(m) = regex::find_at(br"^.{4}jumb\0.{3}jumd(.{4})", "", &hdr, 0)? else {
        return Ok(0);
    };
    let is_c2pa = regex::group(&hdr, &m, 1) == Some(b"c2pa".as_slice());
    let file_type: &[u8] = if is_c2pa { b"C2PA" } else { b"JUMBF" };
    set_file_type(et, Some(file_type), None, None)?;
    process_boxes(et, b"JUMBF")
}

/// `ProcessJP2($et, $dirInfo)`: read a JPEG 2000 file.
pub(crate) fn process_jp2(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    let mut hdr = Vec::new();
    // check to be sure this is a valid JPG2000 file
    if open_file(et).read(&mut hdr, 12) != 12 {
        return Ok(0);
    }
    if !(hdr == b"\0\0\0\x0cjP  \x0d\x0a\x87\x0a" // (ref 1)
        || hdr == b"\0\0\0\x0cjP\x1a\x1a\x0d\x0a\x87\x0a" // (ref 2)
        || et.member(b"IsJXL").is_true())
    {
        // check for JP2 codestream format
        if !hdr.starts_with(b"\xff\x4f\xff\x51\0") {
            return Ok(0);
        }
        // add J2C markers if not done already
        // (they stay in %jpegMarker for the rest of the session)
        let names = package_var("%Image::ExifTool::jpegMarker")?;
        if !hget(&names, b"79").is_true() {
            let markers = package_var("my %Image::ExifTool::Jpeg2000::j2cMarker")?;
            for marker in hkeys(&markers) {
                hset(&names, &marker, hget(&markers, &marker));
            }
        }
        set_file_type(et, Some(b"J2C"), None, None)?;
        open_file(et).seek(0, 0);
        return process_jpeg(et, dir_info); // decode with JPEG processor
    }
    // recognize JPX and JPM as unique types of JP2
    let mut buff = Vec::new();
    let mut file_type: Option<&[u8]> = None;
    if open_file(et).read(&mut buff, 12) == 12 && &buff[4..8] == b"ftyp" {
        file_type = match &buff[8..12] {
            b"jpx " => Some(b"JPX"),
            b"jpm " => Some(b"JPM"),
            b"jxl " => Some(b"JXL"),
            b"jph " => Some(b"JPH"),
            _ => None,
        };
    }
    open_file(et).seek(-(buff.len() as i64), 1);
    set_file_type(et, file_type, None, None)?;
    set_byte_order(et, b"MM"); // JPEG 2000 files are big-endian
    process_boxes(et, b"JP2")
}

/// `ProcessJXL($et, $dirInfo)`: read a JPEG XL file.
pub(crate) fn process_jxl(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    let mut hdr = Vec::new();
    if open_file(et).read(&mut hdr, 12) != 12 {
        return Ok(0);
    }
    if hdr == b"\0\0\0\x0cJXL \x0d\x0a\x87\x0a" {
        // JPEG XL in ISO BMFF container
        et.set_member(b"IsJXL", Scalar::Int(1));
    } else if hdr.starts_with(b"\xff\x0a") {
        // JPEG XL codestream
        let mime_type = Some(b"image/jxl".as_slice());
        set_file_type(et, Some(b"JXL Codestream"), mime_type, Some(b"jxl"))?;
        if et.image_data_hash.is_some() && open_file(et).seek(0, 0) {
            image_data_hash(et, u64::MAX); // (to the end of the file)
        }
        return process_jxl_codestream(et, &hdr);
    } else {
        return Ok(0);
    }
    if !open_file(et).seek(0, 0) {
        error(et, b"Seek error", false)?;
        return Ok(0);
    }
    process_jp2(et, dir_info)
}
