//! Ports of subs from `lib/Image/ExifTool/FujiFilm.pm`, in source order.

use crate::exiftool::{
    found_tag, get_int, get_tag_info, get_tag_table, handle_tag, process_directory, process_jpeg,
    process_tiff, read_value, set_byte_order, set_file_type, substr_bytes, warn, HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hget, new_data_pt, DirInfo, ExifTool};
use crate::writer::image_data_hash;

/// `ProcessFaceRec($et, $dirInfo, $tagTablePtr)`: an index of offsets and
/// lengths, one for each recognized face, whose entries point to its name and
/// birthday and hold its category.
pub fn process_face_rec(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let data_pos = dir_info.data_pos.unwrap_or(0) + dir_info.base.unwrap_or(0);
    let dir_start = dir_info.dir_start.expect("DirStart");
    let end = dir_start + dir_info.dir_len.expect("DirLen");
    let mut pos = dir_start;
    let parms = |start, size| HandleParms {
        data_pt: Some(data_pt.clone()),
        data_pos: Some(data_pos),
        start: Some(start),
        size: Some(size),
        ..HandleParms::default()
    };
    for i in 1.. {
        if pos + 8 > end {
            break;
        }
        let off = get_int(et, &data, pos, 4)? + dir_start;
        let len = get_int(et, &data, pos + 4, 4)?;
        if len == 0 || off > end || off + len > end || len < 62 {
            break;
        }
        // values observed for each offset (always zero if not listed):
        // 0=5; 3=1; 4=4; 6=1; 10-13=numbers(constant for a given registered face)
        // 15=16; 16=3; 18=1; 22=nameLen; 26=1; 27=16; 28=7; 30-33=nameLen(int32u)
        // 34-37=nameOffset(int32u); 38=32; 39=16; 40=4; 42=1; 46=0,2,4,8(category)
        // 50=33; 51=16; 52=7; 54-57=dateLen(int32u); 58-61=dateOffset(int32u)
        let n = get_int(et, &data, off + 30, 4)?;
        let p = get_int(et, &data, off + 34, 4)? + dir_start;
        if p < dir_start || p + n > end {
            break;
        }
        let val = Scalar::Str(substr_bytes(&data, p, n));
        let tag = format!("Face{i}Name");
        handle_tag(et, table, tag.as_bytes(), Some(val), parms(p, n))?;
        let n = get_int(et, &data, off + 54, 4)?;
        let p = get_int(et, &data, off + 58, 4)? + dir_start;
        if p < dir_start || p + n > end {
            break;
        }
        let val = substr_bytes(&data, p, n);
        // (Perl's replacement has the month twice, and no day)
        let (val, _) = substitute(br"(\d{4})(\d{2})(\d{2})", "", false, &val, &mut |s, m| {
            let g = |n| group(s, m, n).to_bytes().into_owned();
            Ok([&g(1)[..], b":", &g(2), b":", &g(2)].concat())
        })?;
        let tag = format!("Face{i}Birthday");
        let val = Some(Scalar::Str(val));
        handle_tag(et, table, tag.as_bytes(), val, parms(p, n))?;
        let tag = format!("Face{i}Category");
        handle_tag(et, table, tag.as_bytes(), None, parms(off + 46, 1))?;
        pos += 8;
    }
    Ok(1)
}

/// The bytes at `at` of `data` as a big-endian integer (`unpack 'N'`).
fn be32(data: &[u8], at: usize) -> i64 {
    u32::from_be_bytes(data[at..at + 4].try_into().expect("4 bytes")).into()
}

/// `$$dirInfo{RAF}` of the RAF subs: the open file.
fn file(et: &mut ExifTool) -> &mut RandomAccess {
    et.raf.as_mut().expect("open file")
}

/// `ProcessFujiDir($et, $dirInfo, $tagTablePtr)`: a RAF directory, read from
/// the file: a count, then each tag's ID, length and value. One that the file
/// ends inside of is Unsupported (Perl unpacks the bytes there are).
pub fn process_fuji_dir(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let cut_short = || PerlError::Unsupported("RAF directory cut short".into());
    let offset = dir_info.dir_start.expect("DirStart");
    if !file(et).seek(offset, 0) {
        return Ok(0);
    }
    let mut buff = Vec::new();
    match file(et).read(&mut buff, 4) {
        0 => return Ok(0),
        4 => {}
        _ => return Err(cut_short()),
    }
    let entries = be32(&buff, 0);
    if entries >= 256 {
        return Ok(0);
    }
    set_byte_order(et, b"MM");
    let mut pos = offset + 4;
    for index in 0..entries {
        match file(et).read(&mut buff, 4) {
            0 => return Ok(0),
            4 => {}
            _ => return Err(cut_short()),
        }
        pos += 4;
        let tag = u16::from_be_bytes([buff[0], buff[1]]).to_string();
        let len = i64::from(u16::from_be_bytes([buff[2], buff[3]]));
        let mut vbuf = Vec::new();
        match file(et).read(&mut vbuf, len) as i64 {
            0 => return Ok(0),
            n if n == len => {}
            _ => return Err(cut_short()),
        }
        let tag_info = get_tag_info(et, table, tag.as_bytes(), None)?
            .info()
            .cloned();
        let key = |k| tag_info.as_ref().map_or(Scalar::Undef, |t| hget(t, k));
        let format = key(b"Format");
        let val = if format.is_true() {
            let count = key(b"Count");
            let count = count.is_defined().then(|| count.to_iv());
            let val = read_value(et, &vbuf, 0, &format.to_bytes(), count, Some(len), false)?.0;
            if !val.is_defined() {
                continue;
            }
            val
        } else if len == 4 {
            // interpret unknown 4-byte values as int32u
            Scalar::Int(get_int(et, &vbuf, 0, 4)?)
        } else {
            // treat other unknown values as binary data
            Scalar::new_scalar_ref(Scalar::Str(vbuf.clone()))
        };
        let parms = HandleParms {
            index: Some(index),
            data_pt: Some(new_data_pt(vbuf)),
            data_pos: Some(pos),
            size: Some(len),
            tag_info,
            ..HandleParms::default()
        };
        handle_tag(et, table, tag.as_bytes(), Some(val), parms)?;
        pos += len;
    }
    Ok(1)
}

/// `ProcessRAF($et, $dirInfo)`: a RAF file: its header, the embedded JPEG,
/// and the directories the header points to. One with an M-RAW header is
/// Unsupported.
pub fn process_raf(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    let base = dir_info.base.unwrap_or(0);
    let mut buff = Vec::new();
    if file(et).read(&mut buff, 0x70) != 0x70 || !buff.starts_with(b"FUJIFILM") {
        return Ok(0);
    }
    // get position and size of jpeg preview
    let (jpos, jlen) = (be32(&buff, 84), be32(&buff, 88));
    if jpos & 0x8000 != 0 {
        return Ok(0);
    }
    let mut jpeg = Vec::new();
    if jpos != 0 {
        if !file(et).seek(jpos + base, 0) {
            return Ok(0);
        }
        if file(et).read(&mut jpeg, jlen) as i64 != jlen {
            return Ok(0);
        }
    }
    set_byte_order(et, b"MM");
    if !et.member(b"DOC_NUM").is_true() {
        set_file_type(et, None, None, None)?;
    }
    let table = |name: &str| -> Result<Scalar, PerlError> {
        let name = format!("Image::ExifTool::FujiFilm::{name}");
        Ok(get_tag_table(name.as_bytes())?.expect("a FujiFilm.pm table"))
    };
    let mut header = DirInfo {
        data_pt: Some(new_data_pt(buff.clone())),
        dir_name: Some(b"RAFHeader".to_vec()),
        base: Some(base),
        ..DirInfo::default()
    };
    process_directory(et, &mut header, &table("RAFHeader")?, None)?;

    // extract information from embedded JPEG
    if jpos != 0 {
        let mut info = DirInfo {
            parent: Some(b"RAF".to_vec()),
            raf_data: Some(jpeg.clone()),
            ..DirInfo::default()
        };
        let old_base = et.member(b"BASE");
        et.set_member(b"BASE", old_base.add(&Scalar::Int(jpos + base)));
        let ok = process_jpeg(et, &mut info)?;
        et.set_member(b"BASE", old_base);
        if ok != 0 {
            let jpeg = Scalar::new_scalar_ref(Scalar::Str(jpeg));
            found_tag(et, &Scalar::from("PreviewImage"), jpeg, &[])?;
        }
    }
    // extract information from Fuji RAF and TIFF directories
    let mut warning = false;
    let (mut raf_num, mut ifd_num) = (None, None);
    let group = |name: &str, num: Option<i64>| {
        let num = num.map_or(String::new(), |n| n.to_string());
        Scalar::from(format!("{name}{num}").as_str())
    };
    for offset in [0x48, 0x5c, 0x64, 0x78, 0x80] {
        if jpos != 0 && offset >= jpos {
            break;
        }
        if !file(et).seek(offset + base, 0) || file(et).read(&mut buff, 8) == 0 {
            warning = true;
            break;
        }
        if buff.len() < 8 {
            return Err(PerlError::Unsupported("RAF header cut short".into()));
        }
        let (start, len) = (be32(&buff, 0), be32(&buff, 4));
        if start == 0 {
            continue;
        }
        let start = start + base;
        if offset == 0x64 || offset == 0x80 {
            // parse FujiIFD directory
            let mut info = DirInfo {
                raf: true,
                base: Some(start),
                ..DirInfo::default()
            };
            et.set_member(b"SET_GROUP1", group("FujiIFD", ifd_num));
            // this is TIFF-format data only for some models, so no warning if it fails
            if process_tiff(et, &mut info, Some(&table("IFD")?))? == 0
                && et.image_data_hash.is_some()
                && file(et).seek(start, 0)
            {
                // do hash of image data if necessary
                if !image_data_hash(et, len as u64) {
                    warn(et, b"Error reading raw data", 0)?;
                }
            }
            et.delete_member(b"SET_GROUP1");
            ifd_num = Some(ifd_num.unwrap_or(1) + 1);
        } else if offset == 0x48 {
            return Err(PerlError::Unsupported(
                "RAF file with an M-RAW header".into(),
            ));
        } else {
            // parse RAF directory
            let mut info = DirInfo {
                raf: true,
                dir_start: Some(start),
                ..DirInfo::default()
            };
            et.set_member(b"SET_GROUP1", group("RAF", raf_num));
            if process_directory(et, &mut info, &table("RAF")?, None)? != 0 {
                raf_num = Some(raf_num.unwrap_or(1) + 1);
            } else {
                warning = true;
            }
            et.delete_member(b"SET_GROUP1");
        }
    }
    if warning {
        warn(et, b"Possibly corrupt RAF information", 0)?;
    }
    Ok(1)
}
