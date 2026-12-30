//! Ports of subs from `lib/Image/ExifTool/PNG.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, decode, found_tag, get_tag_info, get_tag_table, options_get,
    process_directory, process_tiff, require_module, set_byte_order, set_file_type, warn,
};
use crate::expr::port::{arg, group, substitute};
use crate::expr::EvalEnv;
use crate::perl::{self, sprintf, PerlError, PerlHash, Scalar};
use crate::reader::{
    aitems, hdelete, hget, hset, needs_known_tables, new_data_pt, package_var, read_past_profile,
    same_ref, set_package_var, DataPt, DirInfo, ExifTool,
};
use crate::regex;
use crate::writer::image_data_hash;
use crate::xmp::standard_lang_case;

fn unsupported<T>(why: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// A package variable of PNG.pm, such as `my %pngLookup` or `%stdCase`.
fn png_var(id: &str) -> Scalar {
    let full = match id.strip_prefix("my ") {
        Some(rest) => format!("my {}Image::ExifTool::PNG::{}", &rest[..1], &rest[1..]),
        None => format!("{}Image::ExifTool::PNG::{}", &id[..1], &id[1..]),
    };
    package_var(&full).expect("PNG.pm data is embedded")
}

/// `$Image::ExifTool::PNG::colorType`: the ColorType of the last IHDR chunk
/// the session read, or -1.
pub(crate) fn color_type() -> Result<Scalar, PerlError> {
    let color_type = png_var("$colorType");
    if !color_type.is_defined() {
        needs_known_tables("transparency without a PNG header")?;
    }
    Ok(color_type)
}

/// `$Image::ExifTool::PNG::colorType = $val`
pub(crate) fn set_color_type(val: Scalar) {
    set_package_var("$Image::ExifTool::PNG::colorType", val);
}

/// `ConvertPNGDate($val, $et)`: a date like "Mon, 1 Jan 2018 12:10:22 EST" in
/// EXIF format. Any other text is returned unchanged.
pub(crate) fn convert_png_date(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let text = val.to_bytes().into_owned();
    // standard format is like "Mon, 1 Jan 2018 12:10:22 EST" (RFC-1123 section 5.2.14)
    let date = br"(\d+)\s*(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s*(\d+)\s+(\d+):(\d{2})(:\d{2})?\s*(\S*)";
    if let Some(m) = regex::find_at(date, "i", &text, 0)? {
        let part = |n| group(&text, &m, n);
        let mut yr = part(3);
        if yr.num_lt(&Scalar::Int(100)) {
            // boost year to 4 digits if necessary
            let boost = if yr.num_gt(&Scalar::Int(70)) {
                1900
            } else {
                2000
            };
            yr = yr.add(&Scalar::Int(boost));
        }
        let mon = perl::ucfirst(&perl::lc(&part(2)));
        let mon = hget(&png_var("my %monthNum"), &mon.to_bytes());
        let sec = if part(6).is_true() {
            part(6)
        } else {
            Scalar::from(":00")
        };
        let tz = part(7);
        let known = hget(&png_var("my %tzConv"), &perl::uc(&tz).to_bytes());
        // (None for a non-standard date)
        let tz = if !tz.is_true() {
            Some(Scalar::from(""))
        } else if known.is_true() {
            Some(known)
        } else {
            let tz = tz.to_bytes();
            regex::find_at(br"^([-+]\d+):?(\d{2})", "", &tz, 0)?.map(|m| {
                let (hr, min) = (group(&tz, &m, 1), group(&tz, &m, 2));
                hr.concat(&Scalar::from(":")).concat(&min)
            })
        };
        if let Some(tz) = tz {
            let values = [yr, mon, part(1), part(4), part(5), sec, tz];
            let date = sprintf(b"%.4d:%.2d:%.2d %.2d:%.2d%s%s", &values)?;
            return Ok(Scalar::Str(date));
        }
    }
    if env.reader.option("StrictDate").is_true() || env.reader.option("Validate").is_true() {
        return unsupported("StrictDate or Validate option on a PNG date");
    }
    Ok(val)
}

/// `GetLangInfo($tagInfo, $lang)`: the tag information for one language of a
/// text tag, or `None` (undef) for a tag with a SubDirectory.
fn get_lang_info(tag_info: &Scalar, lang: &[u8]) -> Result<Option<Scalar>, PerlError> {
    // RFC 3066 specifies '-' as a separator
    let lang: Vec<u8> = lang
        .iter()
        .map(|&b| if b == b'_' { b'-' } else { b })
        .collect();
    // no alternate languages for XMP or raw profile directories
    if hget(tag_info, b"SubDirectory").is_true() {
        return Ok(None);
    }
    // language code must normalized for use in tag ID
    let lang = standard_lang_case(&lang)?;
    Ok(Some(crate::writer::get_lang_info(tag_info, &lang)?))
}

/// `split /\0/, $data, $limit`: the text before each null, and the rest after
/// `limit - 1` of them. Empty data gives one empty field where Perl gives
/// none; every caller returns 0 for both, because the second field is missing.
fn split_nulls(data: &[u8], limit: usize) -> Vec<&[u8]> {
    data.splitn(limit, |&b| b == 0).collect()
}

/// FoundPNG's arguments after the table, the tag and the value.
#[derive(Default)]
struct PngValue<'a> {
    /// 0 not compressed, 1 unknown compression, 2-N compression with type N-2
    compressed: i64,
    /// character encoding (tEXt/zTXt/iTXt only)
    enc: Option<&'a [u8]>,
    /// language code
    lang: Option<&'a [u8]>,
}

/// `FoundPNG($et, $tagTablePtr, $tag, $val, $compressed, undef, $enc,
/// $lang)`: extract a chunk's or a text's tag, or its directory. Data to
/// inflate is Unsupported.
fn found_png(
    et: &mut ExifTool,
    table: &Scalar,
    tag: &[u8],
    val: Option<&[u8]>,
    more: PngValue,
) -> Result<i64, PerlError> {
    let Some(val) = val else {
        return Ok(0);
    };
    let mut compressed = more.compressed;
    // generate tag ID which includes language code
    let mut id = tag.to_vec();
    let mut lang = None;
    if let Some(l) = more.lang.filter(|l| !l.is_empty() && *l != b"0") {
        // case of language code must be normalized since they are case insensitive
        let l = standard_lang_case(l)?;
        id.push(b'-');
        id.extend_from_slice(&l);
        lang = Some(l);
    }
    let ucfirst = |s: &[u8]| perl::ucfirst(&Scalar::from(s)).to_bytes().into_owned();
    // (some software forgets to capitalize first letter)
    let mut find = |id: &[u8]| -> Result<Option<Scalar>, PerlError> {
        let found = get_tag_info(et, table, id, None)?;
        if let Some(info) = found.info() {
            return Ok(Some(info.clone()));
        }
        Ok(get_tag_info(et, table, &ucfirst(id), None)?.info().cloned())
    };
    let mut tag_info = find(&id)?;
    // (`Title-fr` is both a keyword and the ID of a title in French)
    if tag_info.is_none() {
        let base = id.iter().enumerate().any(|(i, &b)| {
            b == b'-'
                && (hget(table, &id[..i]).is_true() || hget(table, &ucfirst(&id[..i])).is_true())
        });
        if lang.is_some() || base {
            needs_known_tables("unknown PNG text with a language")?;
        }
        // (binary data only under the capitalized keyword, which is found for both)
        if id.starts_with(b"raw profile type ") {
            needs_known_tables("an unknown raw profile in PNG text")?;
        }
    }
    // create alternate language tag if necessary
    if let (None, Some(l)) = (&tag_info, &lang) {
        tag_info = match find(tag)? {
            Some(info) => get_lang_info(&info, l)?,
            None => None,
        };
    }
    //
    // uncompress data if necessary
    //
    if compressed > 1 {
        if compressed == 2 {
            // Inflate/Deflate compression
            let cause = "compressed PNG chunk";
            // (for the ICC profile of a text chunk, ProcessProfile resets
            // PROCESSED, which decides what else is read)
            if tag != b"iCCP" || !same_ref(table, &png_var("%Main")) {
                return unsupported(cause);
            }
            // (without Compress::Zlib, or if the data is damaged, ExifTool only
            // warns and stores the data)
            read_past_profile(cause.to_owned());
            return Ok(1);
        }
        compressed -= 2;
        let mut msg = format!("Unknown compression method {compressed} for ").into_bytes();
        msg.extend_from_slice(tag);
        warn(et, &msg, 0)?;
    }
    let subdir = tag_info
        .as_ref()
        .map_or(Scalar::Undef, |t| hget(t, b"SubDirectory"));
    let mut val = Scalar::from(val);
    // translate character encoding if necessary (tEXt/zTXt/iTXt string values only)
    if let Some(enc) = more.enc.filter(|_| compressed == 0 && !subdir.is_true()) {
        val = decode(et, val, enc)?;
    }
    //
    // extract information from subdirectory if available
    //
    let tag_info = if let Some(tag_info) = tag_info {
        // (the warning about a NonStandard chunk is only for Validate)
        if subdir.is_true() && compressed == 0 {
            let dir_name = hget(&subdir, b"DirName");
            let dir_name = if dir_name.is_true() {
                dir_name
            } else {
                hget(&tag_info, b"Name")
            };
            let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?
                .expect("GetTagTable gives a table or is Unsupported");
            if hget(&subdir, b"IgnoreProp").is_true() {
                return unsupported("IgnoreProp (PNG meTa chunk)");
            }
            let data_pt = new_data_pt(val.to_bytes().into_owned());
            let len = data_pt.borrow().len() as i64;
            let mut subdir_info = DirInfo {
                data_pt: Some(data_pt.clone()),
                dir_start: Some(0),
                data_len: Some(len),
                dir_len: Some(len),
                dir_name: Some(dir_name.to_bytes().into_owned()),
                tag_info: Some(tag_info.clone()),
                ..DirInfo::default()
            };
            let process_proc = hget(&subdir, b"ProcessProc");
            let processed =
                process_directory(et, &mut subdir_info, &sub_table, Some(&process_proc))?;
            if processed != 0 {
                return Ok(1);
            }
            val = Scalar::Str(data_pt.take());
            compressed = 1; // pretend this is compressed since it is binary data
        }
        tag_info
    } else {
        // remove white space from tag name
        let (name, _) = substitute(br"\s+(.)", "", true, tag, &mut |s, m| {
            Ok(perl::ucfirst(&group(s, m, 1)).to_bytes().into_owned())
        })?;
        let mut info = PerlHash::new();
        info.insert(b"Name".to_vec(), Scalar::Str(name));
        if let Some(l) = lang {
            info.insert(b"LangCode".to_vec(), Scalar::Str(l));
        }
        // make unknown profiles binary data type
        if tag.starts_with(b"Raw profile type ") {
            info.insert(b"Binary".to_vec(), Scalar::Int(1));
        }
        add_tag_to_table(table, tag, Scalar::new_hash(info), false)?
    };
    //
    // store this tag information
    //
    // set the RawConv dynamically depending on whether this is binary or not
    let del_raw_conv = compressed != 0 && !hget(&tag_info, b"ValueConv").is_defined();
    if del_raw_conv {
        hset(&tag_info, b"RawConv", Scalar::from("\\$val"));
    }
    let found = found_tag(et, &tag_info, val, &[]);
    if del_raw_conv {
        hdelete(&tag_info, b"RawConv");
    }
    found?;
    Ok(1)
}

/// The directory's data: `$$dirInfo{DataPt}`.
fn data_of(dir_info: &DirInfo) -> DataPt {
    dir_info.data_pt.clone().expect("DataPt")
}

/// `ProcessProfile($et, $dirInfo, $tagTablePtr)`: a profile that ImageMagick
/// wrote as hexadecimal digits in a text chunk.
pub(crate) fn process_profile(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let tag_info = dir_info.tag_info.clone().expect("TagInfo");
    let tag_name = hget(&tag_info, b"Name").to_bytes().into_owned();
    // ImageMagick 5.3.6 writes profiles with the following headers:
    // "\nICC Profile\n", "\nIPTC profile\n", "\n\xaa\x01{generic prof\n"
    // and "\ngeneric profile\n"
    let data = data_of(dir_info).borrow().clone();
    let Some(m) = regex::find_at(br"^\n(.*?)\n\s*(\d+)\n(.*)", "s", &data, 0)? else {
        return Ok(0);
    };
    let (profile_type, len) = (group(&data, &m, 1), group(&data, &m, 2));
    // data is encoded in hex, so change back to binary
    let digits = perl::join(&Scalar::from(""), &perl::split_awk(&group(&data, &m, 3), 0));
    let buff = perl::pack(b"H*", &[digits])?;
    let actual_len = buff.len() as i64;
    if !len.str_eq(&Scalar::Int(actual_len)) {
        let msg = [
            &tag_name[..],
            b" is wrong size (should be ",
            &len.to_bytes(),
            format!(" bytes but is {actual_len})").as_bytes(),
        ]
        .concat();
        warn(et, &msg, 0)?;
    }
    let data_pt = new_data_pt(buff.clone());
    let mut dir_info = DirInfo {
        parent: Some(b"PNG".to_vec()),
        data_pt: Some(data_pt),
        data_len: Some(actual_len),
        dir_start: Some(0),
        dir_len: Some(actual_len),
        base: Some(0),
        ..DirInfo::default()
    };
    // reset processed directory offsets
    et.set_member(b"PROCESSED", Scalar::new_hash(PerlHash::new()));
    let exif_table = get_tag_table(b"Image::ExifTool::Exif::Main")?.expect("Exif::Main");
    // $buff =~ /^$hdr/ for one of ExifTool.pm's APP1 headers
    let header = |name: &str| -> Result<Option<i64>, PerlError> {
        let hdr = package_var(&format!("$Image::ExifTool::{name}"))?;
        let hdr = hdr.to_bytes();
        let starts = regex::is_match_at(&[b"^", &hdr[..]].concat(), "", &buff)?;
        Ok(starts.then_some(hdr.len() as i64))
    };
    if !same_ref(table, &exif_table) {
        // this is unfortunate, but the "IPTC" profile may be stored as either
        // IPTC IIM or a Photoshop IRB resource, so we must test for this
        let mut table = table.clone();
        if tag_name == b"IPTC_Profile" && buff.starts_with(b"\x1c") {
            table = get_tag_table(b"Image::ExifTool::IPTC::Main")?.expect("IPTC::Main");
        }
        // process non-EXIF and non-APP1 profile as-is
        process_directory(et, &mut dir_info, &table, None)
    } else if let Some(hdr_len) = header("exifAPP1hdr")? {
        // APP1 EXIF information
        dir_info.dir_start = Some(hdr_len);
        dir_info.dir_len = Some(actual_len - hdr_len);
        process_tiff(et, &mut dir_info, None)
    } else if let Some(hdr_len) = header("xmpAPP1hdr")? {
        // APP1 XMP information
        let table = get_tag_table(b"Image::ExifTool::XMP::Main")?.expect("XMP::Main");
        dir_info.dir_start = Some(hdr_len);
        dir_info.dir_len = Some(actual_len - hdr_len);
        process_directory(et, &mut dir_info, &table, None)
    } else if buff.starts_with(b"MM\0\x2a") || buff.starts_with(b"II\x2a\0") {
        // TIFF information
        process_tiff(et, &mut dir_info, None)
    } else {
        // $profName =~ tr/\x00-\x1f\x7f-\xff/./;
        let name: Vec<u8> = profile_type
            .to_bytes()
            .iter()
            .map(|&b| if (0x20..0x7f).contains(&b) { b } else { b'.' })
            .collect();
        warn(et, &[b"Unknown raw profile '", &name[..], b"'"].concat(), 0)?;
        Ok(0)
    }
}

/// `ProcessPNG_Compressed($et, $dirInfo, $tagTablePtr)`: a zTXt or iCCP
/// chunk.
pub(crate) fn process_png_compressed(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = data_of(dir_info).borrow().clone();
    let parts = split_nulls(&data, 2);
    let (tag, Some(val)) = (parts[0], parts.get(1)) else {
        return Ok(0);
    };
    let Some((&method, val)) = val.split_first() else {
        return unsupported("PNG chunk without a compression method (Perl warns)");
    };
    // set compressed to 2 + compression method to decompress the data
    let compressed = 2 + i64::from(method);
    // use the PNG chunk tag instead of the embedded tag name for iCCP chunks
    let icc = dir_info
        .tag_info
        .as_ref()
        .is_some_and(|t| hget(t, b"Name").to_bytes().as_ref() == b"ICC_Profile");
    if icc {
        let table = png_var("%Main");
        if !tag.is_empty() {
            found_png(et, &table, b"iCCP-name", Some(tag), PngValue::default())?;
        }
        let more = PngValue {
            compressed,
            ..PngValue::default()
        };
        found_png(et, &table, b"iCCP", Some(val), more)
    } else {
        let more = PngValue {
            compressed,
            enc: Some(b"Latin"),
            lang: None,
        };
        found_png(et, table, tag, Some(val), more)
    }
}

/// `ProcessPNG_tEXt($et, $dirInfo, $tagTablePtr)`
pub(crate) fn process_png_text(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = data_of(dir_info).borrow().clone();
    let parts = split_nulls(&data, 2);
    let more = PngValue {
        enc: Some(b"Latin"),
        ..PngValue::default()
    };
    found_png(et, table, parts[0], parts.get(1).copied(), more)
}

/// `ProcessPNG_iTXt($et, $dirInfo, $tagTablePtr)`
pub(crate) fn process_png_itxt(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = data_of(dir_info).borrow().clone();
    let parts = split_nulls(&data, 2);
    let (tag, Some(dat)) = (parts[0], parts.get(1).filter(|d| d.len() >= 4)) else {
        return Ok(0);
    };
    let (mut compressed, method) = (i64::from(dat[0]), i64::from(dat[1]));
    // my ($lang, $trans, $val) = split /\0/, substr($dat, 2), 3;
    let fields = split_nulls(&dat[2..], 3);
    // set compressed flag so we will decompress it in FoundPNG()
    if compressed != 0 {
        compressed = 2 + method;
    }
    let more = PngValue {
        compressed,
        enc: Some(b"UTF8"),
        lang: Some(fields[0]),
    };
    found_png(et, table, tag, fields.get(2).copied(), more)
}

/// `ProcessPNG_eXIf($et, $dirInfo, $tagTablePtr)`: an eXIf or zXIf chunk.
pub(crate) fn process_png_exif(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    let data_pt = data_of(dir_info);
    if data_pt.borrow().starts_with(b"Exif\0\0") {
        warn(et, b"Improper \"Exif00\" header in EXIF chunk", 0)?;
        data_pt.borrow_mut().drain(..6);
        dir_info.data_len = Some(data_pt.borrow().len() as i64);
        dir_info.dir_len = dir_info.dir_len.map(|l| if l != 0 { l - 6 } else { l });
    }
    let start = data_pt.borrow().get(..2).map(<[u8]>::to_vec);
    if data_pt.borrow().first() == Some(&0) {
        // is this compressed EXIF?
        unsupported("compressed PNG chunk")
    } else if matches!(start.as_deref(), Some(b"II" | b"MM")) {
        process_tiff(et, dir_info, None)
    } else {
        let tag = hget(dir_info.tag_info.as_ref().expect("TagInfo"), b"TagID");
        warn(
            et,
            &[b"Invalid ", &tag.to_bytes()[..], b" chunk"].concat(),
            0,
        )?;
        Ok(0)
    }
}

/// `ProcessPNG($et, $dirInfo)`, reading: 1, or 0 if this isn't a PNG, MNG or
/// JNG image. MNG and JNG stop at MNG.pm.
pub(crate) fn process_png(et: &mut ExifTool) -> Result<i64, PerlError> {
    let fast_scan = options_get(et, "FastScan");
    // check to be sure this is a valid PNG/MNG/JNG image
    let raf = et.raf.as_mut().expect("open file");
    let mut sig = Vec::new();
    let n = raf.read(&mut sig, 8);
    let lookup = hget(&png_var("my %pngLookup"), &sig);
    if n != 8 || !lookup.is_true() {
        return Ok(0);
    }
    // ($$raf{NoBuffer} with FastScan: affects only files that can't seek)
    let [file_type, hdr_chunk, end_chunk] = &aitems(&lookup)[..] else {
        panic!("%pngLookup has three values for each signature")
    };
    let file_type = file_type.to_bytes().into_owned();
    let hdr_chunk = hdr_chunk.to_bytes().into_owned();
    let end_chunk = end_chunk.to_bytes().into_owned();
    set_file_type(et, Some(&file_type), None, None)?; // set the FileType tag
    set_byte_order(et, b"MM"); // PNG files are big-endian
    let table = get_tag_table(b"Image::ExifTool::PNG::Main")?.expect("PNG::Main");
    let mut mng_table = None;
    if file_type != b"PNG" {
        mng_table = get_tag_table(b"Image::ExifTool::MNG::Main")?;
    }
    if options_get(et, "Verbose").is_true() || options_get(et, "Validate").is_true() {
        return unsupported("Verbose or Validate option");
    }
    let is_dat_chunk = png_var("my %isDatChunk");
    let is_txt_chunk = png_var("my %isTxtChunk");
    let std_case = png_var("%stdCase");
    let (mut was_hdr, mut was_end, mut was_trailer) = (false, false, false);
    let mut was_dat: Option<Vec<u8>> = None;
    let (mut hbuf, mut dbuf, mut cbuf) = (Vec::new(), Vec::new(), Vec::new());
    // a message with the file type in it
    let about = |before: &str, after: &[u8]| [before.as_bytes(), &file_type, after].concat();

    // process the PNG/MNG/JNG chunks
    loop {
        let n = et.raf.as_mut().expect("open file").read(&mut hbuf, 8); // read chunk header
        if was_end {
            if n == 0 {
                break; // stop now if normal end of PNG
            }
            let after = [b" ", &end_chunk[..], b" chunk"].concat();
            warn(et, &about("Trailer data after ", &after), 1)?;
            was_trailer = true;
            if n < 8 {
                break;
            }
            et.set_member(b"SET_GROUP1", Scalar::from("Trailer"));
        } else if n != 8 {
            warn(et, &about("Truncated ", b" image"), 0)?;
            break;
        }
        let len = i64::from(u32::from_be_bytes([hbuf[0], hbuf[1], hbuf[2], hbuf[3]]));
        let mut chunk = hbuf[4..].to_vec();
        if len > 0x7fffffff {
            if !was_end {
                warn(et, &about("Invalid ", b" chunk size"), 0)?;
            }
            break;
        }
        if !was_hdr {
            if chunk == hdr_chunk {
                was_hdr = true;
            } else if hdr_chunk == b"IHDR" && chunk == b"CgBI" {
                warn(et, b"Non-standard PNG image (Apple iPhone format)", 0)?;
            } else {
                let after = [b" image did not start with ", &hdr_chunk[..]].concat();
                warn(et, &about("", &after), 0)?;
            }
        }
        let is_dat = hget(&is_dat_chunk, &chunk).is_true();
        if is_dat {
            if fast_scan.is_true() && !fast_scan.num_lt(&Scalar::Int(2)) {
                break;
            }
            was_dat = Some(chunk.clone());
        }
        let raf = et.raf.as_mut().expect("open file");
        if chunk == end_chunk {
            // read CRC
            if raf.read(&mut cbuf, 4) != 4 {
                if !was_end {
                    let after = [b" ", &end_chunk[..], b" chunk"].concat();
                    warn(et, &about("Truncated ", &after), 0)?;
                }
                break;
            }
            was_end = true;
            continue;
        }
        if is_dat {
            // skip over data chunks if possible/necessary
            if et.image_data_hash.is_some() {
                image_data_hash(et, len as u64);
                if et.raf.as_mut().expect("open file").read(&mut cbuf, 4) != 4 {
                    warn(et, b"Truncated data", 0)?;
                    break;
                }
            } else if !raf.seek(len + 4, 1) {
                warn(et, b"Seek error", 0)?;
                break;
            }
            continue;
        }
        if let Some(dat) = was_dat
            .as_ref()
            .filter(|_| hget(&is_txt_chunk, &chunk).is_true())
        {
            let msg = [
                b"Text/EXIF chunk(s) found after ",
                &et.member(b"FileType").to_bytes()[..],
                b" ",
                dat,
                b" (may be ignored by some readers)",
            ]
            .concat();
            warn(et, &msg, 1)?;
        }
        // read chunk data and CRC
        let raf = et.raf.as_mut().expect("open file");
        if !(raf.read(&mut dbuf, len) as i64 == len && raf.read(&mut cbuf, 4) == 4) {
            if !was_end {
                warn(et, &about("Corrupted ", b" image"), 0)?;
            }
            break;
        }
        // (the CRC is checked only with Verbose or Validate)
        // translate case of chunk names that have changed since the first implementation
        let std_chunk = hget(&std_case, &chunk.to_ascii_lowercase());
        if !hget(&table, &chunk).is_true() && std_chunk.is_true() {
            let std_chunk = std_chunk.to_bytes().into_owned();
            let msg = [&chunk[..], b" chunk should be ", &std_chunk].concat();
            warn(et, &msg, 1)?;
            chunk = std_chunk;
        }
        // only extract information from chunks in our tables
        for table in [Some(&table), mng_table.as_ref()].into_iter().flatten() {
            if hget(table, &chunk).is_true() {
                found_png(et, table, &chunk, Some(&dbuf), PngValue::default())?;
                break;
            }
        }
    }
    et.delete_member(b"SET_GROUP1");
    // read Samsung trailer if it exists
    let raf = et.raf.as_mut().expect("open file");
    if was_trailer
        && raf.seek(-8, 2)
        && raf.read(&mut dbuf, 8) != 0
        && regex::is_match_at(br"\0\0(QDIOBS|SEFT)$", "", &dbuf)?
    {
        // (have only seen SEFT type)
        require_module("Image::ExifTool::Samsung")?;
        let mut dir_info = DirInfo {
            dir_name: Some(b"Samsung".to_vec()),
            ..DirInfo::default()
        };
        crate::samsung::process_samsung(et, &mut None, &mut dir_info)?;
    }
    Ok(1) // this was a valid PNG/MNG/JNG image
}
