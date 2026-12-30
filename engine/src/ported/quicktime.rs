//! Hand-ported table code from QuickTime.pm's tables, in source order.

use crate::exiftool::{convert_unix_time, require_module};
use crate::expr::port::{
    arg, group, numeric_use, reader_call, string_use, subst_literal, substitute, tr_one,
};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{Context, EvalEnv, EvalSite};
use crate::gps::to_dms;
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::quicktime::unpack_lang;
use crate::reader::{aitems, hget, hset, package_var};
use crate::regex;
use crate::writer::make_tiff_header;
use crate::xmp::convert_xmp_date;

use super::exif::{elem, get, get_list, put};
use super::makernotes::matched_val_pt;
use super::olympus::split_val;

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// The RawConv of `%timeInfo`, and of MovieHeader CreateDate, whose text
/// differs: seconds since 1970 from seconds since 1904.
fn time_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    if val.is_true() {
        numeric_use(env, &val, "$val", "numeric ge (>=)")?;
        let offset = Scalar::Int((66 * 365 + 17) * 24 * 3600);
        if !val.num_lt(&offset) || env.reader.option("QuickTimeUTC").is_true() {
            val = val.sub(&offset);
        } else {
            let text = "Patched incorrect time zero for QuickTime date/time tag";
            let args = [Scalar::from(text), Scalar::Int(1)];
            reader_call(env, "Image::ExifTool::Warn", &args)?;
        }
    } else if env.reader.option("StrictDate").is_true() {
        val = Scalar::Undef;
    }
    put(env, "val", val.clone());
    Ok(val)
}

/// MovieHeader CreateDate RawConv.
fn create_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = time_raw_conv(env)?;
    env.reader.set_member(b"CreateDate", val.clone());
    Ok(val)
}

/// FileType CompatibleBrands ValueConv: the brands without a null.
fn compatible_brands(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let brands = val
        .to_bytes()
        .chunks_exact(4)
        .filter(|b| !b.contains(&0))
        .map(Scalar::from)
        .collect();
    Ok(Scalar::new_array(brands))
}

/// MatrixStructure ValueConv: the right column is fixed 2.30, not 16.16.
fn matrix_structure(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut a = split_val(env)?;
    if a.len() < 9 {
        return unsupported("MatrixStructure of fewer than 9 numbers (Perl warns)");
    }
    for i in [2, 5, 8] {
        a[i] = a[i].div(&Scalar::Int(0x4000))?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Meta ItemInformation Condition.
fn item_information(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    env.reader.set_member(b"LastItemID", Scalar::Int(-1));
    let val = matched_val_pt(env)?;
    Ok(Scalar::from_bool(val.to_bytes().starts_with(b"\0")))
}

/// Meta ItemReference Condition.
fn item_reference(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = matched_val_pt(env)?;
    env.reader.set_member(b"ItemRefVersion", perl::ord(&val));
    Ok(Scalar::Int(1))
}

/// Meta MetaImageSize PrintConv.
fn meta_image_size(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let text = val.to_bytes().into_owned();
    if let Some(m) = regex::find_at(br"^(\d+) (\d+) (\d+) (\d+)", "", &text, 0)? {
        let (w, h) = (group(&text, &m, 3), group(&text, &m, 4));
        let size = [&w.to_bytes()[..], b"x", &h.to_bytes(), &text[m.end..]];
        val = Scalar::Str(size.concat());
    }
    put(env, "val", val.clone());
    Ok(val)
}

/// ItemPropCont ImageSpatialExtent RawConv: also the size of the main image.
fn image_spatial_extent(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let dim = perl::unpack(b"x4N*", &get(env, "val").to_bytes())?;
    if dim.len() < 2 {
        return Ok(Scalar::Undef);
    }
    let doc_num = env.reader.member(b"DOC_NUM").unwrap_or_default();
    if !doc_num.is_true() {
        for (name, size) in [("ImageWidth", &dim[0]), ("ImageHeight", &dim[1])] {
            let args = [Scalar::from(name), size.clone()];
            reader_call(env, "Image::ExifTool::FoundTag", &args)?;
        }
    }
    Ok(perl::join(&Scalar::from(" "), &dim))
}

/// ItemPropCont AuxiliaryImageType RawConv.
fn auxiliary_image_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    let Some(text) = val.to_bytes().get(4..).map(<[u8]>::to_vec) else {
        return unsupported("AuxiliaryImageType of fewer than 4 bytes (Perl warns)");
    };
    val = Scalar::Str(text);
    subst_literal(env, &mut val, "$val", br"\0.*", "s", false, b"")?;
    put(env, "val", val.clone());
    Ok(val)
}

/// ItemPropCont RelativeLocation RawConv.
fn relative_location(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", br"^\S+\s+", "", false, b"")?;
    put(env, "val", val.clone());
    Ok(val)
}

/// TrackHeader ImageSizeLookahead RawConv.
fn image_size_lookahead(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    env.reader.set_member(b"ImageSizeLookahead", val);
    Ok(Scalar::Undef)
}

/// MediaHeader MediaLanguageCode ValueConv: a Macintosh language code, or
/// an ISO 639-2 code of 3 letters.
fn media_language_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric lt (<)")?;
    if val.num_lt(&Scalar::Int(0x400)) || val.num_eq(&Scalar::Int(0x7fff)) {
        return Ok(val);
    }
    let code = val.to_iv();
    let letters = [10, 5, 0].map(|shift| ((code >> shift) & 0x1f) as u8 + 0x60);
    Ok(Scalar::from(&letters[..]))
}

/// MediaHeader MediaLanguageCode PrintConv: the name of a Macintosh code.
fn media_language_print(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes().into_owned();
    if !regex::is_match_at(br"^\d+$", "", &text)? {
        return Ok(val);
    }
    require_module("Image::ExifTool::Font")?;
    let languages = package_var("%Image::ExifTool::Font::ttLang")?;
    let name = hget(&hget(&languages, b"Macintosh"), &text);
    if name.is_true() {
        return Ok(name);
    }
    Ok(Scalar::Str([b"Unknown (", &text[..], b")"].concat()))
}

/// `return undef if unpack("N",$val) & 0x01; $_ = substr($val,4);` of the
/// DataRef RawConvs: undef for a reference to the file itself.
fn data_reference(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    match val.split_first_chunk::<4>() {
        None => unsupported("data reference of fewer than 4 bytes (Perl warns)"),
        Some((flags, _)) if flags[3] & 1 != 0 => Ok(Scalar::Undef),
        Some((_, text)) => Ok(Scalar::from(text)),
    }
}

/// DataRef URL RawConv.
fn url(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut url = data_reference(env)?;
    if url.is_defined() {
        subst_literal(env, &mut url, "$_", br"\0.*", "s", false, b"")?;
    }
    Ok(url)
}

/// DataRef URN RawConv: its name and location.
fn urn(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut urn = data_reference(env)?;
    if urn.is_defined() {
        subst_literal(env, &mut urn, "$_", br"\0+", "", false, b"; ")?;
        subst_literal(env, &mut urn, "$_", br"\0.*", "s", false, b"")?;
    }
    Ok(urn)
}

/// Handler HandlerType RawConv.
fn handler_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let handler = val.to_bytes().into_owned();
    let has_handler = match env.reader.member(b"HasHandler") {
        Some(h) if h.is_defined() => h,
        _ => {
            let h = Scalar::new_hash(PerlHash::new());
            env.reader.set_member(b"HasHandler", h.clone());
            h
        }
    };
    let ee_box = package_var("%Image::ExifTool::QuickTime::eeBox")?;
    if !(hget(&has_handler, &handler).is_true()
        || !hget(&ee_box, &handler).is_true()
        || handler == b"vide"
        || env.reader.option("ExtractEmbedded").is_true()
        || env.reader.option("Validate").is_true())
    {
        reader_call(env, "Image::ExifTool::QuickTime::EEWarn", &[])?;
    }
    if handler != b"alis" && handler != b"url " {
        env.reader.set_member(b"HandlerType", val.clone());
    }
    let path = aitems(&env.reader.member(b"PATH").unwrap_or_default());
    if path.len() > 1 && path[path.len() - 2].to_bytes().as_ref() == b"Media" {
        env.reader.set_member(b"MediaType", val.clone());
    }
    hset(&has_handler, &handler, Scalar::Int(1)); // remember all our handlers
    Ok(val)
}

/// The RawConv of HandlerDescription and CompressorName: sometimes this is
/// a Pascal string, and sometimes it is a C string.
fn pascal_or_c_string(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes().into_owned();
    if let Some(&len) = text.first() {
        let len = usize::from(len);
        if len <= 0x1f && len < text.len() {
            val = Scalar::from(&text[1..=len]);
            put(env, "val", val.clone());
        }
    }
    if val.to_bytes().is_empty() {
        return Ok(Scalar::Undef);
    }
    Ok(val)
}

/// Composite AvgBitrate RawConv: the size of all the media data over the
/// duration.
fn avg_bitrate(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vals = get_list(env, "val");
    let (mut size, mut duration) = (elem(&vals, 0), elem(&vals, 1));
    if !duration.is_true() {
        return Ok(Scalar::Undef);
    }
    let time_scale = env.reader.member(b"TimeScale").unwrap_or_default();
    if time_scale.is_true() {
        duration = duration.div(&time_scale)?;
    }
    let mut key = Scalar::from("MediaDataSize");
    loop {
        key = reader_call(env, "Image::ExifTool::NextTagKey", &[key])?;
        if !key.is_true() {
            break;
        }
        let args = [key.clone(), Scalar::from("ValueConv")];
        size = size.add(&reader_call(env, "Image::ExifTool::GetValue", &args)?);
    }
    Ok(size
        .mul(&Scalar::Int(8))
        .div(&duration)?
        .add(&Scalar::Float(0.5))
        .int())
}

/// Main PreviewImage RawConv (in a CR3): the image after a 0x30-byte header.
fn preview_image(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let Some(image) = val.to_bytes().get(0x30..).map(Scalar::from) else {
        return unsupported("PreviewImage of fewer than 48 bytes (Perl warns)");
    };
    put(env, "val", image.clone());
    let args = [Scalar::new_scalar_ref(image), get(env, "tag")];
    reader_call(env, "Image::ExifTool::ValidateImage", &args)
}

/// `$val =~ s/pattern/replacement/; $val`
fn subst_val(env: &mut EvalEnv, pattern: &[u8], replacement: &[u8]) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", pattern, "", false, replacement)?;
    put(env, "val", val.clone());
    Ok(val)
}

/// The ValueConv of `%iso8601Date`: an XMP date, with a colon in its time
/// zone.
fn iso8601_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    require_module("Image::ExifTool::XMP")?;
    let val = convert_xmp_date(&get(env, "val"), false)?.0;
    let zone = br"([-+]\d{2})(\d{2})$";
    let (text, _) = substitute(zone, "", false, &val.to_bytes(), &mut |text, m| {
        let (hours, minutes) = (group(text, m, 1), group(text, m, 2));
        Ok([&hours.to_bytes()[..], b":", &minutes.to_bytes()].concat())
    })?;
    let val = Scalar::Str(text);
    put(env, "val", val.clone());
    Ok(val)
}

/// `sv3d` MetadataSource ValueConv: the text without its nulls.
fn metadata_source(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut text = get(env, "val").to_bytes().into_owned();
    text.retain(|&b| b != 0);
    put(env, "val", Scalar::Str(text.clone()));
    Ok(Scalar::Str(text))
}

/// UserData Rating ValueConv.
fn rating(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let text = get(env, "val").to_bytes().into_owned();
    let (text, _) = substitute(b"^(.{4})(.{4})", "i", false, &text, &mut |text, m| {
        let (entity, criteria) = (group(text, m, 1), group(text, m, 2));
        let (entity, criteria) = (entity.to_bytes(), criteria.to_bytes());
        Ok([b"Entity=", &entity[..], b" Criteria=", &criteria, b" "].concat())
    })?;
    put(env, "val", Scalar::Str(text.clone()));
    Ok(Scalar::Str(text))
}

/// UserData Classification ValueConv.
fn classification(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let text = get(env, "val").to_bytes().into_owned();
    let (text, _) = substitute(b"^(.{4})(.{2})", "i", false, &text, &mut |text, m| {
        let (entity, index) = (group(text, m, 1), group(text, m, 2));
        let index = perl::unpack_scalar(b"n", &index.to_bytes())?;
        let (entity, index) = (entity.to_bytes(), index.to_bytes());
        Ok([b"Entity=", &entity[..], b" Index=", &index, b" "].concat())
    })?;
    put(env, "val", Scalar::Str(text.clone()));
    Ok(Scalar::Str(text))
}

/// The big-endian integer of `bytes` bytes at `pos`, as Get8u, Get16u and
/// Get32u read it: ProcessMOV leaves the byte order at `MM`.
fn get_be(env: &mut EvalEnv, data: &[u8], pos: usize, bytes: usize) -> Result<i64, PerlError> {
    let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
    if order.to_bytes().as_ref() != b"MM" {
        return unsupported("QuickTime value in little-endian byte order");
    }
    let digits = &data[pos..pos + bytes];
    Ok(digits.iter().fold(0, |n, &b| n << 8 | i64::from(b)))
}

/// `$self->Decode($val, $charset)`
fn decode(env: &mut EvalEnv, val: &[u8], charset: &str) -> Result<Vec<u8>, PerlError> {
    let args = [Scalar::from(val), Scalar::from(charset)];
    let text = reader_call(env, "Image::ExifTool::Decode", &args)?;
    Ok(text.to_bytes().into_owned())
}

/// TCMediaInfo FontName ValueConv.
fn font_name(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let charset = env.reader.option("CharsetQuickTime");
    let args = [get(env, "val"), charset];
    reader_call(env, "Image::ExifTool::Decode", &args)
}

/// UserData Keywords RawConv.
fn keywords(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let sep = env.reader.option("ListSep");
    if !val.starts_with(b"\0") {
        // (iPhone)
        let words = val.split(|&b| b == 0).filter(|word| !word.is_empty());
        let words: Vec<Scalar> = words.map(Scalar::from).collect();
        return Ok(perl::join(&sep, &words));
    }
    if val.len() < 7 {
        return Ok(Scalar::from("<err>"));
    }
    let lang = unpack_lang(get_be(env, &val, 4, 2)? as usize, false);
    let num = val[6];
    let mut words = Vec::new();
    let mut pos = 7;
    for _ in 0..num {
        if pos >= val.len() {
            break;
        }
        let len = usize::from(val[pos]);
        pos += 1;
        if pos + len > val.len() {
            break;
        }
        let word = &val[pos..pos + len];
        words.push(if word.starts_with(b"\xfe\xff") {
            Scalar::Str(decode(env, word, "UTF16")?)
        } else {
            Scalar::from(word)
        });
        pos += len;
    }
    let lang = lang.map_or(Vec::new(), |lang| [b"(", &lang[..], b") "].concat());
    Ok(Scalar::Str(lang).concat(&perl::join(&sep, &words)))
}

/// `$val =~ s/pattern//s`: `$1`, or `None` without a match.
fn cut_text(val: &mut Vec<u8>, pattern: &[u8]) -> Result<Option<Vec<u8>>, PerlError> {
    let Some(m) = regex::find_at(pattern, "s", val, 0)? else {
        return Ok(None);
    };
    let text = group(val, &m, 1).to_bytes().into_owned();
    val.drain(m.start..m.end);
    Ok(Some(text))
}

/// UserData LocationInformation RawConv.
fn location_information(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    const UTF16: &[u8] = br"^(\xfe\xff(.{2})*?)\0\0";
    const UTF8: &[u8] = br"^(.*?)\0";
    let err = Ok(Scalar::from("<err>"));
    let mut val = get(env, "val").to_bytes().into_owned();
    let (pattern, charset) = if val.starts_with(b"\xfe\xff") {
        (UTF16, "UTF16")
    } else {
        (UTF8, "UTF8")
    };
    let Some(name) = cut_text(&mut val, pattern)? else {
        return err;
    };
    let mut out = decode(env, &name, charset)?;
    if out.is_empty() {
        out = b"(none)".to_vec();
    }
    if val.len() < 13 {
        return err;
    }
    let role = val[0];
    let mut place = Vec::new();
    for pos in [5, 1, 9] {
        // (GetFixed32s: remove insignificant digits)
        let number = f64::from(get_be(env, &val, pos, 4)? as u32 as i32) / 65536.0;
        let half = if number > 0.0 { 0.5 } else { -0.5 };
        let number = Scalar::Float(number * 1e5 + half).int();
        place.push(number.div(&Scalar::Float(1e5))?);
    }
    let role = ["shooting", "real", "fictional", "reserved"]
        .get(usize::from(role))
        .map_or_else(|| format!("unknown({role})"), |role| role.to_string());
    out.extend(format!(" Role={role}").bytes());
    out.extend(perl::sprintf(b" Lat=%.5f Lon=%.5f Alt=%.2f", &place)?);
    val.drain(..13);
    for name in [" Body=", " Notes="] {
        let text = if let Some(text) = cut_text(&mut val, UTF16)? {
            decode(env, &text, "UTF16")?
        } else if let Some(text) = cut_text(&mut val, UTF8)? {
            decode(env, &text, "UTF8")?
        } else {
            continue;
        };
        out.extend(name.bytes());
        out.extend(text);
    }
    Ok(Scalar::Str(out))
}

/// UserData UserRating ValueConv.
fn user_rating(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    Ok(match val.get(7) {
        Some(rating) => Scalar::Int(i64::from(*rating)),
        None => Scalar::from("<err>"),
    })
}

/// UserData Make and Model RawConv.
fn make_or_model(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", br"^\0{4}..", "s", false, b"")?;
    subst_literal(env, &mut val, "$val", br"\0.*", "", false, b"")?;
    put(env, "val", val.clone());
    Ok(val)
}

/// UserData GarminModel RawConv.
fn garmin_model(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    if val.len() <= 25 {
        return Ok(Scalar::Undef);
    }
    let end = 25 + usize::from(val[24]);
    Ok(val.get(25..end).map_or(Scalar::Undef, Scalar::from))
}

/// UserData ThumbnailTIFF RawConv.
fn thumbnail_tiff(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    if val.len() < 8 {
        return Ok(Scalar::Undef);
    }
    let (w, h) = (get_be(env, &val, 0, 4)?, get_be(env, &val, 4, 4)?);
    let size = i128::from(w) * i128::from(h);
    if (val.len() as i128) < size + 8 {
        return Ok(Scalar::Undef);
    }
    let mut tiff = make_tiff_header(w, h, 1, 8, None, b"");
    tiff.extend_from_slice(&val[8..8 + size as usize]);
    Ok(Scalar::Str(tiff))
}

/// `$$self{DOC_NUM} = ++$$self{DOC_COUNT}; $self->ExtractInfo($image, {
/// ReEntry => 1 }); $$self{DOC_NUM} = 0;`: read the metadata of an image as
/// a sub-document.
pub(super) fn extract_sub_document(env: &mut EvalEnv, image: Scalar) -> Result<(), PerlError> {
    let count = env.reader.member(b"DOC_COUNT").unwrap_or_default();
    let count = count.add(&Scalar::Int(1));
    env.reader.set_member(b"DOC_COUNT", count.clone());
    env.reader.set_member(b"DOC_NUM", count);
    let mut parms = PerlHash::new();
    parms.insert(b"ReEntry".to_vec(), Scalar::Int(1));
    let args = [image, Scalar::new_hash(parms)];
    env.reader
        .call("Image::ExifTool::ExtractInfo", &args, Context::List)?;
    env.reader.set_member(b"DOC_NUM", Scalar::Int(0));
    Ok(())
}

/// UserData PreviewImage RawConv, for Sigma's: the image after a 32-byte
/// header.
fn sigma_preview(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let image = get(env, "val").to_bytes()[0x20..].to_vec();
    let image = Scalar::Str(image);
    put(env, "val", image.clone());
    let args = [Scalar::new_scalar_ref(image), get(env, "tag")];
    let pt = reader_call(env, "Image::ExifTool::ValidateImage", &args)?;
    if pt.is_true() {
        let base = env.reader.member(b"BASE").unwrap_or_default();
        env.reader.set_member(b"BASE", base.add(&Scalar::Int(0x20)));
        extract_sub_document(env, pt.clone())?;
    }
    Ok(pt)
}

/// UserData AccelerometerData ValueConv.
fn accelerometer_data(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = subst_val(env, br"^-?\d+ ", b"")?;
    Ok(Scalar::new_scalar_ref(val))
}

/// UserData TimeStamp ValueConv.
fn time_stamp(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = subst_val(env, b" .*", b"")?;
    convert_unix_time(env, &val, &Scalar::Undef, &Scalar::Undef)
}

/// ItemList DiskNumber and TrackNumber ValueConv.
fn number_of_total(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let bytes = val.to_bytes().into_owned();
    if bytes.len() < 6 {
        return Ok(Scalar::new_scalar_ref(val));
    }
    let a = perl::unpack(b"x2nn", &bytes)?;
    Ok(if a[1].is_true() {
        perl::join(&Scalar::from(" of "), &a)
    } else {
        a[0].clone()
    })
}

/// iTunesInfo VolumeNormalization and iTunSMPB PrintConv.
fn strip_leading_zeros(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let val = regex::replace_all(
        br" 0+(\w)",
        "",
        &val,
        &mut |text: &[u8], m: &perl::Match| {
            Ok([b" ", regex::group(text, m, 1).unwrap_or_default()].concat())
        },
    )?
    .0;
    put(env, "val", Scalar::Str(val));
    subst_val(env, br"^\s+", b"")
}

/// HintTrackInfo MaxDataRate PrintConv.
fn max_data_rate(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let a = perl::split_awk(&get(env, "val"), 0);
    let [time, bytes, ..] = &a[..] else {
        return unsupported("MaxDataRate of fewer than 2 numbers (Perl warns)");
    };
    let args = [bytes.clone(), time.div(&Scalar::Int(1000))?];
    Ok(Scalar::Str(perl::sprintf(b"%d bytes in %.3f s", &args)?))
}

/// AudioSampleDesc AudioFormat RawConv.
fn audio_format(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    env.reader.set_member(b"AudioFormat", val.clone());
    if !regex::is_match_at(br"^[\w ]{4}$", "i", &val.to_bytes())? {
        return Ok(Scalar::Undef);
    }
    // check for protected audio format
    let file_type = env.reader.member(b"FileType").unwrap_or_default();
    if val.to_bytes().as_ref() == b"drms" && file_type.to_bytes().as_ref() == b"M4A" {
        let args = [Scalar::from("M4P")];
        reader_call(env, "Image::ExifTool::OverrideFileType", &args)?;
    }
    Ok(val)
}

/// MetaData TrackProperty RawConv.
fn track_property(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let a = perl::unpack(b"Nnn", &get(env, "val").to_bytes())?;
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// MetaData TimeZone RawConv.
fn time_zone(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    if val.len() < 2 {
        return unsupported("TimeZone of fewer than 2 bytes (Perl warns)");
    }
    let minutes = get_be(env, &val, 0, 2)? as u16 as i16;
    Ok(Scalar::Int(i64::from(minutes)))
}

/// MetaData ProductionDate and ModifyDate ValueConv.
fn slashes_to_colons(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b'/', b':')?;
    put(env, "val", val.clone());
    Ok(val)
}

/// `my @c = split " ", $val;` of the Composite GPS tags: `$c[$i]`.
fn coordinate(env: &mut EvalEnv, i: usize) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    Ok(elem(&perl::split_awk(&val, 0), i))
}

/// Composite GPSAltitude ValueConv.
fn gps_altitude(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let alt = coordinate(env, 2)?;
    if !alt.is_defined() {
        return Ok(alt);
    }
    numeric_use(env, &alt, "$c[2]", "abs")?;
    Ok(alt.abs())
}

/// Composite GPSAltitudeRef ValueConv.
fn gps_altitude_ref(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let alt = coordinate(env, 2)?;
    if !alt.is_defined() {
        return Ok(alt);
    }
    numeric_use(env, &alt, "$c[2]", "numeric lt (<)")?;
    Ok(Scalar::Int(i64::from(alt.num_lt(&Scalar::Int(0)))))
}

/// `ConvertISO6709($val)`: latitude, longitude and altitude in degrees and
/// metres.
fn convert_iso6709(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let text = val.to_bytes().into_owned();
    // (group numbers of the sign, degrees, minutes and seconds)
    type Angle = (usize, &'static [usize]);
    let forms: [(&[u8], [Angle; 2], usize); 3] = [
        // +DD.DDD+DDD.DDD+AA.AAA
        (
            br"^([-+]\d{1,2}(?:\.\d*)?)([-+]\d{1,3}(?:\.\d*)?)([-+]\d+(?:\.\d*)?)?",
            [(0, &[1]), (0, &[2])],
            3,
        ),
        // +DDMM.MMM+DDDMM.MMM+AA.AAA
        (
            br"^([-+])(\d{2})(\d{2}(?:\.\d*)?)([-+])(\d{3})(\d{2}(?:\.\d*)?)([-+]\d+(?:\.\d*)?)?",
            [(1, &[2, 3]), (4, &[5, 6])],
            7,
        ),
        // +DDMMSS.SSS+DDDMMSS.SSS+AA.AAA
        (
            br"^([-+])(\d{2})(\d{2})(\d{2}(?:\.\d*)?)([-+])(\d{3})(\d{2})(\d{2}(?:\.\d*)?)([-+]\d+(?:\.\d*)?)?",
            [(1, &[2, 3, 4]), (5, &[6, 7, 8])],
            9,
        ),
    ];
    for (pattern, angles, altitude) in forms {
        let Some(m) = regex::find_at(pattern, "", &text, 0)? else {
            continue;
        };
        let mut out = Vec::new();
        for (sign, parts) in angles {
            let mut angle = group(&text, &m, parts[0]).add(&Scalar::Int(0));
            for (part, unit) in parts[1..].iter().zip([60, 3600]) {
                angle = angle.add(&group(&text, &m, *part).div(&Scalar::Int(unit))?);
            }
            if sign != 0 && group(&text, &m, sign).to_bytes().as_ref() == b"-" {
                angle = angle.neg();
            }
            out.push(angle);
        }
        let altitude = group(&text, &m, altitude);
        if altitude.is_true() {
            out.push(altitude.add(&Scalar::Int(0)));
        }
        return Ok(perl::join(&Scalar::from(" "), &out));
    }
    Ok(val)
}

/// `ConvertChapterList($val)`: the start time and title of each chapter.
fn convert_chapter_list(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0).to_bytes().into_owned();
    if val.len() < 9 {
        return Ok(Scalar::from("<invalid>"));
    }
    let mut chapters = Vec::new();
    let mut pos = 9;
    for _ in 0..val[8] {
        if pos + 9 > val.len() {
            break;
        }
        // (Get64u)
        let (hi, lo) = (get_be(env, &val, pos, 4)?, get_be(env, &val, pos + 4, 4)?);
        let time = Scalar::from_uv((hi as u64) << 32 | lo as u64);
        let time = time.div(&Scalar::Int(10_000_000))?;
        let len = usize::from(val[pos + 8]);
        if pos + 9 + len > val.len() {
            break;
        }
        let title = &val[pos + 9..pos + 9 + len];
        pos += 9 + len;
        chapters.push(Scalar::Str([&time.to_bytes()[..], b" ", title].concat()));
    }
    Ok(Scalar::new_array(chapters))
}

/// `PrintChapter($val)`: a chapter with its start as hours, minutes and
/// seconds.
fn print_chapter(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let text = val.to_bytes().into_owned();
    let Some(m) = regex::find_at(br"^(\S+) (.*)", "", &text, 0)? else {
        return Ok(val);
    };
    let (mut dur, title) = (group(&text, &m, 1), group(&text, &m, 2));
    numeric_use(env, &dur, "$dur", "division (/)")?;
    let (hour, minute) = (Scalar::Int(3600), Scalar::Int(60));
    let mut h = dur.div(&hour)?.int();
    dur = dur.sub(&h.mul(&hour));
    let mut m = dur.div(&minute)?.int();
    let s = dur.sub(&m.mul(&minute));
    let mut ss = Scalar::Str(perl::sprintf(b"%06.3f", &[s])?);
    if !ss.num_lt(&minute) {
        ss = Scalar::from("00.000");
        m = m.add(&Scalar::Int(1));
        if !m.num_lt(&minute) {
            m = m.sub(&minute);
            h = h.add(&Scalar::Int(1));
        }
    }
    let text = perl::sprintf(b"[%d:%.2d:%s] %s", &[h, m, ss, title])?;
    Ok(Scalar::Str(text))
}

/// `PrintGPSCoordinates($val, $et)`
fn print_gps_coordinates(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let v = perl::split_awk(&arg(args, 0), 0);
    if v.len() < 2 {
        return unsupported("GPSCoordinates of fewer than 2 numbers (Perl warns)");
    }
    let one = Scalar::Int(1);
    let lat = to_dms(env, &v[0], &one, &Scalar::from("N"))?;
    let lon = to_dms(env, &v[1], &one, &Scalar::from("E"))?;
    let mut out = [&lat.to_bytes()[..], b", ", &lon.to_bytes()].concat();
    if let Some(alt) = v.get(2) {
        numeric_use(env, alt, "$v[2]", "numeric lt (<)")?;
        let (alt, side) = if alt.num_lt(&Scalar::Int(0)) {
            (alt.neg(), " m Below")
        } else {
            (alt.clone(), " m Above")
        };
        out.extend_from_slice(b", ");
        out.extend_from_slice(&alt.to_bytes());
        out.extend(side.bytes().chain(*b" Sea Level"));
    }
    Ok(Scalar::Str(out))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
        require Image::ExifTool::XMP;
        $val =  Image::ExifTool::XMP::ConvertXMPDate($val);
        $val =~ s/([-+]\d{2})(\d{2})$/$1:$2/; # add colon to timezone if necessary
        return $val;
    "#,
        port: iso8601_date,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~tr/\0//d; $val",
        port: metadata_source,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~s/^(.{4})(.{4})/Entity=$1 Criteria=$2 /i; $val",
        port: rating,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=~s/^(.{4})(.{2})/"Entity=$1 Index=".unpack("n",$2)." "/ie; $val"#,
        port: classification,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $sep = $self->Options('ListSep');
            return join($sep, split /\0+/, $val) unless $val =~ /^\0/; # (iPhone)
            return '<err>' unless length $val >= 7;
            my $lang = Image::ExifTool::QuickTime::UnpackLang(Get16u(\$val, 4));
            $lang = $lang ? "($lang) " : '';
            my $num = Get8u(\$val, 6);
            my ($i, @vals);
            my $pos = 7;
            for ($i=0; $i<$num; ++$i) {
                last if $pos >= length $val;
                my $len = Get8u(\$val, $pos++);
                last if $pos + $len > length $val;
                my $v = substr($val, $pos, $len);
                $v = $self->Decode($v, 'UTF16') if $v =~ /^\xfe\xff/;
                push @vals, $v;
                $pos += $len;
            }
            return $lang . join($sep, @vals);
        "#,
        port: keywords,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $str;
            if ($val =~ /^\xfe\xff/) {
                $val =~ s/^(\xfe\xff(.{2})*?)\0\0//s or return '<err>';
                $str = $self->Decode($1, 'UTF16');
            } else {
                $val =~ s/^(.*?)\0//s or return '<err>';
                $str = $self->Decode($1, 'UTF8');
            }
            $str = '(none)' unless length $str;
            return '<err>' if length $val < 13;
            my $role = Get8u(\$val, 0);
            my $lon = GetFixed32s(\$val, 1);
            my $lat = GetFixed32s(\$val, 5);
            my $alt = GetFixed32s(\$val, 9);
            my $roleStr = {0=>'shooting',1=>'real',2=>'fictional',3=>'reserved'}->{$role};
            $str .= ' Role=' . ($roleStr || "unknown($role)");
            $str .= sprintf(' Lat=%.5f Lon=%.5f Alt=%.2f', $lat, $lon, $alt);
            $val = substr($val, 13);
            if ($val =~ s/^(\xfe\xff(.{2})*?)\0\0//s) {
                $str .= ' Body=' . $self->Decode($1, 'UTF16');
            } elsif ($val =~ s/^(.*?)\0//s) {
                $str .= ' Body=' . $self->Decode($1, 'UTF8');
            }
            if ($val =~ s/^(\xfe\xff(.{2})*?)\0\0//s) {
                $str .= ' Notes=' . $self->Decode($1, 'UTF16');
            } elsif ($val =~ s/^(.*?)\0//s) {
                $str .= ' Notes=' . $self->Decode($1, 'UTF8');
            }
            return $str;
        "#,
        port: location_information,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return '<err>' unless length $val >= 8;
            unpack('x7C', $val);
        "#,
        port: user_rating,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$val=~s/^\0{4}..//s; $val=~s/\0.*//; $val",
        port: make_or_model,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            return undef unless length($val) > 25;
            my $len = unpack('x24C', $val);
            return undef unless length($val) >= 25 + $len;
            return substr($val, 25, $len);
        "#,
        port: garmin_model,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            return undef if length $val < 8;
            my ($w, $h) = unpack('NN', $val);
            return undef if length $val < $w * $h + 8;
            return MakeTiffHeader($w, $h, 1, 8) . substr($val, 8, $w * $h);
        "#,
        port: thumbnail_tiff,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            $val = substr($val, 0x20);
            my $pt = $self->ValidateImage(\$val, $tag);
            if ($pt) {
                $$self{BASE} += 0x20;
                $$self{DOC_NUM} = ++$$self{DOC_COUNT};
                $self->ExtractInfo($pt, { ReEntry => 1 });
                $$self{DOC_NUM} = 0;
            }
            return $pt;
        "#,
        port: sigma_preview,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val =~ s/^-?\d+ //; \$val",
        port: accelerometer_data,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ s/ .*//; ConvertUnixTime($val)",
        port: time_stamp,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ s/^1 //; $val",
        port: |env| subst_val(env, b"^1 ", b""),
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ s/^.*? //; $val",
        port: |env| subst_val(env, b"^.*? ", b""),
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~s/^sdp /(SDP) /; $val",
        port: |env| subst_val(env, b"^sdp ", b"(SDP) "),
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"my @a=split(" ",$val);sprintf("%d bytes in %.3f s",$a[1],$a[0]/1000)"#,
        port: max_data_rate,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~s/ /, /;$val",
        port: |env| subst_val(env, b" ", b", "),
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            $$self{AudioFormat} = $val;
            return undef unless $val =~ /^[\w ]{4}$/i;
            # check for protected audio format
            $self->OverrideFileType('M4P') if $val eq 'drms' and $$self{FileType} eq 'M4A';
            return $val;
        "#,
        port: audio_format,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ s/.* //; $val",
        port: |env| subst_val(env, b".* ", b""),
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$self->Decode($val, $self->Options("CharsetQuickTime"))"#,
        port: font_name,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"my @a=unpack("Nnn",$val); "@a""#,
        port: track_property,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return \$val unless length($val) >= 6;
            my @a = unpack 'x2nn', $val;
            return $a[1] ? join(' of ', @a) : $a[0];
        "#,
        port: number_of_total,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val=~s/ 0+(\w)/ $1/g; $val=~s/^\s+//; $val",
        port: strip_leading_zeros,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"Get16s(\$val,0)",
        port: time_zone,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~tr{/}{:}; $val",
        port: slashes_to_colons,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @c = split " ", $val; $c[0]"#,
        port: |env| coordinate(env, 0),
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @c = split " ", $val; $c[1]"#,
        port: |env| coordinate(env, 1),
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @c = split " ", $val; defined $c[2] ? abs($c[2]) : undef"#,
        port: gps_altitude,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @c = split " ", $val; defined $c[2] ? ($c[2] < 0 ? 1 : 0) : undef"#,
        port: gps_altitude_ref,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$val = substr($val, 0x30); $self->ValidateImage(\$val, $tag)",
        port: preview_image,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
        if ($val) {
            my $offset = (66 * 365 + 17) * 24 * 3600;
            if ($val >= $offset or $$self{OPTIONS}{QuickTimeUTC}) {
                $val -= $offset;
            } elsif (not $$self{IsWriting}) {
                $self->Warn('Patched incorrect time zero for QuickTime date/time tag',1);
            }
        } else {
            undef $val if $self->Options('StrictDate');
        }
        return $val;
    "#,
        port: time_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"my @a=($val=~/.{4}/sg); @a=grep(!/\0/,@a); \@a",
        port: compatible_brands,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            if ($val) {
                my $offset = (66 * 365 + 17) * 24 * 3600;
                if ($val >= $offset or $$self{OPTIONS}{QuickTimeUTC}) {
                    $val -= $offset;
                } elsif (not $$self{IsWriting}) {
                    $self->Warn('Patched incorrect time zero for QuickTime date/time tag',1);
                }
            } else {
                undef $val if $$self{OPTIONS}{StrictDate};
            }
            return $$self{CreateDate} = $val;
        "#,
        port: create_date,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @a = split ' ',$val;
            $_ /= 0x4000 foreach @a[2,5,8];
            return "@a";
        "#,
        port: matrix_structure,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "$$self{ImageSizeLookahead} = $val; undef",
        port: image_size_lookahead,
    },
    HandPort {
        site: EvalSite::Condition,
        text: r"$$self{LastItemID} = -1; $$valPt =~ /^\0/",
        port: item_information,
    },
    HandPort {
        site: EvalSite::Condition,
        text: "$$self{ItemRefVersion} = ord($$valPt); 1",
        port: item_reference,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val =~ s/^(\d+) (\d+) (\d+) (\d+)/${3}x$4/; $val",
        port: meta_image_size,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my @dim = unpack("x4N*", $val);
            return undef if @dim < 2;
            unless ($$self{DOC_NUM}) {
                $self->FoundTag(ImageWidth => $dim[0]);
                $self->FoundTag(ImageHeight => $dim[1]);
            }
            return join ' ', @dim;
        "#,
        port: image_spatial_extent,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$val = substr($val, 4); $val =~ s/\0.*//s; $val",
        port: auxiliary_image_type,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$val =~ s/^\S+\s+//; $val",
        port: relative_location,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"($val < 0x400 or $val == 0x7fff) ? $val : pack "C*", map { (($val>>$_)&0x1f)+0x60 } 10, 5, 0"#,
        port: media_language_value,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return $val unless $val =~ /^\d+$/;
            require Image::ExifTool::Font;
            return $Image::ExifTool::Font::ttLang{Macintosh}{$val} || "Unknown ($val)";
        "#,
        port: media_language_print,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            # ignore if self-contained (flags bit 0 set)
            return undef if unpack("N",$val) & 0x01;
            $_ = substr($val,4); s/\0.*//s; $_;
        "#,
        port: url,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            return undef if unpack("N",$val) & 0x01;
            $_ = substr($val,4); s/\0+/; /; s/\0.*//s; $_;
        "#,
        port: urn,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            unless ($$self{HasHandler}{$val} or not $Image::ExifTool::QuickTime::eeBox{$val}
                or $val eq 'vide' or $$self{OPTIONS}{ExtractEmbedded} or $$self{OPTIONS}{Validate})
            {
                Image::ExifTool::QuickTime::EEWarn($self);
            }
            $$self{HandlerType} = $val unless $val eq 'alis' or $val eq 'url ';
            $$self{MediaType} = $val if @{$$self{PATH}} > 1 and $$self{PATH}[-2] eq 'Media';
            $$self{HasHandler}{$val} = 1; # remember all our handlers
            return $val;
        "#,
        port: handler_type,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            $val=substr($val,1,ord($1)) if $val=~/^([\0-\x1f])/ and ord($1)<length($val);
            length $val ? $val : undef;
        "#,
        port: pascal_or_c_string,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            return undef unless $val[1];
            $val[1] /= $$self{TimeScale} if $$self{TimeScale};
            my $key = 'MediaDataSize';
            my $size = $val[0];
            for (;;) {
                $key = $self->NextTagKey($key) or last;
                $size += $self->GetValue($key, 'ValueConv');
            }
            return int($size * 8 / $val[1] + 0.5);
        "#,
        port: avg_bitrate,
    },
];

/// `FixWrongFormat($val)`: an image size stored in 16 bits instead of 32.
fn fix_wrong_format(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    if !val.is_true() {
        return Ok(Scalar::Undef);
    }
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let size = val.to_uv();
    if size & 0xfff0_0000 != 0 {
        return Ok(Scalar::Int(((size >> 16) & 0xffff) as i64));
    }
    Ok(val)
}

/// A RawConv that is a sub taking `($val, $et)`, ported in
/// [`crate::quicktime`].
macro_rules! item_parser {
    ($name:literal) => {
        CodePort {
            code: CodeKey::Named($name),
            port: |env, args| reader_call(env, $name, args),
        }
    };
}

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Named("Image::ExifTool::QuickTime::FixWrongFormat"),
        port: fix_wrong_format,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::QuickTime::ConvertISO6709"),
        port: convert_iso6709,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::QuickTime::ConvertChapterList"),
        port: convert_chapter_list,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::QuickTime::PrintChapter"),
        port: print_chapter,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::QuickTime::PrintGPSCoordinates"),
        port: print_gps_coordinates,
    },
    item_parser!("Image::ExifTool::QuickTime::ParseItemLocation"),
    item_parser!("Image::ExifTool::QuickTime::ParseContentDescribes"),
    item_parser!("Image::ExifTool::QuickTime::ParseItemInfoEntry"),
    item_parser!("Image::ExifTool::QuickTime::ParseItemPropAssoc"),
];
