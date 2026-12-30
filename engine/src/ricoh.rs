//! Ports of subs from `lib/Image/ExifTool/Ricoh.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, found_tag, get_int, get_tag_info, handle_tag, options_get, set_byte_order,
    substr_bytes, truncate_at_null, warn, HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{hget, hset, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(why: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// `ProcessRicohText($et, $dirInfo, $tagTablePtr)`: text-based maker notes.
pub(crate) fn process_ricoh_text(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    if options_get(et, "Unknown").is_true() {
        // (Perl adds the tags it doesn't know to the table)
        return unsupported("unknown Ricoh text tags");
    }
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => dir_info.data_len.expect("DataLen") - dir_start,
    };

    let data = substr_bytes(&data, dir_start, dir_len);
    if data.starts_with(b"\0") {
        return Ok(1); // blank Ricoh maker notes
    }
    // validate text maker notes
    if !(data.starts_with(b"Rev") || data.starts_with(b"Rv")) {
        warn(et, b"Bad Ricoh maker notes", 0)?;
        return Ok(0);
    }
    for m in regex::find_all(br"([A-Z][a-z]{1,2})([0-9A-F]+);", "s", &data)? {
        let (tag, val) = (group(&data, &m, 1), group(&data, &m, 2));
        if let Some(tag_info) = get_tag_info(et, table, &tag.to_bytes(), None)?.info() {
            found_tag(et, tag_info, val, &[])?;
        }
    }
    Ok(1)
}

/// ProcessRicohRMETA's codes from a "BARCODE" block: each is its length, a
/// comma and its text.
fn barcodes(data: &[u8]) -> Result<Vec<Scalar>, PerlError> {
    let mut val = substr_bytes(data, 20, data.len() as i64);
    truncate_at_null(&mut val);
    let mut delete = |_: &[u8], _: &perl::Match| Ok(Vec::new());
    (val, _) = substitute(br"^BARCODE\w+,\d{2},", "", false, &val, &mut delete)?;
    let mut codes = Vec::new();
    while let Some(m) = regex::find_at(br"(\d+),", "", &val, 0)? {
        let length = group(&val, &m, 1);
        val.drain(m.start..m.end);
        if Scalar::Int(val.len() as i64).num_lt(&length) {
            break;
        }
        let length = length.to_iv() as usize;
        codes.push(Scalar::Str(val[..length].to_vec()));
        if val.len() <= length {
            break;
        }
        val.drain(..=length);
    }
    Ok(codes)
}

/// `ProcessRicohRMETA($et, $dirInfo, $tagTablePtr)`: the APP5 "RMETA"
/// segment. The tags it adds to the table, and the values it adds to their
/// PrintConv, stay for the rest of the session.
pub(crate) fn process_ricoh_rmeta(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option (VerboseDir)");
    }
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.expect("DirStart");
    let data_len = data.len() as i64;
    let dir_len = data_len - dir_start;
    if dir_len < 20 {
        warn(et, b"Truncated Ricoh RMETA data", 1)?;
        return Ok(0);
    }
    let mut byte_order = substr_bytes(&data, dir_start, 2);
    if byte_order == b"\0\0" {
        if !et.byte_order_set {
            return unsupported("Ricoh RMETA data in the byte order of an earlier file");
        }
        byte_order = et.byte_order.to_vec(); // (same order as container)
    }
    if !set_byte_order(et, &byte_order) {
        warn(et, b"Bad Ricoh RMETA data", 1)?;
        return Ok(0);
    }
    // get the RMETA segment number
    let rmeta_num = get_int(et, &data, dir_start + 4, 2)?;
    if rmeta_num != 0 {
        // not sure how to recognize audio, so do it by checking for "RIFF" header
        // and assume all subsequent RMETA segments are part of the audio data
        // (Perl also tests here for fewer than 14 bytes, which it did above)
        if data[20..].starts_with(b"BARCODE") {
            let codes = barcodes(&data)?;
            if !codes.is_empty() {
                let parms = HandleParms::default();
                handle_tag(
                    et,
                    table,
                    b"_barcode",
                    Some(Scalar::new_array(codes)),
                    parms,
                )?;
            }
            return Ok(1);
        } else if data[18..].starts_with(b"ASCII") {
            // (ignore barcode tag names for now)
            return Ok(1);
        }
        let audio_len = get_int(et, &data, dir_start + 12, 2)?;
        if audio_len + 14 > dir_len {
            warn(et, b"Truncated Ricoh RMETA audio data", 1)?;
            return Ok(0);
        }
        let buff = substr_bytes(&data, dir_start + 14, audio_len);
        let sound_file = hget(&et.member(b"VALUE"), b"SoundFile");
        if buff.starts_with(b"RIFF") {
            let audio = Scalar::new_scalar_ref(Scalar::Str(buff));
            handle_tag(et, table, b"_audio", Some(audio), HandleParms::default())?;
        } else if sound_file.is_true() {
            let Scalar::ScalarRef(audio) = &sound_file else {
                return unsupported("a SoundFile that isn't a scalar reference (Perl dies)");
            };
            let joined = audio.borrow().concat(&Scalar::Str(buff));
            *audio.borrow_mut() = joined;
        } else {
            warn(et, b"Unknown Ricoh RMETA type", 1)?;
            return Ok(0);
        }
        return Ok(1);
    }
    // decode standard RMETA tag directory
    let (mut tags, mut vals, mut nums) = (Vec::new(), Vec::new(), Vec::new());
    let mut pos = dir_start + get_int(et, &data, dir_start + 8, 2)?;
    if pos + 2 > data_len {
        return unsupported("Ricoh RMETA directory outside the segment (Perl warns or dies)");
    }
    let num_entries = get_int(et, &data, pos, 2)?;
    if num_entries > 100 {
        warn(et, b"Bad RMETA entry count", 0)?;
        return Ok(0);
    }
    pos += 10; // start of first RMETA section
               // loop through RMETA sections
    while pos <= data_len - 4 {
        let type_ = get_int(et, &data, pos, 2)?;
        let mut size = get_int(et, &data, pos + 2, 2)?;
        if size == 0 {
            break;
        }
        pos += 4;
        size -= 2;
        if size < 0 || pos + size > data_len {
            warn(et, b"Corrupted Ricoh RMETA data", 1)?;
            break;
        }
        let dat = Scalar::Str(substr_bytes(&data, pos, size));
        match type_ {
            // section 1: tag names
            1 => tags = regex::split(br"\0", "", &dat, num_entries + 1)?,
            // section 2/18: string values (G800 uses type 18)
            // (assume "ASCII\0" encoding since others never seen)
            2 | 18 => vals = regex::split(br"\0", "", &dat, num_entries + 1)?,
            // section 3: numerical values
            3 => {
                if size < num_entries * 2 {
                    warn(et, b"Truncated RMETA section 3", 0)?;
                } else {
                    // save the numerical tag values
                    // (0=empty, 0xffff=text input, otherwise menu item number)
                    let order = if byte_order == b"MM" { 'n' } else { 'v' };
                    let template = format!("{order}{num_entries}");
                    nums = perl::unpack(template.as_bytes(), &dat.to_bytes())?;
                }
            }
            16 => {}
            _ => {
                let msg = format!("Unrecognized RMETA section (type {type_}, len {size})");
                warn(et, msg.as_bytes(), 0)?;
            }
        }
        pos += size;
    }
    if tags.is_empty() && vals.is_empty() {
        return Ok(1);
    }
    // find next tag in null-delimited list
    for i in 0..num_entries as usize {
        let tag = tags
            .get(i)
            .map(|t| t.to_bytes().into_owned())
            .unwrap_or_default();
        let val = vals
            .get(i)
            .map(|v| v.to_bytes().into_owned())
            .unwrap_or_default();
        if tag.is_empty() && val.is_empty() {
            continue; // (skip empty entries)
        }
        let mut upper =
            |s: &[u8], m: &perl::Match| Ok(group(s, m, 1).to_bytes().to_ascii_uppercase());
        // capitalize all words
        let (name, _) = substitute(br"\b([a-z])", "s", true, &tag, &mut upper)?;
        // remove special characters
        let (mut name, _) = substitute(br" (\w)", "", true, &name, &mut upper)?;
        if name.is_empty() {
            name = b"RMETA_Unknown".to_vec();
        }
        let tag_info = match get_tag_info(et, table, &tag, None)?.info() {
            Some(tag_info) => {
                // make sure print conversion is defined
                if !matches!(hget(tag_info, b"PrintConv"), Scalar::HashRef(_)) {
                    hset(tag_info, b"PrintConv", Scalar::new_hash(PerlHash::new()));
                }
                tag_info.clone()
            }
            None => {
                // create tagInfo hash
                let tag_info = PerlHash::from([
                    (b"Name".to_vec(), Scalar::Str(name)),
                    (b"PrintConv".to_vec(), Scalar::new_hash(PerlHash::new())),
                ]);
                add_tag_to_table(table, &tag, Scalar::new_hash(tag_info), false)?
            }
        };
        // use string value directly if no numerical value
        let num = nums
            .get(i)
            .cloned()
            .unwrap_or_else(|| Scalar::Str(val.clone()));
        // add conversion for this value (replacing any existing entry)
        let conversion = if val.is_empty() {
            num.clone()
        } else {
            Scalar::Str(val)
        };
        hset(&hget(&tag_info, b"PrintConv"), &num.to_bytes(), conversion);
        found_tag(et, &tag_info, num, &[])?;
    }
    Ok(1)
}
