//! Ports of subs from `lib/Image/ExifTool/Trailer.pm`.

use crate::exiftool::{get_tag_table, handle_tag, options_get, the_raf, HandleParms};
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{depends_on_hash_order, hget, DirInfo, ExifTool};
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
