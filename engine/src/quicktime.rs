//! Ports of subs from `lib/Image/ExifTool/QuickTime.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, decode, found_tag, get_group, get_int, get_tag_info, get_tag_table,
    handle_tag, is_utf8, override_file_type, process_binary_data, process_directory, read_value,
    require_module, same_table, set_byte_order, set_file_type, set_group, the_raf, warn, Found,
    HandleParms,
};
use crate::expr::{EvalSite, Vars};
use crate::item_list::{data_atoms, triplet_tag};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::quicktime_stream::{parse_tag, process_samples, scan_media_data};
use crate::random_access::RandomAccess;
use crate::reader::{
    aitems, apush, as_offset, eval_string, hdelete, hget, hhash, hkeys, hset, needs_known_tables,
    new_data_pt, package_var, DirInfo, ExifTool,
};
use crate::regex;
use crate::writer::{get_lang_info, image_data_hash};

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

pub(crate) fn s(text: &str) -> Scalar {
    Scalar::from(text)
}

/// A hash of QuickTime.pm, such as `my %ftypLookup` or `%eeBox`.
pub(crate) fn qt_var(id: &str) -> Result<Scalar, PerlError> {
    let (my, name) = match id.strip_prefix("my ") {
        Some(name) => ("my ", name),
        None => ("", id),
    };
    package_var(&format!("{my}%Image::ExifTool::QuickTime::{}", &name[1..]))
}

/// `$$hash{$outer}{$inner}`, undef when either is absent.
pub(crate) fn hget2(hash: &Scalar, outer: &[u8], inner: &[u8]) -> Scalar {
    hget(&hget(hash, outer), inner)
}

/// `GetRotationAngle($rotMatrix)`: the clockwise angle of a
/// MatrixStructure, in degrees.
fn get_rotation_angle(matrix: &Scalar) -> Result<Scalar, PerlError> {
    let a = perl::split_awk(matrix, 0);
    let (Some(a0), Some(a1)) = (a.first(), a.get(1)) else {
        return unsupported("MatrixStructure of fewer than 2 numbers (a warning on stderr)");
    };
    let zero = Scalar::Int(0);
    if a0.num_eq(&zero) && a1.num_eq(&zero) {
        return Ok(Scalar::Undef);
    }
    // calculate the rotation angle (assume uniform rotation)
    #[allow(clippy::approx_constant)]
    let pi = Scalar::Float(3.14159);
    let mut angle = perl::atan2(a1, a0).mul(&Scalar::Int(180)).div(&pi)?;
    if angle.num_lt(&zero) {
        angle = angle.add(&Scalar::Int(360));
    }
    angle
        .mul(&Scalar::Int(1000))
        .add(&Scalar::Float(0.5))
        .int()
        .div(&Scalar::Int(1000))
}

/// `CalcRotation($et)`: the rotation of the first video track, or undef.
pub(crate) fn calc_rotation(et: &mut ExifTool) -> Result<Scalar, PerlError> {
    let value = et.member(b"VALUE");
    // get the video track family 1 group (eg. "Track1");
    let mut track = Scalar::Undef;
    for i in 0.. {
        let tag = crate::exiftool::copy_key("HandlerType", i);
        let handler = hget(&value, &tag);
        if !handler.is_true() {
            break;
        }
        if handler.to_bytes().as_ref() == b"vide" {
            track = get_group(et, &tag, Some(1))?;
            break;
        }
    }
    if !track.is_true() {
        return Ok(Scalar::Undef);
    }
    // get the video track matrix
    for i in 0.. {
        let tag = crate::exiftool::copy_key("MatrixStructure", i);
        let matrix = hget(&value, &tag);
        if !matrix.is_true() {
            break;
        }
        if get_group(et, &tag, Some(1))?.str_eq(&track) {
            return get_rotation_angle(&matrix);
        }
    }
    Ok(Scalar::Undef)
}

/// `GetVarInt($dataPt, $pos, $n, $default)`: an integer of `n` bytes (0, 4
/// or 8) at `pos`, which moves past it; undef past the end of the data or
/// for another size.
fn get_var_int(
    et: &ExifTool,
    data: &[u8],
    pos: &mut i64,
    n: i64,
    default: i64,
) -> Result<Scalar, PerlError> {
    let start = *pos;
    *pos = start + n; // update current position
    if start + n > data.len() as i64 {
        return Ok(Scalar::Undef);
    }
    match n {
        0 => Ok(Scalar::Int(default)),
        4 => Ok(Scalar::Int(get_int(et, data, start, 4)?)),
        8 => crate::exiftool::get64(et, data, start, false),
        _ => Ok(Scalar::Undef),
    }
}

/// `GetString($dataPt, $pos)`: the null-terminated string at `pos`, which
/// moves past it.
fn get_string(data: &[u8], pos: &mut i64) -> Scalar {
    let rest = data.get(*pos as usize..).unwrap_or_default();
    let len = rest.iter().position(|&b| b == 0);
    *pos += len.map_or(rest.len(), |n| n + 1) as i64;
    Scalar::from(&rest[..len.unwrap_or(rest.len())])
}

/// `UnpackLang($lang, $noDef)`: the 3 letters of a packed ISO 639-2 code, or
/// `None` for no language and, unless `no_def`, for the default language.
pub(crate) fn unpack_lang(lang: usize, no_def: bool) -> Option<Vec<u8>> {
    if lang == 0 {
        return None;
    }
    // language code is packed in 5-bit characters
    let code = [10, 5, 0].map(|shift| ((lang >> shift) & 0x1f) as u8 + 0x60);
    // validate language code
    if !code.iter().all(u8::is_ascii_lowercase) {
        return Some(b"err".to_vec()); // invalid language code
    }
    // treat 'eng' or 'und' as the default language
    if !no_def && (code == *b"und" || code == *b"eng") {
        return None;
    }
    Some(code.to_vec())
}

/// `GetLangCode($lang, $ctry)`: the language code of a `data` atom, with its
/// country; `None` for the default language.
pub(crate) fn get_lang_code(lang: u16, ctry: u16) -> Option<Vec<u8>> {
    // ignore country ('ctry') and language lists ('lang') for now
    let lang = if lang <= 255 { 0 } else { usize::from(lang) };
    let lang_code = unpack_lang(lang, false);
    // add country code if specified
    // unpack as ISO 3166-1
    let country = ctry.to_be_bytes();
    // treat 'ZZ' like a default country (see ref 12)
    if country == *b"ZZ" || !country.iter().all(u8::is_ascii_uppercase) {
        return lang_code;
    }
    let mut code = lang_code
        .or_else(|| unpack_lang(lang, true))
        .unwrap_or_else(|| b"und".to_vec());
    code.push(b'-');
    code.extend(country);
    Some(code)
}

/// `GetLangInfoQT($et, $tagInfo, $langCode)`: the tag information for one
/// language of a tag, whose name is remembered for the default-language
/// tags.
pub(crate) fn get_lang_info_qt(
    et: &mut ExifTool,
    info: &Scalar,
    code: &[u8],
) -> Result<Scalar, PerlError> {
    let lang_info = get_lang_info(info, code)?;
    if !et.member(b"QTLang").is_true() {
        et.set_member(b"QTLang", Scalar::new_array(Vec::new()));
    }
    apush(&et.member(b"QTLang"), hget(&lang_info, b"Name"));
    Ok(lang_info)
}

/// `PrintableTagID($tag, 2)`: the tag with `\x` escapes for characters other
/// than letters, digits, `-` and `_`.
fn printable_tag_id(tag: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for b in tag {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') {
            out.push(*b);
        } else {
            out.extend(format!("\\x{b:02x}").bytes());
        }
    }
    out
}

/// `PrintableTagID($tag, 1)`: the tag with characters other than letters,
/// digits, `-` and `_` as `x` and 2 hex digits, or its first 4 bytes in
/// hexadecimal if there are more than 2 of them.
fn printable_tag_name(tag: &[u8]) -> Vec<u8> {
    let printable = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    if tag.iter().filter(|b| !printable(b)).count() > 2 {
        let all = hex(&tag[..4]);
        return format!("0x{}", all.strip_prefix("0000").unwrap_or(&all)).into_bytes();
    }
    let mut out = Vec::new();
    for b in tag {
        if printable(b) {
            out.push(*b);
        } else {
            out.extend(format!("x{b:02x}").bytes());
        }
    }
    out
}

/// The key of an item ID in `$$et{ItemInfo}`.
fn item_key(id: i64) -> Vec<u8> {
    id.to_string().into_bytes()
}

/// `ParseItemLocation($val, $et)`: where the data of each item is (`iloc`).
/// Returns undef in Perl.
pub(crate) fn parse_item_location(et: &mut ExifTool, val: &[u8]) -> Result<(), PerlError> {
    let items = et.member_hash(b"ItemInfo");
    let len = val.len() as i64;
    if len < 8 {
        return Ok(());
    }
    let ver = get_int(et, val, 0, 1)?;
    let siz = get_int(et, val, 4, 2)?;
    let noff = siz >> 12;
    let nlen = (siz >> 8) & 0x0f;
    let nbas = (siz >> 4) & 0x0f;
    let nind = siz & 0x0f;
    let num;
    let mut pos;
    if ver < 2 {
        num = get_int(et, val, 6, 2)?;
        pos = 8;
    } else {
        if len < 10 {
            return Ok(());
        }
        num = get_int(et, val, 6, 4)?;
        pos = 10;
    }
    let id_size = if ver < 2 { 2 } else { 4 };
    for _ in 0..num {
        if pos + id_size > len {
            return Ok(());
        }
        let id = item_key(get_int(et, val, pos, id_size as usize)?);
        pos += id_size;
        if ver == 1 || ver == 2 {
            if pos + 2 > len {
                return Ok(());
            }
            let method = get_int(et, val, pos, 2)? & 0x0f;
            hset(
                &hhash(&items, &id),
                b"ConstructionMethod",
                Scalar::Int(method),
            );
            pos += 2;
        }
        if pos + 2 > len {
            return Ok(());
        }
        let index = get_int(et, val, pos, 2)?;
        let item = hhash(&items, &id);
        hset(&item, b"DataReferenceIndex", Scalar::Int(index));
        pos += 2;
        let base = get_var_int(et, val, &mut pos, nbas, 0)?;
        hset(&item, b"BaseOffset", base);
        if pos + 2 > len {
            return Ok(());
        }
        let ext_num = get_int(et, val, pos, 2)?;
        pos += 2;
        let mut extents = Vec::new();
        for _ in 0..ext_num {
            let mut extent_index = Scalar::Undef;
            if ver == 1 || ver == 2 {
                extent_index = get_var_int(et, val, &mut pos, nind, 1)?;
            }
            let extent_offset = get_var_int(et, val, &mut pos, noff, 0)?;
            let extent_length = get_var_int(et, val, &mut pos, nlen, 0)?;
            if !extent_length.is_defined() {
                return Ok(());
            }
            // (the writer's two other elements are left out)
            extents.push(Scalar::new_array(vec![
                extent_index,
                extent_offset,
                extent_length,
            ]));
        }
        // save item location information keyed on 1-based item ID:
        hset(&item, b"Extents", Scalar::new_array(extents));
    }
    Ok(())
}

/// `ParseContentDescribes($val, $et)`: which items an item refers to
/// (`cdsc` and `dimg`). Returns undef in Perl.
pub(crate) fn parse_content_describes(et: &mut ExifTool, val: &[u8]) -> Result<(), PerlError> {
    let long = et.member(b"ItemRefVersion").is_true();
    if val.len() < if long { 10 } else { 6 } {
        return Ok(());
    }
    let template: &[u8] = if long { b"NnN*" } else { b"nnn*" };
    let mut values = perl::unpack(template, val)?;
    let mut to = values.split_off(2);
    let (id, count) = (&values[0], &values[1]);
    let found = Scalar::Int(to.len() as i64);
    if count.num_gt(&found) {
        warn(et, b"Missing values in ContentDescribes box", 0)?;
    } else if count.num_lt(&found) {
        warn(et, b"Ignored extra values in ContentDescribes box", 1)?;
        to = vec![count.clone()]; // (as Perl has it: the count, not the first values)
    }
    // add all referenced item ID's to a "RefersTo" lookup
    let items = et.member_hash(b"ItemInfo");
    let refers_to = hhash(&hhash(&items, &id.to_bytes()), b"RefersTo");
    for item in to {
        hset(&refers_to, &item.to_bytes(), Scalar::Int(1));
    }
    Ok(())
}

/// `ParseItemInfoEntry($val, $et)`: the type of an item (`infe`). Returns
/// undef in Perl.
pub(crate) fn parse_item_info_entry(et: &mut ExifTool, val: &[u8]) -> Result<(), PerlError> {
    let items = et.member_hash(b"ItemInfo");
    let len = val.len() as i64;
    if len < 4 {
        return Ok(());
    }
    let ver = get_int(et, val, 0, 1)?;
    let mut pos = 4;
    if pos + 4 > len {
        return Ok(());
    }
    let id;
    if ver == 0 || ver == 1 {
        id = get_int(et, val, pos, 2)?;
        let item = hhash(&items, &item_key(id));
        let protection = get_int(et, val, pos + 2, 2)?;
        hset(&item, b"ProtectionIndex", Scalar::Int(protection));
        pos += 4;
        for name in [&b"Name"[..], b"ContentType", b"ContentEncoding"] {
            hset(&item, name, get_string(val, &mut pos));
        }
    } else {
        if ver == 2 {
            id = get_int(et, val, pos, 2)?;
            pos += 2;
        } else if ver == 3 {
            id = get_int(et, val, pos, 4)?;
            pos += 4;
        } else if pos + 6 > len {
            return Ok(());
        } else {
            return unsupported(format!(
                "item information entry version {ver} (a warning on stderr)"
            ));
        }
        if pos + 6 > len {
            return Ok(());
        }
        let item = hhash(&items, &item_key(id));
        let protection = get_int(et, val, pos, 2)?;
        hset(&item, b"ProtectionIndex", Scalar::Int(protection));
        let type_ = val[pos as usize + 2..pos as usize + 6].to_vec();
        hset(&item, b"Type", Scalar::Str(type_.clone()));
        pos += 6;
        hset(&item, b"Name", get_string(val, &mut pos));
        if type_ == b"mime" {
            hset(&item, b"ContentType", get_string(val, &mut pos));
            hset(&item, b"ContentEncoding", get_string(val, &mut pos));
        } else if type_ == b"uri " {
            hset(&item, b"URI", get_string(val, &mut pos));
        }
    }
    let last = et.member(b"LastItemID");
    if !last.is_defined() {
        return unsupported("infe before LastItemID is set (a warning on stderr)");
    }
    if !Scalar::Int(id).num_gt(&last) {
        warn(et, b"Item info entries are out of order", 0)?;
    }
    et.set_member(b"LastItemID", Scalar::Int(id));
    Ok(())
}

/// `ParseItemPropAssoc($val, $et)`: which properties each item has
/// (`ipma`). Returns undef in Perl.
pub(crate) fn parse_item_prop_assoc(et: &mut ExifTool, val: &[u8]) -> Result<(), PerlError> {
    let items = et.member_hash(b"ItemInfo");
    let len = val.len() as i64;
    if len < 8 {
        return Ok(());
    }
    let ver = get_int(et, val, 0, 1)?;
    let flg = get_int(et, val, 0, 4)?;
    let num = get_int(et, val, 4, 4)?;
    let mut pos = 8;
    let mut last_id = -1;
    let id_size = if ver == 0 { 2 } else { 4 };
    for _ in 0..num {
        if pos + id_size + 1 > len {
            return Ok(());
        }
        let id = get_int(et, val, pos, id_size as usize)?;
        pos += id_size;
        let n = get_int(et, val, pos, 1)?;
        pos += 1;
        let size = if flg & 1 != 0 { 2 } else { 1 };
        if pos + n * size > len {
            return Ok(());
        }
        let top = 0x80 << (8 * (size - 1));
        let (mut association, mut essential) = (Vec::new(), Vec::new());
        for j in 0..n {
            let tmp = get_int(et, val, pos + j * size, size as usize)?;
            association.push(Scalar::Int(tmp & (top - 1)));
            essential.push(Scalar::Int(i64::from(tmp & top != 0)));
        }
        pos += n * size;
        let item = hhash(&items, &item_key(id));
        hset(&item, b"Association", Scalar::new_array(association));
        hset(&item, b"Essential", Scalar::new_array(essential));
        // (according to ISO/IEC 23008-12, these entries must be sorted by item ID)
        if id <= last_id {
            warn(et, b"Item property association entries are out of order", 0)?;
        }
        last_id = id;
    }
    Ok(())
}

/// `sort { $a <=> $b } keys %$items`
fn sorted_ids(items: &Scalar) -> Vec<Vec<u8>> {
    let mut ids = hkeys(items);
    ids.sort_by_key(|id| Scalar::from(&id[..]).to_iv());
    ids
}

/// `HandleItemInfo($et)`: read the metadata items of a HEIF file, then its
/// item properties.
fn handle_item_info(et: &mut ExifTool) -> Result<(), PerlError> {
    let items = et.member(b"ItemInfo");
    // extract information from EXIF/XMP metadata items
    if items.is_true() && et.raf.is_some() {
        apush(&et.member(b"PATH"), s("ItemInformation"));
        let cur_pos = et.raf.as_ref().expect("open file").tell() as i64;
        let primary = et.member(b"PrimaryItem");
        for id in sorted_ids(&items) {
            handle_item(et, &items, &id, &primary)?;
        }
        // seek back to original position
        if !et.raf.as_mut().expect("open file").seek(cur_pos, 0) {
            warn(et, b"Seek error", 0)?;
        }
        if let Scalar::ArrayRef(path) = &et.member(b"PATH") {
            path.borrow_mut().pop();
        }
    }
    // process the item properties now that we should know their associations and document numbers
    if let Some((mut dir_info, sub_table, proc_)) = et.item_property_container.take() {
        et.set_member(b"IsItemProperty", Scalar::Int(1)); // set item property flag
        process_directory(et, &mut dir_info, &sub_table, proc_.as_ref())?;
        et.delete_member(b"IsItemProperty");
        et.delete_member(b"DOC_NUM");
    }
    et.delete_member(b"ItemInfo");
    et.delete_member(b"MediaDataInfo");
    Ok(())
}

/// The body of HandleItemInfo's loop over the items.
fn handle_item(
    et: &mut ExifTool,
    items: &Scalar,
    id: &[u8],
    primary: &Scalar,
) -> Result<(), PerlError> {
    let item = hget(items, id);
    let mut type_ = hget(&item, b"ContentType");
    if !type_.is_true() {
        type_ = hget(&item, b"Type");
    }
    if !type_.is_true() {
        return Ok(());
    }
    let type_ = type_.to_bytes().into_owned();
    // get ExifTool name for this item
    let name = match type_.as_slice() {
        b"Exif" => "EXIF",
        b"application/rdf+xml" => "XMP",
        b"jpeg" => "PreviewImage",
        b"uri " => "PLIST",
        _ => "",
    };
    let mut warning: Option<Vec<u8>> = None;
    let encoding = hget(&item, b"ContentEncoding");
    if encoding.is_true() && encoding.to_bytes().as_ref() != b"deflate" {
        // (other possible values are 'gzip' and 'compress', but I don't have samples of these)
        warning = Some(
            [
                b"Can't currently decode ",
                &encoding.to_bytes()[..],
                b" encoded ",
                &type_,
                b" metadata",
            ]
            .concat(),
        );
    }
    if hget(&item, b"ProtectionIndex").is_true() {
        warning = Some(
            [
                b"Can't currently decode protected ",
                &type_[..],
                b" metadata",
            ]
            .concat(),
        );
    }
    // Note: In HEIC's, these seem to indicate data in 'idat' instead of 'mdat'
    let const_meth = hget(&item, b"ConstructionMethod").to_iv();
    let media_data_info = et.member(b"MediaDataInfo");
    if const_meth > 1 {
        warning = Some(
            [
                b"Can't currently extract ",
                &type_[..],
                format!(" with construction method {const_meth}").as_bytes(),
            ]
            .concat(),
        );
    }
    if const_meth == 1 && !media_data_info.is_true() {
        warning = Some(
            [
                b"No 'idat' for ",
                &type_[..],
                b" object with construction method 1",
            ]
            .concat(),
        );
    }
    if let Some(text) = warning.as_ref().filter(|_| !name.is_empty()) {
        warn(et, text, 0)?;
    }
    if hget(&item, b"DataReferenceIndex").is_true() {
        return Ok(()); // (can only extract from "this file")
    }
    if warning.is_some() {
        return Ok(());
    }
    let extents = aitems(&hget(&item, b"Extents"));
    if extents.is_empty() {
        if !name.is_empty() {
            warn(et, &[b"No Extents for ", &type_[..], b" item"].concat(), 0)?;
        }
        return Ok(());
    }
    let mut base = hget(&item, b"BaseOffset");
    if !base.is_true() {
        base = Scalar::Int(0);
    }
    if const_meth != 0 {
        base = base.add(&aitems(&media_data_info)[0]);
    }
    // $$extent[1] + $base, and $$extent[2]
    let place = |extent: &Scalar| -> Result<(i64, i64), PerlError> {
        let extent = aitems(extent);
        if !extent[1].is_defined() {
            return unsupported("item extent without an offset (a warning on stderr)");
        }
        Ok((as_offset(&extent[1].add(&base))?, as_offset(&extent[2])?))
    };
    // do hash of AVIF "av01" and HEIC image data
    if et.image_data_hash.is_some() && hget(&qt_var("my %isImageData")?, &type_).is_true() {
        for extent in &extents {
            let (start, len) = place(extent)?;
            if !et.raf.as_mut().expect("open file").seek(start, 0) {
                return unsupported("seek error in image data");
            }
            if !image_data_hash(et, len as u64) {
                warn(
                    et,
                    &[b"Error reading ", &type_[..], b" image data"].concat(),
                    0,
                )?;
            }
        }
    }
    if name.is_empty() {
        return Ok(());
    }
    // assemble the data for this item
    let mut buff = Vec::new();
    for extent in &extents {
        let (start, len) = place(extent)?;
        let raf = et.raf.as_mut().expect("open file");
        if !raf.seek(start, 0) {
            return unsupported("seek error in an item");
        }
        let mut part = Vec::new();
        if raf.read(&mut part, len) == 0 {
            break;
        }
        buff.append(&mut part);
    }
    if buff.is_empty() {
        return Ok(()); // ignore empty directories
    }
    if encoding.is_true() {
        return unsupported("deflated item (Compress::Zlib)");
    }
    let mut start = 0;
    let sub_table;
    let mut proc_ = None;
    let pos = place(&extents[0])?.0;
    if name == "EXIF" && buff.len() >= 4 {
        if buff.starts_with(b"MM\0\x2a") || buff.starts_with(b"II\x2a\0") {
            warn(et, b"Missing Exif header", 0)?;
        } else if buff.starts_with(b"Exif\0\0") {
            // (haven't seen this yet, but it is just a matter of time
            //  until someone screws it up like this)
            warn(et, b"Missing Exif header size", 0)?;
            start = 6;
        } else {
            let n = u32::from_be_bytes(buff[..4].try_into().expect("4 bytes"));
            start = 4 + i64::from(n); // skip "Exif\0\0" header if it exists
            if start > buff.len() as i64 {
                warn(et, b"Invalid EXIF header", 0)?;
                return Ok(());
            }
        }
        sub_table = "Image::ExifTool::Exif::Main";
        proc_ = Some(Scalar::CodeRef("Image::ExifTool::ProcessTIFF".into()));
    } else if name == "PreviewImage" {
        // take a quick stab at determining the size of the image
        // (based on JPEG previews found in Fuji X-H2S HIF images)
        let mut tag = "PreviewImage";
        if let Some(size) = buff
            .get(556..565)
            .filter(|b| b.starts_with(b"\xff\xc0\0\x11"))
        {
            let h = u16::from_be_bytes([size[5], size[6]]);
            let w = u16::from_be_bytes([size[7], size[8]]);
            // (not sure if $h is ever the long dimension, but test it just in case)
            if w == 160 || h == 160 {
                tag = "ThumbnailImage";
            } else if w == 1920 || h == 1920 {
                tag = "OtherImage"; // (large preview)
            } // (PreviewImage is 640x480)
        }
        found_tag(et, &s(tag), Scalar::Str(buff), &[])?;
        return Ok(());
    } else if name == "PLIST" {
        // extract PLIST information from 'uri ' if available
        if !buff.starts_with(b"bplist00") {
            return Ok(());
        }
        sub_table = "Image::ExifTool::PLIST::Main";
    } else {
        sub_table = "Image::ExifTool::XMP::Main";
    }
    let Some(sub_table) = get_tag_table(sub_table.as_bytes())? else {
        return unsupported(format!("missing table {sub_table}"));
    };
    let len = buff.len() as i64;
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(buff)),
        data_len: Some(len),
        dir_start: Some(start),
        dir_len: Some(len - start),
        data_pos: Some(pos),
        base: Some(pos + start), // (needed for HtmlDump and IsOffset tags in binary data)
        ..DirInfo::default()
    };
    // handle processing of metadata for sub-documents
    let refers_to = hget(&item, b"RefersTo");
    if primary.is_defined()
        && refers_to.is_true()
        && !hget(&refers_to, &primary.to_bytes()).is_true()
    {
        // set document number if this doesn't refer to the primary document
        let doc_num = et.member(b"DOC_COUNT").add(&Scalar::Int(1));
        et.set_member(b"DOC_COUNT", doc_num.clone());
        et.set_member(b"DOC_NUM", doc_num.clone());
        // associate this document number with the lowest item index
        let lowest = &sorted_ids(&refers_to)[0];
        hset(&hhash(items, lowest), b"DocNum", doc_num);
    }
    process_directory(et, &mut dir_info, &sub_table, proc_.as_ref())?;
    et.delete_member(b"DOC_NUM");
    Ok(())
}

/// `EEWarn($et)`
pub(crate) fn ee_warn(et: &mut ExifTool) -> Result<(), PerlError> {
    let text = b"The ExtractEmbedded option may find more tags in the media data";
    warn(et, text, 3)?;
    Ok(())
}

/// `CalcSampleRate($et, $valPt)`: the average sample rate, in Hz, of a
/// time-to-sample table, or undef.
pub(crate) fn calc_sample_rate(et: &ExifTool, table: &[u8]) -> Result<Scalar, PerlError> {
    let (mut num, mut dur) = (Scalar::Int(0), Scalar::Int(0));
    let dat = |n: &[u8]| {
        Scalar::Int(i64::from(u32::from_be_bytes(
            n.try_into().expect("4 bytes"),
        )))
    };
    for entry in table.get(8..).unwrap_or_default().chunks_exact(8) {
        let (count, delta) = (dat(&entry[..4]), dat(&entry[4..]));
        num = num.add(&count); // total number of samples
        dur = dur.add(&count.mul(&delta)); // total sample duration
    }
    let ts = et.member(b"MediaTS");
    if !num.is_true() || !dur.is_true() || !ts.is_true() {
        return Ok(Scalar::Undef);
    }
    num.mul(&ts).div(&dur)
}

/// `ProcessSampleDesc($et, $dirInfo, $tagTablePtr)`: each entry of a sample
/// description table (`stsd`).
pub(crate) fn process_sample_desc(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let mut pos = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64 - pos,
    };
    if pos + 8 > dir_len {
        return Ok(0);
    }
    let num = get_int(et, &data_pt.borrow(), 4, 4)?; // get number of sample entries in table
    pos += 8;
    let mut err = false;
    // loop through sample entries
    for _ in 0..num {
        if pos + 8 > dir_len {
            err = true;
            break;
        }
        let size = get_int(et, &data_pt.borrow(), pos, 4)?;
        if pos + size > dir_len {
            err = true;
            break;
        }
        dir_info.dir_start = Some(pos);
        dir_info.dir_len = Some(size);
        process_hybrid(et, dir_info, table)?;
        pos += size;
    }
    let handler = et.member(b"HandlerType");
    if err && handler.is_true() {
        let mut grp = et.member(b"SET_GROUP1");
        if !grp.is_true() {
            grp = dir_info
                .parent
                .clone()
                .map_or_else(|| s("unknown"), Scalar::Str);
        }
        let text = [
            b"Truncated ",
            &handler.to_bytes()[..],
            b" sample table for ",
            &grp.to_bytes(),
        ]
        .concat();
        warn(et, &text, 0)?;
    }
    Ok(1)
}

/// `ProcessMetaKeys($et, $dirInfo, $tagTablePtr)`: the keys of timed
/// metadata, which only the ExtractEmbedded option uses.
pub(crate) fn process_meta_keys(et: &ExifTool) -> Result<i64, PerlError> {
    if et.option("ExtractEmbedded").is_true() {
        return unsupported("timed metadata keys (SaveMetaKeys)");
    }
    Ok(1)
}

/// `ProcessEncodingParams($et, $dirInfo, $tagTablePtr)`: 4-character tags,
/// each with an integer.
pub(crate) fn process_encoding_params(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    for entry in data.chunks_exact(8) {
        let number = u32::from_be_bytes(entry[4..].try_into().expect("4 bytes"));
        let val = Some(Scalar::Int(i64::from(number)));
        handle_tag(et, table, &entry[..4], val, HandleParms::default())?;
    }
    Ok(1)
}

/// `ProcessMetaData($et, $dirInfo, $tagTablePtr)`: the tags of Sony's `MTDT`
/// box, which have numbers and languages.
pub(crate) fn process_meta_data(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    if data.len() < 2 {
        return Ok(0);
    }
    let int = |et: &ExifTool, pos: usize, bytes| get_int(et, &data, pos as i64, bytes);
    let count = int(et, 0, 2)?;
    let mut pos = 2;
    for _ in 0..count {
        if pos + 10 > data.len() {
            break;
        }
        let size = int(et, pos, 2)? as usize;
        if size < 10 || size + pos > data.len() {
            break;
        }
        let tag = int(et, pos + 2, 4)?;
        let lang = int(et, pos + 6, 2)? as usize;
        let enc = int(et, pos + 8, 2)?;
        let mut val = Scalar::from(&data[pos + 10..pos + size]);
        let found = get_tag_info(et, table, tag.to_string().as_bytes(), None)?;
        if let Some(info) = found.info() {
            // convert language code to ASCII (ignore read-only bit)
            // and handle alternate languages
            let info = match unpack_lang(lang, false) {
                Some(code) => get_lang_info_qt(et, info, &code)?,
                None => info.clone(),
            };
            // convert from UTF-16 BE if necessary
            if enc == 1 {
                val = decode(et, val, b"UTF16")?;
            }
            if enc == 0 && hget(&info, b"Unknown").is_true() {
                // binary data
                val = Scalar::new_scalar_ref(val);
            }
            found_tag(et, &info, val, &[])?;
        }
        pos += size;
    }
    Ok(1)
}

/// `ProcessHybrid($et, $dirInfo, $tagTablePtr)`: binary data that may end in
/// child atoms.
pub(crate) fn process_hybrid(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    // brute-force search for child atoms after first 8 bytes of binary data
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64 - dir_start,
    };
    let end = dir_start + dir_len;
    let mut pos = dir_start + 8; // skip length/version
    let mut try_ = pos;
    let mut child_pos = None;
    while pos <= end - 8 {
        let data = data_pt.borrow();
        let tag = &data[try_ as usize + 4..try_ as usize + 8];
        // look only for well-behaved tag ID's ($tag =~ /[^\w ]/)
        if !tag
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b' '))
        {
            pos += 1;
            try_ = pos;
            continue;
        }
        let size = get_int(et, &data, try_, 4)?;
        if size + try_ == end {
            // the atom ends exactly at the end of the parent -- this must be it
            child_pos = Some(pos);
            // the binary data ends at the first child atom
            dir_info.dir_len = Some(pos);
            break;
        }
        if size < 8 || size + try_ > end - 8 {
            pos += 1; // fail.  try next position
            try_ = pos;
        } else {
            try_ += size; // could be another atom following this
        }
    }
    // process binary data
    dir_info.mixed_tags = true; // ignore non-integer tag ID's
    process_binary_data(et, dir_info, table)?;
    // process child atoms if found
    if let Some(child_pos) = child_pos {
        dir_info.dir_start = Some(child_pos);
        dir_info.dir_len = Some(end - child_pos);
        process_mov(et, dir_info, Some(table))?;
    }
    Ok(1)
}

/// A trailer that IdentifyTrailers finds: only Insta360's is ported.
struct Trailer {
    /// Absolute offset to the start of this trailer. (Before the file, if the
    /// length is wrong.)
    start: i64,
    len: i64,
}

/// `IdentifyTrailers($raf)`: the trailers at the end of the file, in file
/// order. `$raf` is returned to its original location.
fn identify_trailers(raf: &mut RandomAccess) -> Result<Vec<Trailer>, PerlError> {
    let mut trailers = Vec::new();
    let pos = raf.tell() as i64;
    let mut buff = Vec::new();
    let mut offset = 0; // positive offset back from end of file
    while raf.seek(-40 - offset, 2) && raf.read(&mut buff, 40) == 40 {
        let len = if buff[8..] == *b"8db42d694ccc418790edff439fe026bf" {
            i64::from(u32::from_le_bytes(buff[..4].try_into().expect("4 bytes")))
        } else if regex::is_match_at(br"\&\&\&\&(.{4})$", "", &buff)? {
            return unsupported("LigoGPS trailer");
        } else if regex::is_match_at(
            br"~\0\x04\0zmie~\0\0\x06.{4}([\x10\x18])(\x04)$",
            "s",
            &buff,
        )? || regex::is_match_at(
            br"~\0\x04\0zmie~\0\0\x0a.{8}([\x10\x18])(\x08)$",
            "s",
            &buff,
        )? {
            return unsupported("MIE trailer");
        } else {
            break;
        };
        if len == 0 {
            // (Perl finds the same trailer again, for ever)
            return unsupported("Insta360 trailer with a length of 0");
        }
        let start = raf.tell() as i64 - len;
        trailers.push(Trailer { start, len });
        offset += len;
    }
    raf.seek(pos, 0);
    trailers.reverse();
    Ok(trailers)
}

/// The file type ProcessMOV gives a file by its `ftyp` atom, whose header
/// has been read: `buff` becomes the atom's data, which is read again as an
/// atom.
fn ftyp_file_type(
    et: &mut ExifTool,
    buff: &mut Vec<u8>,
    size: i64,
) -> Result<Option<Vec<u8>>, PerlError> {
    // read ftyp atom to see what type of file this is
    let raf = et.raf.as_mut().expect("open file");
    let mut file_type = None;
    if raf.read(buff, size - 8) as i64 == size - 8 {
        if !raf.seek(-(size - 8), 1) {
            warn(et, b"Seek error", 0)?;
            return Ok(None);
        }
        let type_ = &buff[..4];
        et.set_member(b"save_ftyp", Scalar::from(type_));
        // see if we know the extension for this file type
        let known = hget(&qt_var("my %ftypLookup")?, type_)
            .to_bytes()
            .into_owned();
        if let Some(m) = regex::find_at(br"\(\.(\w+)", "", &known, 0)? {
            file_type = Some(crate::expr::port::group(&known, &m, 1));
        } else {
            // check compatible brands
            for (brands, t) in [
                (&br"^.{8}(.{4})+(mp41|mp42|avc1)"[..], "MP4"),
                (br"^.{8}(.{4})+(f4v )", "F4V"),
                (br"^.{8}(.{4})+(qt  )", "MOV"),
            ] {
                if regex::is_match_at(brands, "s", buff)? {
                    file_type = Some(s(t));
                    break;
                }
            }
        }
    }
    // default to MP4
    let mut file_type = file_type.unwrap_or_else(|| s("MP4"));
    // set file type from extension if appropriate
    let ext = et.member(b"FILE_EXT");
    if ext.is_true() {
        let from = hget(&qt_var("my %useExt")?, &ext.to_bytes());
        if from.is_true() && file_type.str_eq(&from) {
            file_type = ext;
        }
    }
    Ok(Some(file_type.to_bytes().into_owned()))
}

/// ProcessMOV's document number for an item property: the main document
/// (undef) if the property belongs to the primary item, or else the lowest
/// document number of the items it belongs to.
fn item_property_doc_num(
    et: &mut ExifTool,
    tag: &[u8],
    index: Option<i64>,
) -> Result<Scalar, PerlError> {
    let items = et.member_hash(b"ItemInfo");
    let primary = et.member(b"PrimaryItem");
    let primary = if primary.is_true() {
        primary.to_bytes().into_owned()
    } else {
        b"0".to_vec()
    };
    let refers = |item: &Scalar, id: &[u8]| {
        let refers_to = hget(item, b"RefersTo");
        refers_to.is_true() && hget(&refers_to, id).is_true()
    };
    let pitem = hget(&items, &primary);
    let dont = hget(&qt_var("%dontInherit")?, tag).to_iv();
    let (mut doc_num, mut lowest) = (Scalar::Undef, None);
    for id in sorted_ids(&items).into_iter().rev() {
        let item = hget(&items, &id);
        for prop in aitems(&hget(&item, b"Association")) {
            let Some(index) = index else {
                return unsupported("item property without an index (a warning on stderr)");
            };
            if prop.to_iv() != index {
                continue;
            }
            if id == primary
                || (dont == 0 && refers(&item, &primary))
                // special case to assume this property belongs to the primary
                // image if it belongs to an item referred to by the primary
                || (dont != 1 && refers(&pitem, &id))
            {
                // this is associated with the primary item or an item describing
                // the primary item, so consider this part of the main document
                return Ok(Scalar::Undef);
            }
            let item_doc = hget(&item, b"DocNum");
            if item_doc.is_true() {
                // this property is already associated with an item that has
                // an ExifTool document number, so use the lowest associated DocNum
                if !doc_num.is_defined() || doc_num.num_gt(&item_doc) {
                    doc_num = item_doc;
                }
            } else {
                // keep track of the lowest associated item ID
                lowest = Some(id.clone());
            }
        }
    }
    if let Some(lowest) = lowest.filter(|_| !doc_num.is_defined()) {
        // this is the first time we've seen metadata from this item,
        // so use a new document number
        doc_num = et.member(b"DOC_COUNT").add(&Scalar::Int(1));
        et.set_member(b"DOC_COUNT", doc_num.clone());
        hset(&hhash(&items, &lowest), b"DocNum", doc_num.clone());
    }
    Ok(doc_num)
}

/// ProcessMOV's `$tag` for UserData inside a track: the track's name is
/// added to the tag, and to the name in a copy of its tag information,
/// unless the tag has a SubDirectory.
fn track_user_data_tag(
    et: &mut ExifTool,
    table: &Scalar,
    tag: Vec<u8>,
) -> Result<Vec<u8>, PerlError> {
    let found = get_tag_info(et, table, &tag, None)?;
    let info = found.info();
    if info.is_some_and(|info| hget(info, b"SubDirectory").is_true()) {
        return Ok(tag);
    }
    // (an unknown atom is added to the table when it isn't in a track)
    if info.is_none() && tag.starts_with(b"\xa9") {
        needs_known_tables("unknown user data in a track")?;
    }
    // add track name to UserData tags inside tracks
    let track = et.member(b"SET_GROUP1").to_bytes().into_owned();
    let tag = [&track[..], &tag].concat();
    if let Some(Scalar::HashRef(src)) = info.filter(|_| !hget(table, &tag).is_true()) {
        let new_info = Scalar::new_hash(src.borrow().clone());
        for key in [&b"Name"[..], b"Description"] {
            let text = hget(&new_info, key);
            if !text.is_true() {
                continue;
            }
            let mut text = [&track[..], &text.to_bytes()].concat();
            // remove duplicate "Track" in name
            if let Some(m) = regex::find_at(br"^(Track\d+)Track", "", &text, 0)? {
                text.drain(m.end - b"Track".len()..m.end);
            }
            hset(&new_info, key, Scalar::Str(text));
        }
        add_tag_to_table(table, &tag, new_info, false)?;
    }
    Ok(tag)
}

/// The tag information ProcessMOV makes for an unknown atom, and adds to the
/// table.
fn unknown_tag_info(table: &Scalar, tag: &[u8]) -> Result<Scalar, PerlError> {
    let name = printable_tag_name(tag);
    let info = Scalar::new_hash(PerlHash::new());
    let (prefix, description, name) = match name.strip_prefix(b"xa9") {
        Some(rest) => ("UserData_", "User Data ", rest),
        None => {
            let unknown = qt_var("my %unknownInfo")?;
            for key in hkeys(&unknown) {
                hset(&info, &key, hget(&unknown, &key));
            }
            ("Unknown_", "Unknown ", &name[..])
        }
    };
    let text = |prefix: &str| Scalar::Str([prefix.as_bytes(), name].concat());
    hset(&info, b"Name", text(prefix));
    hset(&info, b"Description", text(description));
    add_tag_to_table(table, tag, info, false)
}

/// ProcessMOV's branch for international text: a tag for each language. The
/// keys of the tags.
fn international_text(
    et: &mut ExifTool,
    info: &Scalar,
    val: &[u8],
) -> Result<Vec<Option<Vec<u8>>>, PerlError> {
    let size = val.len();
    let mut found = Vec::new();
    let mut pos = 0;
    let format = hget(info, b"Format");
    if format.is_true() {
        let len = Some(size as i64);
        let value = read_value(et, val, 0, &format.to_bytes(), None, len, false)?.0;
        // (ReadValue is in list context here: FoundTag takes the numbers after
        // the first as the tag's groups)
        let mut vals = vec![value];
        if !matches!(&*format.to_bytes(), b"undef" | b"string") {
            let text = vals[0].to_bytes().into_owned();
            if text.contains(&b' ') {
                vals = text.split(|&b| b == b' ').map(Scalar::from).collect();
            }
        }
        found.push(found_tag(et, info, vals[0].clone(), &vals[1..])?);
        pos = size;
    }
    let itext = hget(info, b"IText").to_iv() as usize;
    let int16u = |pos: usize| usize::from(u16::from_be_bytes([val[pos], val[pos + 1]]));
    loop {
        let (mut len, lang);
        if itext >= 6 {
            if pos + itext > size {
                break;
            }
            pos += itext - 2;
            lang = int16u(pos);
            pos += 2;
            len = size - pos;
        } else {
            if pos + 4 > size {
                break;
            }
            (len, lang) = (int16u(pos), int16u(pos + 2));
            pos += 4;
            // according to the QuickTime spec (ref 12), $len should include
            // 4 bytes for length and type words, but nobody (including
            // Apple, Pentax and Kodak) seems to add these in, so try
            // to allow for either
            if pos + len > size {
                if len < 4 || pos + len - 4 > size {
                    break;
                }
                len -= 4;
            }
        }
        // ignore any empty entries (or null padding) after the first
        // ($pos is past a header here, so this ignores the first one too)
        if len == 0 {
            continue;
        }
        let mut text = &val[pos..pos + len];
        let (enc, lang_code);
        if (lang < 0x400 || lang == 0x7fff) && !text.starts_with(b"\xfe\xff") {
            // this is a Macintosh language code
            // the spec says only "Macintosh text encoding", but
            // allow this to be configured by the user
            let charset = et.option("CharsetQuickTime").to_bytes().into_owned();
            // a language code of 0 is Macintosh english, so treat as default
            if lang == 0 {
                // for the default language code of 0x0000, use UTF-8 instead
                // of the CharsetQuickTime setting if obviously UTF8
                let utf8 = is_utf8(text) > 0;
                enc = if utf8 { b"UTF8".to_vec() } else { charset };
                lang_code = None;
            } else {
                enc = charset;
                lang_code = if lang == 0x7fff {
                    // technically, ISO 639-2 doesn't have a 2-character
                    // equivalent for 'und', but use 'un' anyway
                    Some(b"un".to_vec())
                } else {
                    // use Font.pm to look up language string
                    require_module("Image::ExifTool::Font")?;
                    let languages = package_var("%Image::ExifTool::Font::ttLang")?;
                    let code = hget2(&languages, b"Macintosh", lang.to_string().as_bytes());
                    code.is_true().then(|| code.to_bytes().into_owned())
                };
            }
        } else {
            // convert language code to ASCII (ignore read-only bit)
            lang_code = unpack_lang(lang, false);
            // may be either UTF-8 or UTF-16BE
            enc = match text.strip_prefix(b"\xfe\xff") {
                Some(rest) => {
                    text = rest;
                    b"UTF16".to_vec()
                }
                None => b"UTF8".to_vec(),
            };
        }
        let mut value = text.to_vec();
        if !hget(info, b"NoDecode").is_true() {
            value = decode(et, Scalar::Str(value), &enc)?
                .to_bytes()
                .into_owned();
            // remove any trailing nulls (eg. 3gp tags)
            if let Some(m) = regex::find_at(br"\0+$", "", &value, 0)? {
                value.drain(m.start..m.end);
            }
        }
        if itext > 6 {
            // add back extra bytes (eg. 'rtng' box)
            let n = itext - 6;
            value.splice(..0, val[pos - n - 2..pos - 2].iter().copied());
        }
        let lang_info = match lang_code {
            Some(code) => get_lang_info_qt(et, info, &code)?,
            None => info.clone(),
        };
        found.push(found_tag(et, &lang_info, Scalar::Str(value), &[])?);
        pos += len;
    }
    Ok(found)
}

/// ProcessMOV's default-language tags: for each tag found only in another
/// language, the same value under the plain name.
fn default_language_tags(et: &mut ExifTool) -> Result<(), PerlError> {
    let tags = aitems(&et.member(b"QTLang"));
    'tags: for tag in tags {
        let tag = tag.to_bytes().into_owned();
        let val = hget(&et.member(b"VALUE"), &tag);
        let info_hash = et.member_hash(b"TAG_INFO");
        let lang_info = hget(&info_hash, &tag);
        if !val.is_defined() || !lang_info.is_true() {
            continue;
        }
        let info = hget(&lang_info, b"SrcTagInfo");
        if !info.is_true() {
            continue;
        }
        let name = hget(&info, b"Name").to_bytes().into_owned();
        // loop through all instances of this tag name and generate the default-language
        // version only if we don't already have a QuickTime tag with this name
        let mut key = name.clone();
        let mut i = 0;
        while hget(&info_hash, &key).is_true() {
            if get_group(et, &key, Some(0))?.to_bytes().as_ref() == b"QuickTime" {
                continue 'tags;
            }
            i += 1;
            key = [&name[..], format!(" ({i})").as_bytes()].concat();
        }
        let old_raw_conv = hget(&info, b"RawConv");
        if old_raw_conv.is_defined() {
            hdelete(&info, b"RawConv"); // (avoid doing RawConv twice)
        }
        let key = found_tag(et, &info, val, &[]);
        if old_raw_conv.is_defined() {
            hset(&info, b"RawConv", old_raw_conv);
        }
        let Some(key) = key? else {
            return unsupported("default-language tag that isn't stored (Perl warns)");
        };
        // copy extra tag information (groups, etc) to the synthetic tag
        let tag_extra = et.member_hash(b"TAG_EXTRA");
        hset(&tag_extra, &key, hget(&tag_extra, &tag));
    }
    et.delete_member(b"QTLang");
    Ok(())
}

/// `ProcessMOV($et, $dirInfo, $tagTablePtr)`: walk the atoms of a file, or
/// of the data of an atom. Not ported: the caller's ExtractEmbedded option
/// (ProcessMOV sets it itself for a CR3) and trailers.
pub(crate) fn process_mov(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    let top_level = !et.member(b"InQuickTime").is_true();
    for option in ["Verbose", "Validate", "ExtractEmbedded"] {
        // (inside a file, ExtractEmbedded is ProcessMOV's own)
        if et.option(option).is_true() && (top_level || option != "ExtractEmbedded") {
            return unsupported(format!("{option} option"));
        }
    }
    let dir_base = dir_info.base.unwrap_or(0);
    let mut data_pos = dir_base;
    let dir_id = dir_info
        .dir_id
        .as_ref()
        .filter(|id| id.is_true())
        .map_or(Vec::new(), |id| id.to_bytes().into_owned());

    et.set_member(b"InQuickTime", Scalar::Int(1));
    if top_level {
        for member in [&b"HandlerType"[..], b"MetaFormat", b"MediaType"] {
            et.set_member(member, s(""));
        }
    }
    // whether to generate default language tags
    let do_default_lang = !et.member(b"KeysCount").is_defined();
    if do_default_lang {
        et.set_member(b"KeysCount", Scalar::Int(0)); // initialize ItemList key directory count
    }
    // more convenient to package data as a RandomAccess file
    let mut data = None;
    let mut dir_end = 0;
    if !dir_info.raf {
        let data_pt = dir_info.data_pt.as_ref().expect("DataPt");
        data = Some(RandomAccess::from_data_pt(data_pt.clone()));
        if let Some(len) = dir_info.dir_len.filter(|&l| l != 0) {
            dir_end = data_pos + len + dir_info.dir_start.unwrap_or(0);
        }
    }
    let in_memory = data.is_some();
    // skip leading bytes if necessary
    if let Some(start) = dir_info.dir_start.filter(|&start| start != 0) {
        if !the_raf(et, &mut data).seek(start, 1) {
            return Ok(0);
        }
        data_pos += start;
    }
    // read size/tag name atom header
    let mut buff = Vec::new();
    if the_raf(et, &mut data).read(&mut buff, 8) != 8 {
        return Ok(0);
    }
    data_pos += 8;
    let main;
    let table = match table {
        Some(table) => table,
        None => {
            main = get_tag_table(b"Image::ExifTool::QuickTime::Main")?.expect("QuickTime::Main");
            &main
        }
    };
    let is_user_data = same_table(table, b"Image::ExifTool::QuickTime::UserData");
    let header = |buff: &[u8]| {
        let size = u32::from_be_bytes(buff[..4].try_into().expect("4 bytes"));
        (i64::from(size), buff[4..8].to_vec())
    };
    let (mut size, mut tag) = header(&buff);
    let fast = et.option("FastScan");
    let fast = if fast.is_true() { fast.to_iv() } else { 0 };
    // check for Insta360, LIGOGPSINFO or MIE trailer
    let mut trailers = Vec::new();
    if top_level && fast == 0 {
        trailers = identify_trailers(the_raf(et, &mut data))?;
    }
    let mut trailers = &trailers[..]; // ($trailer is the first of them)
    let mut save_ee = None;
    if !in_memory {
        // check on file type if called with a RAF
        if !hget(table, &tag).is_true() {
            return Ok(0);
        }
        let mut file_type = None;
        if tag == b"ftyp" && size >= 12 {
            let Some(t) = ftyp_file_type(et, &mut buff, size)? else {
                return Ok(0);
            };
            let mime = hget(&qt_var("my %mimeLookup")?, &t);
            let mime = if mime.is_true() { mime } else { s("video/mp4") };
            set_file_type(et, Some(&t), Some(&mime.to_bytes()), None)?;
            // temporarily set ExtractEmbedded option for CRX files
            if t == b"CRX" {
                save_ee = Some(et.option("ExtractEmbedded"));
                et.set_option("ExtractEmbedded", Scalar::Int(1));
            }
            file_type = Some(t);
        } else {
            set_file_type(et, None, None, None)?; // MOV
        }
        set_byte_order(et, b"MM");
        // have XMP take priority except for HEIC
        if file_type.as_deref() != Some(b"HEIC") {
            et.set_member(b"PRIORITY_DIR", s("XMP"));
        }
    }
    if fast != 0 {
        the_raf(et, &mut data).no_buffer = true; // disable buffering in FastScan mode
    }

    let ee = et.option("ExtractEmbedded").is_true();
    let hash = et.image_data_hash.is_some();
    let ee_box = qt_var("%eeBox")?;
    let hash_box = qt_var("my %hashBox")?;
    let vars = hget(table, b"VARS");
    let mut index = Some(hget(&vars, b"START_INDEX"))
        .filter(Scalar::is_defined)
        .map(|i| i.to_iv());
    let mut atom_count = Some(hget(&vars, b"ATOM_COUNT"))
        .filter(Scalar::is_defined)
        .map(|n| n.to_iv());
    let in_table = |tag: &[u8], suffix: &str| {
        let id = [tag, suffix.as_bytes()].concat();
        hget(table, &id).is_true().then_some(id)
    };
    let mut track = 0;
    let mut last_tag = Vec::new();
    // the mean and name of an iTunesInfo triplet
    let (mut mean, mut name) = (Scalar::Undef, Scalar::Undef);
    let mut last_pos = 0;
    let mut warn_str: Option<Vec<u8>> = None;
    loop {
        if let Some(n) = &mut atom_count {
            *n -= 1;
            if *n < 0 {
                break;
            }
        }
        if size < 8 {
            if size == 0 {
                // a zero size isn't legal for contained atoms, but Canon uses it to
                // terminate the CNTH atom (eg. CanonEOS100D.mov), so tolerate it here
                if in_memory {
                    if !the_raf(et, &mut data).seek(0, 2) {
                        warn(et, b"Seek error", 0)?;
                        return Ok(0);
                    }
                } else if let Some(id) = in_table(&tag, "-size") {
                    let raf = the_raf(et, &mut data);
                    let pos = raf.tell() as i64;
                    if fast == 0 {
                        if !raf.seek(0, 2) {
                            warn(et, b"Seek error", 0)?;
                            return Ok(0);
                        }
                        let len = raf.tell() as i64 - pos;
                        let val = Some(Scalar::Int(len));
                        handle_tag(et, table, &id, val, HandleParms::default())?;
                    }
                    if let Some(id) = in_table(&tag, "-offset") {
                        let val = Some(Scalar::Int(pos));
                        handle_tag(et, table, &id, val, HandleParms::default())?;
                    }
                }
                break;
            }
            if size != 1 {
                warn_str = Some(b"Invalid atom size".to_vec());
                break;
            }
            // read extended atom size
            if the_raf(et, &mut data).read(&mut buff, 8) != 8 {
                warn_str = Some(b"Truncated atom header".to_vec());
                break;
            }
            data_pos += 8;
            let extended = u64::from_be_bytes(buff[..].try_into().expect("8 bytes"));
            if extended > 0x7fff_ffff {
                let large = et.option("LargeFileSupport");
                if extended >> 32 > 0x7fff_ffff {
                    warn_str = Some(b"Invalid atom size".to_vec());
                    break;
                } else if !large.is_true() {
                    warn_str = Some(
                        b"End of processing at large atom (LargeFileSupport not enabled)".to_vec(),
                    );
                    break;
                } else if large.to_bytes().as_ref() == b"2" {
                    warn(et, b"Processing large atom (LargeFileSupport is 2)", 0)?;
                }
            }
            size = extended as i64 - 16;
            if size < 0 {
                warn_str = Some(b"Invalid extended size".to_vec());
                break;
            }
        } else {
            size -= 8;
        }
        if is_user_data && et.member(b"SET_GROUP1").is_true() {
            tag = track_user_data_tag(et, table, tag)?;
        }
        // set flag to store additional information for ExtractEmbedded option
        let handler_type = et.member(b"HandlerType").to_bytes().into_owned();
        let mut ee_tag = false;
        let container = hget2(&ee_box, &handler_type, &tag);
        if container.is_true() {
            // (there is another 'gps ' box with a track log that doesn't contain offsets)
            ee_tag = (ee || hash) && (tag != b"gps " || container.to_bytes().as_ref() == dir_id);
        } else if hash && hget2(&hash_box, &handler_type, &tag).is_true() {
            // (%eeBox2 needs ExtractEmbedded to be 2 or higher)
            ee_tag = true;
        }
        let unknown = et.option("Unknown");
        if ee_tag {
            et.set_option("Unknown", Scalar::Int(1)); // temporarily enable "Unknown" option
        }
        let mut tag_info = get_tag_info(et, table, &tag, None)?;
        if ee_tag {
            et.set_option("Unknown", unknown.clone()); // restore Unknown option
        }
        // (a triplet adds its tag to iTunesInfo, or makes one there a List)
        if same_table(table, b"Image::ExifTool::QuickTime::iTunesInfo")
            && !tag_info
                .info()
                .is_some_and(|info| hget(info, b"Triplet").is_true())
        {
            needs_known_tables("an iTunesInfo atom outside a triplet")?;
        }
        // allow numerical tag ID's
        if tag_info.info().is_none() {
            let number = u32::from_be_bytes(tag[..4].try_into().expect("4 bytes"));
            let id = [
                &et.member(b"KeysCount").to_bytes()[..],
                format!(".{number}").as_bytes(),
            ]
            .concat();
            if hget(table, &id).is_true() {
                tag_info = get_tag_info(et, table, &id, None)?;
                tag = id;
            } else if same_table(table, b"Image::ExifTool::QuickTime::ItemList") {
                // (an index takes 8 bytes of a directory below 4 GiB)
                let key = number < 1 << 29 && et.member(b"KeysCount").is_true();
                if key || regex::is_match_at(br"^\d+\.\d+$", "", &tag)? {
                    needs_known_tables("an item whose key isn't in the file")?;
                }
            }
        }
        // generate tagInfo if Unknown option set
        if matches!(tag_info, Found::None)
            && (et.option("Unknown").is_true() || tag.starts_with(b"\xa9"))
        {
            tag_info = Found::Info(unknown_tag_info(table, &tag)?);
        }
        // save required tag sizes
        let start = the_raf(et, &mut data).tell() as i64;
        if let Some(id) = in_table(&tag, "-size") {
            let val = Some(Scalar::Int(size));
            handle_tag(et, table, &id, val, HandleParms::default())?;
            if let Some(id) = in_table(&tag, "-offset") {
                let val = Some(Scalar::Int(start + dir_base));
                handle_tag(et, table, &id, val, HandleParms::default())?;
            }
        }
        // save position/size of 'idat'
        if tag == b"idat" {
            let info = vec![Scalar::Int(start + dir_base), Scalar::Int(size)];
            et.set_member(b"MediaDataInfo", Scalar::new_array(info));
        }
        // stop processing at mdat/idat if -fast2 is used
        if fast > 1
            && (tag == b"mdat"
                || (tag == b"idat" && et.member(b"FileType").to_bytes().as_ref() != b"HEIC"))
        {
            break;
        }
        // load values only if associated with a tag (or verbose) and not too big
        let mut ignore = false;
        // start to get worried above 32 MiB
        if size > 0x200_0000 {
            // check for RIFF trailer (written by Auto-Vox dashcam)
            // (yet seen only gpsa as first record)
            if regex::is_match_at(br"^(gpsa|gps0|gsen|gsea)...\0", "s", &buff)? {
                if ee {
                    return unsupported("RIFF trailer (ProcessRIFFTrailer)");
                }
                ee_warn(et)?;
                break;
            } else if buff == b"CCCCCCCC" {
                return unsupported("Kenwood trailer");
            }
            match tag_info.info() {
                Some(info) if !hget(info, b"Unknown").is_true() => {
                    let t = printable_tag_id(&tag);
                    let limit = if size > 0x800_0000 {
                        Some(("128", if ee_tag { 2 } else { 1 }))
                    } else {
                        (!ee_tag).then_some(("32", 2))
                    };
                    if let Some((limit, minor)) = limit {
                        let end = format!("' atom > {limit} MiB");
                        let text = [b"Skipping '", &t[..], end.as_bytes()].concat();
                        ignore = warn(et, &text, minor)?;
                    }
                }
                _ => ignore = true,
            }
        }
        let dont_read = tag_info
            .info()
            .is_some_and(|info| hget(info, b"DontRead").is_true());
        if !matches!(tag_info, Found::None) && !ignore && !dont_read {
            // set document number for this item property if necessary
            if et.member(b"IsItemProperty").is_true() {
                let doc_num = item_property_doc_num(et, &tag, index)?;
                et.set_member(b"DOC_NUM", doc_num);
            }
            let mut val = Vec::new();
            let missing = size - the_raf(et, &mut data).read(&mut val, size) as i64;
            if missing != 0 {
                let t = printable_tag_id(&tag);
                let end = format!("' data (missing {missing} bytes)");
                warn_str = Some([b"Truncated '", &t[..], end.as_bytes()].concat());
                break;
            }
            // use value to get tag info if necessary
            if tag_info.info().is_none() {
                let val_pt = Scalar::new_scalar_ref(Scalar::Str(val.clone()));
                let args = Some((val_pt, Scalar::Undef, Scalar::Undef));
                tag_info = get_tag_info(et, table, &tag, args)?;
            }
            let mut found_info = tag_info.info().cloned();
            // extract metadata from stream if ExtractEmbedded option is enabled
            if ee_tag {
                parse_tag(et, &tag, &val)?;
                // forget this tag if we generated it only for ExtractEmbedded
                if !unknown.is_true() {
                    found_info = found_info.filter(|info| !hget(info, b"Unknown").is_true());
                }
            }
            let has_data = dir_info.has_data && val.get(4..9).is_some_and(|b| b == b"data\0");
            // handle iTunesInfo mean/name/data triplets
            let mut val = Scalar::Str(val);
            if found_info
                .as_ref()
                .is_some_and(|info| hget(info, b"Triplet").is_true())
            {
                if tag == b"data" && mean.is_true() && name.is_true() {
                    let info;
                    (tag, info, val) = triplet_tag(et, table, &mean, &name, &val)?;
                    found_info = Some(info);
                } else {
                    let bytes = val.to_bytes();
                    if bytes.len() > 4 {
                        match &tag[..] {
                            b"mean" => mean = Scalar::from(&bytes[4..]),
                            b"name" => name = Scalar::from(&bytes[4..]),
                            _ => {}
                        }
                    }
                    found_info = None; // don't store this tag
                }
            }
            if let Some(info) = found_info {
                let mut found = Vec::new();
                if hget(&info, b"SubDirectory").is_true() {
                    let place = Place {
                        tag: &tag,
                        size,
                        data_pos,
                        fast,
                    };
                    // (moved: a copy at each level would hold the whole movie
                    // atom several times)
                    let Scalar::Str(val) = val else {
                        unreachable!("triplet_tag makes no reference for a SubDirectory");
                    };
                    process_subdirectory(et, &info, val, place, &mut track)?;
                } else if has_data {
                    found = data_atoms(et, &info, &val.to_bytes())?;
                } else if tag.starts_with(b"\xa9") || hget(&info, b"IText").is_true() {
                    found = match &val {
                        Scalar::Str(text) if text.len() as i64 == size => {
                            international_text(et, &info, text)?
                        }
                        // (Perl reads up to $size, past the end of the value)
                        _ => return unsupported("international text in an iTunesInfo triplet"),
                    };
                } else {
                    found.push(found_value(et, &info, val, data_pos)?);
                }
                // tweak family 1 group names for Keys/ItemList/UserData tags in a track
                if et.member(b"SET_GROUP1").is_true()
                    && (dir_id == b"ilst" || dir_id == b"udta")
                    && !found.is_empty()
                {
                    let path = perl::join(&s("-"), &aitems(&et.member(b"PATH")));
                    let type_ = hget(&qt_var("my %trackPath")?, &path.to_bytes());
                    if type_.is_true() {
                        let media = et.member(b"MediaType").to_bytes().into_owned();
                        let mut grp = hget(&qt_var("%avType")?, &media);
                        if !grp.is_true() {
                            grp = et.member(b"SET_GROUP1");
                        }
                        for key in found.iter().flatten() {
                            set_group(et, key, grp.concat(&type_), None);
                        }
                    }
                }
            }
        } else {
            let Some(seek_to) = start.checked_add(size) else {
                return unsupported("atom that ends past 2**63");
            };
            if dont_read && hget(tag_info.info().expect("checked"), b"SubDirectory").is_true() {
                // ignore first trailer if it is the payload of this box
                if trailers.first().is_some_and(|t| t.start == start) {
                    trailers = &trailers[1..];
                }
                let info = tag_info.info().expect("checked").clone();
                let subdir = hget(&info, b"SubDirectory");
                let mut sub_info = DirInfo {
                    raf: !in_memory,
                    dir_name: Some(hget(&info, b"Name").to_bytes().into_owned()),
                    dir_id: Some(Scalar::Str(tag.clone())),
                    dir_end: Some(seek_to),
                    ..DirInfo::default()
                };
                let (sub_table, proc_) = sub_table_and_proc(&subdir)?;
                process_directory(et, &mut sub_info, &sub_table, proc_.as_ref())?;
                the_raf(et, &mut data).seek(seek_to, 0);
            }
            let raf = the_raf(et, &mut data);
            if !(raf.seek(seek_to - 1, 0) && raf.read(&mut buff, 1) == 1) {
                let size_bytes = (size as u32).to_be_bytes();
                warn_str = Some(if matches!(&size_bytes[..3], b"<br" | b"<b>") {
                    // check for corrupted HEIC file downloaded from heic.digital
                    format!("Extraneous HTML text appended to file at offset 0x{last_pos:x}")
                        .into_bytes()
                } else {
                    let t = printable_tag_id(&tag);
                    let end = format!("' data at offset 0x{last_pos:x}");
                    [b"Truncated '", &t[..], end.as_bytes()].concat()
                });
                break;
            }
        }
        if tag == b"trak" {
            et.set_member(b"MediaType", s("")); // reset track type at end of track
        }
        data_pos += size + 8; // point to start of next atom data
        if dir_end != 0 && data_pos >= dir_end {
            break; // (note: ignores last value if 0 bytes)
        }
        let raf = the_raf(et, &mut data);
        last_pos = raf.tell() as i64 + dir_base;
        if let Some(Trailer { start, len }) = trailers.first().filter(|t| last_pos >= t.start) {
            // (%x of a negative number is its two's complement)
            let text = format!("Insta360 trailer at offset 0x{start:x} ({len} bytes)");
            warn(et, text.as_bytes(), 1)?;
            break;
        }
        let raf = the_raf(et, &mut data);
        if raf.read(&mut buff, 8) != 8 {
            break;
        }
        if hget(table, &tag).is_true() && tag != b"free" {
            last_tag = tag; // (Insta360 sometimes puts free block before trailer)
        }
        (size, tag) = header(&buff);
        if let Some(index) = &mut index {
            *index += 1;
        }
    }
    if let Some(mut text) = warn_str {
        // assume this is an unknown trailer if it comes immediately after
        // mdat or moov and has a tag name we don't recognize
        let entry = hget(table, &tag);
        let unknown = !entry.is_true()
            || (matches!(entry, Scalar::HashRef(_)) && hget(&entry, b"Unknown").is_true());
        if (last_tag == b"mdat" || last_tag == b"moov") && unknown {
            text[0] = text[0].to_ascii_lowercase();
            text = [b"Unknown trailer with ", &text[..]].concat();
        }
        warn(et, &text, 0)?;
    }
    // tweak file type based on track content ("iso*" and "dash" ftyp only ["mp42" added in 13.39])
    let handlers = et.member(b"HasHandler");
    if top_level
        && et.member(b"FileType").to_bytes().as_ref() == b"MP4"
        && handlers.is_true()
        && regex::is_match_at(
            br"^(iso|dash|mp42)",
            "",
            &et.member(b"save_ftyp").to_bytes(),
        )?
        && hget(&handlers, b"soun").is_true()
        && !hget(&handlers, b"vide").is_true()
    {
        override_file_type(et, b"M4A", Some(b"audio/mp4"), None);
    }
    // fill in missing defaults for alternate language tags
    // (the first language is taken as the default)
    if do_default_lang {
        default_language_tags(et)?;
    }
    // process item information now that we are done processing its 'meta' container
    if top_level || dir_id == b"meta" {
        handle_item_info(et)?;
    }
    // process linked list of trailers
    for trailer in trailers {
        if last_pos > trailer.start {
            continue; // skip if we have already processed this as an atom
        }
        if !the_raf(et, &mut data).seek(trailer.start, 0) {
            break;
        }
        if ee {
            // process Insta360 trailer if it exists
            return unsupported("Insta360 records (ExtractEmbedded option)");
        }
    }
    // brute force scan for metadata embedded in media data
    if ee && top_level && fast == 0 {
        scan_media_data(et)?;
    }
    // restore any changed options
    if let Some(ee) = save_ee {
        et.set_option("ExtractEmbedded", ee);
    }
    Ok(1)
}

/// What [`process_subdirectory`] needs of ProcessMOV's variables: `$tag`,
/// `$size` (of the atom, whose header an iTunesInfo triplet's value lacks),
/// `$dataPos` and `$fast`.
struct Place<'a> {
    tag: &'a [u8],
    size: i64,
    data_pos: i64,
    fast: i64,
}

/// `$subTable` and `$proc` of a SubDirectory: ProcessMOV is the default
/// processing procedure.
fn sub_table_and_proc(subdir: &Scalar) -> Result<(Scalar, Option<Scalar>), PerlError> {
    let name = hget(subdir, b"TagTable").to_bytes().into_owned();
    let Some(sub_table) = get_tag_table(&name)? else {
        return unsupported(format!("missing table {}", String::from_utf8_lossy(&name)));
    };
    let proc_ = hget(subdir, b"ProcessProc");
    let proc_ = if proc_.is_true() {
        Some(proc_)
    } else if !hget(&sub_table, b"PROCESS_PROC").is_true() {
        Some(Scalar::CodeRef(
            "Image::ExifTool::QuickTime::ProcessMOV".into(),
        ))
    } else {
        None
    };
    Ok((sub_table, proc_))
}

/// ProcessMOV's branch for an atom with a SubDirectory. `track` is its
/// `$track`, the number of tracks so far.
fn process_subdirectory(
    et: &mut ExifTool,
    info: &Scalar,
    val: Vec<u8>,
    place: Place,
    track: &mut i64,
) -> Result<(), PerlError> {
    let Place {
        tag,
        size,
        data_pos,
        fast,
    } = place;
    let subdir = hget(info, b"SubDirectory");
    if hget(&subdir, b"IgnoreProp").is_true() {
        return unsupported("SubDirectory IgnoreProp in QuickTime.pm");
    }
    if hget(info, b"BlockExtract").is_true() {
        return unsupported("BlockExtract tag");
    }
    let start = as_offset(&hget(&subdir, b"Start"))?;
    let (mut base, mut dir_pos) = (data_pos, 0);
    let base_expr = hget(&subdir, b"Base");
    if base_expr.is_true() {
        // (the table's expressions use only $start, one of this site's variables)
        let vars = Vars::Base {
            start: Scalar::Int(start),
            base: Scalar::Int(base),
        };
        let done = eval_string(et, EvalSite::ExifBase, &base_expr.to_bytes(), vars)?;
        dir_pos -= as_offset(&done.result.unwrap_or_default())?;
        base -= dir_pos;
    }
    let mut dir_name = hget(&subdir, b"DirName");
    if !dir_name.is_true() {
        dir_name = hget(info, b"Name");
    }
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(val)),
        data_len: Some(size),
        dir_start: Some(start),
        dir_len: Some(size - start),
        dir_name: Some(dir_name.to_bytes().into_owned()),
        dir_id: Some(Scalar::from(tag)),
        has_data: hget(&subdir, b"HasData").is_true(),
        multi: Some(hget(&subdir, b"Multi")).filter(Scalar::is_defined),
        data_pos: Some(dir_pos),
        base: Some(base), // (needed for IsOffset tags in binary data)
        ..DirInfo::default()
    };
    if hget(&subdir, b"ByteOrder")
        .to_bytes()
        .starts_with(b"Little")
    {
        set_byte_order(et, b"II");
    }
    let old_group1 = et.member(b"SET_GROUP1");
    if hget(&subdir, b"TagTable").to_bytes().as_ref() == b"Image::ExifTool::QuickTime::Track" {
        *track += 1;
        et.set_member(b"SET_GROUP1", s(&format!("Track{track}")));
    }
    let (sub_table, proc_) = sub_table_and_proc(&subdir)?;
    if size > start {
        // delay processing of ipco box until after all other boxes
        if tag == b"ipco" && !et.member(b"IsItemProperty").is_true() {
            et.item_property_container = Some((dir_info, sub_table, proc_));
        } else if fast < 2 || !hget(info, b"MakerNotes").is_true() {
            process_directory(et, &mut dir_info, &sub_table, proc_.as_ref())?;
        }
    }
    if tag == b"stbl" {
        // process sample data when exiting SampleTable box if extracting embedded
        // (without ExtractEmbedded or ImageDataHash there are no sample tables)
        process_samples(et)?;
    } else if tag == b"minf" {
        et.set_member(b"HandlerType", s("")); // reset handler type at end of media info box
    }
    et.set_member(b"SET_GROUP1", old_group1);
    set_byte_order(et, b"MM");
    Ok(())
}

/// ProcessMOV's last branch, for the value of an atom: the key of its tag.
fn found_value(
    et: &mut ExifTool,
    info: &Scalar,
    val: Scalar,
    data_pos: i64,
) -> Result<Option<Vec<u8>>, PerlError> {
    let format = hget(info, b"Format");
    let val = if format.is_true() {
        let count = Some(hget(info, b"Count"))
            .filter(Scalar::is_defined)
            .map(|c| c.to_iv());
        let val = val.to_bytes();
        let len = Some(val.len() as i64);
        read_value(et, &val, 0, &format.to_bytes(), count, len, false)?.0
    } else {
        val
    };
    let old_base = et.member(b"BASE");
    let set_base = hget(info, b"SetBase").is_true();
    if set_base {
        et.set_member(b"BASE", Scalar::Int(data_pos));
    }
    let key = found_tag(et, info, val, &[])?;
    if set_base {
        et.set_member(b"BASE", old_base);
    }
    // decode if necessary (NOTE: must be done after RawConv)
    if let Some(key) = &key {
        let values = et.member(b"VALUE");
        let decodes = (!format.is_true() || format.to_bytes().starts_with(b"string"))
            && !["Unknown", "ValueConv", "Binary"]
                .iter()
                .any(|k| hget(info, k.as_bytes()).is_true());
        if let (true, Scalar::Str(text)) = (decodes, hget(&values, key)) {
            if text.len() <= 65536 && !text.is_ascii() {
                // the encoding of this is not specified, so use CharsetQuickTime
                // unless the string is valid UTF-8
                let charset = if is_utf8(&text) > 0 {
                    b"UTF8".to_vec()
                } else {
                    et.option("CharsetQuickTime").to_bytes().into_owned()
                };
                let decoded = crate::exiftool::decode(et, Scalar::Str(text), &charset)?;
                hset(&values, key, decoded);
            }
        }
    }
    Ok(key)
}
