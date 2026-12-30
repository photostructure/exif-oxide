//! Ports of subs from `lib/Image/ExifTool/FLIR.pm`, in source order.

use crate::charset;
use crate::exiftool::{
    add_tag_to_table, get_int, get_tag_table, handle_tag, options_get, process_directory,
    same_table, set_byte_order, set_file_type, substr_bytes, the_raf, toggle_byte_order,
    truncate_at_null, warn, HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hexists, hget, new_data_pt, DirInfo, ExifTool};
use crate::regex;
use crate::writer::make_tiff_header;
use crate::xmp::pack_c0u;

fn unsupported<T>(why: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// `GetImageType($et, $val, $tag)`: the type of an image, which it stores in
/// `$$et{$tag}`, with a TIFF header if it is raw 16-bit data.
pub(crate) fn get_image_type(
    et: &mut ExifTool,
    val: &Scalar,
    tag: &[u8],
) -> Result<Scalar, PerlError> {
    let val = val.to_bytes();
    let w = et.member(&[tag, b"Width"].concat()).to_iv();
    let h = et.member(&[tag, b"Height"].concat()).to_iv();
    let mut image = val.to_vec();
    let mut type_ = "DAT";
    // add TIFF header only if this looks like 16-bit raw data
    if val.starts_with(b"\x89PNG\r\n\x1a\n") {
        type_ = "PNG";
    } else if val.starts_with(b"\xff\xd8\xff") {
        type_ = "JPG";
    } else if val.len() as i64 != w * h * 2 {
        let msg = [b"Unrecognized FLIR ", tag, b" data format"].concat();
        warn(et, &msg, 0)?;
    } else if et.byte_order == *b"II" {
        image = [make_tiff_header(w, h, 1, 16, None, b""), image].concat();
        type_ = "TIFF";
    } else {
        let msg = [b"Don't yet support big-endian TIFF ", tag].concat();
        warn(et, &msg, 0)?;
    }
    // save image data
    et.set_member(tag, Scalar::Str(image));
    Ok(Scalar::from(type_))
}

/// `UnescapeFLIR($char)`: the UTF-8 character for an escaped character code.
fn unescape_flir(char_: &Scalar) -> Result<Vec<u8>, PerlError> {
    let char_ = char_.to_bytes();
    if char_.len() != 4 {
        return Ok(char_.into_owned()); // escaped ASCII char (eg. '\\')
    }
    // (chr below 0x80 gives the same byte)
    let text = std::str::from_utf8(&char_).expect("hexadecimal digits");
    let val = i64::from_str_radix(text, 16).expect("hexadecimal digits");
    pack_c0u(&Scalar::Int(val))
}

/// `ProcessFLIRText($et, $dirInfo, $tagTablePtr)`: a text info record. The
/// tags it adds to the table stay for the rest of the session.
pub(crate) fn process_flir_text(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = dir_info.dir_len.expect("DirLen");
    if dir_len < 12 {
        return Ok(0);
    }

    let mut dat = substr_bytes(&data, dir_start + 12, dir_len - 12);
    truncate_at_null(&mut dat);

    // the parameter text contains an additional header entry...
    if same_table(table, b"Image::ExifTool::FLIR::ParamInfo") {
        if let Some(m) = regex::find_at(br"# (Generated) at (.*?)[\n\r]", "", &dat, 0)? {
            let (tag, val) = (group(&dat, &m, 1), group(&dat, &m, 2));
            handle_tag(
                et,
                table,
                &tag.to_bytes(),
                Some(val),
                HandleParms::default(),
            )?;
        }
    }

    let pattern = br#".(\d+).(label|value|param) (unicode|text) "(.*)""#;
    for m in regex::find_all(pattern, "", &dat)? {
        let kind = perl::ucfirst(&group(&dat, &m, 2));
        let tag = kind.concat(&group(&dat, &m, 1)).to_bytes().into_owned();
        let mut val = group(&dat, &m, 4).to_bytes().into_owned();
        if group(&dat, &m, 3).to_bytes().as_ref() == b"unicode" && val.contains(&b'\\') {
            // convert escaped Unicode characters (backslash followed by 4 hex digits)
            let mut unescape = |s: &[u8], m: &perl::Match| -> Result<_, PerlError> {
                unescape_flir(&group(s, m, 1))
            };
            let pattern = br"\\([0-9a-fA-F]{4}|.)";
            (val, _) = substitute(pattern, "s", true, &val, &mut unescape)?;
            // (Perl calls Decode here but doesn't use what it returns)
        }
        if !hget(table, &tag).is_true() {
            let tag_info = PerlHash::from([(b"Name".to_vec(), Scalar::Str(tag.clone()))]);
            add_tag_to_table(table, &tag, Scalar::new_hash(tag_info), false)?;
        }
        let parms = HandleParms::default();
        handle_tag(et, table, &tag, Some(Scalar::Str(val)), parms)?;
    }
    Ok(1)
}

/// `ProcessMeasInfo($et, $dirInfo, $tagTablePtr)`: a measurement tool record.
/// The tags it adds to the table stay for the rest of the session.
pub(crate) fn process_meas_info(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_end = dir_start + dir_info.dir_len.expect("DirLen");

    let mut pos = dir_start + 12;
    if pos > dir_end {
        return Ok(0);
    }
    if get_int(et, &data, dir_start, 2)? >= 0x100 {
        toggle_byte_order(et);
    }
    for i in 1.. {
        if pos + 2 > dir_end {
            break;
        }
        let rec_len = get_int(et, &data, pos, 2)?;
        if rec_len < 0x28 || pos + rec_len > dir_end {
            break;
        }
        let tag = |name: &str| format!("Meas{i}{name}").into_bytes();
        let coord_len = get_int(et, &data, pos + 4, 2)?;
        // generate tag table entries for this tool if necessary
        for name in ["Type", "Params", "Label"] {
            let tag = tag(name);
            if hget(table, &tag).is_true() {
                break;
            }
            let first = hget(table, format!("Meas1{name}").as_bytes());
            let tag_info = PerlHash::from([
                (b"Name".to_vec(), Scalar::Str(tag.clone())),
                (b"PrintConv".to_vec(), hget(&first, b"PrintConv")),
            ]);
            add_tag_to_table(table, &tag, Scalar::new_hash(tag_info), false)?;
        }
        let parms = |start, size| HandleParms {
            data_pt: Some(data_pt.clone()),
            data_pos: dir_info.data_pos,
            start: Some(start),
            size: Some(size),
            ..HandleParms::default()
        };
        // extract measurement tool type
        handle_tag(et, table, &tag("Type"), None, parms(pos + 0x0a, 2))?;
        if pos + 0x24 + coord_len > dir_end {
            break;
        }
        // extract measurement parameters
        handle_tag(
            et,
            table,
            &tag("Params"),
            None,
            parms(pos + 0x24, coord_len),
        )?;
        let mut uni = Vec::new();
        // extract label (sometimes-null-terminated Unicode)
        let mut p = 0x24 + coord_len;
        while p < rec_len - 1 {
            let ch = get_int(et, &data, p + pos, 2)?;
            // FLIR Tools v2.0 for Mac doesn't properly null-terminate these strings,
            // so end the string at any funny character
            if !(0x20..=0x7f).contains(&ch) {
                break;
            }
            uni.push(ch);
            p += 2;
        }
        // convert to the ExifTool character set
        let charset = options_get(et, "Charset").to_bytes().into_owned();
        let val = Scalar::Str(charset::recompose(&uni, &charset)?);
        let label = parms(pos + 0x24 + coord_len, 2 * uni.len() as i64);
        handle_tag(et, table, &tag("Label"), Some(val), label)?;
        pos += rec_len; // step to next record
    }
    Ok(1)
}

/// `ProcessFLIR($et, $dirInfo, $tagTablePtr)`: an FFF or AFF record, from an
/// APP1 segment or (without a table) a file.
pub(crate) fn process_flir(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    // $$dirInfo{RAF} || File::RandomAccess->new($$dirInfo{DataPt})
    let mut data = (!dir_info.raf)
        .then(|| RandomAccess::from_data_pt(dir_info.data_pt.clone().expect("DataPt")));
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option");
    }
    let raf = the_raf(et, &mut data);
    let base = raf.tell() as i64;

    // read and verify FFF header
    let mut hdr = Vec::new();
    if raf.read(&mut hdr, 0x40) != 0x40 || !matches!(&hdr[..4], b"AFF\0" | b"FFF\0") {
        return Ok(0);
    }
    let type_ = String::from_utf8_lossy(&hdr[..3]).into_owned();

    // set file type if reading from FFF or SEQ file ($tagTablePtr will not be defined)
    if table.is_none() {
        let file_type: &[u8] = if type_ == "FFF" { b"FLIR" } else { b"SEQ" };
        set_file_type(et, Some(file_type), None, None)?;
    }

    // determine byte ordering by validating version number
    let valid = |ver: i64| (100..200).contains(&ver); // (have seen 100 and 101)
    let big_endian = u32::from_be_bytes(hdr[0x14..0x18].try_into().expect("4 bytes"));
    let little_endian = u32::from_le_bytes(hdr[0x14..0x18].try_into().expect("4 bytes"));
    // (the version is valid in one order at most, and Perl tries both,
    //  leaving the order as it was if neither is)
    if valid(big_endian.into()) {
        set_byte_order(et, b"MM");
    } else if valid(little_endian.into()) {
        set_byte_order(et, b"II");
    } else {
        if et.member(b"DOC_NUM").is_true() {
            return Ok(0);
        }
        let msg = format!("Unsupported FLIR {type_} version");
        warn(et, msg.as_bytes(), 0)?;
        return Ok(1);
    }

    // read the FLIR record directory
    let pos = get_int(et, &hdr, 0x18, 4)?;
    let num = get_int(et, &hdr, 0x1c, 4)?;
    let raf = the_raf(et, &mut data);
    let mut buff = Vec::new();
    if !(raf.seek(base + pos, 0) && raf.read(&mut buff, num * 0x20) as i64 == num * 0x20) {
        warn(et, b"Truncated FLIR FFF directory", 0)?;
        return Ok(if et.member(b"DOC_NUM").is_true() {
            0
        } else {
            1
        });
    }

    let table = match table {
        Some(table) => table.clone(),
        None => {
            let name = format!("Image::ExifTool::FLIR::{type_}");
            let table = get_tag_table(name.as_bytes())?.expect("FLIR::FFF or FLIR::AFF");
            // (set group 0 to 'FLIR' for FFF files)
            et.set_member(b"SET_GROUP0", Scalar::from("FLIR"));
            table
        }
    };

    // process the header data
    handle_tag(
        et,
        &table,
        b"_header",
        Some(Scalar::Str(hdr)),
        HandleParms::default(),
    )?;

    let mut success = 1;
    let old_indent = et.member(b"INDENT");
    et.set_member(b"INDENT", old_indent.concat(&Scalar::from("| ")));

    for entry in (0..num).map(|i| i * 0x20) {
        let rec_type = get_int(et, &buff, entry, 2)?;
        if rec_type == 0 {
            continue;
        }
        let rec_pos = get_int(et, &buff, entry + 0x0c, 4)?;
        let rec_len = get_int(et, &buff, entry + 0x10, 4)?;

        // skip RawData records for embedded documents
        if rec_type == 1 && et.member(b"DOC_NUM").is_true() {
            let embedded = options_get(et, "ExtractEmbedded");
            if !embedded.is_defined() {
                return unsupported("FLIR RawData of an embedded document (Perl warns)");
            }
            if embedded.num_lt(&Scalar::Int(2)) {
                if !the_raf(et, &mut data).seek(base + rec_pos + rec_len, 0) {
                    success = 0;
                    break;
                }
                continue;
            }
        }
        let raf = the_raf(et, &mut data);
        let mut rec = Vec::new();
        if !(raf.seek(base + rec_pos, 0) && raf.read(&mut rec, rec_len) as i64 == rec_len) {
            if et.member(b"DOC_NUM").is_true() {
                success = 0; // abort processing more documents
            } else {
                warn(et, b"Invalid FLIR record", 0)?;
            }
            break;
        }
        let tag = rec_type.to_string().into_bytes();
        if hexists(&table, &tag) {
            let parms = HandleParms {
                base: Some(base),
                data_pt: Some(new_data_pt(rec)),
                data_pos: Some(rec_pos),
                start: Some(0),
                size: Some(rec_len),
                ..HandleParms::default()
            };
            handle_tag(et, &table, &tag, None, parms)?;
        }
    }
    et.delete_member(b"SET_GROUP0");
    et.set_member(b"INDENT", old_indent);

    // extract information from subsequent frames in SEQ file if ExtractEmbedded is used
    if dir_info.raf
        && options_get(et, "ExtractEmbedded").is_true()
        && !et.member(b"DOC_NUM").is_true()
    {
        return unsupported("the later frames of a SEQ file");
    }
    Ok(success)
}

/// `ProcessFPF($et, $dirInfo)`: a FLIR public image format file.
pub(crate) fn process_fpf(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();
    let raf = et.raf.as_mut().expect("open file");
    if raf.read(&mut buff, 892) != 892 || !buff.starts_with(b"FPF Public Image Format\0") {
        return Ok(0);
    }

    // I think these are always little-endian, but check FPFVersion just in case
    set_byte_order(et, b"II");
    if get_int(et, &buff, 0x20, 4)? & 0xffff == 0 {
        toggle_byte_order(et);
    }

    let table = get_tag_table(b"Image::ExifTool::FLIR::FPF")?.expect("FLIR::FPF");
    set_file_type(et, None, None, None)?;
    let mut fpf_info = DirInfo {
        data_pt: Some(new_data_pt(buff)),
        parent: Some(b"FPF".to_vec()),
        ..DirInfo::default()
    };
    process_directory(et, &mut fpf_info, &table, None)?;
    Ok(1)
}
