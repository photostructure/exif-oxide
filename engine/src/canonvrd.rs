//! Ports of subs from `lib/Image/ExifTool/CanonVRD.pm`, in source order.

use crate::exiftool::{
    found_tag, get_int, get_tag_table, handle_tag, options_get, process_directory, read_value,
    set_byte_order, set_file_type, substr_bytes, the_raf, warn, HandleParms,
};
use crate::expr::port::{arg, numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{split_awk, Num, PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hget, new_data_pt, package_var, DirInfo, ExifTool};
use crate::regex;

/// What the header and the footer of a VRD record start with.
pub(crate) const SIGNATURE: &[u8] = b"CANON OPTIONAL DATA\0";

fn unsupported<T>(why: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// `VerboseDir`, `VerboseDump` and `DumpTrailer` print with these options.
fn no_dump(et: &ExifTool) -> Result<(), PerlError> {
    if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
        return unsupported("Verbose or HtmlDump option on CanonVRD data");
    }
    Ok(())
}

/// `ToneCurvePrint($val)`: the points of a curve as "(x,y) (x,y)".
fn tone_curve_print(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$val", "split")?;
    let vals = split_awk(&val, 0);
    if vals.len() != 21 {
        return Ok(val);
    }
    let n = &vals[0];
    numeric_use(env, n, "$n", "numeric ge (>=)")?;
    let n = n.to_nv();
    if !(2.0..=10.0).contains(&n) {
        return Ok(val);
    }
    if n.fract() != 0.0 {
        // (while ($n--) then never gets to 0)
        return unsupported("tone curve with a fraction of a point (Perl warns)");
    }
    let points: Vec<Vec<u8>> = vals[1..]
        .chunks(2)
        .take(n as usize)
        .map(|p| [b"(", &p[0].to_bytes()[..], b",", &p[1].to_bytes(), b")"].concat())
        .collect();
    Ok(Scalar::Str(points.join(&b' ')))
}

/// The CanonVRD.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::CanonVRD::ToneCurvePrint",
    port: tone_curve_print,
    takes_reader: false,
    one_value: true,
}];

/// `ProcessEditData($et, $dirInfo, $tagTablePtr)`, reading: the sections that
/// the table lists, one after the other, in the first record of the edit data.
/// Returns 1, or 0 for a record that is too long.
pub(crate) fn process_edit_data(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    no_dump(et)?;
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let mut pos = dir_info.dir_start.expect("DirStart");
    let dir_end = pos + dir_info.dir_len.expect("DirLen");

    // loop through all records in the edit data
    let mut rec_num = 0;
    loop {
        let rec_len;
        if pos + 4 > dir_end {
            if pos == dir_end {
                break; // all done if we arrived at end
            }
            rec_len = 0; // just reset record size (will exit loop on test below)
        } else {
            rec_len = get_int(et, &data_pt.borrow(), pos, 4)?;
            // (DR4 has a null terminator)
            if rec_len == 0 && pos + 4 == dir_end {
                break;
            }
        }
        pos += 4; // move to start of record
        if pos + rec_len > dir_end {
            warn(et, b"Possibly corrupt CanonVRD Edit record", 0)?;
            return Ok(0);
        }
        // our edit information is the 0th record, so don't process the others
        if rec_num == 0 {
            process_edit_record(et, dir_info, table, pos, rec_len)?;
        }
        rec_num += 1;
        pos += rec_len;
    }
    Ok(1)
}

/// ProcessEditData's loop through the sections of the edit record of
/// `rec_len` bytes at `pos`.
fn process_edit_record(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
    pos: i64,
    rec_len: i64,
) -> Result<(), PerlError> {
    let data_pt = dir_info.data_pt.as_ref().expect("DataPt");
    let mut sub_start = 0;
    for index in 0.. {
        let tag_info = hget(table, index.to_string().as_bytes());
        if !tag_info.is_true() {
            break;
        }
        let max_len = rec_len - sub_start;
        let size = hget(&tag_info, b"Size");
        let mut sub_len;
        if size.is_true() {
            sub_len = size.to_iv();
        } else if size.is_defined() {
            // get size from int32u at $subStart
            if sub_start + 4 > rec_len {
                break;
            }
            sub_len = get_int(et, &data_pt.borrow(), sub_start + pos, 4)?;
            sub_start += 4; // skip the length word
        } else {
            sub_len = max_len;
        }
        // (max_len counts the length word too, so a section that is too long
        //  ends up to 4 bytes after the record, and the next one's length is
        //  then negative)
        sub_len = sub_len.min(max_len);
        if sub_len != 0 {
            let sub_table = hget(&hget(&tag_info, b"SubDirectory"), b"TagTable");
            let sub_table = get_tag_table(&sub_table.to_bytes())?.expect("an edit table");
            // extract tags from this section of the VRD edit information
            let mut subdir_info = DirInfo {
                data_pt: Some(data_pt.clone()),
                data_pos: dir_info.data_pos,
                dir_start: Some(sub_start + pos),
                dir_len: Some(sub_len),
                dir_name: Some(hget(&tag_info, b"Name").to_bytes().into_owned()),
                ..DirInfo::default()
            };
            process_directory(et, &mut subdir_info, &sub_table, None)?;
        }
        // next section starts at the end of this one
        sub_start += sub_len;
    }
    Ok(())
}

/// `ProcessIHL($et, $dirInfo, $tagTablePtr)`: the records of the "IHL Created
/// Optional Item Data".
pub(crate) fn process_ihl(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    no_dump(et)?;
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let mut pos = dir_info.dir_start.expect("DirStart");
    let dir_end = pos + dir_info.dir_len.expect("DirLen");

    set_byte_order(et, b"II"); // (make up your mind, Canon!)
    while pos + 48 <= dir_end {
        let hdr = substr_bytes(&data_pt.borrow(), pos, 48);
        if !hdr.starts_with(b"IHL Created Optional Item Data\0\0") {
            warn(et, b"Possibly corrupted VRD IHL data", 0)?;
            break;
        }
        let tag = get_int(et, &hdr, 36, 4)?;
        let size = get_int(et, &hdr, 40, 4)?; // size of data in IHL record
        let next = get_int(et, &hdr, 44, 4)?; // size of complete IHL record
        if size > next || pos + 48 + next > dir_end {
            let text = format!("Bad size for VRD IHL tag 0x{tag:04x}");
            warn(et, text.as_bytes(), 0)?;
            break;
        }
        pos += 48;
        let val = Scalar::Str(substr_bytes(&data_pt.borrow(), pos, size));
        let parms = HandleParms {
            data_pt: Some(data_pt.clone()),
            data_pos: dir_info.data_pos,
            start: Some(pos),
            size: Some(size),
            ..HandleParms::default()
        };
        handle_tag(et, table, tag.to_string().as_bytes(), Some(val), parms)?;
        pos += next;
    }
    Ok(1)
}

/// `$val` after Perl compares it with a number or takes its `abs`: a whole
/// number below 2**53 then also has an integer value, which Perl prints
/// instead (1000000000000000, not 1e+15). Zero stays as it is, because
/// `sprintf` still shows the sign of -0.0.
pub(crate) fn compared(val: Scalar) -> Scalar {
    match val.num() {
        Num::IV(n) if n != 0 && matches!(val, Scalar::Float(_)) => Scalar::Int(n),
        _ => val,
    }
}

/// `ProcessDR4($et, $dirInfo, $tagTablePtr)`, reading: the edit data of DPP
/// version 4 in `DataPt`, or else the open file. Returns 1, or 0 for a file
/// that isn't a DR4 file and for a directory that isn't valid.
pub(crate) fn process_dr4(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    given_table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    let data_pos = dir_info.data_pos.unwrap_or(0);
    let (data_pt, pos, dir_len, table);
    if let Some(given) = &dir_info.data_pt {
        no_dump(et)?;
        table = given_table.expect("a directory's table").clone();
        data_pt = given.clone();
        pos = dir_info.dir_start.unwrap_or(0);
        dir_len = match dir_info.dir_len {
            Some(len) if len != 0 => len,
            _ => data_pt.borrow().len() as i64 - pos,
        };
    } else {
        // load DR4 file into memory
        let raf = et.raf.as_mut().expect("open file");
        let mut buff = Vec::new();
        if raf.read(&mut buff, 8) != 8
            || !regex::is_match_at(br"^IIII[\x04|\x05]\0\x04\0", "", &buff)?
        {
            return Ok(0);
        }
        no_dump(et)?;
        set_file_type(et, None, None, None)?;
        let raf = et.raf.as_mut().expect("open file");
        if !raf.seek(0, 2) {
            return Ok(1);
        }
        dir_len = raf.tell() as i64;
        if !raf.seek(0, 0) {
            return Ok(1);
        }
        if raf.read(&mut buff, dir_len) as i64 != dir_len {
            warn(et, b"Error reading DR4 file", 0)?;
            return Ok(1);
        }
        table = get_tag_table(b"Image::ExifTool::CanonVRD::DR4")?.expect("CanonVRD::DR4");
        data_pt = new_data_pt(buff);
        pos = 0;
    }
    let dir_end = pos + dir_len;

    // extract CanonDR4 block if requested
    // (nothing ported sets TAGS_FROM_FILE)
    if hget(&et.member(b"REQ_TAG_LOOKUP"), b"canondr4").is_true() {
        let block = substr_bytes(&data_pt.borrow(), pos, dir_len);
        found_tag(et, &Scalar::from("CanonDR4"), Scalar::Str(block), &[])?;
    }

    // version 4 header is 32 bytes (int32u[8])
    let mut num_entries = 0;
    let mut err = dir_len < 32;
    if !err {
        let order = substr_bytes(&data_pt.borrow(), pos, 2);
        err = !set_byte_order(et, &order);
        // process the DR4 header
        let mut hdr_info = DirInfo {
            data_pt: Some(data_pt.clone()),
            dir_start: Some(pos),
            dir_len: Some(32),
            dir_name: Some(b"DR4Header".to_vec()),
            ..DirInfo::default()
        };
        let hdr_table = get_tag_table(b"Image::ExifTool::CanonVRD::DR4Header")?;
        let hdr_table = hdr_table.expect("CanonVRD::DR4Header");
        process_directory(et, &mut hdr_info, &hdr_table, None)?;
        // number of entries in the DR4 directory
        num_entries = get_int(et, &data_pt.borrow(), pos + 28, 4)?;
        err |= dir_len < 36 + 28 * num_entries;
    }
    if err {
        warn(et, b"Invalid DR4 directory", 0)?;
        return Ok(0);
    }

    let formats = package_var("my %Image::ExifTool::CanonVRD::vrdFormat")?;
    for index in 0..num_entries {
        let entry = pos + 36 + 28 * index;
        if entry + 28 > dir_end {
            break;
        }
        let words = substr_bytes(&data_pt.borrow(), entry, 28);
        let word = |n: i64| get_int(et, &words, 4 * n, 4);
        let (tag, fmt) = (word(0)?, word(1)?);
        // flg[0] is on/off flag
        // flg[1] "is default" flag?
        // flg[2] changed to 0 when some unsharp mask settings were changed
        let flg = [word(2)?, word(3)?, word(4)?];
        let (off, len) = (word(5)? + pos, word(6)?);
        if off + len >= dir_end {
            continue;
        }
        let mut val = None;
        let mut format = hget(&formats, fmt.to_string().as_bytes())
            .to_bytes()
            .into_owned();
        if format.is_empty() {
            // $val = unpack 'H*', substr($$dataPt, $off, $len);
            let bytes = substr_bytes(&data_pt.borrow(), off, len);
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            val = Some(Scalar::Str(hex.into_bytes()));
            format = b"undef".to_vec();
        } else if format == b"double" && len == 8 {
            // avoid teeny weeny values
            let (v, _) = read_value(et, &data_pt.borrow(), off, &format, None, Some(len), false)?;
            let teeny = v.abs().num_lt(&Scalar::Float(1e-100));
            val = Some(if teeny { Scalar::Int(0) } else { compared(v) });
        }
        let parms = HandleParms {
            data_pt: Some(data_pt.clone()),
            data_pos: Some(data_pos),
            start: Some(off),
            size: Some(len),
            index: Some(index),
            format: Some(format),
            ..HandleParms::default()
        };
        handle_tag(et, &table, tag.to_string().as_bytes(), val, parms)?;
        for (i, flag) in flg.into_iter().enumerate() {
            let flag_id = format!("0x{tag:x}.{i}").into_bytes();
            if hget(&table, &flag_id).is_true() {
                let val = Some(Scalar::Int(flag));
                handle_tag(et, &table, &flag_id, val, HandleParms::default())?;
            }
        }
    }
    Ok(1)
}

/// `ProcessVRD($et, $dirInfo)`, reading: 1, or 0 if this isn't a Canon VRD
/// file.
pub(crate) fn process_vrd(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    if the_raf(et, &mut None).read(&mut buff, 0x1c) != 0x1c || !buff.starts_with(SIGNATURE) {
        return Ok(0);
    }
    set_file_type(et, None, None, None)?;
    dir_info.dir_name = Some(b"CanonVRD".to_vec()); // set directory name for verbose output
    if process_canon_vrd(et, &mut None, dir_info)? == 0 {
        warn(et, b"Format error in VRD file", 0)?;
    }
    Ok(1)
}

/// `ProcessCanonVRD($et, $dirInfo)`, reading: the VRD record that ends
/// `$$dirInfo{Offset}` bytes before the end of the file, or of `DataPt` if
/// there is one. Returns 1, or 0 for one that isn't valid. Sets DataPos and
/// DirLen. `data` is the `$raf` that isn't `$$self{RAF}`, if any.
pub(crate) fn process_canon_vrd(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    no_dump(et)?;
    let offset = dir_info.offset.unwrap_or(0);
    let given = dir_info.data_pt.clone();
    let mut given_raf = given.clone().map(RandomAccess::from_data_pt);
    let raf = the_raf(
        et,
        if given.is_some() {
            &mut given_raf
        } else {
            data
        },
    );
    let mut buff = Vec::new();
    // The CanonVRD trailer has a 0x1c-byte header and a 0x40-byte footer,
    // each beginning with "CANON OPTIONAL DATA\0" and containing an int32u
    // giving the size of the contained data (at byte 0x18 and 0x14 respectively)

    // read and validate the footer
    if !(raf.seek(-0x40 - offset, 2) && raf.read(&mut buff, 0x40) == 0x40) {
        return Ok(0);
    }
    let Some(len) = buff.strip_prefix(SIGNATURE).and_then(|b| b.first_chunk()) else {
        return Ok(0);
    };
    let dir_len = i64::from(u32::from_be_bytes(*len)) + 0x5c; // size including header+footer

    // read and validate the header
    if !(dir_len < 0x8000_0000
        && raf.seek(-dir_len, 1)
        && raf.read(&mut buff, 0x1c) == 0x1c
        && buff.starts_with(SIGNATURE)
        && raf.seek(-0x1c, 1))
    {
        warn(et, b"Bad CanonVRD trailer", 0)?;
        return Ok(0);
    }
    // set variables returned in dirInfo hash
    let data_pos = raf.tell() as i64;
    dir_info.data_pos = Some(data_pos);
    dir_info.dir_len = Some(dir_len);

    let mut data_pt = given.clone();
    if given.is_none() || dir_info.dir_start.unwrap_or(0) != 0 {
        // read VRD data into memory if necessary
        let mut record = Vec::new();
        if raf.read(&mut record, dir_len) as i64 != dir_len {
            warn(et, b"Error reading CanonVRD data", 0)?;
            return Ok(0);
        }
        match &given {
            Some(given) => {
                given.replace(record);
            }
            None => {
                buff.clone_from(&record);
                data_pt = Some(new_data_pt(record));
            }
        }
    }
    // (else the record is taken to start where DataPt does)
    let data_pt = data_pt.expect("set above");
    let mut vrd_type = "VRD";
    let table = get_tag_table(b"Image::ExifTool::CanonVRD::Main")?.expect("CanonVRD::Main");

    // validate VRD trailer and get position and length of edit record
    set_byte_order(et, b"MM"); // VRD header/footer is big-endian
    let mut pos = 0x1c; // start at end of header
    let end = dir_len - 0x40; // end of last VRD block (and start of footer)
    let mut block_type = None;

    // loop through the VRD blocks
    loop {
        let block_len;
        if pos + 8 > end {
            if pos == end {
                break;
            }
            block_len = end; // mark as invalid
        } else {
            block_type = Some(get_int(et, &data_pt.borrow(), pos, 4)?);
            block_len = get_int(et, &data_pt.borrow(), pos + 4, 4)?;
        }
        let Some(block_type) = block_type else {
            return unsupported("CanonVRD data too short for a block (a Perl warning)");
        };
        if block_type == 0xffff_00f7 {
            vrd_type = "DR4";
        }
        pos += 8; // move to start of block
        if pos + block_len > end {
            warn(et, b"Possibly corrupt CanonVRD block", 0)?;
            break;
        }
        let tag_info = hget(&table, block_type.to_string().as_bytes());
        if tag_info.is_true() {
            // (every block in the table is a SubDirectory)
            let sub_table = hget(&hget(&tag_info, b"SubDirectory"), b"TagTable");
            let sub_table = get_tag_table(&sub_table.to_bytes())?.expect("a VRD block table");
            let data_len = data_pt.borrow().len() as i64;
            let mut subdir_info = DirInfo {
                data_pt: Some(data_pt.clone()),
                data_len: Some(data_len),
                data_pos: Some(data_pos),
                dir_start: Some(pos),
                dir_len: Some(block_len),
                dir_name: Some(hget(&tag_info, b"Name").to_bytes().into_owned()),
                parent: Some(b"CanonVRD".to_vec()),
                ..DirInfo::default()
            };
            process_directory(et, &mut subdir_info, &sub_table, None)?;
        } else if options_get(et, "Unknown").is_true() {
            // (Perl adds a tag for it to the table)
            return unsupported(format!(
                "Unknown option on CanonVRD block 0x{block_type:08x}"
            ));
        }
        pos += block_len; // step to next block
    }
    // extract CanonVRD block if requested (and not DR4 info)
    // (nothing ported sets TAGS_FROM_FILE)
    if vrd_type == "VRD" && hget(&et.member(b"REQ_TAG_LOOKUP"), b"canonvrd").is_true() {
        // (for a record in DataPt, $buff is only its header)
        found_tag(et, &Scalar::from("CanonVRD"), Scalar::Str(buff), &[])?;
    }
    Ok(1)
}
