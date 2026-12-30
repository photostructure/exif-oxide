//! Ports of subs from `lib/Image/ExifTool/Sony.pm`, in source order.
//!
//! `SortLensTypes` and the block after it run while the module loads, so
//! their result, `%sonyLensTypes`, is in the extracted tables.

use std::collections::BTreeMap;

use crate::exif::process_exif;
use crate::exiftool::{
    add_tag_to_table, get_int, get_tag_table, handle_tag, options_get, process_binary_data,
    process_directory, require_module, substr_bytes, toggle_byte_order, warn, HandleParms,
};
use crate::expr::port::{arg, group, numeric_use, reader_call, string_use, substitute};
use crate::expr::EvalEnv;
use crate::minoltaraw::process_mrw;
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{aitems, as_offset, hget, hkeys, new_data_pt, package_var, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `ProcessSonyPIC($et, $dirInfo, $tagTablePtr)`: "SONY PIC\0" maker notes
/// (DSC-H200/J10/W370/W510, MHS-TS20), blocks of text after an optional IFD.
pub fn process_sony_pic(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let start = dir_info.dir_start.unwrap_or(0);
    let len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64 - start,
    };
    let data = substr_bytes(&data_pt.borrow(), start, len);

    // H200 panorama images have an IFD at offset 12 (non-panoramas have 0's here)
    // - assume other images could too, but do a bit of validation to check
    // - MHS-TS20 images have some other data here
    if len >= 26 {
        let mut count = get_int(et, &data_pt.borrow(), start + 12, 2)?;
        if count > 256 {
            toggle_byte_order(et);
            count = get_int(et, &data_pt.borrow(), start + 12, 2)?;
        }
        if count != 0 && count < 256 {
            let format = get_int(et, &data_pt.borrow(), start + 16, 2)?;
            if (1..=10).contains(&format) {
                dir_info.dir_start = Some(start + 12);
                dir_info.dir_len = Some(len - 12);
                let sony_table =
                    get_tag_table(b"Image::ExifTool::Sony::Main")?.expect("Sony::Main");
                process_exif(et, dir_info, &sony_table)?;
            }
        }
    }
    // Do a brute force search for text data:
    // For the DSC-J10/W370/W510 the first text block is at offset 0x1ec and
    // starts with "BarCode:".  For the H200 it is at 0x1f0 and starts with "BC:".
    // For the TS20 it is at 0x5b and starts with "V400 AELOG\nbarcode:".
    // The second text block starts with "AFLOG" (Auto-Focus log) and is at
    // 0x600 for all models, except for the TS20 it is at 0x45b.
    let mut i = 0;
    for m in regex::find_all(br"(\w[\x09\x0a\x0d\x20-\x7e]+)", "s", &data)? {
        let val = group(&data, &m, 1);
        let text = val.to_bytes().into_owned();
        if text.len() <= 32 {
            continue;
        }
        i += 1;
        let tag = format!("TextInfo{i}");
        if !hget(table, tag.as_bytes()).is_true() {
            let info = PerlHash::from([
                (b"Name".to_vec(), Scalar::from(tag.as_str())),
                (b"Binary".to_vec(), Scalar::Int(1)),
            ]);
            add_tag_to_table(table, tag.as_bytes(), Scalar::new_hash(info), false)?;
        }
        handle_tag(et, table, tag.as_bytes(), Some(val), HandleParms::default())?;
        // extract interesting tags separately
        let mut tags = hkeys(table);
        tags.retain(|t| t.ends_with(b":"));
        tags.sort_by_key(|t| t.to_ascii_lowercase());
        let mut last: Option<Vec<u8>> = None;
        for tag in tags {
            let pattern = [br"\b", &tag[..], br"\s*([^\s;,:]+)"].concat();
            let Some(m) = regex::find_at(&pattern, "", &text, 0)? else {
                continue;
            };
            // Perl's sort leaves keys that differ only in case in hash order
            if last.is_some_and(|l| l.eq_ignore_ascii_case(&tag)) {
                return unsupported("Sony PIC text with two tags that differ only in case");
            }
            handle_tag(
                et,
                table,
                &tag,
                Some(group(&text, &m, 1)),
                HandleParms::default(),
            )?;
            last = Some(tag);
        }
    }
    Ok(1)
}

/// Sony.pm `ConvLensSpec`: the 8-byte LensSpec as flags, short and long
/// focal length, maximum aperture at each, and flags.
pub(crate) fn conv_lens_spec(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    if !perl::length(&val).num_eq(&Scalar::Int(8)) {
        return Ok(Scalar::new_scalar_ref(val));
    }
    let mut a = perl::unpack(b"H2H4H4H2H2H2", &val.to_bytes())?;
    // remove leading zeros from focal lengths
    for i in [1, 2] {
        numeric_use(env, &a[i], "", "addition (+)")?;
        a[i] = a[i].add(&Scalar::Int(0));
    }
    // convert hex digits (ie. "b0" = f11), then divide f-numbers by 10
    for i in [3, 4] {
        let (text, n) = substitute(b"([a-f])", "", false, &a[i].to_bytes(), &mut |s, m| {
            Ok(perl::hex(&group(s, m, 1)).to_bytes().into_owned())
        })?;
        if n > 0 {
            a[i] = Scalar::Str(text);
        }
        numeric_use(env, &a[i], "", "division (/)")?;
        a[i] = a[i].div(&Scalar::Int(10))?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Sony.pm `PrintLensSpec`: a LensSpec as text, such as "DT 18-55mm
/// F3.5-5.6 SAM".
pub(crate) fn print_lens_spec(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$val", "split")?;
    // 0=flags1, 1=short focal, 2=long focal, 3=max aperture at short focal,
    // 4=max aperture at long focal, 5=flags2
    let a = perl::split_awk(&val, 0);
    let zero = Scalar::Int(0);
    let mut rtn_val: Option<Vec<u8>> = None;
    let mut flags = Vec::new();
    if a.len() == 2 {
        // LensSpecFeatures patch
        flags = [a[0].to_bytes(), a[1].to_bytes()].concat();
        rtn_val = Some(Vec::new());
    } else if a.len() >= 6 {
        flags = [a[0].to_bytes(), a[5].to_bytes()].concat();
        let (sf, lf, sa, la) = (&a[1], &a[2], &a[3], &a[4]);
        for v in [sf, sa, lf, la] {
            numeric_use(env, v, "", "numeric ne (!=)")?;
        }
        let ge = |a: &Scalar, b: &Scalar| a.num_cmp(b).is_some_and(|o| o.is_ge());
        // crude validation of focal length and aperture values
        if !sf.num_eq(&zero)
            && !sa.num_eq(&zero)
            && (lf.num_eq(&zero) || ge(lf, sf))
            && (la.num_eq(&zero) || ge(la, sa))
        {
            // use focal and aperture range if this is a zoom lens
            let range = |short: &Scalar, long: &Scalar| {
                if !long.num_eq(short) && !long.num_eq(&zero) {
                    [&short.to_bytes()[..], b"-", &long.to_bytes()].concat()
                } else {
                    short.to_bytes().into_owned()
                }
            };
            // heart of LensSpec is a LensInfo string
            rtn_val = Some([&range(sf, lf)[..], b"mm F", &range(sa, la)].concat());
        }
    }
    let Some(mut rtn_val) = rtn_val else {
        string_use(env, &val, "$val", "concatenation (.) or string")?;
        return Ok(Scalar::Str(
            [b"Unknown (", &val.to_bytes()[..], b")"].concat(),
        ));
    };
    if flags.is_empty() || flags.len() > 8 || !flags.iter().all(u8::is_ascii_hexdigit) {
        // (Perl warns about an illegal digit)
        return unsupported("hex of LensSpec flags that aren't hex digits");
    }
    let flags = perl::hex(&Scalar::Str(flags));
    // loop through available lens features
    for feature in aitems(&package_var("my @Image::ExifTool::Sony::lensFeatures")?) {
        let feature = aitems(&feature);
        let bits = feature[0].bit_and(&flags);
        // (no feature has a name for 0)
        if !bits.is_true() {
            continue;
        }
        // add feature name as a prefix or suffix to the LensSpec
        let name = hget(&feature[1], &bits.to_bytes());
        let name = if name.is_true() {
            name.to_bytes().into_owned()
        } else {
            perl::sprintf(b"Unknown(%.4x)", &[bits])?
        };
        rtn_val = if rtn_val.is_empty() {
            name
        } else if arg(&feature, 2).is_true() {
            [&name[..], b" ", &rtn_val].concat()
        } else {
            [&rtn_val[..], b" ", &name].concat()
        };
    }
    Ok(Scalar::Str(rtn_val))
}

/// `ProcessMoreInfo($et, $dirInfo, $tagTablePtr)` for reading: MoreInfo (tag
/// 0x0020, count 20480), an index of tag IDs and offsets, then the blocks.
pub fn process_more_info(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64,
    };
    if dir_len < 4 {
        return Ok(0);
    }
    let data = data_pt.borrow().clone();
    let num = get_int(et, &data, start, 2)?; // number of entries
    let mut len = get_int(et, &data, start + 2, 2)?; // total data length

    if dir_len < 4 + num * 4 {
        warn(et, b"Truncated MoreInfo data", 1)?;
        return Ok(0);
    }
    if num > 50 {
        warn(et, b"Possibly corrupted MoreInfo data", 1)?;
        return Ok(0);
    }
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option");
    }
    if len > dir_len {
        warn(et, b"MoreInfo data length too large", 1)?;
        len = dir_len;
    }
    // loop through the MoreInfo index section to get the block offsets and tag ID's
    // (in case they are out of order, even though this may never happen)
    let mut blocks = Vec::new(); // @tagID and @offset
    for i in 0..num {
        let entry = start + 4 + i * 4;
        let tag = get_int(et, &data, entry, 2)?;
        let offset = get_int(et, &data, entry + 2, 2)?;
        blocks.push((tag, offset));
        if offset > len && offset <= dir_len {
            warn(et, b"MoreInfo data length too small", 1)?;
            len = dir_len;
        }
    }
    // generate a lookup table of block sizes
    let mut sorted: Vec<i64> = blocks.iter().map(|&(_, offset)| offset).collect();
    sorted.sort_unstable();
    sorted.push(0xffff); // (simplifies logic in loop below)
    let mut block_size = BTreeMap::new();
    for pair in sorted.windows(2) {
        let offset = pair[0];
        // note that block size will be negative for blocks with starting
        // offsets greater than $dirLen, but we will ignore these below
        let size = (pair[1] - offset).min(len - offset);
        // (if blockSize is already defined for this offset, then there
        //  are 2 blocks with the same starting offset and the existing
        //  size must be zero.  Since we can't know which block is
        //  actually non-zero size, the reasonable thing to do is
        //  assume that both have a size of zero)
        block_size.entry(offset).or_insert(size);
    }
    // now process each block
    let unknown = options_get(et, "Unknown");
    for (i, &(tag, offset)) in blocks.iter().enumerate() {
        if offset > dir_len {
            continue; // ignore bad offsets
        }
        let tag = tag.to_string();
        // generate binary tables for unknown tags if -U option used
        if !hget(table, tag.as_bytes()).is_defined() && unknown.num_gt(&Scalar::Int(1)) {
            return unsupported("binary tables for unknown MoreInfo tags (-U option)");
        }
        handle_tag(
            et,
            table,
            tag.as_bytes(),
            None,
            HandleParms {
                index: Some(i as i64),
                data_pt: Some(data_pt.clone()),
                data_pos: dir_info.data_pos,
                start: Some(start + offset),
                size: Some(block_size[&offset]),
                ..HandleParms::default()
            },
        )?;
    }
    Ok(1)
}

/// `SetARW($et, $valPt)`: set the ARW file type, and decide whether IFD0
/// tag 0x14a is a SubIFD.
pub(crate) fn set_arw(env: &mut EvalEnv, val_pt: &Scalar) -> Result<Scalar, PerlError> {
    // assume ARW for now -- SR2's get identified when FileFormat is parsed
    env.reader.set_member(b"TIFF_TYPE", Scalar::from("ARW"));
    reader_call(
        env,
        "Image::ExifTool::OverrideFileType",
        &[Scalar::from("ARW")],
    )?;
    // this should always be a SubIFD for models other than the A100
    let model = env.reader.member(b"Model").unwrap_or_default();
    string_use(env, &model, "", "string eq")?;
    let Scalar::ScalarRef(val) = val_pt else {
        unreachable!("$valPt is a scalar reference");
    };
    let val = val.borrow().to_bytes().into_owned();
    let Ok(start) = <[u8; 4]>::try_from(val) else {
        return Ok(Scalar::yes());
    };
    if model.to_bytes().as_ref() != b"DSLR-A100" {
        return Ok(Scalar::yes());
    }
    // for the A100, IFD0 tag 0x14a is either a pointer to the raw data if this is
    // an original image, or a SubIFD offset if the image was edited by Sony IDC,
    // so assume it points to the raw data if it isn't a valid IFD (this assumption
    // will be checked later when we try to parse the SR2Private directory)
    let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
    let start = if order.to_bytes().as_ref() == b"MM" {
        u32::from_be_bytes(start)
    } else {
        u32::from_le_bytes(start)
    };
    let mut subdir = PerlHash::new();
    subdir.insert(b"DirStart".to_vec(), Scalar::Int(i64::from(start)));
    subdir.insert(b"AllowOutOfOrderTags".to_vec(), Scalar::Int(1)); // doh!
    reader_call(
        env,
        "Image::ExifTool::Exif::ValidateIFD",
        &[Scalar::new_hash(subdir)],
    )
}

/// `Decrypt(\$data, 0, $len, $key)`: Sony's reversible encryption, in place.
pub fn decrypt(data: &mut [u8], len: usize, mut key: u32) {
    let mut pad = [0u32; 0x80];
    for p in &mut pad[..4] {
        let lo = (key & 0xffff) * 0x0edd + 1;
        let hi = (key >> 16) * 0x0edd + (key & 0xffff) * 0x02e9 + (lo >> 16);
        key = ((hi & 0xffff) << 16) + (lo & 0xffff);
        *p = key;
    }
    pad[3] = (pad[3] << 1) | ((pad[0] ^ pad[2]) >> 31);
    for i in 4..0x7f {
        pad[i] = ((pad[i - 4] ^ pad[i - 2]) << 1) | ((pad[i - 3] ^ pad[i - 1]) >> 31);
    }
    for (word, i) in data[..len / 4 * 4].chunks_exact_mut(4).zip(0x7f..) {
        pad[i & 0x7f] = pad[(i + 1) & 0x7f] ^ pad[(i + 65) & 0x7f];
        for (b, p) in word.iter_mut().zip(pad[i & 0x7f].to_be_bytes()) {
            *b ^= p;
        }
    }
}

/// `Decipher(\$data)`: undo Sony's substitution cipher. Perl writes the
/// translation out; its comment gives the formula used here.
pub fn decipher(data: &mut [u8]) {
    let mut table: [u8; 256] = std::array::from_fn(|c| c as u8);
    // (0-1 and 248-255 are not translated)
    for b in 2..=247u32 {
        table[(b * b * b % 249) as usize] = b as u8;
    }
    for c in data {
        *c = table[usize::from(*c)];
    }
}

/// `ProcessEnciphered($et, $dirInfo, $tagTablePtr)`: a 0x94xx, 0x2010,
/// 0x900b or 0x9050 block, a binary table under a substitution cipher.
pub fn process_enciphered(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64 - dir_start,
    };
    let mut data = substr_bytes(&data_pt.borrow(), dir_start, dir_len);
    decipher(&mut data);
    if et.member(b"DoubleCipher").is_true() {
        decipher(&mut data);
        warn(
            et,
            b"Some Sony metadata is double-enciphered. Write any tag to fix",
            1,
        )?;
    }
    // (ProcessBinaryData refuses the Verbose option, which dumps the data here)
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(data)),
        data_pos: Some(dir_info.data_pos.unwrap_or(0) + dir_start),
        dir_start: Some(0),
        ..dir_info.clone()
    };
    process_binary_data(et, &mut dir_info, table)
}

/// `$$et{A100DataOffset}` as a file offset. Perl warns on stderr when it uses
/// one of several numbers, or text, as a number.
pub(crate) fn a100_data_offset(offset: &Scalar) -> Result<i64, PerlError> {
    if !perl::looks_like_number(&offset.to_bytes()) {
        return unsupported("an A100DataOffset that isn't a number");
    }
    as_offset(offset)
}

/// `ProcessSR2($et, $dirInfo, $tagTablePtr)` for reading: the private IFD
/// of an SR2 or ARW file, then the encrypted SubIFDs it points to.
pub fn process_sr2(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let raf = dir_info.raf;
    let mut data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data_pos = dir_info.data_pos.unwrap_or(0);
    let data_len = match dir_info.data_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64,
    };
    let base = dir_info.base.unwrap_or(0);

    // clear SR2 member variables to be safe
    et.delete_member(b"SR2SubIFDOffset");
    et.delete_member(b"SR2SubIFDLength");
    et.delete_member(b"SR2SubIFDKey");

    // make sure we have the first 4 bytes available to test directory type
    if data_len < 4 && raf {
        let pos = data_pos + dir_info.dir_start.unwrap_or(0) + base;
        let file = et.raf.as_mut().expect("open file");
        let mut buff = Vec::new();
        if file.seek(pos, 0) && file.read(&mut buff, 4) == 4 {
            data_pt = new_data_pt(buff);
            dir_info.data_pt = Some(new_data_pt(Vec::new())); // must load data from file
            file.seek(pos, 0);
        }
    }
    // this may either be a normal IFD, or a MRW data block
    // (only original ARW images from the A100 use the MRW block)
    let data_offset = et.member(b"A100DataOffset");
    if data_pt.borrow().starts_with(b"\0MRM") || data_pt.borrow().starts_with(b"\0MRI") {
        if data_len >= 4 {
            // (Perl reads on from wherever the file was left)
            return unsupported("MRW block in the data of a Sony directory");
        }
        let mut buff = Vec::new();
        let err = if !data_offset.is_true() {
            Some(&b"A100DataOffset tag is missing from A100 ARW image"[..])
        } else {
            let data_offset = a100_data_offset(&data_offset)?;
            let file = et.raf.as_mut().expect("open file");
            let srf_len = data_offset - file.tell() as i64;
            let read = srf_len > 0 && file.read(&mut buff, srf_len) as i64 == srf_len;
            (!read).then_some(&b"Error reading MRW directory"[..])
        };
        if let Some(err) = err {
            warn(et, err, 0)?;
            return Ok(0);
        }
        let mut info = DirInfo {
            data_pt: Some(new_data_pt(buff)),
            ..DirInfo::default()
        };
        require_module("Image::ExifTool::MinoltaRaw")?;
        return process_mrw(et, &mut info);
    } else if data_offset.is_true() {
        warn(et, b"Unexpected A100DataOffset tag", 0)?;
        return Ok(0);
    }
    let mut result = process_exif(et, dir_info, table)?;
    let offsets = et.member(b"SR2SubIFDOffset");
    if result == 0 || !offsets.is_true() {
        return Ok(result);
    }
    let mut offsets = perl::split_awk(&offsets, 0).into_iter();
    let first = offsets.next().unwrap_or_default();
    let length = et.member(b"SR2SubIFDLength");
    let key = et.member(b"SR2SubIFDKey");
    if !(first.is_true() && length.is_true() && key.is_defined()) {
        return Ok(result);
    }
    // (a tag can hold any number, but the read and Decrypt below take 32 bits)
    let int32u = |v: &Scalar| match u32::try_from(as_offset(v)?) {
        Ok(v) => Ok(v),
        Err(_) => unsupported("an SR2SubIFD offset, length or key outside 32 bits"),
    };
    let first = i64::from(int32u(&first)?);
    let length = i64::from(int32u(&length)?);
    let key = int32u(&key)?;
    // read encrypted SR2SubIFD from file
    let mut buff = Vec::new();
    let read = raf && {
        let file = et.raf.as_mut().expect("open file");
        file.seek(first + base, 0) && file.read(&mut buff, length) as i64 == length
    };
    if !read {
        // or read from data (when processing Adobe DNGPrivateData)
        let start = first - data_pos;
        if !(start >= 0 && start + length < data_len) {
            warn(et, b"Error reading SR2 data", 0)?;
            return Ok(result);
        }
        buff = substr_bytes(&data_pt.borrow(), start, length);
    }
    decrypt(&mut buff, length as usize, key);
    let data_len = buff.len() as i64;
    let data_pt = new_data_pt(buff);
    let sub_table = get_tag_table(b"Image::ExifTool::Sony::SR2SubIFD")?.expect("Sony::SR2SubIFD");
    let mut offset = first;
    let mut num = 1;
    loop {
        let name = match num {
            1 => "SR2SubIFD".to_string(),
            _ => format!("SR2SubIFD{num}"),
        };
        let mut sub = DirInfo {
            base: Some(base),
            data_pt: Some(data_pt.clone()),
            data_len: Some(data_len),
            dir_start: Some(offset - first),
            dir_name: Some(name.into_bytes()),
            data_pos: Some(first),
            ..DirInfo::default()
        };
        result = process_directory(et, &mut sub, &sub_table, None)?;
        let Some(next) = offsets.next() else {
            return Ok(result);
        };
        offset = i64::from(int32u(&next)?);
        num += 1;
    }
}
