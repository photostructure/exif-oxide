//! Ports of subs from `lib/Image/ExifTool/RIFF.pm`, in source order.

use md5::Digest;

use crate::exiftool::{
    decode, get_int, get_tag_info, get_tag_table, group_matches, handle_tag, options_get,
    override_file_type, process_directory, set_byte_order, set_file_type, substr_bytes, warn,
    HandleParms,
};
use crate::expr::port::{arg, group, numeric_use, substitute};
use crate::expr::registry::Helper;
use crate::expr::{EvalEnv, EvalSite, Vars};
use crate::perl::{self, sprintf, PerlError, Scalar};
use crate::reader::{
    as_offset, eval_string, hdelete, hget, hset, new_data_pt, package_var, DirInfo, ExifTool,
};
use crate::regex;
use crate::writer::image_data_hash;

fn unsupported<T>(why: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// `$name{$key}` for a file-scope hash of RIFF.pm.
fn lookup(name: &str, key: &[u8]) -> Scalar {
    let table = package_var(&format!("my %Image::ExifTool::RIFF::{name}"));
    hget(&table.expect("RIFF.pm data is embedded"), key)
}

/// `ConvertRIFFDate($val)`: an AVI date in EXIF format, in the standard form
/// or one of the forms some cameras write. Any other text is returned
/// unchanged.
fn convert_riff_date(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let text = val.to_bytes().into_owned();
    let part = perl::split_awk(&val, 0);
    let mon = if part.len() >= 5 {
        lookup("monthNum", &perl::ucfirst(&perl::lc(&part[1])).to_bytes())
    } else {
        Scalar::Undef
    };
    if mon.is_true() {
        // the standard AVI date format (eg. "Mon Mar 10 15:04:43 2003")
        for v in [&part[4], &part[2]] {
            numeric_use(env, v, "", "sprintf")?;
        }
        let values = [part[4].clone(), mon, part[2].clone(), part[3].clone()];
        return Ok(Scalar::Str(sprintf(b"%.4d:%.2d:%.2d %s", &values)?));
    }
    // but the Casio QV-3EX writes dates like "2001/ 1/27  1:42PM",
    // and the Casio EX-Z30 writes "2005/11/28/ 09:19"... doh!
    let casio = br"(\d{4})/\s*(\d+)/\s*(\d+)/?\s+(\d+):\s*(\d+)\s*(P?)";
    if let Some(m) = regex::find_at(casio, "", &text, 0)? {
        let g = |n| group(&text, &m, n);
        let noon = if g(6).is_true() { 12 } else { 0 };
        let values = [g(1), g(2), g(3), g(4).add(&Scalar::Int(noon)), g(5)];
        let date = sprintf(b"%.4d:%.2d:%.2d %.2d:%.2d:00", &values)?;
        return Ok(Scalar::Str(date));
    }
    // the Konica KD500Z writes "2002-12-16  15:35:01\0\0"
    let konica = br"(\d{4})[-/](\d+)[-/](\d+)\s+(\d+:\d+:\d+)";
    if let Some(m) = regex::find_at(konica, "", &text, 0)? {
        let g = |n| group(&text, &m, n).to_bytes().into_owned();
        let date = [&g(1)[..], b":", &g(2), b":", &g(3), b" ", &g(4)].concat();
        return Ok(Scalar::Str(date));
    }
    Ok(val)
}

/// `ConvertTimecode($val)`: seconds as a time.
pub(crate) fn convert_timecode(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    numeric_use(env, &val, "$val", "division (/)")?;
    let (hour, sixty) = (Scalar::Int(3600), Scalar::Int(60));
    let mut hr = val.div(&hour)?.int();
    let val = val.sub(&hr.mul(&hour));
    let mut min = val.div(&sixty)?.int();
    let val = val.sub(&min.mul(&sixty));
    let mut ss = Scalar::Str(sprintf(b"%05.2f", &[val])?);
    if ss.num_cmp(&sixty).is_some_and(|o| o.is_ge()) {
        // handle round-off problems
        ss = Scalar::from("00.00");
        min = min.add(&Scalar::Int(1));
        if min.num_cmp(&sixty).is_some_and(|o| o.is_ge()) {
            min = min.sub(&sixty);
            hr = hr.add(&Scalar::Int(1));
        }
    }
    Ok(Scalar::Str(sprintf(b"%d:%.2d:%s", &[hr, min, ss])?))
}

/// `CalcDuration($et, @val)`: the duration in seconds, summed over the
/// sub-documents of concatenated AVI files. `@val` is the RIFF header's
/// FrameRate and FrameCount, then the video stream's.
pub(crate) fn calc_duration(et: &mut ExifTool, val: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val: Vec<Scalar> = (0..4).map(|i| arg(val, i)).collect();
    let mut total_duration = Scalar::Int(0);
    let mut sub_doc = 0;
    let mut key_list: Vec<Vec<Vec<u8>>> = Vec::new();
    loop {
        // (the RIFF header's FrameCount seems to count every video track, but
        // the stream's isn't reliable for some cameras, so it is used only if
        // the header's duration is 2 to 3 times longer)
        let mut dur1 = None;
        if val[0].is_true() {
            dur1 = Some(val[1].div(&val[0])?);
        }
        if val[2].is_true() && val[3].is_true() {
            let dur2 = val[3].div(&val[2])?;
            let Some(d) = &dur1 else {
                return unsupported("AVI without a frame rate in its header (Perl warns)");
            };
            let rat = d.div(&dur2)?.to_nv();
            if rat > 1.9 && rat < 3.1 {
                dur1 = Some(dur2);
            }
        }
        if let Some(d) = &dur1 {
            total_duration = total_duration.add(d);
        }
        if sub_doc >= et.member(b"DOC_COUNT").to_iv() {
            break;
        }
        sub_doc += 1;
        // get tag values for next sub-document
        let raw_value = et.member_hash(b"VALUE");
        let tags = [
            "FrameRate",
            "FrameCount",
            "VideoFrameRate",
            "VideoFrameCount",
        ];
        for (i, tag) in tags.into_iter().enumerate() {
            if sub_doc == 1 {
                // generate list of available keys for each tag
                let copies = (0..).map(|j| match j {
                    0 => tag.as_bytes().to_vec(),
                    _ => format!("{tag} ({j})").into_bytes(),
                });
                let found = copies.take_while(|key| hget(&raw_value, key).is_defined());
                key_list.push(found.collect());
            }
            // find key for tag in this sub-document
            // (tags 0 and 1 also in RIFF group)
            let grp = format!("Doc{sub_doc}{}", if i < 2 { ":RIFF" } else { "" });
            let key = group_matches(et, grp.as_bytes(), &key_list[i])?;
            val[i] = key.map_or(Scalar::Undef, |key| hget(&raw_value, &key));
        }
        // (Require'd tags)
        if !(val[0].is_defined() && val[1].is_defined()) {
            break;
        }
    }
    Ok(total_duration)
}

/// `ProcessStreamData($et, $dirInfo, $tagTbl)`: a camera maker's data in an
/// AVI stream, identified by its first 4 bytes.
pub(crate) fn process_stream_data(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let start = dir_info.dir_start.unwrap_or(0);
    let size = dir_info.dir_len.unwrap_or(0);
    if size < 4 {
        return Ok(0);
    }
    let tag = substr_bytes(&data_pt.borrow(), start, 4);
    let mut tag_info = get_tag_info(et, table, &tag, None)?.info().cloned();
    if tag_info.is_none() {
        tag_info = get_tag_info(et, table, b"unknown", None)?.info().cloned();
    }
    let Some(tag_info) = tag_info else {
        return Ok(1);
    };
    let data_pos = dir_info.data_pos.unwrap_or(0);
    let subdir = hget(&tag_info, b"SubDirectory");
    if subdir.is_true() {
        let offset = as_offset(&hget(&subdir, b"Start"))?;
        let base_shift = data_pos + start + offset;
        let mut subdir_info = DirInfo {
            data_pt: Some(data_pt),
            data_pos: Some(data_pos - base_shift),
            base: Some(dir_info.base.unwrap_or(0) + base_shift),
            data_len: dir_info.data_len,
            dir_start: Some(start + offset),
            dir_len: Some(size - offset),
            dir_name: Some(hget(&subdir, b"DirName").to_bytes().into_owned()),
            parent: dir_info.dir_name.clone(),
            ..DirInfo::default()
        };
        if offset == 0 {
            // allow processing of 2nd directory at the same address
            let addr = start + dir_info.base.unwrap_or(0) + data_pos;
            hdelete(&et.member_hash(b"PROCESSED"), addr.to_string().as_bytes());
        }
        let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?
            .expect("GetTagTable gives a table or is Unsupported");
        process_directory(et, &mut subdir_info, &sub_table, None)?;
    } else {
        let parms = HandleParms {
            data_pt: Some(data_pt),
            data_pos: Some(data_pos),
            start: Some(start),
            size: Some(size),
            tag_info: Some(tag_info),
            ..HandleParms::default()
        };
        handle_tag(et, table, &tag, None, parms)?;
    }
    Ok(1)
}

/// `ProcessChunks($et, $dirInfo, $tagTbl)`: the chunks in a LIST chunk.
/// (MakeTagInfo is only for the Unknown option, which [`process_riff`]
/// refuses.)
pub(crate) fn process_chunks(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let mut start = dir_info.dir_start.unwrap_or(0);
    let end = start + dir_info.dir_len.unwrap_or(0);
    let base = dir_info.base.unwrap_or(0);
    let mut charset = options_get(et, "CharsetRIFF");
    if !charset.is_true() {
        let code_page = et.member(b"CodePage");
        if code_page.is_true() {
            charset = code_page;
        } else if charset.is_defined() && charset.to_bytes().as_ref() == b"0" {
            charset = Scalar::from("Latin");
        }
    }
    while start + 8 < end {
        let mut tag = substr_bytes(&data_pt.borrow(), start, 4);
        let mut len = get_int(et, &data_pt.borrow(), start + 4, 4)?;
        start += 8;
        if start + len > end {
            warn(et, &[b"Bad ", &tag[..], b" chunk"].concat(), 0)?;
            return Ok(0);
        }
        if tag == b"LIST" && len >= 4 {
            tag.push(b'_');
            tag.extend(substr_bytes(&data_pt.borrow(), start, 4));
            len -= 4;
            start += 4;
        }
        let tag_info = get_tag_info(et, table, &tag, None)?.info().cloned();
        let mut base_shift = 0;
        let mut val = None;
        if let Some(tag_info) = &tag_info {
            let subdir = hget(tag_info, b"SubDirectory");
            if subdir.is_true() {
                // adjust base if necessary (needed for Ricoh maker notes)
                let new_base = hget(&subdir, b"Base");
                if new_base.is_defined() {
                    // different than your average Base eval...
                    // here we use an absolute $start address
                    let start = Scalar::Int(start + base);
                    let done = eval_string(
                        et,
                        EvalSite::RiffBase,
                        &new_base.to_bytes(),
                        Vars::RiffBase { start },
                    )?;
                    base_shift = as_offset(&done.result.unwrap_or_default())? - base;
                }
            } else if !hget(tag_info, b"Binary").is_true() {
                let mut format = hget(tag_info, b"Format");
                if !format.is_true() {
                    format = hget(table, b"FORMAT");
                }
                if format.to_bytes().as_ref() == b"string" {
                    let text = substr_bytes(&data_pt.borrow(), start, len);
                    // remove trailing nulls from strings
                    let (text, _) =
                        substitute(br"\0+$", "", false, &text, &mut |_, _| Ok(Vec::new()))?;
                    // decode if necessary
                    let mut text = Scalar::Str(text);
                    if charset.is_true() {
                        text = decode(et, text, &charset.to_bytes())?;
                    }
                    val = Some(text);
                }
            }
        }
        let parms = HandleParms {
            data_pt: Some(data_pt.clone()),
            data_pos: Some(dir_info.data_pos.unwrap_or(0) - base_shift),
            start: Some(start),
            size: Some(len),
            base: Some(base + base_shift),
            ..HandleParms::default()
        };
        handle_tag(et, table, &tag, val, parms)?;
        len += len & 1; // must account for padding if odd number of bytes
        start += len;
    }
    Ok(1)
}

/// `$$et{DOC_NUM} = ++$$et{DOC_COUNT}`
fn next_document(et: &mut ExifTool) {
    let count = Scalar::Int(et.member(b"DOC_COUNT").to_iv() + 1);
    et.set_member(b"DOC_COUNT", count.clone());
    et.set_member(b"DOC_NUM", count);
}

/// `ProcessRIFF($et, $dirInfo)`: 1, or 0 if this isn't a RIFF file.
pub(crate) fn process_riff(et: &mut ExifTool) -> Result<i64, PerlError> {
    for option in ["Unknown", "Verbose", "Validate", "ExtractEmbedded"] {
        if options_get(et, option).is_true() {
            return unsupported(format!("{option} option on a RIFF file"));
        }
    }
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    let mut base = 0;
    // verify this is a valid RIFF file
    if raf.read(&mut buff, 12) != 12 {
        return Ok(0);
    }
    let rf64 = buff.starts_with(b"RF64");
    // (empty where Perl's is undef)
    let type_;
    if rf64 || buff.starts_with(b"RIFF") {
        type_ = lookup("riffType", &buff[8..]).to_bytes().into_owned();
    } else {
        // minimal support for a few obscure lossless audio formats...
        let mut buf2 = Vec::new();
        if !regex::is_match_at(b"^(LA0[234]|OFR |LPAC|wvpk)", "", &buff)?
            || raf.read(&mut buf2, 1024) == 0
        {
            return Ok(0);
        }
        type_ = lookup("riffType", &buff[..4]).to_bytes().into_owned();
        buff.extend_from_slice(&buf2);
        let Some(m) = regex::find_at(b"WAVE(.{4})?(junk|fmt )", "s", &buff, 0)? else {
            return Ok(0);
        };
        if !raf.seek(m.end as i64 - 4, 0) {
            return Ok(0);
        }
        base = m.end as i64 - 16;
    }
    // ($$raf{NoBuffer} with FastScan: affects only files that can't seek)
    let mime = lookup("riffMimeType", &type_).to_bytes().into_owned();
    let given = |v: &[u8]| (!v.is_empty()).then(|| v.to_vec());
    set_file_type(et, given(&type_).as_deref(), given(&mime).as_deref(), None)?;
    let values = et.member_hash(b"VALUE");
    let file_type = hget(&values, b"FileType");
    if rf64 && file_type.is_true() {
        hset(
            &values,
            b"FileType",
            file_type.concat(&Scalar::from(" (RF64)")),
        );
    }
    et.set_member(b"RIFFStreamType", Scalar::from("")); // initialize stream type
    et.set_member(b"RIFFStreamCodec", Scalar::new_array(Vec::new())); // initialize codec array
    set_byte_order(et, b"II");
    // ($riffEnd is only for Validate)
    let table = get_tag_table(b"Image::ExifTool::RIFF::Main")?.expect("RIFF::Main");
    let fast_scan = options_get(et, "FastScan").is_true();
    let mut pos: i64 = 12;
    let mut err = false;
    //
    // Read chunks in RIFF image
    // ($moviEnd is set only with ExtractEmbedded, so any error ends the loop)
    //
    loop {
        let raf = et.raf.as_mut().expect("open file");
        let num = raf.read(&mut buff, 8);
        if num < 8 {
            err = num != 0;
            break;
        }
        pos += 8;
        let mut tag = buff[..4].to_vec();
        let mut len = i64::from(u32::from_le_bytes([buff[4], buff[5], buff[6], buff[7]]));
        // tweak WEBP type if this is an extended WebP
        if tag == b"VP8X" {
            if type_.is_empty() {
                return unsupported("VP8X chunk in an unknown type of RIFF file (Perl warns)");
            }
            if type_ == b"WEBP" {
                override_file_type(et, b"Extended WEBP", None, Some(b"webp"));
            }
        }
        // special case: construct new tag name from specific LIST type
        if tag == b"LIST" {
            if et.raf.as_mut().expect("open file").read(&mut buff, 4) != 4 {
                err = true;
                break;
            }
            pos += 4;
            tag.push(b'_');
            tag.extend_from_slice(&buff);
            len -= 4; // already read 4 bytes (the LIST type)
        } else if tag == b"data" {
            let data_size = et.member(b"DataSize64");
            if len == 0xffffffff && data_size.is_true() {
                len = as_offset(&data_size)?;
            }
            let total = et.member(b"RIFFDataLen").add(&Scalar::Int(len));
            et.set_member(b"RIFFDataLen", total);
        }
        if len <= 0 {
            if len < 0 {
                warn(et, b"Invalid chunk length", 0)?;
            } else if tag == b"\0\0\0\0" {
                // avoid reading through corupted files filled with nulls because it takes forever
                warn(et, b"Encountered empty null chunk. Processing aborted", 0)?;
            } else {
                continue;
            }
            break;
        }
        // stop when we hit the audio data or AVI index or AVI movie data
        // (only on the FastScan option)
        if fast_scan && matches!(&tag[..], b"data" | b"idx1" | b"LIST_movi") {
            break;
        }
        // RIFF chunks are padded to an even number of bytes
        let len2 = len + (len & 1);
        let known = hget(&table, &tag);
        let is_image_data = et.image_data_hash.is_some() && lookup("isImageData", &tag).is_true();
        if known.is_true() {
            let raf = et.raf.as_mut().expect("open file");
            if (raf.read(&mut buff, len2) as i64) < len {
                err = true;
                break;
            }
            if buff.len() as i64 != len2 {
                let msg = [b"No padding on odd-sized ", &tag[..], b" chunk"].concat();
                warn(et, &msg, 0)?;
            }
            if let Some(hash) = et.image_data_hash.as_mut().filter(|_| is_image_data) {
                hash.update(&buff);
            }
            if hget_hash(&known, b"SetGroups").is_true() {
                return unsupported("RIFF chunk with QuickTime stream data");
            }
            let parms = HandleParms {
                data_pt: Some(new_data_pt(buff.clone())),
                data_pos: Some(0), // (relative to Base)
                start: Some(0),
                size: Some(len),
                base: Some(pos + base),
                ..HandleParms::default()
            };
            let val = Scalar::Str(std::mem::take(&mut buff));
            handle_tag(et, &table, &tag, Some(val), parms)?;
        } else if tag == b"RIFF" {
            // don't read into RIFF chunk (eg. concatenated video file)
            // (skip RIFF type word)
            if et.raf.as_mut().expect("open file").read(&mut buff, 4) != 4 {
                err = true;
                break;
            }
            pos += 4;
            // extract information from remaining file as an embedded file
            next_document(et);
            continue; // (must not increment $pos)
        } else if is_image_data {
            // do hash if required
            if !image_data_hash(et, len2 as u64) {
                let msg = [b"Error reading '", &tag[..], b"' chunk data"].concat();
                warn(et, &msg, 0)?;
            }
        } else if !et.raf.as_mut().expect("open file").seek(len2, 1) {
            // (LargeFileSupport is 1, its default, for a chunk above 2 GB)
            err = true;
            break;
        }
        pos += len2;
    }
    et.delete_member(b"DOC_NUM");
    if err {
        warn(et, b"Error reading RIFF file (corrupted?)", 0)?;
    }
    Ok(1)
}

/// `ref $tagInfo eq 'HASH' and $$tagInfo{$key}`
fn hget_hash(tag_info: &Scalar, key: &[u8]) -> Scalar {
    match tag_info {
        Scalar::HashRef(_) => hget(tag_info, key),
        _ => Scalar::Undef,
    }
}

pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::RIFF::ConvertRIFFDate",
    port: convert_riff_date,
    takes_reader: false,
    one_value: true,
}];
