//! Ports of subs from `lib/Image/ExifTool/Exif.pm`, in source order.

use std::collections::BTreeMap;
use std::mem::discriminant;

use crate::exiftool::{
    self, add_tag_to_table, do_unpack_std, extract_binary, found_tag, get_int, get_tag_info,
    get_tag_table, override_file_type, process_directory, read_value, set16u, set_byte_order,
    set_group, warn, Found,
};
use crate::exiftool::{is_float, to_float};
use crate::expr::port::{
    arg, group, numeric_use, reader_call, subst_literal, substitute, tr_one, warn_uninit,
};
use crate::expr::registry::Helper;
use crate::expr::{Context, EvalEnv, EvalSite, Vars};
use crate::perl::{self, Match, PerlError, PerlHash, Scalar};
use crate::reader::{
    as_offset, eval_string, hget, hhash, hkeys, hset, needs_known_tables, package_var, DataPt,
    DirInfo, ExifTool,
};
use crate::regex;
use crate::writeexif::{add_image_data_hash, validate_ifd};

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `BINARY_DATA_LIMIT`: the size of a value that isn't read unless it's
/// needed.
const BINARY_DATA_LIMIT: i64 = 10 * 1024 * 1024;

/// A package variable of Exif.pm, such as `@formatSize`.
fn exif_var(id: &str) -> Scalar {
    package_var(&format!("{}Image::ExifTool::Exif::{}", &id[..1], &id[1..]))
        .expect("Exif.pm data is embedded")
}

/// `$formatSize[$format]` / `$formatName[$format]`
pub(crate) fn format_entry(array: &str, format: i64) -> Scalar {
    match exif_var(array) {
        Scalar::ArrayRef(items) => items
            .borrow()
            .get(format as usize)
            .cloned()
            .unwrap_or_default(),
        _ => unreachable!("{array} is an array"),
    }
}

/// `IdentifyRawFile($et, $comp)`: set TIFF_TYPE and FileType for a
/// TIFF-based RAW format recognized by its Compression value.
pub fn identify_raw_file(et: &mut ExifTool, comp: &Scalar) -> Result<(), PerlError> {
    if et.member(b"FILE_TYPE").to_bytes().as_ref() == b"TIFF"
        && !et.member(b"IdentifiedRawFile").is_true()
    {
        let name = hget(&exif_var("%compression"), &comp.to_bytes());
        if name.is_true() {
            let name = name.to_bytes().into_owned();
            if let Some(m) = regex::find("/^\\w+ ([A-Z]{3}) Compressed$/", &name)? {
                let file_type = group(&name, &m, 1);
                et.set_member(b"TIFF_TYPE", file_type.clone());
                override_file_type(et, &file_type.to_bytes(), None, None);
                et.set_member(b"IdentifiedRawFile", Scalar::Int(1));
            }
        }
    }
    Ok(())
}
/// Whether two values are the same Perl value of the same kind, for the
/// helpers that can't pass a change to an argument back to their caller.
fn unchanged(before: &[Scalar], after: &[Scalar]) -> bool {
    before
        .iter()
        .zip(after)
        .all(|(a, b)| discriminant(a) == discriminant(b) && a.to_bytes() == b.to_bytes())
}

/// The float CalculateLV extracts from each argument.
const LV_FLOAT: &[u8] = br"([+-]?(?=\d|\.\d)\d*(\.\d*)?([Ee]([+-]?\d+))?)";

/// Exif.pm `CalculateLV`: the light value from aperture, shutter speed and
/// ISO. Like Perl, which loops over `@_` with `$_ = $1`, it replaces each
/// argument it accepts with the number extracted from it, up to the first
/// one it rejects.
pub fn calculate_lv(args: &mut [Scalar]) -> Result<Scalar, PerlError> {
    if args.len() < 3 {
        return Ok(Scalar::Undef);
    }
    for a in args.iter_mut() {
        if !a.is_true() {
            return Ok(Scalar::Undef);
        }
        let text = a.to_bytes().into_owned();
        let Some(m) = regex::find_at(LV_FLOAT, "", &text, 0)? else {
            return Ok(Scalar::Undef);
        };
        let one = group(&text, &m, 1);
        if !one.num_gt(&Scalar::Int(0)) {
            return Ok(Scalar::Undef);
        }
        *a = one;
    }
    let num = args[0].mul(&args[0]).mul(&Scalar::Int(100));
    let lv = perl::log(&num.div(&args[1].mul(&args[2]))?)?;
    lv.div(&perl::log(&Scalar::Int(2))?)
}

fn calculate_lv_helper(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut copy = args.to_vec();
    let r = calculate_lv(&mut copy)?;
    if !unchanged(args, &copy) {
        return Err(PerlError::Unsupported(
            "CalculateLV changing its caller's arguments".into(),
        ));
    }
    Ok(r)
}

/// Exif.pm `CalcScaleFactor35efl`: the 35 mm focal length scale factor.
/// `args` are the arguments after the ExifTool object; Perl's
/// `ToFloat(@_)` changes them in place, as here.
pub fn calc_scale_factor_35efl(
    env: &mut EvalEnv,
    args: &mut [Scalar],
) -> Result<Scalar, PerlError> {
    let res = args.get(7).cloned().unwrap_or_default();
    let sens_xy = args.get(4).cloned().unwrap_or_default();
    to_float(args)?;
    // Perl's `shift` from `@_`, which ToFloat changed
    let vals: &[Scalar] = args;
    let mut pos = 0;
    let focal = shift(vals, &mut pos);
    let foc35 = shift(vals, &mut pos);

    if focal.is_true() && foc35.is_true() {
        return foc35.div(&focal);
    }

    let digz = match shift(vals, &mut pos) {
        d if d.is_true() => d,
        _ => Scalar::Int(1),
    };
    let mut diag = shift(vals, &mut pos);
    let sens = shift(vals, &mut pos);
    // calculate Canon sensor size using a dedicated algorithm
    let make = env.reader.member(b"Make").unwrap_or_default();
    if !make.is_defined() {
        warn_uninit(env, "", "string eq")?;
    }
    if make.to_bytes().as_ref() == b"Canon" {
        exiftool::require_module("Image::ExifTool::Canon")?;
        let canon_diag = crate::canon::calc_sensor_diag(env, &[])?;
        if canon_diag.is_true() {
            diag = canon_diag;
        }
    }
    if !(diag.is_true() && is_float(env, &mut diag)?) {
        let sens_match = if sens.is_true() {
            if !sens_xy.is_defined() {
                warn_uninit(env, "$sensXY", "pattern match (m//)")?;
            }
            let text = sens_xy.to_bytes().into_owned();
            regex::find_at(br" (\d+(\.?\d*)?)$", "", &text, 0)?.map(|m| group(&text, &m, 1))
        } else {
            None
        };
        if let Some(one) = sens_match {
            diag = perl::sqrt(&sens.mul(&sens).add(&one.mul(&one)))?;
        } else {
            diag = Scalar::Undef;
            let xsize = shift(vals, &mut pos);
            let ysize = shift(vals, &mut pos);
            if xsize.is_true() && ysize.is_true() {
                // validate by checking aspect ratio because FocalPlaneX/YSize is not reliable
                let a = xsize.div(&ysize)?;
                if a.sub(&Scalar::Float(1.3333))
                    .abs()
                    .num_lt(&Scalar::Float(0.1))
                    || a.sub(&Scalar::Float(1.5)).abs().num_lt(&Scalar::Float(0.1))
                {
                    diag = perl::sqrt(&xsize.mul(&xsize).add(&ysize.mul(&ysize)))?;
                }
            }
        }
        if !diag.is_true() {
            // get number of mm in units (assume inches unless otherwise specified)
            let key = match shift(vals, &mut pos) {
                k if k.is_true() => k,
                _ if res.is_true() => res.clone(),
                _ => Scalar::from(""),
            };
            let units = match key.to_bytes().as_ref() {
                b"3" | b"cm" => Scalar::Int(10),
                b"4" | b"mm" => Scalar::Int(1),
                b"5" | b"um" => Scalar::Float(0.001),
                _ => Scalar::Float(25.4),
            };
            let mut x_res = shift(vals, &mut pos);
            if !x_res.is_true() {
                return Ok(Scalar::Undef);
            }
            let mut y_res = match shift(vals, &mut pos) {
                y if y.is_true() => y,
                _ => x_res.clone(),
            };
            if !is_float(env, &mut x_res)? || x_res.num_eq(&Scalar::Int(0)) {
                return Ok(Scalar::Undef);
            }
            if !is_float(env, &mut y_res)? || y_res.num_eq(&Scalar::Int(0)) {
                return Ok(Scalar::Undef);
            }
            let (mut w, mut h);
            loop {
                if vals.len().saturating_sub(pos) < 2 {
                    return Ok(Scalar::Undef);
                }
                w = shift(vals, &mut pos);
                h = shift(vals, &mut pos);
                if !(w.is_true() && h.is_true()) {
                    continue;
                }
                let a = w.div(&h)?;
                if a.num_gt(&Scalar::Float(0.5)) && a.num_lt(&Scalar::Int(2)) {
                    break; // stop if we get a reasonable value
                }
            }
            // calculate focal plane size in mm
            w = w.mul(&units.div(&x_res)?);
            h = h.mul(&units.div(&y_res)?);
            diag = perl::sqrt(&w.mul(&w).add(&h.mul(&h)))?;
            // make sure size is reasonable
            if !(diag.num_gt(&Scalar::Int(1)) && diag.num_lt(&Scalar::Int(100))) {
                return Ok(Scalar::Undef);
            }
        }
    }
    perl::sqrt(&Scalar::Int(36 * 36 + 24 * 24))?
        .mul(&digz)
        .div(&diag)
}

/// Perl's `shift` from `@_` (`args` from position `pos` on).
fn shift(args: &[Scalar], pos: &mut usize) -> Scalar {
    let v = args.get(*pos).cloned().unwrap_or_default();
    *pos += 1;
    v
}

fn calc_scale_factor_35efl_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut copy = args.to_vec();
    let r = calc_scale_factor_35efl(env, &mut copy)?;
    if !unchanged(args, &copy) {
        return Err(PerlError::Unsupported(
            "CalcScaleFactor35efl changing its caller's arguments".into(),
        ));
    }
    Ok(r)
}

/// Exif.pm `PrintFraction`: an exposure compensation as a fraction.
pub fn print_fraction(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args.first().cloned().unwrap_or_default();
    if !val.is_defined() {
        return Ok(Scalar::Undef);
    }
    numeric_use(env, &val, "$val", "multiplication (*)")?;
    let val = val.mul(&Scalar::Float(1.00001)); // avoid round-off errors
                                                // int($x)/$x > 0.999
    let close = |x: &Scalar| -> Result<bool, PerlError> {
        Ok(x.int().div(x)?.num_gt(&Scalar::Float(0.999)))
    };
    let (val2, val3) = (val.mul(&Scalar::Int(2)), val.mul(&Scalar::Int(3)));
    let str = if !val.is_true() {
        b"0".to_vec()
    } else if close(&val)? {
        perl::sprintf(b"%+d", &[val.int()])?
    } else if close(&val2)? {
        perl::sprintf(b"%+d/2", &[val2.int()])?
    } else if close(&val3)? {
        perl::sprintf(b"%+d/3", &[val3.int()])?
    } else {
        perl::sprintf(b"%+.3g", &[val])?
    };
    Ok(Scalar::Str(str))
}

/// Exif.pm `ConvertExifText`: an EXIF text value (an 8-byte character-code
/// header, then the text) as a string. `args` follow the ExifTool object:
/// `($val, $asciiFlex, $tag)`. Decoding (the `CharsetEXIF` option, UNICODE
/// and JIS texts) goes through ExifTool's `Decode`, reached through the
/// reader.
pub fn convert_exif_text(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, ascii_flex) = (arg(args, 0), arg(args, 1));
    let mut tag = arg(args, 2);
    // return $val if length($val) < 8;
    let len = perl::length(&val);
    if !len.is_defined() {
        warn_uninit(env, "length($val)", "numeric lt (<)")?;
    }
    if len.num_lt(&Scalar::Int(8)) {
        return Ok(val);
    }
    let bytes = val.to_bytes().into_owned();
    let id = bytes[..8].to_vec();
    let mut text = bytes[8..].to_vec();
    let mut type_: Option<Vec<u8>> = None;
    env.reader.delete_member(b"WrongByteOrder");
    let validate = env.reader.option("Validate").is_true();
    let for_tag = |tag: &Scalar| -> Vec<u8> {
        if tag.is_true() {
            [b" for ".as_slice(), &tag.to_bytes()].concat()
        } else {
            Vec::new()
        }
    };
    if validate {
        if let Some(m) = regex::find_at(br"^(ASCII|UNICODE|JIS)?\0* \0*$", "", &id, 0)? {
            let kind = match group(&id, &m, 1) {
                Scalar::Undef => Scalar::from("Undefined"),
                k => k,
            };
            let msg = [
                kind.to_bytes().as_ref(),
                b" text header",
                &for_tag(&tag),
                b" has spaces instead of nulls",
            ]
            .concat();
            warn_call(env, msg)?;
        }
    }
    if regex::find_at(br"^(ASCII)?(\0|[\0 ]+$)", "", &id, 0)?.is_some() {
        // truncate at the null terminator
        if let Some(m) = regex::find_at(br"\0.*", "s", &text, 0)? {
            text.truncate(m.start);
        }
        if ascii_flex.is_true() && ascii_flex.to_bytes().as_ref() == b"1" {
            let enc = env.reader.option("CharsetEXIF");
            if enc.is_true() {
                text = decode(env, text, &[enc])?;
            }
        }
    } else if let Some(m) = regex::find_at(br"^(UNICODE)[\0 ]$", "", &id, 0)? {
        type_ = Some(group(&id, &m, 1).to_bytes().into_owned());
        text = decode(env, text, &[Scalar::from("UTF16"), Scalar::from("Unknown")])?;
    } else if let Some(m) = regex::find_at(br"^(JIS)[\0 ]{5}$", "", &id, 0)? {
        type_ = Some(group(&id, &m, 1).to_bytes().into_owned());
        text = decode(env, text, &[Scalar::from("JIS"), Scalar::from("Unknown")])?;
    } else {
        if ascii_flex.is_true() && ascii_flex.to_bytes().as_ref() != b"1" {
            tag = ascii_flex.clone();
        }
        warn_call(
            env,
            [b"Invalid EXIF text encoding".as_slice(), &for_tag(&tag)].concat(),
        )?;
        text = [id.as_slice(), &text].concat();
    }
    let wrong_order = env.reader.member(b"WrongByteOrder").unwrap_or_default();
    if wrong_order.is_true() && validate {
        let tag_part = if tag.is_true() {
            [b" ".as_slice(), &tag.to_bytes()].concat()
        } else {
            Vec::new()
        };
        let type_part = type_
            .map(|t| [b" ".as_slice(), &t].concat())
            .unwrap_or_default();
        warn_call(
            env,
            [
                b"Wrong byte order for EXIF".as_slice(),
                &tag_part,
                &type_part,
                b" text",
            ]
            .concat(),
        )?;
    }
    // $str =~ s/ +$//;  (`$` also matches before a final newline)
    if let Some(m) = regex::find_at(br" +$", "", &text, 0)? {
        text.drain(m.start..m.end);
    }
    Ok(Scalar::Str(text))
}

/// `$et->Warn($msg)`
fn warn_call(env: &mut EvalEnv, msg: Vec<u8>) -> Result<(), PerlError> {
    env.reader.call(
        "Image::ExifTool::Warn",
        &[Scalar::Str(msg)],
        Context::Scalar,
    )?;
    Ok(())
}

/// `$et->Decode($str, ...)`
fn decode(env: &mut EvalEnv, text: Vec<u8>, rest: &[Scalar]) -> Result<Vec<u8>, PerlError> {
    let mut args = vec![Scalar::Str(text)];
    args.extend_from_slice(rest);
    let out = env
        .reader
        .call("Image::ExifTool::Decode", &args, Context::Scalar)?;
    Ok(out
        .last()
        .cloned()
        .unwrap_or_default()
        .to_bytes()
        .into_owned())
}

/// ExifTool.pm `GetRational64u($dataPt, $pos)`, called by table code.
fn get_rational64u(env: &mut EvalEnv, data_pt: &Scalar, pos: i64) -> Result<Scalar, PerlError> {
    let numer = do_unpack_std(env, b'L', data_pt, &Scalar::Int(pos))?;
    let denom = do_unpack_std(env, b'L', data_pt, &Scalar::Int(pos + 4))?;
    if !denom.is_true() {
        return Ok(Scalar::from(if numer.is_true() { "inf" } else { "undef" }));
    }
    let v = perl::sprintf(b"%.10g", &[numer.div(&denom)?])?;
    Ok(Scalar::Str(v))
}

/// Exif.pm `PrintSFR($val)`: each column of a SpatialFrequencyResponse, with
/// its name.
fn print_sfr(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let bytes = val.to_bytes();
    if bytes.len() <= 4 {
        return Ok(val.clone());
    }
    let data_pt = Scalar::new_scalar_ref(val.clone());
    let n = do_unpack_std(env, b'S', &data_pt, &Scalar::Int(0))?.to_iv();
    let m = do_unpack_std(env, b'S', &data_pt, &Scalar::Int(2))?.to_iv();
    let mut cols = regex::split(br"\0", "", &Scalar::from(&bytes[4..]), n + 1)?;
    let pos = bytes.len() as i64 - 8 * n * m;
    if !(cols.len() as i64 == n + 1 && pos >= 4) {
        return Ok(val.clone());
    }
    cols.pop();
    for (i, col) in (0..).zip(&mut cols) {
        let mut rows = Vec::new();
        for j in 0..m {
            rows.push(get_rational64u(env, &data_pt, pos + 8 * (i + j * n))?);
        }
        let rows = perl::join(&Scalar::from(","), &rows);
        *col = col.concat(&Scalar::from("=")).concat(&rows);
    }
    Ok(perl::join(&Scalar::from("; "), &cols))
}

/// Exif.pm `PrintParameter`: a numerical parameter with its sign (an
/// `OTHER` sub: `($val, $inv, $conv)`).
pub fn print_parameter(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args.first().cloned().unwrap_or_default();
    if args.get(1).is_some_and(Scalar::is_true) {
        return Ok(val);
    }
    numeric_use(env, &val, "$val", "numeric gt (>)")?;
    if val.num_gt(&Scalar::Int(0)) {
        if val.num_gt(&Scalar::Int(0xfff0)) {
            // a negative value in disguise?
            return Ok(val.sub(&Scalar::Int(0x10000)));
        }
        return Ok(Scalar::from("+").concat(&val));
    }
    Ok(val)
}

/// Exif.pm `RedBlueBalance`: the red (`$blue` 0) or blue (1) balance from
/// the first WB levels argument that has enough levels, else from the
/// last two arguments. The `@rggbLookup` indices come from the extracted
/// tables.
pub fn red_blue_balance(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let lookup = crate::tables::package_var("my @Image::ExifTool::Exif::rggbLookup")
        .map_err(|e| PerlError::Unsupported(format!("@rggbLookup is not extracted: {e:?}")))?
        .and_then(|d| d.as_array())
        .ok_or_else(|| {
            PerlError::Unsupported("@rggbLookup is not in the extracted tables".into())
        })?;
    let blue = args.first().cloned().unwrap_or_default();
    let mut rest = args.iter().skip(1).cloned();
    let index = |row: &crate::tables::PerlArray, i: &Scalar| -> i64 {
        row.get(i.to_iv() as usize)
            .and_then(|d| d.as_int())
            .expect("@rggbLookup rows hold four integers")
    };
    // a level the lookup indexes; a missing one would warn with a name a
    // port can't be sure of
    let level = |env: &mut EvalEnv, levels: &[Scalar], i: i64| -> Result<Scalar, PerlError> {
        let v = levels.get(i as usize).cloned().ok_or_else(|| {
            PerlError::Unsupported(format!("RedBlueBalance reading missing level {i}"))
        })?;
        numeric_use(env, &v, "", "numeric operation")?;
        Ok(v)
    };
    let blue3 = blue.mul(&Scalar::Int(3));
    let mut val = Scalar::Undef;
    for row in lookup.iter() {
        let row = row.as_array().expect("@rggbLookup rows are arrays");
        let levels = rest.next().unwrap_or_default();
        if !levels.is_true() {
            continue;
        }
        let levels = perl::split_awk(&levels, 0);
        if levels.len() < 2 {
            continue;
        }
        let mut g = Scalar::Int(index(row, &Scalar::Int(1)));
        if g.num_lt(&Scalar::Int(4)) {
            if levels.len() < 3 {
                continue;
            }
            let a = level(env, &levels, g.to_iv())?;
            let b = level(env, &levels, index(row, &Scalar::Int(2)))?;
            g = a.add(&b).div(&Scalar::Int(2))?;
            if !g.is_true() {
                continue;
            }
        } else if level(env, &levels, index(row, &blue3))?.num_lt(&Scalar::Int(4)) {
            g = Scalar::Int(1); // Some Nikon cameras use a scaling factor of 1 (E5700)
        }
        val = level(env, &levels, index(row, &blue3))?.div(&g)?;
        break;
    }
    if !val.is_defined() {
        let a = rest.next().unwrap_or_default();
        let b = rest.next().unwrap_or_default();
        if a.is_true() && b.is_true() {
            numeric_use(env, &a, "", "division (/)")?;
            numeric_use(env, &b, "", "division (/)")?;
            val = a.div(&b)?;
        }
    }
    Ok(val)
}

/// Exif.pm `PrintExposureTime`: an exposure time as a fraction. (Perl
/// leaves the result in the global `$_` too, which no table code reads.)
pub fn print_exposure_time(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut secs = args.first().cloned().unwrap_or_default();
    if !is_float(env, &mut secs)? {
        return Ok(secs);
    }
    if secs.num_lt(&Scalar::Float(0.25001)) && secs.num_gt(&Scalar::Int(0)) {
        let n = perl::int(&Scalar::Float(0.5).add(&Scalar::Int(1).div(&secs)?));
        return Ok(Scalar::Str(perl::sprintf(b"1/%d", &[n])?));
    }
    let mut s = Scalar::Str(perl::sprintf(b"%.1f", &[secs])?);
    subst_literal(env, &mut s, "$_", br"\.0$", "", false, b"")?;
    Ok(s)
}

/// Exif.pm `PrintFNumber`: an f-number rounded to 1 decimal place, or 2
/// below 1.0.
pub fn print_fnumber(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = args.first().cloned().unwrap_or_default();
    if is_float(env, &mut val)? && val.num_gt(&Scalar::Int(0)) {
        let format: &[u8] = if val.num_lt(&Scalar::Int(1)) {
            b"%.2f"
        } else {
            b"%.1f"
        };
        val = Scalar::Str(perl::sprintf(format, &[val])?);
    }
    Ok(val)
}

/// Exif.pm `DecodeCFAPattern($self, $val)`: the raw pattern as a string of
/// numbers, the two sizes first.
pub fn decode_cfa_pattern(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = arg(args, 0).to_bytes().into_owned();
    let warn = |env: &mut EvalEnv, msg: &str| {
        reader_call(
            env,
            "Image::ExifTool::Warn",
            &[Scalar::from(msg), Scalar::Int(1)],
        )
    };
    // some panasonic cameras (SV-AS3, SV-AS30) write this in ascii (very odd)
    if regex::find_at(b"^[0-6]+$", "", &val, 0)?.is_some() {
        warn(env, "Incorrectly formatted CFAPattern")?;
        for b in val.iter_mut().filter(|b| b.is_ascii_digit()) {
            *b -= b'0';
        }
    }
    if val.len() < 4 {
        return Ok(Scalar::Str(val));
    }
    let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
    let little = order.to_bytes().as_ref() == b"II";
    let mut a = perl::unpack(if little { b"v2C*" } else { b"n2C*" }, &val)?;
    let too_few = |a: &[Scalar], x: i64, y: i64| 2 + x * y > a.len() as i64;
    let (x, y) = (a[0].to_iv(), a[1].to_iv());
    if too_few(&a, x, y) {
        // try swapping byte order (I have seen this order different than in EXIF)
        let swap = |n: i64| i64::from((n as u16).swap_bytes());
        if too_few(&a, swap(x), swap(y)) {
            warn(env, "Invalid CFAPattern")?;
        } else {
            (a[0], a[1]) = (Scalar::Int(swap(x)), Scalar::Int(swap(y)));
        }
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Exif.pm `PrintCFAPattern($val)`: the colors, a row at a time.
pub fn print_cfa_pattern(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let a = perl::split_awk(&arg(args, 0), 0);
    if a.len() < 2 {
        return Ok(Scalar::from("<truncated data>"));
    }
    if !a[0].is_true() || !a[1].is_true() {
        return Ok(Scalar::from("<zero pattern size>"));
    }
    for v in &a {
        numeric_use(env, v, "", "multiplication (*)")?;
    }
    let (rows, columns) = (as_offset(&a[0])?, as_offset(&a[1])?);
    let end = 2 + rows * columns;
    if end > a.len() as i64 {
        return Ok(Scalar::from("<invalid pattern size>"));
    }
    let colors = ["Red", "Green", "Blue", "Cyan", "Magenta", "Yellow", "White"];
    let mut out = String::from("[");
    let mut pos = 2;
    loop {
        let color = as_offset(&a[pos as usize])? as usize;
        out.push_str(colors.get(color).unwrap_or(&"Unknown"));
        pos += 1;
        if pos >= end {
            break;
        }
        out.push_str(if (pos - 2) % columns != 0 { "," } else { "][" });
    }
    out.push(']');
    Ok(Scalar::from(out.as_str()))
}

/// Exif.pm `PrintOpcode($val, $inv, $conv)`: the name of each opcode in a DNG
/// OpcodeList. An `OTHER` sub.
pub fn print_opcode(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, inv, conv) = (arg(args, 0), arg(args, 1), arg(args, 2));
    if inv.is_true() {
        return Ok(Scalar::Undef); // (can't do inverse conversion)
    }
    let Scalar::ScalarRef(val) = val else {
        return unsupported("PrintOpcode of a value that isn't a scalar reference");
    };
    let val = val.borrow().to_bytes().into_owned();
    if val.len() <= 4 {
        return Ok(Scalar::from(""));
    }
    // unpack("x${pos}N4", $$val), one number at a time
    let get = |pos: usize| u32::from_be_bytes(val[pos..pos + 4].try_into().expect("4 bytes"));
    let num = get(0);
    let mut pos = 4;
    let mut ops = Vec::new();
    for _ in 0..num {
        if pos + 16 > val.len() {
            ops.push(Scalar::from("<err>"));
            break;
        }
        let (op, len) = (get(pos), get(pos + 12));
        let name = hget(&conv, op.to_string().as_bytes());
        ops.push(if name.is_true() {
            name
        } else {
            Scalar::from(format!("[opcode {op}]").as_str())
        });
        pos += 16 + len as usize;
    }
    Ok(perl::join(&Scalar::from(", "), &ops))
}

/// Exif.pm `PrintLensInfo`: the four LensInfo values as a lens description.
pub fn print_lens_info(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args.first().cloned().unwrap_or_default();
    if !val.is_defined() {
        warn_uninit(env, "$val", "split")?;
    }
    let mut vals = perl::split_awk(&val, 0);
    if vals.len() != 4 {
        return Ok(val);
    }
    let mut c = 0;
    for v in vals.iter_mut() {
        if is_float(env, v)? {
            c += 1;
            continue;
        }
        let b = v.to_bytes().into_owned();
        if b == b"inf" || b == b"undef" {
            *v = Scalar::from("?");
            c += 1;
        }
    }
    if c != 4 {
        return Ok(val);
    }
    let mut out = vals[0].clone();
    // (the Pentax Q writes zero for upper value of fixed-focal-length lenses)
    if vals[1].is_true() && !vals[1].str_eq(&vals[0]) {
        out = out.concat(&Scalar::from("-")).concat(&vals[1]);
    }
    out = out.concat(&Scalar::from("mm f/")).concat(&vals[2]);
    if vals[3].is_true() && !vals[3].str_eq(&vals[2]) {
        out = out.concat(&Scalar::from("-")).concat(&vals[3]);
    }
    Ok(out)
}

/// `$v =~ /pattern/flags` on a value Perl names `name` in its
/// "uninitialized" warning.
fn match_named(
    env: &mut EvalEnv,
    pattern: &[u8],
    flags: &str,
    v: &Scalar,
    name: &str,
) -> Result<Option<(Vec<u8>, Match)>, PerlError> {
    if !v.is_defined() {
        warn_uninit(env, name, "pattern match (m//)")?;
    }
    let text = v.to_bytes().into_owned();
    Ok(regex::find_at(pattern, flags, &text, 0)?.map(|m| (text, m)))
}

/// Exif.pm `GetLensInfo` (without the `$unk` argument, which no caller
/// here passes): the short and long focal lengths and the maximum
/// apertures at each, from a lens description; `None` (Perl's empty list)
/// when the description has no focal length and aperture.
fn get_lens_info(lens: &[u8]) -> Result<Option<[Scalar; 4]>, PerlError> {
    let pat = br"(\d+(?:\.\d+)?)(?:-(\d+(?:\.\d+)?))?\s*mm.*?(?:[fF]\/?\s*)(\d+(?:\.\d+)?)(?:-(\d+(?:\.\d+)?))?";
    let Some(m) = regex::find_at(pat, "", lens, 0)? else {
        return Ok(None);
    };
    let mut a = [
        group(lens, &m, 1),
        group(lens, &m, 2),
        group(lens, &m, 3),
        group(lens, &m, 4),
    ];
    if !a[1].is_true() {
        a[1] = a[0].clone();
    }
    if !a[3].is_true() {
        a[3] = a[2].clone();
    }
    Ok(Some(a))
}

/// Exif.pm `MatchLensModel`: narrow the candidate lenses by the focal
/// length, aperture and version (`I+`, `USM`) in the LensModel string. The
/// values captured from LensModel go into the patterns unquoted, as in Perl.
pub(crate) fn match_lens_model(
    try_: &mut Vec<Scalar>,
    lens_model: &Scalar,
) -> Result<(), PerlError> {
    if !(try_.len() > 1 && lens_model.is_true()) {
        return Ok(());
    }
    let model = lens_model.to_bytes().into_owned();
    let narrow = |try_: &mut Vec<Scalar>, pattern: &[u8], flags: &str| -> Result<(), PerlError> {
        let mut filt = Vec::new();
        for t in try_.iter() {
            if regex::find_at(pattern, flags, &t.to_bytes(), 0)?.is_some() {
                filt.push(t.clone());
            }
        }
        if !filt.is_empty() && filt.len() < try_.len() {
            *try_ = filt;
        }
        Ok(())
    };
    // filter by focal length
    if let Some(m) = regex::find_at(br"((\d+-)?\d+mm)", "", &model, 0)? {
        let focal = group(&model, &m, 1).to_bytes().into_owned();
        narrow(try_, &focal, "")?;
    }
    // filter by aperture
    if try_.len() > 1 {
        if let Some(m) = regex::find_at(br"(?:F/?|1:)(\d+(\.\d+)?)", "i", &model, 0)? {
            let fnum = group(&model, &m, 1).to_bytes().into_owned();
            let pattern = [b"(F/?|1:)".as_slice(), &fnum, br"(\b|[A-Z])"].concat();
            narrow(try_, &pattern, "i")?;
        }
    }
    // filter by model version, and other lens parameters
    for pat in [b"I+".as_slice(), b"USM"] {
        if try_.len() <= 1 {
            continue;
        }
        let Some(m) = regex::find_at(&[br"\b(".as_slice(), pat, br")\b"].concat(), "", &model, 0)?
        else {
            continue;
        };
        let val = group(&model, &m, 1).to_bytes().into_owned();
        narrow(try_, &[br"\b".as_slice(), &val, br"\b"].concat(), "")?;
    }
    Ok(())
}

/// Exif.pm `%sonyEtype`, which `PrintLensID` builds from Sony.pm's E-mount
/// lens types: every lens name, once, as a choice for LensType 65535.
fn sony_etype() -> Result<Scalar, PerlError> {
    exiftool::require_module("Image::ExifTool::Sony")?;
    let types = package_var("%Image::ExifTool::Sony::sonyLensTypes2")?;
    let mut sony_etype = PerlHash::new();
    let mut did = std::collections::HashSet::new();
    for key in hkeys(&types) {
        let name = hget(&types, &key).to_bytes().into_owned();
        let (lens, _) =
            crate::expr::port::substitute(b" or .*", "", false, &name, &mut |_, _| Ok(Vec::new()))?;
        if !did.insert(lens.clone()) {
            continue;
        }
        let i = match sony_etype.len() {
            0 => b"65535".to_vec(),
            index => format!("65535.{index}").into_bytes(),
        };
        sony_etype.insert(i, Scalar::Str(lens));
    }
    Ok(Scalar::new_hash(sony_etype))
}

/// Exif.pm `PrintLensID`: the lens name from LensType, narrowed by the
/// other lens tags when several lenses share a LensType. `args` follow the
/// ExifTool object: (LensType print value, PrintConv hash, LensSpec print
/// value, LensType, FocalLength, MaxAperture, MaxApertureValue,
/// MinFocalLength, MaxFocalLength, LensModel, LensFocalRange, LensSpec).
pub fn print_lens_id(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut lens_type_prt = arg(args, 0);
    let mut print_conv = arg(args, 1);
    let lens_spec_prt = arg(args, 2);
    let mut lens_type = arg(args, 3);
    let focal_length = arg(args, 4);
    let mut max_aperture = arg(args, 5);
    let max_aperture_value = arg(args, 6);
    let mut short_focal = arg(args, 7);
    let mut long_focal = arg(args, 8);
    let lens_model = arg(args, 9);
    let lens_focal_range = arg(args, 10);
    // this logic relies on the LensType lookup:
    if !lens_type.is_defined() {
        return Ok(Scalar::Undef);
    }
    if !print_conv.is_true() {
        // $$et{TAG_INFO}{LensType}{PrintConv}, autovivifying as an rvalue
        let tag_info = match env.reader.member(b"TAG_INFO") {
            Some(t @ Scalar::HashRef(_)) => t,
            _ => {
                return Err(PerlError::Unsupported(
                    "PrintLensID without TAG_INFO".into(),
                ))
            }
        };
        let lens_info = hget(&tag_info, b"LensType");
        print_conv = match lens_info {
            Scalar::HashRef(_) => hget(&lens_info, b"PrintConv"),
            Scalar::Undef => {
                return Err(PerlError::Unsupported(
                    "PrintLensID autovivifying $$et{TAG_INFO}{LensType}".into(),
                ))
            }
            other => {
                return Err(PerlError::Unsupported(format!(
                    "TAG_INFO LensType {other:?}"
                )))
            }
        };
    }
    // just copy the LensType PrintConv value if it was a lens name
    if print_conv.ref_type() != Some("HASH") {
        let first = match &print_conv {
            Scalar::ArrayRef(a) => a.borrow().first().cloned(),
            _ => None,
        };
        if let Some(h @ Scalar::HashRef(_)) = first {
            print_conv = h;
            crate::expr::port::subst_literal(
                env,
                &mut lens_type_prt,
                "$lensTypePrt",
                b";.*",
                "",
                false,
                b"",
            )?;
            crate::expr::port::subst_literal(
                env,
                &mut lens_type,
                "$lensType",
                b" .*",
                "",
                false,
                b"",
            )?;
        } else {
            if match_named(env, b"mm", "", &lens_type_prt, "$lensTypePrt")?.is_some() {
                return Ok(lens_type_prt);
            }
            if !lens_type_prt.is_defined() {
                warn_uninit(env, "$lensTypePrt", "substitution (s///)")?;
            }
            let (out, n) = crate::expr::port::substitute(
                br"(\d)\/F",
                "",
                false,
                &lens_type_prt.to_bytes(),
                &mut |s, m| Ok([group(s, m, 1).to_bytes().as_ref(), b"mm F"].concat()),
            )?;
            if n > 0 {
                return Ok(Scalar::Str(out));
            }
            return Ok(Scalar::Undef);
        }
    }
    // get LensSpec information if available (Sony)
    let mut spec: Option<[Scalar; 4]> = None;
    if lens_spec_prt.is_true() {
        spec = get_lens_info(&lens_spec_prt.to_bytes())?;
        // (make sure the aperture isn't zero)
        if spec.as_ref().is_some_and(|a| !a[2].is_true()) {
            spec = None;
        }
    }
    // use MaxApertureValue if MaxAperture is not available
    if !max_aperture.is_true() {
        max_aperture = max_aperture_value;
    }
    if lens_focal_range.is_true() {
        let text = lens_focal_range.to_bytes().into_owned();
        if let Some(m) = regex::find_at(br"^(\d+)(?: (?:to )?(\d+))?$", "", &text, 0)? {
            short_focal = group(&text, &m, 1);
            let lf = group(&text, &m, 2);
            long_focal = if lf.is_true() {
                lf
            } else {
                short_focal.clone()
            };
        }
    }
    let make = env.reader.member(b"Make").unwrap_or_default();
    if !make.is_defined() {
        warn_uninit(env, "", "string eq")?;
    }
    if make.to_bytes().as_ref() == b"SONY" {
        numeric_use(env, &lens_type, "$lensType", "numeric ne (!=)")?;
        if lens_type.to_bytes().as_ref() == b"65535" {
            // patch for manual lens (forum17379)
            let lens = hget(&print_conv, b"65535");
            if lens.is_true() && !focal_length.is_true() {
                numeric_use(env, &max_aperture, "$maxAperture", "numeric eq (==)")?;
                if max_aperture.num_eq(&Scalar::Int(1)) {
                    return Ok(lens);
                }
            }
            // handle Sony E-type lenses when LensType2 isn't valid (NEX/ILCE models only)
            let model = env.reader.member(b"Model").unwrap_or_default();
            if match_named(env, b"NEX|ILCE", "", &model, "")?.is_some() {
                print_conv = sony_etype()?;
            }
        } else if !lens_type.num_eq(&Scalar::Int(0xff00)) {
            // Patch for Metabones or other adapters on Sony E-mount cameras (ref Jos Roost)
            // Metabones Canon EF to E-mount adapters add 0xef00, 0xbc00 or 0x7700 to the
            // high byte for 2-byte Canon LensType values, so we need to adjust for these.
            // Offset 0xef00 is also used by Sigma MC-11, Fotodiox and Viltrox EF-E adapters.
            // Have to exclude A-mount Sigma Filtermatic with 'odd' LensType=0xff00.
            exiftool::require_module("Image::ExifTool::Minolta")?;
            let ge = |n: i64| {
                lens_type
                    .num_cmp(&Scalar::Int(n))
                    .is_some_and(|o| o.is_ge())
            };
            let high = lens_type.bit_and(&Scalar::Int(0xff00));
            let metabones_id = package_var("%Image::ExifTool::Minolta::metabonesID")?;
            let adapter = if hget(&metabones_id, &high.to_bytes()).is_true() {
                exiftool::require_module("Image::ExifTool::Canon")?;
                let offset = [0xef00, 0xbc00].into_iter().find(|&n| ge(n));
                Some((
                    offset.unwrap_or(0x7700),
                    "%Image::ExifTool::Canon::canonLensTypes",
                ))
            // Test for Sigma MC-11 SA-E adapter with Sigma SA lens using 0x4900 offset.
            // (upper limit of test cuts off two highest Sigma lenses, but prevents
            // conflict with old Minolta 25xxx and higher ID's)
            } else if ge(0x4900) && !lens_type.num_gt(&Scalar::Int(0x590a)) {
                exiftool::require_module("Image::ExifTool::Sigma")?;
                Some((0x4900, "%Image::ExifTool::Sigma::sigmaLensTypes"))
            } else {
                None
            };
            if let Some((offset, types)) = adapter {
                lens_type = lens_type.sub(&Scalar::Int(offset));
                print_conv = package_var(types)?;
                let lens = hget(&print_conv, &lens_type.to_bytes());
                if lens.is_true() {
                    lens_type_prt = lens;
                }
            }
        }
    // (Min/MaxFocalLength may report the current focal length for Tamron zoom lenses)
    } else if short_focal.is_true()
        && long_focal.is_true()
        && (!lens_model.is_true()
            || regex::find_at(br"^TAMRON.*-\d+mm", "", &lens_model.to_bytes(), 0)?.is_none())
    {
        // Canon (and some other makes) include makernote information which
        // allows better lens identification
        exiftool::require_module("Image::ExifTool::Canon")?;
        return crate::canon::print_lens_id(
            env,
            &print_conv,
            &lens_type,
            &short_focal,
            &long_focal,
            &max_aperture,
            &lens_model,
        );
    }
    let lens_key = lens_type.to_bytes().into_owned();
    let lens = hget(&print_conv, &lens_key);
    if !lens.is_true() {
        return Ok(if lens_model.is_true() {
            lens_model
        } else {
            lens_type_prt
        });
    }
    let dot = |i: i64| [lens_key.as_slice(), b".", i.to_string().as_bytes()].concat();
    if !hget(&print_conv, &dot(1)).is_true() {
        return Ok(lens);
    }
    // remove everything after "or"
    let first =
        crate::expr::port::substitute(br" or .*", "s", false, &lens.to_bytes(), &mut |_, _| {
            Ok(Vec::new())
        })?
        .0;
    // make list of all possible matching lenses
    let mut lenses = vec![Scalar::Str(first)];
    let mut i = 1;
    while hget(&print_conv, &dot(i)).is_true() {
        lenses.push(hget(&print_conv, &dot(i)));
        i += 1;
    }
    // attempt to determine the actual lens
    let user_lens = crate::reader::package_var("%Image::ExifTool::userLens")?;
    let (mut matches, mut best, mut user): (Vec<Scalar>, Vec<Scalar>, Vec<Scalar>) =
        Default::default();
    let mut diff: Option<Scalar> = None;
    let num = |env: &mut EvalEnv, v: &Scalar, name: &str, op: &str| numeric_use(env, v, name, op);
    for lens in &lenses {
        if hget(&user_lens, &lens.to_bytes()).is_true() {
            user.push(lens.clone());
        }
        let lens_bytes = lens.to_bytes().into_owned();
        let Some([mut sf, mut lf, mut sa, mut la]) = get_lens_info(&lens_bytes)? else {
            continue;
        };
        if !sf.is_true() {
            continue;
        }
        // check against LensSpec parameters if available
        if let Some([sf0, lf0, sa0, la0]) = spec.as_ref().filter(|s| s[0].is_true()) {
            let far = |a: &Scalar, b: &Scalar, tol: f64| a.sub(b).abs().num_gt(&Scalar::Float(tol));
            if far(&sf, sf0, 0.5)
                || far(&sa, sa0, 0.15)
                || far(&lf, lf0, 0.5)
                || far(&la, la0, 0.15)
            {
                continue;
            }
            let quoted = regex::quotemeta(&lens_spec_prt.to_bytes());
            let pattern = [b" ".as_slice(), &quoted, br"( \(| GM$|$)"].concat();
            if lens_spec_prt.is_true() && regex::find_at(&pattern, "", &lens_bytes, 0)?.is_some() {
                best = vec![lens.clone()];
                break;
            }
            // only non-Sony lenses are added here
            if regex::find_at(b"^Sony ", "", &lens_bytes, 0)?.is_none() {
                best.push(lens.clone());
            }
            continue;
        }
        // adjust focal length and aperture if a teleconverter is attached (Minolta)
        if let Some(m) = regex::find_at(br" \+ .*? (\d+(\.\d+)?)x( |$)", "", &lens_bytes, 0)? {
            let f = group(&lens_bytes, &m, 1);
            sf = sf.mul(&f);
            lf = lf.mul(&f);
            sa = sa.mul(&f);
            la = la.mul(&f);
        }
        // see if we can rule out this lens using FocalLength and MaxAperture
        if focal_length.is_true() {
            num(env, &focal_length, "$focalLength", "numeric lt (<)")?;
            if focal_length.num_lt(&sf.sub(&Scalar::Float(0.5))) {
                continue;
            }
            if focal_length.num_gt(&lf.add(&Scalar::Float(0.5))) {
                continue;
            }
        }
        if max_aperture.is_true() {
            num(env, &max_aperture, "$maxAperture", "numeric lt (<)")?;
            if max_aperture.num_lt(&sa.sub(&Scalar::Float(0.15))) {
                continue;
            }
            if max_aperture.num_gt(&la.add(&Scalar::Float(0.15))) {
                continue;
            }
            // now determine the best match for this aperture
            let le = |a: &Scalar, b: &Scalar| {
                matches!(
                    a.num_cmp(b),
                    Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                )
            };
            let ge = |a: &Scalar, b: &Scalar| {
                matches!(
                    a.num_cmp(b),
                    Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
                )
            };
            let aa = if sf.num_eq(&lf) || sa.num_eq(&la) || {
                numeric_use(env, &focal_length, "$focalLength", "numeric le (<=)")?;
                le(&focal_length, &sf)
            } {
                sa.clone()
            } else if ge(&focal_length, &lf) {
                la.clone()
            } else {
                // a log-log variation of max aperture with focal length
                let ln = perl::log;
                let slope = ln(&la)?.sub(&ln(&sa)?).div(&ln(&lf)?.sub(&ln(&sf)?))?;
                perl::exp(&ln(&sa)?.add(&slope.mul(&ln(&focal_length)?.sub(&ln(&sf)?))))
            };
            let d = max_aperture.sub(&aa).abs();
            if let Some(prev) = &diff {
                if d.num_gt(&prev.add(&Scalar::Float(0.15))) {
                    continue;
                }
                if d.num_lt(&prev.sub(&Scalar::Float(0.15))) {
                    best.clear();
                }
            }
            diff = Some(d);
            best.push(lens.clone());
        }
        matches.push(lens.clone());
    }
    // return the user-defined lens if it exists
    if !user.is_empty() {
        if user.len() > 1 {
            for try_ in [&best, &matches] {
                let good: Vec<Scalar> = try_
                    .iter()
                    .filter(|l| hget(&user_lens, &l.to_bytes()).is_true())
                    .cloned()
                    .collect();
                if !good.is_empty() {
                    return Ok(perl::join(&Scalar::from(" or "), &good));
                }
            }
        }
        return Ok(perl::join(&Scalar::from(" or "), &user));
    }
    // the best match(es), after checking against LensModel
    if best.is_empty() {
        best = matches;
    }
    if !best.is_empty() {
        match_lens_model(&mut best, &lens_model)?;
        return Ok(perl::join(&Scalar::from(" or "), &best));
    }
    let lens = hget(&print_conv, &lens_key);
    if lens_model.is_true() && regex::find_at(b" or ", "", &lens.to_bytes(), 0)?.is_some() {
        return Ok(lens_model);
    }
    Ok(lens)
}

/// Exif.pm `ExifDate`: a date with colons between year, month and day.
pub fn exif_date(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut date = args.first().cloned().unwrap_or_default();
    // remove any null terminator
    subst_literal(env, &mut date, "$date", br"\0$", "", false, b"")?;
    // separate year:month:day with colons
    // (have seen many other characters, including nulls, used erroneously)
    subst_groups_colons(
        env,
        &mut date,
        "$date",
        br"(\d{4})[^\d]*(\d{2})[^\d]*(\d{2})$",
        3,
    )?;
    Ok(date)
}

/// Exif.pm `ExifTime`: a time in EXIF format (`10:30:55`), keeping any
/// time zone.
pub fn exif_time(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut time = args.first().cloned().unwrap_or_default();
    // use ':' (not ' ') as a separator
    tr_one(env, &mut time, "$time", b' ', b':')?;
    // remove any null terminator
    subst_literal(env, &mut time, "$time", br"\0$", "", false, b"")?;
    // add separators if they don't exist
    subst_groups_colons(env, &mut time, "$time", br"^(\d{2})(\d{2})(\d{2})", 3)?;
    // to timezone too
    subst_groups_colons(env, &mut time, "$time", br"([+-]\d{2})(\d{2})\s*$", 2)?;
    Ok(time)
}

/// A value that RebuildTIFF calculates with. Perl warns about one that isn't
/// a number.
fn integer(val: &Scalar) -> Result<i64, PerlError> {
    if regex::find_at(br"^\d{1,10}$", "", &val.to_bytes(), 0)?.is_none() {
        return unsupported("RebuildTIFF with a value that isn't an integer");
    }
    Ok(val.to_iv())
}

/// Exif.pm `GenerateTIFF($entries, $dataPt)`: a TIFF of one IFD in the
/// current byte order, from tag IDs in ascending order with their values,
/// and the image data.
fn generate_tiff(
    et: &ExifTool,
    entries: &[(u16, Scalar)],
    data: &[u8],
) -> Result<Vec<u8>, PerlError> {
    let little = et.byte_order == *b"II";
    let set16u = |v: i64| match little {
        true => (v as u16).to_le_bytes(),
        false => (v as u16).to_be_bytes(),
    };
    let set32u = |v: i64| match little {
        true => (v as u32).to_le_bytes(),
        false => (v as u32).to_be_bytes(),
    };
    let num = entries.len() as i64;
    let mut ifd = et.byte_order.to_vec();
    ifd.extend(set16u(42));
    ifd.extend(set32u(8));
    ifd.extend(set16u(num));
    let mut values: Vec<u8> = Vec::new();
    let table = get_tag_table(b"Image::ExifTool::Exif::Main")?.expect("a table");
    let mut offset_pos = 0;
    for (tag, val) in entries {
        let format = match hget(&table, tag.to_string().as_bytes()) {
            info @ Scalar::HashRef(_) => hget(&info, b"Writable").to_bytes().into_owned(),
            _ => b"int32u".to_vec(),
        };
        // WriteValue($$entries{$tag}, $fmt, -1), for the three formats of
        // these tags
        let (number, size) = match format.as_slice() {
            b"int16u" => (3, 2),
            b"int32u" => (4, 4),
            b"rational64u" => (5, 8),
            other => {
                let other = String::from_utf8_lossy(other);
                return unsupported(format!("GenerateTIFF with a {other} tag"));
            }
        };
        let mut bytes = Vec::new();
        for v in perl::split_awk(val, 0) {
            let v = integer(&v)?;
            match number {
                3 => bytes.extend(set16u(v)),
                4 => bytes.extend(set32u(v)),
                _ => bytes.extend([set32u(v), set32u(1)].concat()),
            }
        }
        ifd.extend(set16u((*tag).into()));
        ifd.extend(set16u(number));
        ifd.extend(set32u(bytes.len() as i64 / size));
        if *tag == 0x111 {
            offset_pos = ifd.len(); // (remember StripOffsets position)
        }
        if bytes.len() > 4 {
            ifd.extend(set32u(10 + 12 * num + 4 + values.len() as i64));
            values.extend(bytes);
        } else {
            bytes.resize(4, 0);
            ifd.extend(bytes);
        }
    }
    ifd.extend([0; 4]); // (no IFD1)
    let offset = set32u((ifd.len() + values.len()) as i64);
    ifd[offset_pos..offset_pos + 4].copy_from_slice(&offset);
    Ok([&ifd, &values, data].concat())
}

/// Exif.pm `RebuildTIFF($et)`: the first uncompressed TIFF thumbnail as a
/// file of its own, then the family 0 and 1 groups of its IFD. Others, and
/// any wider than 256 pixels, become PreviewTIFF tags.
pub fn rebuild_tiff(et: &mut ExifTool) -> Result<Vec<Scalar>, PerlError> {
    if et.member(b"FILE_TYPE").to_bytes().as_ref() == b"RWZ" {
        return Ok(vec![Scalar::Undef]);
    }
    let mut rtn = vec![Scalar::Undef; 3];
    'sub_file: for i in 0.. {
        let key = exiftool::copy_key("SubfileType", i);
        let subfile_type = hget(&et.member(b"VALUE"), &key);
        if !subfile_type.is_defined() {
            break;
        }
        if integer(&subfile_type)? != 1 {
            continue; // (not a reduced-resolution image)
        }
        let grp = exiftool::get_group(et, &key, Some(1))?;
        let cmp = exiftool::find_value(et, "Compression", &grp)?;
        if integer(&cmp)? != 1 {
            continue; // (compressed)
        }
        let mut vals = BTreeMap::from([
            ("PlanarConfiguration", Scalar::Int(1)),
            ("Orientation", Scalar::Int(1)),
        ]);
        for name in [
            "ImageWidth",
            "ImageHeight",
            "BitsPerSample",
            "PhotometricInterpretation",
            "StripOffsets",
            "SamplesPerPixel",
            "RowsPerStrip",
            "StripByteCounts",
            "PlanarConfiguration",
            "Orientation",
        ] {
            let val = exiftool::find_value(et, name, &grp)?;
            if val.is_defined() {
                vals.insert(name, val);
            } else if !vals.contains_key(name) {
                continue 'sub_file;
            }
        }
        let (w, h) = (
            integer(&vals["ImageWidth"])?,
            integer(&vals["ImageHeight"])?,
        );
        let mut row_bytes: i128 = 0;
        for bits in perl::split_awk(&vals["BitsPerSample"], 0) {
            row_bytes += i128::from(w) * i128::from((integer(&bits)? + 7) / 8);
        }
        let offsets = perl::split_awk(&vals["StripOffsets"], 0);
        let lengths = perl::split_awk(&vals["StripByteCounts"], 0);
        // read the image data
        let mut data = Vec::new();
        for (j, offset) in offsets.iter().enumerate() {
            let len = lengths.get(j).cloned().unwrap_or_default();
            if i128::from(integer(&len)?) != row_bytes * i128::from(integer(&vals["RowsPerStrip"])?)
            {
                continue 'sub_file;
            }
            let strip = exiftool::extract_binary(et, offset, &len, None)?;
            if !strip.is_defined() {
                continue 'sub_file;
            }
            data.extend_from_slice(&strip.to_bytes());
        }
        // generate the TIFF image
        let Ok(size) = i64::try_from(i128::from(h) * row_bytes) else {
            return unsupported("RebuildTIFF of an image of 2**63 bytes or more");
        };
        let mut val = |name| vals.remove(name).expect("a value for every name");
        let entries = [
            (0x0fe, Scalar::Int(0)),
            (0x100, Scalar::Int(w)),
            (0x101, Scalar::Int(h)),
            (0x102, val("BitsPerSample")),
            (0x103, cmp),
            (0x106, val("PhotometricInterpretation")),
            (0x111, Scalar::Int(0)), // (will be adjusted later)
            (0x112, val("Orientation")),
            (0x115, val("SamplesPerPixel")),
            (0x116, Scalar::Int(h)),
            (0x117, Scalar::Int(size)),
            (0x11a, Scalar::Int(72)),
            (0x11b, Scalar::Int(72)),
            (0x11c, val("PlanarConfiguration")),
            (0x128, Scalar::Int(2)),
        ];
        let img = Scalar::new_scalar_ref(Scalar::Str(generate_tiff(et, &entries, &data)?));
        let groups = exiftool::get_group_list(et, &key)?;
        if rtn[0].is_defined() || w > 256 {
            // (call it a preview if larger than 256 pixels)
            found_tag(et, &Scalar::from("PreviewTIFF"), img, &groups)?;
        } else {
            rtn = [&[img], &groups[..2]].concat();
        }
    }
    Ok(rtn)
}

/// `ExtractImage($et, $offset, $len, $tag)`: the image at an offset, from
/// the EXIF block when it is there, else from the file; validated.
pub fn extract_image(
    et: &mut ExifTool,
    offset: &Scalar,
    len: &Scalar,
    tag: Option<&[u8]>,
) -> Result<Scalar, PerlError> {
    let data = et.member(b"EXIF_DATA").to_bytes().into_owned();
    let data_pos = et.member(b"EXIF_POS");
    // no image if length is zero, and don't try to extract binary from XMP file
    if !len.is_true() || et.member(b"FILE_TYPE").to_bytes().as_ref() == b"XMP" {
        return Ok(Scalar::Undef);
    }
    let (start, size) = (as_offset(offset)?, as_offset(len)?);
    let mut image;
    // take data from EXIF block if possible
    if data_pos.is_defined()
        && start >= data_pos.to_iv()
        && start + size <= data_pos.to_iv() + data.len() as i64
    {
        image = Scalar::Str(substr(&data, start - data_pos.to_iv(), size));
    } else {
        image = exiftool::extract_binary(et, offset, len, tag)?;
        if !image.is_defined() {
            return Ok(Scalar::Undef);
        }
        let is_jpeg = |image: &Scalar| image.to_bytes().starts_with(b"\xff\xd8\xff");
        // patch for incorrect ThumbnailOffset in some Sony DSLR-A100 ARW images
        if tag == Some(b"ThumbnailImage")
            && et.member(b"TIFF_TYPE").to_bytes().as_ref() == b"ARW"
            && et.member(b"Model").to_bytes().as_ref() == b"DSLR-A100"
            && start < 0x10000
            && !image.to_bytes().starts_with(b"Binary data")
            && !is_jpeg(&image)
        {
            let shift = Scalar::Int(0x10000);
            let try_ = exiftool::extract_binary(et, &offset.add(&shift), len, tag)?;
            if is_jpeg(&try_) {
                image = try_;
                let values = et.member_hash(b"VALUE");
                let shifted = hget(&values, b"ThumbnailOffset").add(&shift);
                hset(&values, b"ThumbnailOffset", shifted);
                warn(et, b"Adjusted incorrect A100 ThumbnailOffset", 1)?;
            }
        }
    }
    exiftool::validate_image(et, &Scalar::new_scalar_ref(image), tag.unwrap_or_default())
}

/// `TagName($tagID, $tagInfo)`
pub fn tag_name(tag_id: i64, tag_info: Option<&Scalar>) -> Vec<u8> {
    let mut s = format!("tag 0x{tag_id:04x}").into_bytes();
    if let Some(info) = tag_info {
        s.push(b' ');
        s.extend_from_slice(&hget(info, b"Name").to_bytes());
    }
    s
}

/// `GetOffList($dataPt, $dirStart, $dataPos, $numEntries, $tagTablePtr)` in
/// WriteExif.pl: the offsets in an IFD that are after its end, sorted as
/// strings. (The hash of list indices is the position in the list.)
pub(crate) fn get_off_list(
    et: &ExifTool,
    data: &[u8],
    dir_start: i64,
    data_pos: i64,
    num_entries: i64,
    table: &Scalar,
) -> Result<Vec<i64>, PerlError> {
    let ifd_end = dir_start + 2 + 12 * num_entries + data_pos;
    let mut off_list = Vec::new();
    for index in 0..num_entries {
        let entry = dir_start + 2 + 12 * index;
        let format = get_int(et, data, entry + 2, 2)?;
        if !(1..=13).contains(&format) {
            continue;
        }
        let count = get_int(et, data, entry + 4, 2)?;
        let size = format_entry("@formatSize", format).to_iv() * count;
        if size <= 4 {
            let tag_id = get_int(et, data, entry, 2)?;
            let entry_def = hget(table, tag_id.to_string().as_bytes());
            if !(matches!(entry_def, Scalar::HashRef(_)) && hget(&entry_def, b"FixCount").is_true())
            {
                continue;
            }
        }
        let offset = get_int(et, data, entry + 8, 2)?;
        if offset >= ifd_end {
            off_list.push(offset);
        }
    }
    off_list.sort_by_key(i64::to_string);
    off_list.dedup();
    Ok(off_list)
}

/// `ProcessExif($et, $dirInfo, $tagTablePtr)`: read an EXIF IFD. Returns 1
/// on success, otherwise 0 (with a warning).
pub fn process_exif(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut data_pt: DataPt = dir_info.data_pt.clone().expect("DataPt");
    let mut data_pos = dir_info.data_pos.unwrap_or(0);
    let mut data_len = dir_info.data_len.expect("DataLen");
    let mut dir_start = dir_info.dir_start.unwrap_or(0);
    let mut dir_len = match dir_info.dir_len {
        Some(l) if l != 0 => l,
        _ => data_len - dir_start,
    };
    let mut dir_name = dir_info.dir_name.clone().unwrap_or_default();
    let mut base = dir_info.base.unwrap_or(0);
    let first_base = base;
    let raf = dir_info.raf;
    for opt in ["Verbose", "Validate", "SaveFormat", "SaveBin"] {
        if et.option(opt).is_true() {
            return unsupported(format!("{opt} option"));
        }
    }
    if et.member(b"HTML_DUMP").is_true() {
        return unsupported("HtmlDump");
    }
    let mut success = 1;
    let groups = hget(table, b"GROUPS");
    let in_maker_notes = hget(&groups, b"0").to_bytes().as_ref() == b"MakerNotes";
    let is_exif = exiftool::same_table(table, b"Image::ExifTool::Exif::Main");

    // warn for incorrect maker notes in CR3 files
    if dir_name == b"MakerNotes" {
        if et.member(b"FileType").to_bytes().as_ref() == b"CR3"
            && dir_info.parent.as_deref() == Some(b"ExifIFD")
        {
            let text = b"MakerNotes shouldn't exist ExifIFD of CR3 image";
            exiftool::warn(et, text, 1)?;
        }
        if let Some(ti) = &dir_info.tag_info {
            let ebo = et.member(b"ExifByteOrder");
            if hget(ti, b"MakerNotes").is_true()
                && ebo.is_true()
                && ebo.to_bytes().as_ref() != et.byte_order
            {
                let order = Scalar::Str(et.byte_order.to_vec());
                found_tag(et, &Scalar::from("MakerNoteByteOrder"), order, &[])?;
            }
        }
    }
    // set flag to calculate image data hash if requested
    let do_hash = et.image_data_hash.is_some()
        && match et.member(b"FILE_TYPE").to_bytes().as_ref() {
            b"TIFF" => base == 0 && !in_maker_notes,
            b"RAF" => dir_name == b"FujiIFD",
            _ => false,
        };
    let mut offset_info = BTreeMap::new();
    // set encoding to assume for strings
    let str_enc = if hget(&groups, b"0").to_bytes().as_ref() == b"EXIF" {
        exiftool::options_get(et, "CharsetEXIF")
    } else {
        Scalar::Undef
    };
    if dir_name == b"EXIF" {
        dir_name = b"IFD0".to_vec();
        dir_info.dir_name = Some(dir_name.clone());
    }
    if (dir_name == b"IFD0" || dir_name == b"SubIFD") && dir_info.multi.is_none() {
        dir_info.multi = Some(Scalar::Int(1));
    }
    // get a more descriptive name for MakerNote sub-directories
    let dir = match &dir_info.name {
        Some(n) if !n.is_empty() && n != b"0" && in_maker_notes && !n.starts_with(b"MakerNote") => {
            n.clone()
        }
        _ => dir_name.clone(),
    };

    let mut num_entries: i64 = 0;
    let mut dir_end: i64 = 0;
    let mut dir_size: Option<i64> = None;
    if dir_start >= 0 && dir_start <= data_len - 2 {
        // make sure data is large enough (patches bug in Olympus subdirectory lengths)
        num_entries = get_int(et, &data_pt.borrow(), dir_start, 2)?;
        let size = 2 + 12 * num_entries;
        dir_size = Some(size);
        dir_end = dir_start + size;
        if size > dir_len && dir_end > data_len {
            dir_size = None; // read from file if necessary
        }
    }
    // read IFD from file if necessary
    if dir_size.is_none() {
        success = 0;
        if raf {
            // read the count of entries in this IFD
            let offset = dir_start + data_pos;
            let raf = et.raf.as_mut().expect("open file");
            let mut buff = Vec::new();
            if raf.seek(offset + base, 0) && raf.read(&mut buff, 2) == 2 {
                let order = et.byte_order;
                let n = if order == *b"II" {
                    u16::from_le_bytes([buff[0], buff[1]])
                } else {
                    u16::from_be_bytes([buff[0], buff[1]])
                } as i64;
                let len = 12 * n;
                // also read next IFD pointer if available
                let mut buf2 = Vec::new();
                if raf.read(&mut buf2, len + 4) as i64 >= len {
                    buff.extend_from_slice(&buf2);
                    data_len = buff.len() as i64;
                    data_pt = crate::reader::new_data_pt(buff);
                    dir_info.data_pt = Some(data_pt.clone());
                    data_pos = offset;
                    dir_info.data_pos = Some(offset);
                    dir_info.data_len = Some(data_len);
                    dir_start = 0;
                    dir_info.dir_start = Some(0);
                    dir_len = data_len;
                    dir_info.dir_len = Some(data_len);
                    success = 1;
                }
            }
        }
        if success != 0 {
            num_entries = get_int(et, &data_pt.borrow(), dir_start, 2)?;
        } else {
            let mut msg = b"Bad ".to_vec();
            msg.extend_from_slice(&dir);
            msg.extend_from_slice(b" directory");
            warn(et, &msg, i64::from(in_maker_notes))?;
            if !(in_maker_notes
                && dir_len >= 14
                && dir_start >= 0
                && dir_start + dir_len <= data_pt.borrow().len() as i64)
            {
                return Ok(0);
            }
            num_entries = (dir_len - 2) / 12; // read what we can
            let mut data = data_pt.borrow_mut();
            set16u(et, num_entries as u16, &mut data, dir_start);
        }
        dir_end = dir_start + 2 + 12 * num_entries;
    }
    let bytes_from_end = data_len - dir_end;
    if bytes_from_end < 4 && !(bytes_from_end == 2 || bytes_from_end == 0) {
        let mut msg = b"Illegal ".to_vec();
        msg.extend_from_slice(&dir);
        msg.extend_from_slice(format!(" directory size ({num_entries} entries)").as_bytes());
        warn(et, &msg, 0)?;
        return Ok(0);
    }
    // fix base offset for maker notes if necessary
    if dir_info.maker_note_addr.is_some() {
        dir_info.maker_note_addr = None;
        if crate::makernotes::fix_base(et, dir_info)? != 0 {
            base = dir_info.base.unwrap_or(0);
            data_pos = dir_info.data_pos.unwrap_or(0);
        }
    }
    // patch for Canon EOS 40D firmware 1.0.4 bug (incorrect directory counts)
    if in_maker_notes
        && et.member(b"Model").to_bytes().as_ref() == b"Canon EOS 40D"
        && num_entries != 0
    {
        let entry = dir_start + 2 + 12 * (num_entries - 1);
        let fmt = get_int(et, &data_pt.borrow(), entry + 2, 2)?;
        if !(1..=13).contains(&fmt) {
            num_entries -= 1;
            dir_end -= 12;
        }
    }
    // make sure that Compression and SubfileType are defined for this IFD (for Condition's)
    et.set_member(b"Compression", Scalar::from(""));
    et.set_member(b"SubfileType", Scalar::from(""));

    // loop through all entries in an EXIF directory (IFD)
    let vars = hget(table, b"VARS");
    let map_fmt = if vars.is_true() {
        hget(&vars, b"MAP_FORMAT")
    } else {
        Scalar::Undef
    };
    let mut warn_count = 0;
    let mut val_end = Scalar::Undef;
    let int_format = exif_var("%intFormat");
    let format_number = exif_var("%formatNumber");
    let make = et.member(b"Make");
    let mut off_list: Option<Vec<i64>> = None;
    for index in 0..num_entries {
        if warn_count > 10 {
            let mut msg = b"Too many warnings -- ".to_vec();
            msg.extend_from_slice(&dir);
            msg.extend_from_slice(b" parsing aborted");
            if warn(et, &msg, 2)? {
                return Ok(0);
            }
        }
        let entry = dir_start + 2 + 12 * index;
        let (tag_id, mut format, mut count) = {
            let d = data_pt.borrow();
            (
                get_int(et, &d, entry, 2)?,
                get_int(et, &d, entry + 2, 2)?,
                get_int(et, &d, entry + 4, 4)?,
            )
        };
        // (Apple uses the BigTIFF format code 16 in the maker notes of their ProRaw DNG files)
        if !(1..=13).contains(&format)
            && format != 129
            && !(format == 16 && make.to_bytes().as_ref() == b"Apple" && in_maker_notes)
        {
            if map_fmt.is_true() && hget(&map_fmt, format.to_string().as_bytes()).is_true() {
                format = hget(&map_fmt, format.to_string().as_bytes()).to_iv();
            } else {
                // warn unless the IFD was just padded with zeros
                if format != 0 {
                    let mut msg = format!("Bad format ({format}) for ").into_bytes();
                    msg.extend_from_slice(&dir);
                    msg.extend_from_slice(format!(" entry {index}").as_bytes());
                    warn(et, &msg, i64::from(in_maker_notes))?;
                    warn_count += 1;
                }
                // assume corrupted IFD if this is our first entry (except Sony ILCE which have an empty first entry)
                if index != 0 || et.member(b"Model").to_bytes().starts_with(b"ILCE") {
                    continue;
                }
                return Ok(0);
            }
        }
        let mut format_str = format_entry("@formatName", format).to_bytes().into_owned();
        let mut value_data_pt = data_pt.clone();
        let mut value_data_pos = data_pos;
        let mut value_data_len = data_len;
        let mut value_ptr = entry + 8;
        let mut tag_info = get_tag_info(et, table, tag_id.to_string().as_bytes(), None)?;
        let mut bad = false;
        let entry_def = hget(table, tag_id.to_string().as_bytes());
        // whether this value can name the tag, as Photoshop RAW values do
        let ps_raw = tag_id > 0xf000
            && is_exif
            && (!entry_def.is_true()
                || (matches!(entry_def, Scalar::HashRef(_))
                    && hget(&entry_def, b"Condition").is_true()
                    && !hget(&entry_def, b"PSRaw").is_true()));
        if ps_raw {
            // (an earlier file's value names it for this one too, whatever this
            // value is, and in warnings)
            needs_known_tables("a Photoshop raw tag that isn't in the table")?;
        }
        // hack to patch incorrect count in Kodak SubIFD3 tags
        if count < 2
            && matches!(entry_def, Scalar::HashRef(_))
            && hget(&entry_def, b"FixCount").is_true()
        {
            if off_list.is_none() {
                let data = data_pt.borrow();
                off_list = Some(get_off_list(
                    et,
                    &data,
                    dir_start,
                    data_pos,
                    num_entries,
                    table,
                )?);
            }
            let off_list = off_list.as_deref().expect("set above");
            let offset = get_int(et, &data_pt.borrow(), value_ptr, 4)?;
            if let Some(i) = off_list.iter().position(|o| *o == offset) {
                if let Some(next) = off_list.get(i + 1) {
                    count = (next - offset) / format_entry("@formatSize", format).to_iv();
                }
            }
        }
        let mut size = count * format_entry("@formatSize", format).to_iv();
        let mut read_size = size;
        if size > 4 {
            if size > 0x7fffffff
                && tag_info
                    .info()
                    .is_none_or(|t| !hget(t, b"ReadFromRAF").is_true())
            {
                let mut msg = format!("Invalid size ({size}) for ").into_bytes();
                msg.extend_from_slice(&dir);
                msg.push(b' ');
                msg.extend_from_slice(&tag_name(tag_id, tag_info.info()));
                warn(et, &msg, i64::from(in_maker_notes))?;
                warn_count += 1;
                continue;
            }
            value_ptr = get_int(et, &data_pt.borrow(), value_ptr, 4)?;
            // fix valuePtr if necessary
            if let Some(fix) = dir_info.fix_offsets.as_ref().filter(|f| f.is_true()) {
                if !val_end.is_true() {
                    val_end = Scalar::Int(data_pos + dir_end + 4);
                }
                let done = eval_string(
                    et,
                    EvalSite::ExifFixOffsets,
                    &fix.to_bytes(),
                    Vars::FixOffsets {
                        value_ptr: Scalar::Int(value_ptr),
                        val_end,
                        size: Scalar::Int(size),
                        tag_id: Scalar::Int(tag_id),
                        w_flag: Scalar::Undef,
                    },
                )?;
                let Vars::FixOffsets {
                    value_ptr: v,
                    val_end: e,
                    size: s,
                    ..
                } = done.vars
                else {
                    unreachable!("the site's variables")
                };
                (value_ptr, val_end, size) = (as_offset(&v)?, e, as_offset(&s)?);
            }
            let mut suspect: Option<i64> = None;
            // offset shouldn't point into TIFF header
            if value_ptr < 8 && !dir_info.zero_offset_ok {
                suspect = Some(warn_count);
            }
            // convert offset to pointer in $$dataPt
            if dir_info.entry_based.as_ref().is_some_and(Scalar::is_true)
                || (matches!(entry_def, Scalar::HashRef(_))
                    && hget(&entry_def, b"EntryBased").is_true())
            {
                value_ptr += entry;
            } else {
                value_ptr -= data_pos;
            }
            // value shouldn't overlap our directory
            if value_ptr < dir_end && value_ptr + size > dir_start {
                suspect = Some(warn_count);
            }
            // load value from file if necessary
            if value_ptr < 0 || value_ptr + size > data_len {
                // get value by seeking in file if we are allowed
                let mut buff: Option<Vec<u8>> = None;
                if raf {
                    // avoid loading large binary data unless necessary
                    let too_large = size > BINARY_DATA_LIMIT
                        && match tag_info.info() {
                            Some(t) => {
                                // make large unknown blocks binary data
                                if hget(t, b"Unknown").is_true() {
                                    hset(t, b"Binary", Scalar::Int(1));
                                }
                                let lc = hget(t, b"Name").to_bytes().to_ascii_lowercase();
                                hget(t, b"Binary").is_true() // must read non-binary data
                                    && !hget(t, b"SubDirectory").is_true()
                                    // read binary data if specified
                                    // (nothing ported sets TAGS_FROM_FILE)
                                    && (!et.option("Binary").is_true()
                                        || hget(&et.member(b"EXCL_TAG_LOOKUP"), &lc).is_true())
                                    // must read if tag is specified by name
                                    && !hget(&et.member(b"REQ_TAG_LOOKUP"), &lc).is_true()
                            }
                            // must read value if needed for a condition
                            None => !matches!(tag_info, Found::NeedValue),
                        };
                    let read_from_raf = tag_info
                        .info()
                        .is_some_and(|t| hget(t, b"ReadFromRAF").is_true());
                    let r = et.raf.as_mut().expect("open file");
                    let mut wrn: Option<Vec<u8>> = None;
                    let mut b = Vec::new();
                    if too_large {
                        b = format!("Binary data {size} bytes").into_bytes();
                        read_size = b.len() as i64;
                    } else if !r.seek(base + value_ptr + data_pos, 0) {
                        wrn = Some(
                            [
                                b"Invalid offset for ".as_slice(),
                                &dir,
                                format!(" entry {index}").as_bytes(),
                            ]
                            .concat(),
                        );
                    } else if read_from_raf && size > BINARY_DATA_LIMIT {
                        return unsupported("ReadFromRAF");
                    } else if r.read(&mut b, size) as i64 != size {
                        let mut w = [
                            b"Error reading value for ".as_slice(),
                            &dir,
                            format!(" entry {index}, ID 0x{tag_id:04x}").as_bytes(),
                        ]
                        .concat();
                        if let Some(t) = tag_info.info() {
                            if !hget(t, b"Unknown").is_true() {
                                w.push(b' ');
                                w.extend_from_slice(&hget(t, b"Name").to_bytes());
                                if hget(t, b"TruncateOK").is_true() {
                                    return unsupported("TruncateOK");
                                }
                            }
                        }
                        wrn = Some(w);
                    } else if read_from_raf {
                        r.seek(base + value_ptr + data_pos, 0);
                    }
                    if let Some(w) = wrn {
                        warn(et, &w, i64::from(in_maker_notes))?;
                        if !in_maker_notes {
                            return Ok(0);
                        }
                        warn_count += 1;
                        read_size = b.len() as i64;
                        bad = true;
                    }
                    buff = Some(b);
                    let b = buff.clone().expect("set");
                    value_data_len = b.len() as i64;
                    value_data_pt = crate::reader::new_data_pt(b);
                    value_data_pos = value_ptr + data_pos;
                    value_ptr = 0;
                } else {
                    let mut tag_str: Option<Vec<u8>> = None;
                    // ($tagInfo || $tmpInfo, when it has LeicaTrailer set)
                    let mut leica_trailer = None;
                    let has_trailer = |t: &&Scalar| hget(t, b"LeicaTrailer").is_true();
                    if let Some(t) = tag_info.info() {
                        tag_str = Some(hget(t, b"Name").to_bytes().into_owned());
                        leica_trailer = Some(t).filter(has_trailer).cloned();
                    } else if matches!(tag_info, Found::NeedValue) {
                        let tmp = get_tag_info(
                            et,
                            table,
                            tag_id.to_string().as_bytes(),
                            Some((
                                Scalar::new_scalar_ref(Scalar::from("")),
                                Scalar::Str(format_str.clone()),
                                Scalar::Int(count),
                            )),
                        )?;
                        if let Some(t) = tmp.info() {
                            tag_str = Some(hget(t, b"Name").to_bytes().into_owned());
                            leica_trailer = Some(t).filter(has_trailer).cloned();
                        }
                    }
                    let change_base = tag_info
                        .info()
                        .map_or(Scalar::Undef, |t| hget(t, b"ChangeBase"));
                    if change_base.is_true() {
                        // adjust base offset for this tag only
                        let done = eval_string(
                            et,
                            EvalSite::ExifChangeBase,
                            &change_base.to_bytes(),
                            Vars::ChangeBase {
                                dir_start: Scalar::Int(dir_start),
                                data_pos: Scalar::Int(data_pos),
                            },
                        )?;
                        value_ptr += as_offset(&done.result.unwrap_or_default())?;
                    }
                    let tag_str =
                        tag_str.unwrap_or_else(|| format!("tag 0x{tag_id:04x}").into_bytes());
                    // allow PreviewImage to run outside EXIF data
                    if let Some(pos) = (tag_str == b"PreviewImage")
                        .then(|| et.raf.as_ref().map(|r| r.tell() as i64))
                        .flatten()
                    {
                        let offset = Scalar::Int(base + value_ptr + data_pos);
                        let preview =
                            extract_binary(et, &offset, &Scalar::Int(size), Some(&tag_str))?;
                        et.raf.as_mut().expect("open file").seek(pos, 0);
                        if preview.is_defined() {
                            let b = preview.to_bytes().into_owned();
                            value_data_pt = crate::reader::new_data_pt(b.clone());
                            buff = Some(b);
                        }
                        value_data_pos = value_ptr + data_pos;
                        value_data_len = size;
                        value_ptr = 0;
                    } else if let Some(info) = leica_trailer.filter(|_| et.raf.is_some()) {
                        if exiftool::options_get(et, "FastScan").is_true() {
                            warn(et, b"Ignored Leica MakerNote trailer", 0)?;
                        } else {
                            // (Fixup is only for writing)
                            let trailer = PerlHash::from([
                                (b"TagInfo".to_vec(), info),
                                (b"Offset".to_vec(), Scalar::Int(base + value_ptr + data_pos)),
                                (b"Size".to_vec(), Scalar::Int(size)),
                            ]);
                            et.set_member(b"LeicaTrailer", Scalar::new_hash(trailer));
                        }
                    } else {
                        let msg = [b"Bad offset for ".as_slice(), &dir, b" ", &tag_str].concat();
                        warn(et, &msg, i64::from(in_maker_notes))?;
                        warn_count += 1;
                    }
                    if buff.is_none() {
                        value_data_pt = crate::reader::new_data_pt(Vec::new());
                        value_data_pos = value_ptr + data_pos;
                        value_data_len = 0;
                        value_ptr = 0;
                        bad = true;
                    }
                }
            }
            // warn about suspect offsets if they didn't already cause another warning
            if suspect == Some(warn_count) {
                let tag_str = match tag_info.info() {
                    Some(t) => hget(t, b"Name").to_bytes().into_owned(),
                    None => format!("tag 0x{tag_id:04x}").into_bytes(),
                };
                let msg = [b"Suspicious ".as_slice(), &dir, b" offset for ", &tag_str].concat();
                if warn(et, &msg, i64::from(in_maker_notes))? {
                    warn_count += 1;
                    continue;
                }
            }
        }
        // treat single unknown byte as int8u
        if format == 7 && count == 1 {
            format_str = b"int8u".to_vec();
        }
        let mut val = Scalar::Undef;
        if ps_raw && !bad {
            // handle special case of Photoshop RAW tags (0xfde8-0xfe58)
            // --> generate tags from the value if possible
            let (value, _) = read_value(
                et,
                &value_data_pt.borrow(),
                value_ptr,
                &format_str,
                Some(count),
                Some(read_size),
                false,
            )?;
            let value = value.to_bytes();
            if let Some(m) = regex::find_at(br"(.*): (.*)", "", &value, 0)? {
                let tag = group(&value, &m, 1).to_bytes().into_owned();
                // remove 's (so "Owner's Name" becomes "OwnerName")
                let (mut tag, _) = substitute(b"'s", "", false, &tag, &mut |_, _| Ok(Vec::new()))?;
                // remove unknown characters
                tag.retain(|b| b.is_ascii_alphanumeric() || *b == b'_');
                let tag = Scalar::Str(tag);
                if tag.is_true() {
                    let mut new_info = PerlHash::new();
                    for (key, value) in [
                        ("Name", tag),
                        ("Condition", Scalar::from(r#"$$self{TIFF_TYPE} ne "DCR""#)),
                        // remove descr
                        ("ValueConv", Scalar::from("$_=$val;s/^.*: //;$_")),
                        // (just as flag to avoid adding this again)
                        ("PSRaw", Scalar::Int(1)),
                    ] {
                        new_info.insert(key.into(), value);
                    }
                    let id = tag_id.to_string();
                    let new_info =
                        add_tag_to_table(table, id.as_bytes(), Scalar::new_hash(new_info), false)?;
                    // generate conditional list if a conditional tag already existed
                    if entry_def.is_true() {
                        let both = vec![entry_def, new_info.clone()];
                        hset(table, id.as_bytes(), Scalar::new_array(both));
                    }
                    tag_info = Found::Info(new_info);
                }
            }
        }
        if matches!(tag_info, Found::NeedValue) {
            if bad {
                tag_info = Found::None;
            } else {
                // GetTagInfo() required the value for a Condition
                let tmp_val = {
                    let d = value_data_pt.borrow();
                    substr(&d, value_ptr, read_size.min(128))
                };
                tag_info = get_tag_info(
                    et,
                    table,
                    tag_id.to_string().as_bytes(),
                    Some((
                        Scalar::new_scalar_ref(Scalar::Str(tmp_val)),
                        format_entry("@formatName", format),
                        Scalar::Int(count),
                    )),
                )?;
            }
        }
        // make sure we are handling the 'ifd' format properly
        if (format == 13 || format == 18)
            && tag_info
                .info()
                .is_none_or(|t| !hget(t, b"SubIFD").is_true())
        {
            let msg = [
                &dir_name[..],
                format!(" tag 0x{tag_id:04x} IFD format not handled").as_bytes(),
            ]
            .concat();
            warn(et, &msg, i64::from(in_maker_notes))?;
        }
        let Some(tag_info) = tag_info.info().cloned() else {
            continue; // (next unless $verbose)
        };
        let mut read_format = hget(&tag_info, b"Format");
        let subdir = hget(&tag_info, b"SubDirectory");
        // unless otherwise specified, all SubDirectory data except
        // EXIF SubIFD offsets should be unformatted
        if subdir.is_true() && !hget(&tag_info, b"SubIFD").is_true() && !read_format.is_true() {
            read_format = Scalar::from("undef");
        }
        // override EXIF format if specified
        if read_format.is_true() {
            format_str = read_format.to_bytes().into_owned();
            let new_num = hget(&format_number, &format_str);
            if new_num.is_true() && new_num.to_iv() != format {
                format = new_num.to_iv();
                let fixed = hget(&tag_info, b"FixedSize");
                if fixed.is_true() {
                    size = fixed.to_iv();
                    read_size = size;
                }
                // adjust number of items for new format size
                count = size / format_entry("@formatSize", format).to_iv();
            }
        }
        // verify that offset-type values are integral
        if (hget(&tag_info, b"IsOffset").is_true() || hget(&tag_info, b"SubIFD").is_true())
            && !hget(&int_format, &format_str).is_true()
        {
            let msg = [
                format!(
                    "Wrong format ({}) for ",
                    String::from_utf8_lossy(&format_str)
                )
                .as_bytes(),
                &dir,
                format!(" 0x{tag_id:04x} ").as_bytes(),
                &hget(&tag_info, b"Name").to_bytes(),
            ]
            .concat();
            warn(et, &msg, 0)?;
            continue;
        }
        let mut rational = None;
        if !bad {
            // limit maximum length of data to reformat
            let packed = matches!(format_str.as_slice(), b"undef" | b"string" | b"binary");
            // (avoids long delays when processing some corrupted files)
            if count > 100000 && !packed {
                let tag_name = hget(&tag_info, b"Name").to_bytes().into_owned();
                // (count of 196608 is typical for ColorMap)
                if tag_name != b"TransferFunction" || count != 196608 {
                    let minor = if count > 2000000 { 0 } else { 2 };
                    let msg = [
                        b"Ignoring ",
                        &dir_name[..],
                        b" ",
                        &tag_name,
                        b" with excessive count",
                    ]
                    .concat();
                    if warn(et, &msg, minor)? {
                        continue;
                    }
                }
            }
            if count > 500
                && !packed
                && hget(&tag_info, b"LongBinary").is_true()
                && !et.option("IgnoreMinorErrors").is_true()
            {
                warn(
                    et,
                    b"Not decoding some large array(s). Ignore minor errors to decode",
                    2,
                )?;
                if et.member(b"TAGS_FROM_FILE").is_true() {
                    continue;
                }
                val = Scalar::Str(
                    format!(
                        "(large array of {count} {} values)",
                        String::from_utf8_lossy(&format_str)
                    )
                    .into_bytes(),
                );
            } else {
                // convert according to specified format
                let (v, r) = read_value(
                    et,
                    &value_data_pt.borrow(),
                    value_ptr,
                    &format_str,
                    Some(count),
                    Some(read_size),
                    true,
                )?;
                val = v;
                rational = r;
                // re-code if necessary
                if val.is_defined() {
                    if format_str == b"utf8" {
                        val = exiftool::decode(et, val, b"UTF8")?;
                    } else if str_enc.is_true() && format_str == b"string" {
                        val = exiftool::decode(et, val, &str_enc.to_bytes())?;
                    }
                }
            }
        }
        // (the non-verbose duplicate and sequence checks:)
        if !val.is_defined() {
            continue;
        }
        if subdir.is_true() {
            if size == 0 {
                if !(hget(&tag_info, b"MakerNotes").is_true() || in_maker_notes) {
                    let msg = [
                        b"Empty ".as_slice(),
                        &hget(&tag_info, b"Name").to_bytes(),
                        b" data",
                    ]
                    .concat();
                    warn(et, &msg, 1)?;
                }
                continue;
            }
            let tag_str = hget(&tag_info, b"Name").to_bytes().into_owned();
            let mut values: Vec<Scalar> = Vec::new();
            let max_subdirs = hget(&subdir, b"MaxSubdirs");
            if max_subdirs.is_true() {
                values = perl::split_awk(&val, 0);
                let over = values.len() as i64 - max_subdirs.to_iv();
                if over > 0 {
                    let msg = [
                        format!("Ignoring {over} ").as_bytes(),
                        &tag_str,
                        b" directories",
                    ]
                    .concat();
                    warn(et, &msg, 0)?;
                    values.truncate(max_subdirs.to_iv() as usize);
                }
                val = if values.is_empty() {
                    Scalar::Undef
                } else {
                    values.remove(0)
                };
            }
            let new_table = if hget(&subdir, b"TagTable").is_true() {
                match get_tag_table(&hget(&subdir, b"TagTable").to_bytes())? {
                    Some(t) => t,
                    None => return unsupported("Unknown tag table (a warning on stderr)"),
                }
            } else {
                table.clone()
            };
            let mut new_byte_order: [u8; 2];
            let mut dir_num = 0;
            loop {
                let mut subdir_base = base;
                let mut subdir_data_pt = value_data_pt.clone();
                let mut subdir_data_pos = value_data_pos;
                let mut subdir_data_len = value_data_len;
                let mut subdir_start = value_ptr;
                let start_expr = hget(&subdir, b"Start");
                if start_expr.is_defined() {
                    // set local $valuePtr relative to file $base for eval
                    let vp = subdir_start + subdir_data_pos;
                    let done = eval_string(
                        et,
                        EvalSite::ExifStart,
                        &start_expr.to_bytes(),
                        Vars::ExifStart {
                            value_ptr: Scalar::Int(vp),
                            val: val.clone(),
                        },
                    )?;
                    let new_start = done.result.unwrap_or_default();
                    if !exiftool::is_int(&new_start.to_bytes()) {
                        let msg = [b"Bad value for ".as_slice(), &tag_str].concat();
                        warn(et, &msg, 0)?;
                        break;
                    }
                    let new_start = as_offset(&new_start)? - subdir_data_pos;
                    if !(hget(&tag_info, b"SubIFD").is_true()
                        || hget(&subdir, b"BadOffset").is_true())
                    {
                        size -= new_start - subdir_start;
                    }
                    subdir_start = new_start;
                }
                let old_byte_order = et.byte_order;
                let bo = hget(&subdir, b"ByteOrder");
                if bo.is_true() {
                    let text = bo.to_bytes();
                    if text.len() >= 6 && text[..6].eq_ignore_ascii_case(b"little") {
                        new_byte_order = *b"II";
                    } else if text.len() >= 3 && text[..3].eq_ignore_ascii_case(b"big") {
                        new_byte_order = *b"MM";
                    } else if hget(&subdir, b"OffsetPt").is_true() {
                        return unsupported(
                            "variable byte ordering with OffsetPt (a warning on stderr)",
                        );
                    } else if subdir_start + 2 <= subdir_data_len {
                        let num = get_int(et, &subdir_data_pt.borrow(), subdir_start, 2)?;
                        new_byte_order = if num & 0xff00 != 0 && (num >> 8) > (num & 0xff) {
                            if old_byte_order == *b"II" {
                                *b"MM"
                            } else {
                                *b"II"
                            }
                        } else {
                            old_byte_order
                        };
                    } else if text.as_ref() == b"Unknown" {
                        // (SetByteOrder('Unknown') changes nothing)
                        new_byte_order = old_byte_order;
                    } else {
                        return unsupported("byte order with no data");
                    }
                } else {
                    new_byte_order = old_byte_order;
                }
                // set base offset if necessary
                let base_expr = hget(&subdir, b"Base");
                if base_expr.is_true() {
                    let start = subdir_start + subdir_data_pos;
                    let done = eval_string(
                        et,
                        EvalSite::ExifBase,
                        &base_expr.to_bytes(),
                        Vars::Base {
                            start: Scalar::Int(start),
                            base: Scalar::Int(base),
                        },
                    )?;
                    subdir_base = as_offset(&done.result.unwrap_or_default())? + base;
                }
                // add offset to the start of the directory if necessary
                let offset_pt = hget(&subdir, b"OffsetPt");
                if offset_pt.is_true() {
                    let done = eval_string(
                        et,
                        EvalSite::ExifOffsetPt,
                        &offset_pt.to_bytes(),
                        Vars::ValuePtr {
                            value_ptr: Scalar::Int(value_ptr),
                        },
                    )?;
                    let pos = as_offset(&done.result.unwrap_or_default())?;
                    if pos + 4 > subdir_data_len {
                        let msg = [b"Bad ".as_slice(), &tag_str, b" OffsetPt"].concat();
                        warn(et, &msg, 0)?;
                        break;
                    }
                    set_byte_order(et, &new_byte_order);
                    subdir_start += get_int(et, &subdir_data_pt.borrow(), pos, 4)?;
                    set_byte_order(et, &old_byte_order);
                }
                if subdir_start < 0 || subdir_start + 2 > subdir_data_len {
                    // convert $subdirStart back to a file offset
                    if raf {
                        // reset SubDirectory buffer (we will load it later)
                        subdir_data_pt = crate::reader::new_data_pt(Vec::new());
                        subdir_data_len = 0;
                        size = 0;
                    } else {
                        let msg = [b"Bad ".as_slice(), &tag_str, b" SubDirectory start"].concat();
                        warn(et, &msg, i64::from(in_maker_notes))?;
                        break;
                    }
                }
                // must update subdirDataPos if $base changes for this subdirectory
                subdir_data_pos += base - subdir_base;

                let mut sub = DirInfo {
                    name: Some(tag_str.clone()),
                    base: Some(subdir_base),
                    data_pt: Some(subdir_data_pt.clone()),
                    data_pos: Some(subdir_data_pos),
                    data_len: Some(subdir_data_len),
                    dir_start: Some(subdir_start),
                    dir_len: Some(size),
                    raf,
                    parent: Some(dir_name.clone()),
                    dir_name: Some(hget(&subdir, b"DirName"))
                        .filter(Scalar::is_defined)
                        .map(|d| d.to_bytes().into_owned()),
                    fix_base: Some(hget(&subdir, b"FixBase")).filter(Scalar::is_defined),
                    fix_offsets: Some(hget(&subdir, b"FixOffsets")).filter(Scalar::is_defined),
                    entry_based: Some(hget(&subdir, b"EntryBased")).filter(Scalar::is_defined),
                    tag_info: Some(tag_info.clone()),
                    sub_ifd: Some(hget(&tag_info, b"SubIFD")).filter(Scalar::is_defined),
                    subdir: Some(subdir.clone()),
                    ..DirInfo::default()
                };
                if hget(&tag_info, b"MakerNotes").is_true() {
                    // don't parse makernotes if FastScan > 1
                    let fast = exiftool::options_get(et, "FastScan");
                    if fast.is_true() && fast.num_gt(&Scalar::Int(1)) {
                        break;
                    }
                    sub.maker_note_addr = Some(value_ptr + value_data_pos + base);
                    if hget(&subdir, b"Base").is_defined() {
                        sub.no_fix_base = true;
                    }
                }
                // set directory IFD name from group name of family 1 if it exists,
                // unless the tag is writable as a block in which case group 1 may
                // have been set automatically
                let tag_groups = hget(&tag_info, b"Groups");
                if tag_groups.is_true() && !hget(&tag_info, b"Writable").is_true() {
                    let mut name = hget(&tag_groups, b"1").to_bytes().into_owned();
                    if dir_num != 0 {
                        // s/\d*$/$dirNum/
                        while name.last().is_some_and(u8::is_ascii_digit) {
                            name.pop();
                        }
                        name.extend_from_slice(dir_num.to_string().as_bytes());
                    }
                    sub.dir_name = Some(name);
                }
                set_byte_order(et, &new_byte_order); // set byte order for this subdir
                                                     // validate the subdirectory if necessary
                let validate = hget(&subdir, b"Validate");
                let valid = if validate.is_defined() {
                    let dir_data =
                        Scalar::new_scalar_ref(Scalar::Str(subdir_data_pt.borrow().clone()));
                    let done = eval_string(
                        et,
                        EvalSite::ExifValidate,
                        &validate.to_bytes(),
                        Vars::Validate {
                            val: val.clone(),
                            dir_data,
                            subdir_start: Scalar::Int(subdir_start),
                            size: Scalar::Int(size),
                        },
                    )?;
                    done.result.unwrap_or_default().is_true()
                } else {
                    true
                };
                if !valid {
                    let msg = [b"Invalid ".as_slice(), &tag_str, b" data"].concat();
                    warn(et, &msg, i64::from(in_maker_notes))?;
                } else {
                    if sub
                        .dir_name
                        .as_ref()
                        .is_none_or(|n| n.is_empty() || n == b"0")
                        && in_maker_notes
                    {
                        sub.dir_name = Some(tag_str.clone());
                    }
                    let proc_ = hget(&subdir, b"ProcessProc");
                    // ($ok only feeds a verbose message)
                    process_directory(et, &mut sub, &new_table, Some(&proc_))?;
                }
                et.byte_order = old_byte_order; // restore original byte swapping
                if values.is_empty() {
                    break;
                }
                val = values.remove(0); // continue with next subdir
                dir_num += 1;
            }
            let do_maker = exiftool::options_get(et, "MakerNotes");
            if !(do_maker.is_true()
                || hget(&et.member(b"REQ_TAG_LOOKUP"), &tag_str.to_ascii_lowercase()).is_true()
                || hget(&tag_info, b"BlockExtract").is_true())
            {
                continue;
            }
            // extract as a block if specified
            if hget(&tag_info, b"MakerNotes").is_true() {
                return unsupported("extracting a SubDirectory as a block");
            }
            // extract this directory as a block if specified
            if !hget(&tag_info, b"Writable").is_true() {
                continue;
            }
        }
        // convert to absolute offsets if this tag is an offset
        let is_offset = hget(&tag_info, b"IsOffset");
        if is_offset.is_true() {
            let done = eval_string(
                et,
                EvalSite::ExifIsOffset,
                &is_offset.to_bytes(),
                Vars::IsOffset { val: val.clone() },
            )?;
            if done.result.unwrap_or_default().is_true() {
                let mut offset_base = Scalar::Int(if is_offset.to_bytes().as_ref() == b"2" {
                    first_base
                } else {
                    base
                });
                offset_base = offset_base.add(&et.member(b"BASE"));
                // handle offsets which use a wrong base (Minolta A200)
                let wrong_base = hget(&tag_info, b"WrongBase");
                if wrong_base.is_true() {
                    let done = eval_string(
                        et,
                        EvalSite::ExifWrongBase,
                        &wrong_base.to_bytes(),
                        Vars::SelfOnly,
                    )?;
                    let shift = done.result.unwrap_or_default();
                    if shift.is_true() {
                        offset_base = offset_base.add(&shift);
                    }
                }
                let vals: Vec<Scalar> = perl::split_awk(&val, 0)
                    .into_iter()
                    .map(|v| v.add(&offset_base))
                    .collect();
                val = perl::join(&Scalar::from(" "), &vals);
            }
        }
        if do_hash && hget(&tag_info, b"OffsetPair").is_true() {
            let tag_id = tag_id.to_string().into_bytes();
            offset_info.insert(tag_id, (tag_info.clone(), val.clone()));
        }
        // save the value of this tag
        let tag_key = found_tag(et, &tag_info, val, &[])?;
        if let Some(key) = tag_key {
            if hget(table, b"SET_GROUP1").is_true() {
                set_group(et, &key, Scalar::Str(dir_name.clone()), None);
            }
            if let Some(r) = rational {
                hset(
                    &hhash(&et.member_hash(b"TAG_EXTRA"), &key),
                    b"Rational",
                    Scalar::Str(r),
                );
            }
            let fixup = et.member(b"MAKER_NOTE_FIXUP");
            if fixup.is_true() {
                return unsupported("MAKER_NOTE_FIXUP");
            }
        }
    }

    // calculate image data hash if requested
    if do_hash {
        let is_image = |(info, _): &(Scalar, Scalar)| hget(info, b"IsImageData").is_true();
        if !raf && offset_info.values().any(is_image) {
            return unsupported("image data of an IFD in memory (Perl dies)");
        }
        add_image_data_hash(et, &offset_info);
    }

    if dir_info.multi.as_ref().is_some_and(Scalar::is_true) && bytes_from_end >= 4 {
        // process the next IFD unless we have hit the end of the IFD chain
        let mut new = dir_info.clone();
        new.multi = Some(Scalar::Int(0)); // prevent recursion
        let indent = et.member(b"INDENT").to_bytes().into_owned();
        et.set_member(
            b"INDENT",
            Scalar::Str(indent[..indent.len().saturating_sub(2)].to_vec()),
        );
        let mut data_pt = data_pt.clone();
        loop {
            let offset = get_int(et, &data_pt.borrow(), dir_end, 4)?;
            if offset == 0 {
                break;
            }
            new.dir_start = Some(offset - data_pos);
            // my $ifdNum = $newDirInfo{DirName} =~ s/(\d+)$// ? $1 : 0;
            let mut name = new.dir_name.clone().unwrap_or_default();
            let digits = name.iter().rev().take_while(|b| b.is_ascii_digit()).count();
            let ifd_num: i64 = if digits > 0 {
                let n = std::str::from_utf8(&name[name.len() - digits..])
                    .expect("digits")
                    .parse()
                    .unwrap_or(0);
                name.truncate(name.len() - digits);
                n
            } else {
                0
            };
            name.extend_from_slice((ifd_num + 1).to_string().as_bytes());
            new.dir_name = Some(name.clone());
            // must validate SubIFD1 because the nextIFD pointer is invalid for some RAW formats
            let start = new.dir_start.unwrap_or(0) + new.data_pos.unwrap_or(0);
            let offset = start + new.base.unwrap_or(0);
            if name == b"SubIFD1" && !(new.raf && validate_ifd(et, offset, false)?) {
                if et.member(b"TIFF_TYPE").to_bytes().as_ref() == b"TIFF" {
                    warn(et, b"Ignored bad IFD linked from SubIFD", 0)?;
                }
                break;
            }
            let path = et.member(b"PATH");
            let cur = match &path {
                Scalar::ArrayRef(items) => items.borrow_mut().pop(),
                _ => None,
            };
            if exiftool::process_directory(et, &mut new, table, None)? == 0 {
                success = 0;
            }
            if let (Scalar::ArrayRef(items), Some(c)) = (&path, cur) {
                items.borrow_mut().push(c);
            }
            if success != 0 && new.bytes_from_end.is_some_and(|b| b >= 4) {
                data_pt = new.data_pt.clone().expect("DataPt");
                data_pos = new.data_pos.unwrap_or(0);
                dir_end = new.dir_end.expect("DirEnd");
                continue;
            }
            break;
        }
    } else if dir_info.multi.is_some() {
        dir_info.dir_end = Some(dir_end);
        dir_info.bytes_from_end = Some(bytes_from_end);
    }
    Ok(success)
}

/// `substr($$dataPt, $pos, $len)` for a non-negative position.
fn substr(data: &[u8], pos: i64, len: i64) -> Vec<u8> {
    let start = (pos.max(0) as usize).min(data.len());
    let end = (start + len.max(0) as usize).min(data.len());
    data[start..end].to_vec()
}

/// `$var =~ s/pattern/$1:$2.../` for ExifDate and ExifTime: the first
/// `groups` capture groups joined with colons.
fn subst_groups_colons(
    env: &mut EvalEnv,
    var: &mut Scalar,
    name: &str,
    pattern: &[u8],
    groups: usize,
) -> Result<(), PerlError> {
    if !var.is_defined() {
        warn_uninit(env, name, "substitution (s///)")?;
    }
    let (out, n) =
        crate::expr::port::substitute(pattern, "", false, &var.to_bytes(), &mut |s, m| {
            Ok((1..=groups)
                .map(|i| group(s, m, i).to_bytes().into_owned())
                .collect::<Vec<_>>()
                .join(&b':'))
        })?;
    if n > 0 {
        *var = Scalar::Str(out);
    }
    Ok(())
}

/// The Exif.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[
    Helper {
        name: "Image::ExifTool::Exif::PrintLensID",
        port: print_lens_id,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::ConvertExifText",
        port: convert_exif_text,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::CalculateLV",
        port: calculate_lv_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::CalcScaleFactor35efl",
        port: calc_scale_factor_35efl_helper,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::PrintFraction",
        port: print_fraction,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::PrintSFR",
        port: print_sfr,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::PrintParameter",
        port: print_parameter,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::RedBlueBalance",
        port: red_blue_balance,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::PrintExposureTime",
        port: print_exposure_time,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::PrintFNumber",
        port: print_fnumber,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::DecodeCFAPattern",
        port: decode_cfa_pattern,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::PrintCFAPattern",
        port: print_cfa_pattern,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::PrintLensInfo",
        port: print_lens_info,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::ExifDate",
        port: exif_date,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Exif::ExifTime",
        port: exif_time,
        takes_reader: false,
        one_value: true,
    },
];
