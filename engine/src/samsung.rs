//! Ports of subs from `lib/Image/ExifTool/Samsung.pm`, in source order.

use crate::exif::process_exif;
use crate::exiftool::{
    add_tag_to_table, get_int, get_tag_table, handle_tag, options_get, set_byte_order,
    substr_bytes, the_raf, warn, HandleParms,
};
use crate::expr::port::{arg, numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{aitems, hget, new_data_pt, package_var, DirInfo, ExifTool};
use crate::regex;

fn s(text: &str) -> Scalar {
    Scalar::from(text)
}

/// `Crypt($et, $val, $tagInfo, @salt)`: decrypt a string of integers with
/// `$$et{EncryptionKey}`. A salt that starts with "-" subtracts the key. With
/// more than one salt the value holds several arrays, and its first integer
/// is their length.
fn crypt(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, tag_info) = (arg(args, 0), arg(args, 1));
    let mut salts = args.get(2..).unwrap_or_default().iter();
    let key = env.reader.member(b"EncryptionKey").unwrap_or_default();
    if !key.is_true() {
        return Ok(Scalar::Undef);
    }
    let key = aitems(&key);
    let mut format = hget(&tag_info, b"Writable");
    if !format.is_true() {
        format = hget(&tag_info, b"Format");
    }
    if !format.is_true() {
        return Ok(Scalar::Undef);
    }
    let format_min_max = package_var("my %Image::ExifTool::Samsung::formatMinMax")?;
    let min_max = hget(&format_min_max, &format.to_bytes());
    if !min_max.is_true() {
        return Ok(Scalar::Undef);
    }
    let min_max = aitems(&min_max);
    let (min, max) = (&min_max[0], &min_max[1]);
    let range = max.sub(min).add(&Scalar::Int(1));
    string_use(env, &val, "$val", "split")?;
    let mut a = perl::split_awk(&val, 0);
    // skip length entry if this is an array
    let first = usize::from(salts.len() > 1);
    let mut new_salt = Scalar::Int(first as i64);
    let (mut start, mut salt, mut subtract) = (0, 0, false);
    for i in first..a.len() {
        if new_salt.num_eq(&Scalar::Int(i as i64)) {
            start = i;
            let text = arg(salts.as_slice(), 0).to_bytes().into_owned();
            salts.next();
            subtract = text.starts_with(b"-");
            salt = Scalar::Str(text[usize::from(subtract)..].to_vec()).to_iv();
            if salts.len() > 0 {
                numeric_use(env, &a[0], "$a[0]", "addition (+)")?;
                new_salt = new_salt.add(&a[0]);
            }
        }
        let index = Scalar::Int(salt + (i - start) as i64);
        let index = index.modulo(&Scalar::Int(key.len() as i64))?.to_iv();
        let k = &key[index as usize];
        numeric_use(env, k, "", "multiplication (*)")?;
        numeric_use(env, &a[i], "", "addition (+)")?;
        // handle integer wrap-around
        if subtract {
            a[i] = a[i].sub(k);
            if a[i].num_lt(min) {
                a[i] = a[i].add(&range);
            }
        } else {
            a[i] = a[i].add(k);
            if a[i].num_gt(max) {
                a[i] = a[i].sub(&range);
            }
        }
    }
    let text: Vec<_> = a.iter().map(|v| v.to_bytes()).collect();
    Ok(Scalar::Str(text.join(&b' ')))
}

/// `ProcessSamsungIFD($et, $dirInfo, $tagTablePtr)`: an IFD whose entry count
/// is 4 bytes and whose offsets are from its end.
pub(crate) fn process_samsung_ifd(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let len = dir_info.data_len.unwrap_or(0);
    let pos = dir_info.dir_start.unwrap_or(0);
    if pos + 4 >= len {
        return Ok(0);
    }
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let at = pos as usize;
    // this is not an IFD for many models
    // (the string "Park Byeongchan" is often found here)
    let num_entries = match data_pt.borrow()[at..at + 4] {
        [n, 0, 0, 0] if n != 0 => n,
        _ => return Ok(0),
    };
    if et.member(b"HTML_DUMP").is_true() {
        return Err(PerlError::Unsupported("HtmlDump".into()));
    }
    // insert bogus 2-byte entry count
    data_pt.borrow_mut()[at + 2] = num_entries;
    // offset base is at end of IFD
    let shift = pos + 4 + i64::from(num_entries) * 12 + 4;
    dir_info.base = Some(dir_info.base.unwrap_or(0) + shift);
    dir_info.data_pos = Some(dir_info.data_pos.unwrap_or(0) - shift);
    dir_info.dir_start = Some(pos + 2); // start at bogus entry count
    dir_info.zero_offset_ok = true; // disable check for zero offset
    et.delete_member(b"NO_UNKNOWN"); // (set for BinaryData, but not for EXIF IFD's)
    let rtn = process_exif(et, dir_info, table)?;
    data_pt.borrow_mut()[at + 2] = 0; // remove bogus count
    Ok(rtn)
}

/// `ProcessSamsung($et, $dirInfo)`, reading: the trailer that ends
/// `$$dirInfo{Offset}` bytes before the end of the file. Sets DataPos and
/// DirLen. `data` is the `$raf` that isn't `$$self{RAF}`, if any.
pub(crate) fn process_samsung(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    let offset = dir_info.offset.unwrap_or(0);
    let raf = the_raf(et, data);
    let mut buff = Vec::new();
    if !(raf.seek(-6 - offset, 2)
        && raf.read(&mut buff, 6) == 6
        && (buff == b"QDIOBS" || buff == b"\0\0SEFT"))
    {
        return Ok(0);
    }
    let end_pos = raf.tell() as i64;
    if buff == b"QDIOBS" {
        raf.seek(-2, 1); // rewind to before 'BS'
    }
    let mut block_end = raf.tell() as i64;
    set_byte_order(et, b"II");

    // read blocks backward until we find the SEFH/SEFT block
    // (the only other block I have seen is QDIO/QDIO)
    'sam_block: loop {
        let raf = the_raf(et, data);
        if !(raf.seek(block_end - 8, 0) && raf.read(&mut buff, 8) == 8) {
            break;
        }
        let type_ = buff[4..].to_vec();
        if !regex::is_match_at(br"^\w+$", "", &type_)? {
            break;
        }
        let len = get_int(et, &buff, 0, 4)?;
        if !((4..0x10000).contains(&len) && len + 8 < block_end) {
            break;
        }
        let raf = the_raf(et, data);
        if !(raf.seek(-8 - len, 1) && raf.read(&mut buff, len) as i64 == len) {
            break;
        }
        block_end -= len + 8;
        if type_ != b"SEFT" {
            // look for directory block (ends with "SEFT")
            continue;
        }
        let dir_pos = raf.tell() as i64 - len;
        // validate SEFH header
        if !(buff.starts_with(b"SEFH") && len >= 12) {
            // tolerate extra junk written by Samsung Gallery
            let Some(at) = buff.windows(6).position(|w| w == b"\0\0SEFT") else {
                break;
            };
            warn(et, b"Trailer likely corrupted by Samsung Gallery", 0)?;
            block_end += at as i64 + 6;
            continue;
        }
        let count = get_int(et, &buff, 0x08, 4)?;
        if 12 + 12 * count > len {
            break;
        }
        let table = get_tag_table(b"Image::ExifTool::Samsung::Trailer")?.expect("Trailer");

        // scan ahead quickly to look for the block where the data comes first
        // (have only seen this to be the first in the directory, but just in case)
        let mut first_block = 0;
        for index in 0..count {
            // negative offset
            first_block = first_block.max(get_int(et, &buff, 12 + 12 * index + 4, 4)?);
        }
        // save trailer position and length
        let data_pos = dir_pos - first_block;
        dir_info.data_pos = Some(data_pos);
        dir_info.dir_len = Some(end_pos - data_pos);
        if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
            return Err(PerlError::Unsupported("DumpTrailer".into()));
        }
        // read through the SEFH/SEFT directory entries
        for index in 0..count {
            let entry = 12 + 12 * index;
            // first 2 bytes always 0 (may be part of block type)
            let type_ = get_int(et, &buff, entry + 2, 2)?; // block type
            let noff = get_int(et, &buff, entry + 4, 4)?; // negative offset
            let size = get_int(et, &buff, entry + 8, 4)?; // block size
            if noff > dir_pos || size > noff || size < 8 {
                break 'sam_block;
            }
            let raf = the_raf(et, data);
            let mut buf2 = Vec::new();
            if !(raf.seek(dir_pos - noff, 0) && raf.read(&mut buf2, size) as i64 == size) {
                break;
            }
            // (could validate the first 4 bytes of the block because they
            // are the same as the first 4 bytes of the directory entry)
            let len = get_int(et, &buf2, 4, 4)?;
            if len + 8 > size {
                break;
            }
            let tag = format!("0x{type_:04x}");
            // add unknown tags if necessary
            if !hget(&table, tag.as_bytes()).is_true() {
                if options_get(et, "Unknown").is_true() {
                    return Err(PerlError::Unsupported(
                        "unknown Samsung trailer tags".into(),
                    ));
                }
                continue;
            }
            let name_tag = format!("{tag}-name");
            if !hget(&table, name_tag.as_bytes()).is_true() {
                let info: PerlHash = [
                    ("Name", s(&format!("SamsungTrailer_{tag}Name"))),
                    ("Description", s(&format!("Samsung Trailer {tag} Name"))),
                    ("Unknown", Scalar::Int(1)),
                ]
                .into_iter()
                .map(|(k, v)| (k.as_bytes().to_vec(), v))
                .collect();
                add_tag_to_table(&table, name_tag.as_bytes(), Scalar::new_hash(info), false)?;
            }
            // set SamsungTagName ExifTool member for use in tag Condition
            let name = substr_bytes(&buf2, 8, len);
            et.set_member(b"SamsungTagName", Scalar::Str(name));
            // extract tag name and value
            let buf2 = new_data_pt(buf2);
            for (id, start, size) in [(&name_tag, 8, len), (&tag, 8 + len, size - (8 + len))] {
                let parms = HandleParms {
                    data_pt: Some(buf2.clone()),
                    data_pos: Some(dir_pos - noff),
                    start: Some(start),
                    size: Some(size),
                    ..HandleParms::default()
                };
                handle_tag(et, &table, id.as_bytes(), None, parms)?;
            }
            et.delete_member(b"SamsungTagName");
        }
        return Ok(1);
    }
    warn(et, b"Error processing Samsung trailer", 1)?;
    Ok(0)
}

/// The Samsung.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::Samsung::Crypt",
    port: crypt,
    takes_reader: true,
    one_value: true,
}];
