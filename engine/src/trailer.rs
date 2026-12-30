//! Ports of subs from `lib/Image/ExifTool/Trailer.pm`.

use crate::exiftool::{
    get_tag_table, handle_tag, options_get, require_module, the_raf, warn, HandleParms,
};
use crate::expr::port::substitute;
use crate::import::read_json_object;
use crate::perl::{looks_like_number, PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{aitems, depends_on_hash_order, hget, new_data_pt, DirInfo, ExifTool};
use crate::regex;

/// `ProcessVivo($et, $dirInfo)`, reading: the trailer that ends
/// `$$dirInfo{Offset}` bytes before the end of the file. Its footer doesn't
/// say how long it is, so this returns -1 without `scan`
/// (`$$dirInfo{ScanForTrailer}`), and then looks for its start from
/// TrailerStart on. Returns 0 for no trailer, or 1. Sets DataPos and DirLen.
/// `data` is the `$raf` that isn't `$$self{RAF}`, if any.
pub(crate) fn process_vivo(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
    scan: bool,
) -> Result<i64, PerlError> {
    // return now unless we are at a position to scan for the trailer
    // (must scan because the trailer footer doesn't indicate the trailer length)
    if !scan {
        return Ok(-1);
    }
    let pos = et.member(b"TrailerStart");
    if !pos.is_true() {
        return Ok(0);
    }
    let mut pos = pos.to_iv();
    let mut len = et.member(b"FileEnd").to_iv() - pos - dir_info.offset.unwrap_or(0);
    let raf = the_raf(et, data);
    if !raf.seek(pos, 0) {
        return Ok(0);
    }
    let mut buff = Vec::new();
    if !(len > 0
        && len < 10_000_000
        && raf.read(&mut buff, len) as i64 == len
        // validate footer
        && regex::is_match(r"/\xff{4}\x1b\*9HWfu\x84\x93\xa2\xb1$/", &buff)?)
    {
        return Ok(0);
    }
    // find start
    let Some(found) = regex::find(r#"/(streamdata|vivo\{")/"#, &buff)? else {
        return Ok(0);
    };
    let start = found.start;
    if start != 0 {
        pos += start as i64;
        len -= start as i64;
        buff.drain(..start);
    }
    // set trailer position and length
    dir_info.data_pos = Some(pos);
    dir_info.dir_len = Some(len);

    no_dump(et)?;
    let table = get_tag_table(b"Image::ExifTool::Trailer::Vivo")?.expect("Trailer::Vivo");
    let mut at = 0; // (pos($buff): a search that fails sets it back to 0)
    if regex::is_match(r"/^streamdata\xff\xd8\xff/", &buff)? {
        if let Some(m) = regex::find(r"/\xff\xd9stream(info|coun)/", &buff)? {
            at = m.end;
            let image = Scalar::from(&buff[10..at - 10]);
            handle_tag(et, &table, b"HDRImage", Some(image), HandleParms::default())?;
        }
    }
    // continue looking for Vivo JSON data
    if let Some(m) = regex::find_at(br#"vivo\{""#, "", &buff, at)? {
        let json_start = m.end - 2;
        if let Some(m) = regex::find_at(br"\}\0", "", &buff, m.end)? {
            let json = Scalar::from(&buff[json_start..m.end - 1]);
            handle_tag(et, &table, b"JSONInfo", Some(json), HandleParms::default())?;
        }
    }
    Ok(1)
}

/// `ProcessOnePlus($et, $dirInfo)`, reading: the trailer that ends
/// `$$dirInfo{Offset}` bytes before the end of the file. Returns -1 without
/// `scan` (`$$dirInfo{ScanForTrailer}`), as ProcessVivo does, 0 without a
/// TrailerStart or a footer to read, or 1. Sets DataPos, and DirLen to 0 for a trailer it can't
/// read. `data` is the `$raf` that isn't `$$self{RAF}`, if any.
pub(crate) fn process_one_plus(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
    scan: bool,
) -> Result<i64, PerlError> {
    // return now unless we are at a position to scan for the trailer
    // (must scan because the trailer footer doesn't indicate the entire trailer length)
    if !scan {
        return Ok(-1);
    }
    let start = et.member(b"TrailerStart");
    if !start.is_true() {
        return Ok(0);
    }
    let start = start.to_iv();
    let (mut buff, mut buf2) = (Vec::new(), Vec::new());
    let raf = the_raf(et, data);
    if !(raf.seek(-8 - dir_info.offset.unwrap_or(0), 2) && raf.read(&mut buff, 8) == 8) {
        return Ok(0);
    }
    let end = raf.tell() as i64; // (same as FileEnd - Offset)

    no_dump(et)?;
    let table = get_tag_table(b"Image::ExifTool::Trailer::OnePlus")?.expect("Trailer::OnePlus");
    let mut trail_len = 0;
    // (without /s, a length with a newline in its low three bytes doesn't match)
    if regex::is_match(r"/^jxrs...\0$/", &buff)? {
        let jlen = i64::from(u32::from_le_bytes(buff[4..].try_into().expect("4 bytes")));
        let raf = the_raf(et, data);
        if jlen < end - start
            && jlen > 8
            && raf.seek(end - jlen, 0)
            && raf.read(&mut buff, jlen - 8) as i64 == jlen - 8
        {
            // remove trailing null(s)
            let (json, _) = substitute(br"\0+$", "", false, &buff, &mut |_, _| Ok(Vec::new()))?;
            require_module("Image::ExifTool::Import")?;
            let list = read_json_object(&json)?;
            let json = Some(Scalar::Str(json));
            if list.ref_type() == Some("ARRAY") {
                let list = aitems(&list);
                let mut max_off = 0;
                for item in &list {
                    max_off = max_off.max(number(item, b"offset")?);
                }
                trail_len = max_off + jlen;
                handle_tag(et, &table, b"JSONInfo", json, HandleParms::default())?;
                for item in &list {
                    let [off, name, len] =
                        [&b"offset"[..], b"name", b"length"].map(|key| hget(item, key));
                    if !(off.is_true() && name.is_true() && len.is_true()) {
                        continue;
                    }
                    let (off, len) = (number(item, b"offset")?, number(item, b"length")?);
                    if len >= 1 << 32 && len & 0xf800_0000 == 0 {
                        // (Read's test for a large size misses these: Perl
                        //  allocates it all, and dies if it can't)
                        return Err(PerlError::Unsupported(
                            "OnePlus length: more than Perl may have memory for".into(),
                        ));
                    }
                    let pos = end - jlen - off;
                    let raf = the_raf(et, data);
                    if raf.seek(pos, 0) && raf.read(&mut buf2, len) as i64 == len {
                        let parms = HandleParms {
                            data_pos: Some(pos),
                            data_pt: Some(new_data_pt(buf2.clone())),
                            ..HandleParms::default()
                        };
                        let val = Some(Scalar::Str(buf2.clone()));
                        handle_tag(et, &table, &name.to_bytes(), val, parms)?;
                    }
                }
            } else {
                handle_tag(et, &table, b"JSONInfo", json, HandleParms::default())?;
                warn(et, b"Error parsing OnePlus JSON information", 0)?;
            }
        }
    }
    dir_info.data_pos = Some(end - trail_len);
    dir_info.dir_len = Some(trail_len);
    Ok(1)
}

/// `$$item{$key}` as a number, 0 if it is false. Perl dies for an item that
/// isn't a hash and warns on stderr for text that isn't a number. A position
/// that isn't whole, or has more than 53 bits, isn't ported.
fn number(item: &Scalar, key: &[u8]) -> Result<i64, PerlError> {
    let unsupported = |why: &str| {
        let key = String::from_utf8_lossy(key);
        Err(PerlError::Unsupported(format!("OnePlus {key}: {why}")))
    };
    if item.ref_type() != Some("HASH") {
        return unsupported("not in a JSON object (Perl dies)");
    }
    let val = hget(item, key);
    if !val.is_true() {
        return Ok(0);
    }
    let Scalar::Str(text) = &val else {
        return unsupported("the address of a Perl reference");
    };
    if !looks_like_number(text) {
        return unsupported("not a number (a Perl warning)");
    }
    let n = val.to_nv();
    if !(n.fract() == 0.0 && n.abs() < (1_i64 << 53) as f64) {
        return unsupported("not a position in a file");
    }
    Ok(n as i64)
}

/// `$et->DumpTrailer($dirInfo)`, which only these options ask for.
fn no_dump(et: &ExifTool) -> Result<(), PerlError> {
    if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
        return Err(PerlError::Unsupported("DumpTrailer".into()));
    }
    Ok(())
}

/// ProcessJPEG's scan of the EXIF segment of a Vivo phone for HiddenData.
pub(crate) fn vivo_hidden_data(et: &mut ExifTool, segment: &[u8]) -> Result<(), PerlError> {
    // (stored as UserComment by some models)
    let comment = hget(&et.member(b"VALUE"), b"UserComment");
    if comment.is_true() && regex::is_match("/^filter:/", &comment.to_bytes())? {
        return Ok(());
    }
    if let Some(m) = regex::find(r"/(filter: .*?; \n)\0/s", segment)? {
        let data = regex::group(segment, &m, 1)
            .expect("always matches")
            .to_vec();
        let table = get_tag_table(b"Image::ExifTool::Trailer::Vivo")?.expect("Trailer::Vivo");
        let data = Some(Scalar::Str(data));
        handle_tag(et, &table, b"HiddenData", data, HandleParms::default())?;
    }
    Ok(())
}

/// `ProcessGoogle($et, $dirInfo)` for the Struct option's value 1, which every
/// ported command has. This sub reads the trailer with lists of the Container
/// Items' fields, and with that option ProcessXMP makes none (`NO_LIST`) and
/// RestoreStruct deletes the fields' tags. So it finds no trailer and returns
/// 0. With the lists, it is Unsupported.
pub(crate) fn process_google(et: &mut ExifTool) -> Result<i64, PerlError> {
    let info = et.member(b"VALUE");
    // (HDR+ text can only replace a list with one value, not make one)
    let both_lists = |tag: &[u8], mime: &[u8]| {
        [tag, mime].iter().all(|name| {
            matches!(hget(&info, name), Scalar::ArrayRef(_)) || depends_on_hash_order(name)
        })
    };
    if both_lists(b"DirectoryItemSemantic", b"DirectoryItemMime")
        || both_lists(
            b"ContainerDirectoryItemDataURI",
            b"ContainerDirectoryItemMime",
        )
    {
        return Err(PerlError::Unsupported("Google trailer".into()));
    }
    et.delete_member(b"ProcessGoogleTrailer");
    Ok(0)
}
