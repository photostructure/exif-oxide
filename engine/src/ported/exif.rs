//! Hand-ported table code from Exif.pm's tables (Exif::Main, the Composite
//! tags Exif.pm defines).

use crate::exif::{
    calc_scale_factor_35efl, calculate_lv, print_exposure_time, print_lens_info, print_opcode,
    print_parameter,
};
use crate::exiftool::{
    convert_unix_time, do_unpack_std, is_float, require_module, time_zone_string, to_float,
};
use crate::expr::binding::{array_var, scalar_var};
use crate::expr::port::{
    group, grps_from_val0, numeric_use, reader_call, string_use, subst_literal, substitute, tr_one,
    warn_uninit,
};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{Context, EvalEnv, EvalSite};
use crate::perl::{self, sprintf, PerlError, PerlHash, Scalar};
use crate::reader::{as_offset, hget, hset, package_var};
use crate::regex;
use crate::xmp::convert_xmp_date;

/// The site variable `$name`.
pub(super) fn get(env: &mut EvalEnv, name: &str) -> Scalar {
    scalar_var(&mut env.vars, name)
        .unwrap_or_else(|| panic!("the site has no ${name}"))
        .clone()
}

pub(super) fn put(env: &mut EvalEnv, name: &str, v: Scalar) {
    *scalar_var(&mut env.vars, name).unwrap_or_else(|| panic!("the site has no ${name}")) = v;
}

/// The site variable `@name`.
pub(super) fn get_list(env: &mut EvalEnv, name: &str) -> Vec<Scalar> {
    array_var(&mut env.vars, name)
        .unwrap_or_else(|| panic!("the site has no @{name}"))
        .clone()
}

fn put_list(env: &mut EvalEnv, name: &str, v: Vec<Scalar>) {
    *array_var(&mut env.vars, name).unwrap_or_else(|| panic!("the site has no @{name}")) = v;
}

/// `$list[i]`: undef past the end.
pub(super) fn elem(list: &[Scalar], i: usize) -> Scalar {
    list.get(i).cloned().unwrap_or_default()
}

/// `$list[i] = v`, extending the array as Perl does.
pub(super) fn set_elem(list: &mut Vec<Scalar>, i: usize, v: Scalar) {
    if list.len() <= i {
        list.resize(i + 1, Scalar::Undef);
    }
    list[i] = v;
}

/// `$$self{name} eq lit`, warning as Perl does when the member is undef.
fn member_eq(env: &mut EvalEnv, name: &[u8], lit: &[u8]) -> Result<bool, PerlError> {
    let v = env.reader.member(name).unwrap_or_default();
    if !v.is_defined() {
        warn_uninit(env, "", "string eq")?;
    }
    Ok(v.to_bytes().as_ref() == lit)
}

/// `$$self{name} =~ /pattern/` in boolean context.
pub(super) fn member_matches(
    env: &mut EvalEnv,
    name: &[u8],
    pattern: &[u8],
) -> Result<bool, PerlError> {
    let v = env.reader.member(name).unwrap_or_default();
    if !v.is_defined() {
        warn_uninit(env, "", "pattern match (m//)")?;
    }
    Ok(regex::find_at(pattern, "", &v.to_bytes(), 0)?.is_some())
}

/// `$v =~ /pattern/` in boolean context, on a variable named `name`.
pub(super) fn matches(
    env: &mut EvalEnv,
    v: &Scalar,
    name: &str,
    pattern: &[u8],
) -> Result<bool, PerlError> {
    if !v.is_defined() {
        warn_uninit(env, name, "pattern match (m//)")?;
    }
    Ok(regex::find_at(pattern, "", &v.to_bytes(), 0)?.is_some())
}

/// `$$hash{key}` as an rvalue. On an undef variable Perl autovivifies a
/// hash, so the element is undef; anything else that isn't a hash
/// reference dies under `strict refs`, which isn't reproduced.
pub(super) fn hash_elem(hash: &Scalar, key: &[u8]) -> Result<Scalar, PerlError> {
    match hash {
        Scalar::HashRef(h) => Ok(h.borrow().get(key).cloned().unwrap_or_default()),
        Scalar::Undef => Ok(Scalar::Undef),
        other => Err(PerlError::Unsupported(format!(
            "{other:?} used as a hash reference"
        ))),
    }
}

/// `$$self{member}{key}{last}` as an rvalue: Perl autovivifies
/// `$$self{member}` and `$$self{member}{key}` as hashes.
fn member_deep(
    env: &mut EvalEnv,
    member: &[u8],
    key: &[u8],
    last: &[u8],
) -> Result<Scalar, PerlError> {
    let top = match env.reader.member(member) {
        Some(h @ Scalar::HashRef(_)) => h,
        None | Some(Scalar::Undef) => {
            let h = Scalar::new_hash(PerlHash::new());
            env.reader.set_member(member, h.clone());
            h
        }
        Some(other) => {
            return Err(PerlError::Unsupported(format!(
                "member {member:?} is not a hash: {other:?}"
            )))
        }
    };
    let Scalar::HashRef(top) = top else {
        unreachable!()
    };
    let inner = top.borrow().get(key).cloned();
    let inner = match inner {
        Some(h @ Scalar::HashRef(_)) => h,
        None | Some(Scalar::Undef) => {
            let h = Scalar::new_hash(PerlHash::new());
            top.borrow_mut().insert(key.to_vec(), h.clone());
            h
        }
        Some(other) => {
            return Err(PerlError::Unsupported(format!(
                "{key:?} is not a hash: {other:?}"
            )))
        }
    };
    hash_elem(&inner, last)
}

/// Exif::Main Make, Model and Software RawConv: `$val =~ s/\s+$//;
/// $$self{<member>} = $val`.
fn trim_and_set(env: &mut EvalEnv, member: &[u8]) -> Result<Scalar, PerlError> {
    let mut v = get(env, "val");
    subst_literal(env, &mut v, "$val", br"\s+$", "", false, b"")?;
    put(env, "val", v.clone());
    env.reader.set_member(member, v.clone());
    Ok(v)
}

/// Exif::Main Make RawConv.
fn make_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    trim_and_set(env, b"Make")
}

/// Exif::Main Model RawConv.
fn model_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    trim_and_set(env, b"Model")
}

/// Exif::Main Software RawConv.
fn software_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    trim_and_set(env, b"Software")
}

/// `$val =~ s/<pattern>/<replacement>/; $val`
pub(super) fn subst_val(
    env: &mut EvalEnv,
    pattern: &[u8],
    global: bool,
    replacement: &[u8],
) -> Result<Scalar, PerlError> {
    let mut v = get(env, "val");
    subst_literal(env, &mut v, "$val", pattern, "", global, replacement)?;
    put(env, "val", v.clone());
    Ok(v)
}

/// Exif::Main Artist RawConv: `$val =~ s/\s+$//; $val`.
fn trim_space_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"\s+$", false, b"")
}

/// Exif::Main ExifVersion, FlashpixVersion and InteropVersion RawConv:
/// `$val=~s/\0+$//; $val`.
fn trim_nul_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"\0+$", false, b"")
}

/// Exif::Main SubSecTime, SubSecTimeOriginal and SubSecTimeDigitized
/// ValueConv: `$val=~s/ +$//; $val`.
fn trim_blank_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br" +$", false, b"")
}

/// Exif::Main ValueConv of the tags Photoshop Camera RAW writes, OwnerName
/// (0xfde8) to MoireFilter (0xfe58): `$val=~s/^.*: //;$val`.
fn photoshop_raw_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"^.*: ", false, b"")
}

/// Exif::Main StripOffsets and StripByteCounts ValueConv for the DiMAGE A200,
/// which writes them in the wrong byte order: each int32u's bytes reversed,
/// as binary data.
fn a200_strips_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let words = perl::split_awk(&get(env, "val"), 0);
    for word in &words {
        numeric_use(env, word, "", "pack")?;
    }
    let words = perl::unpack(b"N*", &perl::pack(b"V*", &words)?)?;
    let val = perl::join(&Scalar::from(" "), &words);
    put(env, "val", val.clone());
    Ok(Scalar::new_scalar_ref(val))
}

/// The ValueConv of the tags ProcessExif makes from a value:
/// `$_=$val;s/^.*: //;$_`.
fn new_photoshop_raw_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$_", br"^.*: ", "", false, b"")?;
    Ok(val)
}

/// Exif::Main ISO PrintConv: `$val=~s/\s+/, /g; $val`.
fn iso_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"\s+", true, b", ")
}

/// The page count both subfile-type RawConvs keep:
/// `$$self{PageCount} = ($$self{PageCount} || 0) + 1`, then `$$self{MultiPage}
/// = 1` for one page of several (`page`) or a second image.
fn count_page(env: &mut EvalEnv, page: bool) {
    let count = env.reader.member(b"PageCount").unwrap_or_default();
    let count = if count.is_true() {
        count
    } else {
        Scalar::Int(0)
    };
    let count = count.add(&Scalar::Int(1));
    env.reader.set_member(b"PageCount", count.clone());
    if page || count.num_gt(&Scalar::Int(1)) {
        env.reader.set_member(b"MultiPage", Scalar::Int(1));
    }
}

/// Exif::Main SubfileType RawConv: a full-resolution image (0) makes its
/// directory the priority directory, and it and a page (2) are counted.
fn subfile_type_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = get(env, "val");
    numeric_use(env, &v, "$val", "bitwise and (&)")?;
    if v.num_eq(&v.bit_and(&Scalar::Int(0x02))) {
        if v.num_eq(&Scalar::Int(0)) {
            reader_call(env, "Image::ExifTool::SetPriorityDir", &[])?;
        }
        count_page(env, v.num_eq(&Scalar::Int(2)));
    }
    env.reader.set_member(b"SubfileType", v.clone());
    Ok(v)
}

/// Exif::Main OldSubfileType RawConv: the same for a full-resolution image
/// (1) and a page (3).
fn old_subfile_type_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = get(env, "val");
    numeric_use(env, &v, "$val", "numeric eq (==)")?;
    let (full, page) = (v.num_eq(&Scalar::Int(1)), v.num_eq(&Scalar::Int(3)));
    if full || page {
        if full {
            reader_call(env, "Image::ExifTool::SetPriorityDir", &[])?;
        }
        count_page(env, page);
    }
    Ok(v)
}

/// Exif::Main Compression RawConv: IdentifyRawFile (a processing sub) and
/// `$$self{Compression} = $val`.
fn compression_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = get(env, "val");
    reader_call(
        env,
        "Image::ExifTool::Exif::IdentifyRawFile",
        std::slice::from_ref(&v),
    )?;
    env.reader.set_member(b"Compression", v.clone());
    Ok(v)
}

/// Exif::Main SubIFD (0x14a) Condition: false only for a Sony TIFF whose
/// IFD0 is a JPEG-compressed reduced-resolution image, where SetARW decides.
fn sub_ifd_condition(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    if !member_eq(env, b"DIR_NAME", b"IFD0")?
        || !member_eq(env, b"FILE_TYPE", b"TIFF")?
        || !member_matches(env, b"Make", b"^SONY")?
    {
        return Ok(Scalar::yes());
    }
    for (member, value) in [(&b"SubfileType"[..], 1), (b"Compression", 6)] {
        let v = env.reader.member(member).unwrap_or_default();
        if !v.is_true() {
            return Ok(Scalar::yes());
        }
        numeric_use(env, &v, "", "numeric ne (!=)")?;
        if !v.num_eq(&Scalar::Int(value)) {
            return Ok(Scalar::yes());
        }
    }
    require_module("Image::ExifTool::Sony")?;
    let val_pt = get(env, "valPt");
    crate::sony::set_arw(env, &val_pt)
}

/// Exif::Main ThumbnailOffset Condition (the NRW check, then IFD1 or a
/// RIFF/MOV IFD0).
fn thumbnail_offset_condition(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    // recognize NRW file from a JPEG-compressed thumbnail in IFD0
    if member_eq(env, b"TIFF_TYPE", b"NEF")? && member_eq(env, b"DIR_NAME", b"IFD0")? {
        let comp = env.reader.member(b"Compression").unwrap_or_default();
        numeric_use(env, &comp, "", "numeric eq (==)")?;
        if comp.num_eq(&Scalar::Int(6)) {
            env.reader.set_member(b"TIFF_TYPE", Scalar::from("NRW"));
            reader_call(
                env,
                "Image::ExifTool::OverrideFileType",
                &[Scalar::from("NRW")],
            )?;
        }
    }
    if member_eq(env, b"DIR_NAME", b"IFD1")? {
        return Ok(Scalar::yes());
    }
    if !member_eq(env, b"DIR_NAME", b"IFD0")? {
        return Ok(Scalar::no());
    }
    Ok(Scalar::from_bool(member_matches(
        env,
        b"FILE_TYPE",
        br"^(RIFF|MOV)$",
    )?))
}

/// Exif::Main Copyright RawConv (anonymous sub): the NUL-separated
/// photographer and editor copyrights on two lines, decoded with
/// CharsetEXIF.
fn copyright_raw_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = elem(args, 0);
    // translate first NULL to a newline, removing trailing blanks
    subst_literal(env, &mut val, "$val", br" *\0", "", false, b"\n")?;
    // truncate at second NULL and remove trailing blanks
    subst_literal(env, &mut val, "$val", br" *\0.*", "s", false, b"")?;
    // remove trailing newline if it exists
    subst_literal(env, &mut val, "$val", br"\n$", "", false, b"")?;
    // decode if necessary (note: this is the only non-'string' EXIF value like this)
    let enc = env.reader.option("CharsetEXIF");
    if enc.is_true() {
        val = reader_call(env, "Image::ExifTool::Decode", &[val, enc])?;
    }
    Ok(val)
}

/// Exif::Main SRW ThumbnailOffset and ThumbnailLength Condition (a SubIFD of
/// IFD1).
fn srw_thumbnail_condition(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    if !member_eq(env, b"TIFF_TYPE", b"SRW")? || !member_eq(env, b"DIR_NAME", b"SubIFD")? {
        return Ok(Scalar::no());
    }
    let parent = match env.reader.member(b"PATH") {
        Some(Scalar::ArrayRef(path)) => {
            let path = path.borrow();
            path.iter().rev().nth(1).cloned().unwrap_or_default()
        }
        _ => return Err(PerlError::Unsupported("PATH is not an array".into())),
    };
    if !parent.is_defined() {
        warn_uninit(env, "", "string eq")?;
    }
    Ok(Scalar::from_bool(parent.to_bytes().as_ref() == b"IFD1"))
}

/// The `OTHER` subs of `%flash` and of the GPS tags' conversions, which
/// translate only for the inverse conversion (`return undef unless $inv`).
/// GetValue never passes that flag.
pub(super) fn other_for_writing(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if elem(args, 1).is_true() {
        return Err(PerlError::Unsupported("inverse conversion".into()));
    }
    Ok(Scalar::Undef)
}

/// Exif::Main ComponentsConfiguration PrintConv `OTHER` sub: each component
/// code by its name in the conversion hash.
fn components_configuration_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, inv, conv) = (elem(args, 0), elem(args, 1), elem(args, 2));
    if !val.is_defined() {
        warn_uninit(env, "$val", "split")?;
    }
    // the conversion hash is always given at the OTHER site; without it
    // (a replay that didn't record it) the names can't be looked up
    if conv.ref_type() != Some("HASH") {
        return Err(PerlError::Unsupported(
            "ComponentsConfiguration OTHER without its conversion hash".into(),
        ));
    }
    let mut a = regex::split(br",?\s+", "", &val, 0)?;
    if inv.is_true() {
        return Err(PerlError::Unsupported(
            "ComponentsConfiguration inverse conversion (GetValue passes no flag)".into(),
        ));
    }
    for x in a.iter_mut() {
        let name = hash_elem(&conv, &x.to_bytes())?;
        *x = if name.is_true() {
            name
        } else {
            Scalar::from("Err (").concat(x).concat(&Scalar::from(")"))
        };
    }
    Ok(perl::join(&Scalar::from(", "), &a))
}

/// Exif::Main LearningOptOutIn PrintConv: the uses and what applies to each,
/// after the count that comes first.
fn learning_opt_out_in(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = elem(args, 0);
    string_use(env, &val, "", "split")?;
    let uses = package_var("my %Image::ExifTool::Exif::use")?;
    let choices = package_var("my %Image::ExifTool::Exif::ind")?;
    let mut rtn = Vec::new();
    for (i, a) in perl::split_awk(&val, 0).iter().enumerate().skip(1) {
        let name = hget(if i % 2 == 1 { &uses } else { &choices }, &a.to_bytes());
        rtn.push(if name.is_true() {
            name
        } else {
            Scalar::from("Unknown(")
                .concat(a)
                .concat(&Scalar::from(")"))
        });
    }
    Ok(perl::join(&Scalar::from("; "), &rtn))
}

/// Exif::Main PreviewDateTime ValueConv.
fn preview_date_time(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    require_module("Image::ExifTool::XMP")?;
    Ok(convert_xmp_date(&get(env, "val"), false)?.0)
}

/// Exif::Main CompositeImageExposureTimes RawConv: rationals, with two
/// 16-bit counts after the first seven.
fn exposure_times_raw_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = elem(args, 0);
    let len = val.to_bytes().len() as i64;
    let val = Scalar::new_scalar_ref(val);
    let mut v = Vec::new();
    let mut i = 0;
    loop {
        if i == 56 || i == 58 {
            if i + 2 > len {
                break;
            }
            v.push(do_unpack_std(env, b'S', &val, &Scalar::Int(i))?);
            i += 2;
        } else {
            if i + 8 > len {
                break;
            }
            // Image::ExifTool::GetRational64u(\$val, $i)
            let numer = do_unpack_std(env, b'L', &val, &Scalar::Int(i))?;
            let denom = do_unpack_std(env, b'L', &val, &Scalar::Int(i + 4))?;
            v.push(if denom.is_true() {
                Scalar::Str(perl::sprintf(b"%.10g", &[numer.div(&denom)?])?)
            } else if numer.is_true() {
                Scalar::from("inf")
            } else {
                Scalar::from("undef")
            });
            i += 8;
        }
    }
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// Exif::Main CompositeImageExposureTimes PrintConv: each time as
/// PrintExposureTime writes it, and the two counts as they are.
fn exposure_times_print_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = elem(args, 0);
    string_use(env, &val, "$val", "split")?;
    let mut v = perl::split_awk(&val, 0);
    for (i, time) in v.iter_mut().enumerate() {
        if !(i == 7 || i == 8) {
            *time = print_exposure_time(env, std::slice::from_ref(time))?;
        }
    }
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// Exif::Main CFAPlaneColor PrintConv: the name of each color.
fn cfa_plane_color_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let cols = ["Red", "Green", "Blue", "Cyan", "Magenta", "Yellow", "White"];
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut vals = Vec::new();
    for v in perl::split_awk(&val, 0) {
        numeric_use(env, &v, "$_", "array element")?;
        let i = as_offset(&v)?;
        // (a negative index counts from the end)
        let i = if i < 0 { i + cols.len() as i64 } else { i };
        vals.push(match usize::try_from(i).ok().and_then(|i| cols.get(i)) {
            Some(col) => Scalar::from(*col),
            None => Scalar::from("Unknown(")
                .concat(&v)
                .concat(&Scalar::from(")")),
        });
    }
    Ok(perl::join(&Scalar::from(","), &vals))
}

/// Exif::Main TimeCodes ValueConv: each time code as 8 bytes in hexadecimal.
fn time_codes_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut v = Vec::new();
    for a in perl::split_awk(&val, 0).chunks_exact(8) {
        let mut bytes = Vec::new();
        for byte in a {
            numeric_use(env, byte, "$_", "sprintf")?;
            bytes.push(Scalar::Str(sprintf(b"%.2x", std::slice::from_ref(byte))?));
        }
        v.push(perl::join(&Scalar::from("."), &bytes));
    }
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// Exif::Main TimeCodes PrintConv: each time code as a time, with the date
/// and time zone of those that have one.
fn time_codes_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut a = Vec::new();
    for digits in regex::split(br"[. ]+", "", &val, 0)? {
        // (Perl warns about other characters and longer numbers)
        let digits = digits.to_bytes();
        if digits.len() > 8 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(PerlError::Unsupported(
                "TimeCodes that isn't bytes in hexadecimal".into(),
            ));
        }
        a.push(perl::hex(&Scalar::Str(digits.into_owned())).to_iv());
    }
    // `sprintf('%.2x', $n)` in an addition, which warns if it has a letter
    let bcd = |env: &mut EvalEnv, n: i64| {
        let digits = Scalar::Str(format!("{n:02x}").into_bytes());
        numeric_use(env, &digits, "", "addition (+)")?;
        Ok::<i64, PerlError>(digits.to_iv())
    };
    let mut v = Vec::new();
    for a in a.chunks_exact(8) {
        let [f, s, m, h] = [a[0] & 0x3f, a[1] & 0x7f, a[2] & 0x7f, a[3] & 0x3f];
        let mut str_ = Scalar::Str(format!("{h:02x}:{m:02x}:{s:02x}.{f:02x}").into_bytes());
        // date+timezone exist if BGF2 is set
        if a[3] & 0x80 != 0 {
            let tz = a[7] & 0x3f;
            // (100 if not BCD)
            let bz = format!("{tz:02x}").parse().unwrap_or(100);
            let tz = match bz {
                0..=12 => Some(-bz as f64),
                13..=25 => Some((26 - bz) as f64),
                32 => Some(12.75),
                28..=31 => Some(0.0), // UTC
                ..=99 => None,        // undefined or user-defined
                _ if tz < 0x20 => Some(((if tz < 0x10 { 10 } else { 20 }) - tz) as f64 - 0.5),
                _ => Some(((if tz < 0x30 { 53 } else { 63 }) - tz) as f64 + 0.5),
            };
            if a[7] & 0x80 != 0 {
                // MJD format (/w UTC time)
                let jday = Scalar::Str(format!("{:x}{:02x}{:02x}", a[6], a[5], a[4]).into_bytes());
                numeric_use(env, &jday, "$jday", "subtraction (-)")?;
                if tz.is_none() {
                    warn_uninit(env, "$tz", "addition (+)")?;
                }
                let h = bcd(env, h)? as f64 + tz.unwrap_or(0.0);
                let m = bcd(env, m)? as f64;
                let s = bcd(env, s)? as f64;
                let days = (jday.to_iv() - 40587) as f64;
                let time = days * 24.0 * 3600.0 + (h * 60.0 + m) * 60.0 + s;
                let date =
                    convert_unix_time(env, &Scalar::Float(time), &Scalar::Undef, &Scalar::Undef)?;
                let text = [&date.to_bytes()[..], format!(".{f:02x}").as_bytes()].concat();
                let pattern = br"^(\d+):(\d+):(\d+) ";
                let (text, _) = substitute(pattern, "", false, &text, &mut |s, m| {
                    let part = |n| group(s, m, n).to_bytes().into_owned();
                    Ok([&part(1)[..], b"-", &part(2), b"-", &part(3), b"T"].concat())
                })?;
                str_ = Scalar::Str(text);
            } else {
                // YYMMDD (Note: CinemaDNG 1.1 example seems wrong)
                let mut yr = bcd(env, a[6])? + 1900;
                if yr < 1970 {
                    yr += 100;
                }
                let date = format!("{yr}-{:02x}-{:02x}T", a[5], a[4]);
                str_ = Scalar::Str(date.into_bytes()).concat(&str_);
            }
            if let Some(tz) = tz {
                str_ = str_.concat(&time_zone_string(env, &Scalar::Float(tz * 60.0), None)?);
            }
        }
        v.push(str_);
    }
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// Composite SubSecDateTimeOriginal, SubSecCreateDate and SubSecModifyDate
/// RawConv (`%subSecConv`): the date/time with its sub-seconds and time
/// zone.
fn sub_sec_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    let (v0, v1, v2) = (elem(&vl, 0), elem(&vl, 1), elem(&vl, 2));
    let mut v = Scalar::Undef;
    if v1.is_defined() {
        let t1 = v1.to_bytes().into_owned();
        if let Some(m) = regex::find_at(br"^(\d+)", "", &t1, 0)? {
            let sub_sec = group(&t1, &m, 1);
            // be careful here just in case the time already contains sub-seconds or a timezone (contrary to spec)
            v = v0.clone();
            if !v.is_defined() {
                warn_uninit(env, "$v", "substitution (s///)")?;
            }
            let (out, n) = crate::expr::port::substitute(
                br"( \d{2}:\d{2}:\d{2})(?!\.\d+)",
                "",
                false,
                &v.to_bytes(),
                &mut |s, m| {
                    Ok([&*group(s, m, 1).to_bytes(), &b"."[..], &*sub_sec.to_bytes()].concat())
                },
            )?;
            v = if n > 0 {
                Scalar::Str(out)
            } else {
                Scalar::Undef
            };
        }
    }
    if v2.is_defined() && !matches(env, &v0, "$val[0]", br"[-+]")? {
        let t2 = v2.to_bytes().into_owned();
        if let Some(m) = regex::find_at(br"^([-+])(\d{1,2}):(\d{2})", "", &t2, 0)? {
            let base = if v.is_true() { v } else { v0 };
            if !base.is_defined() {
                return Err(PerlError::Unsupported(
                    "SubSec RawConv concatenating an undef date".into(),
                ));
            }
            let zone = perl::sprintf(
                b"%s%.2d:%.2d",
                &[group(&t2, &m, 1), group(&t2, &m, 2), group(&t2, &m, 3)],
            )?;
            v = base.concat(&Scalar::Str(zone));
        }
    }
    Ok(v)
}

/// Composite DateTimeOriginal ValueConv: DateTimeCreated if it holds a time,
/// or DateCreated and TimeCreated.
fn date_time_original_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    let date_time = elem(&vl, 0);
    if date_time.is_true() && date_time.to_bytes().contains(&b' ') {
        return Ok(date_time);
    }
    // (the RawConv requires both)
    Ok(elem(&vl, 1)
        .concat(&Scalar::from(" "))
        .concat(&elem(&vl, 2)))
}

/// Composite ThumbnailImage RawConv: the thumbnail from ThumbnailOffset and
/// ThumbnailLength.
fn thumbnail_image_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    grps_from_val0(env)?; // set groups from ThumbnailOffsets
    let vl = get_list(env, "val");
    reader_call(
        env,
        "Image::ExifTool::Exif::ExtractImage",
        &[elem(&vl, 0), elem(&vl, 1), Scalar::from("ThumbnailImage")],
    )
}

/// Composite ThumbnailTIFF RawConv: the TIFF thumbnail rebuilt from our EXIF
/// data.
fn thumbnail_tiff_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    let mut rebuilt = env
        .reader
        .call("Image::ExifTool::Exif::RebuildTIFF", &vl, Context::List)?;
    let tiff = rebuilt.remove(0);
    put_list(env, "grps", rebuilt);
    Ok(tiff)
}

/// Composite JpgFromRaw RawConv: the image from JpgFromRawStart and
/// JpgFromRawLength.
fn jpg_from_raw_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    grps_from_val0(env)?;
    let vl = get_list(env, "val");
    reader_call(
        env,
        "Image::ExifTool::Exif::ExtractImage",
        &[elem(&vl, 0), elem(&vl, 1), Scalar::from("JpgFromRaw")],
    )
}

/// Composite PreviewImage RawConv: a second preview as another PreviewImage,
/// then the preview from PreviewImageStart and PreviewImageLength.
fn preview_image_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    if elem(&vl, 3).is_true() && elem(&vl, 4).is_true() {
        let v0 = elem(&vl, 0);
        if !v0.is_defined() {
            warn_uninit(env, "$val[0]", "string ne")?;
        }
        if !v0.str_eq(&elem(&vl, 3)) {
            let mut h = PerlHash::new();
            h.insert(b"0".to_vec(), Scalar::from("PreviewImageStart (1)"));
            h.insert(b"1".to_vec(), Scalar::from("PreviewImageLength (1)"));
            h.insert(b"2".to_vec(), Scalar::from("PreviewImageValid"));
            let tag_info = get(env, "tagInfo");
            reader_call(
                env,
                "Image::ExifTool::FoundTag",
                &[tag_info, Scalar::new_hash(h)],
            )?;
        }
    }
    let v2 = elem(&vl, 2);
    if v2.is_defined() && !v2.is_true() {
        return Ok(Scalar::Undef);
    }
    grps_from_val0(env)?;
    reader_call(
        env,
        "Image::ExifTool::Exif::ExtractImage",
        &[elem(&vl, 0), elem(&vl, 1), Scalar::from("PreviewImage")],
    )
}

/// Composite OtherImage RawConv: every further image as another OtherImage,
/// then the one from OtherImageStart and OtherImageLength.
fn other_image_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    if elem(&vl, 2).is_true() && elem(&vl, 3).is_true() {
        // $val is the hash of the tag keys @val came from
        let (keys, tag_info) = (get(env, "val"), get(env, "tagInfo"));
        let mut i = 1;
        loop {
            let mut h = PerlHash::new();
            h.insert(b"0".to_vec(), hash_elem(&keys, b"2")?);
            h.insert(b"1".to_vec(), hash_elem(&keys, b"3")?);
            reader_call(
                env,
                "Image::ExifTool::FoundTag",
                &[tag_info.clone(), Scalar::new_hash(h)],
            )?;
            i += 1;
            // $$val{$to} = "$$val{$from} ($i)": whether that tag has a value
            let values = env.reader.member(b"VALUE").unwrap_or_default();
            let next = |from: &[u8], to: &[u8]| -> Result<bool, PerlError> {
                let key = hash_elem(&keys, from)?.concat(&Scalar::Str(format!(" ({i})").into()));
                let found = hash_elem(&values, &key.to_bytes())?.is_defined();
                hset(&keys, to, key);
                Ok(found)
            };
            if !next(b"0", b"2")? || !next(b"1", b"3")? {
                break;
            }
        }
    }
    grps_from_val0(env)?;
    reader_call(
        env,
        "Image::ExifTool::Exif::ExtractImage",
        &[elem(&vl, 0), elem(&vl, 1), Scalar::from("OtherImage")],
    )
}

/// Composite CFAPattern ValueConv: the size of the pattern, then its colors.
fn cfa_pattern_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    let (dim, colors) = (elem(&vl, 0), elem(&vl, 1));
    string_use(env, &dim, "$val[0]", "split")?;
    let a = regex::split(b" ", "", &dim, 0)?;
    string_use(env, &colors, "$val[1]", "split")?;
    let b = regex::split(b" ", "", &colors, 0)?;
    if a.len() != 2 {
        return Ok(Scalar::from("?"));
    }
    numeric_use(env, &a[0], "$a[0]", "multiplication (*)")?;
    numeric_use(env, &a[1], "$a[1]", "multiplication (*)")?;
    if !Scalar::Int(b.len() as i64).num_eq(&a[0].mul(&a[1])) {
        return Ok(Scalar::from("?"));
    }
    let b = perl::join(&Scalar::from(" "), &b);
    Ok(perl::join(
        &Scalar::from(" "),
        &[a[0].clone(), a[1].clone(), b],
    ))
}

/// Composite ImageSize ValueConv.
fn image_size_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    let space = |a: &Scalar, b: &Scalar| a.concat(&Scalar::from(" ")).concat(b);
    if elem(&vl, 4).is_true() {
        return Ok(elem(&vl, 4));
    }
    if elem(&vl, 2).is_true()
        && elem(&vl, 3).is_true()
        && member_matches(env, b"TIFF_TYPE", br"^(CR2|Canon 1D RAW|IIQ|EIP)$")?
    {
        return Ok(space(&elem(&vl, 2), &elem(&vl, 3)));
    }
    // IsFloat changes its argument, an element of @val, for a comma decimal
    let is_float_elem =
        |env: &mut EvalEnv, vl: &mut Vec<Scalar>, i: usize| -> Result<bool, PerlError> {
            match vl.get_mut(i) {
                Some(v) => is_float(env, v),
                None => is_float(env, &mut Scalar::Undef),
            }
        };
    let both = is_float_elem(env, &mut vl, 0)? && is_float_elem(env, &mut vl, 1)?;
    put_list(env, "val", vl.clone());
    if both {
        return Ok(space(&vl[0], &vl[1]));
    }
    Ok(Scalar::Undef)
}

/// Composite ImageSize PrintConv: `$val =~ tr/ /x/; $val`.
fn image_size_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = get(env, "val");
    tr_one(env, &mut v, "$val", b' ', b'x')?;
    put(env, "val", v.clone());
    Ok(v)
}

/// Composite Megapixels ValueConv: the product of the first two numbers in
/// ImageSize, in millions.
fn megapixels_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = get(env, "val");
    if !v.is_defined() {
        warn_uninit(env, "$val", "pattern match (m//)")?;
    }
    let text = v.to_bytes().into_owned();
    let d: Vec<Scalar> = regex::find_all(br"\d+", "", &text)?
        .iter()
        .map(|m| Scalar::Str(text[m.start..m.end].to_vec()))
        .collect();
    let (d0, d1) = (elem(&d, 0), elem(&d, 1));
    // every match is defined, so an undefined element is past the end of
    // @d, beside the other element: Perl names neither (Evaluator::uninit_name)
    numeric_use(env, &d0, "", "multiplication (*)")?;
    numeric_use(env, &d1, "", "multiplication (*)")?;
    d0.mul(&d1).div(&Scalar::Int(1000000))
}

/// Composite FocalLength35efl ValueConv.
fn focal_length_35efl_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    to_float(&mut vl)?;
    put_list(env, "val", vl.clone());
    let (a, b) = (elem(&vl, 0), elem(&vl, 1));
    let a = if a.is_true() { a } else { Scalar::Int(0) };
    let b = if b.is_true() { b } else { Scalar::Int(1) };
    Ok(a.mul(&b))
}

/// Composite LightValue ValueConv: CalculateLV, which replaces the
/// arguments it accepts (elements of `@val` and `@prt`) with their numbers.
fn light_value_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    let mut prt = get_list(env, "prt");
    let mut args = [elem(&vl, 0), elem(&vl, 1), elem(&prt, 2)];
    let r = calculate_lv(&mut args);
    // an element past the end is undef, which CalculateLV rejects before
    // assigning to it
    let [a0, a1, a2] = args;
    if !vl.is_empty() {
        vl[0] = a0;
    }
    if vl.len() > 1 {
        vl[1] = a1;
    }
    if prt.len() > 2 {
        prt[2] = a2;
    }
    put_list(env, "val", vl);
    put_list(env, "prt", prt);
    r
}

/// Composite ScaleFactor35efl ValueConv: CalcScaleFactor35efl, whose
/// ToFloat changes `@val`.
fn scale_factor_35efl_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    let r = calc_scale_factor_35efl(env, &mut vl);
    put_list(env, "val", vl);
    r
}

/// Composite HyperfocalDistance ValueConv.
fn hyperfocal_distance_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    to_float(&mut vl)?;
    put_list(env, "val", vl.clone());
    let (v0, v1, v2) = (elem(&vl, 0), elem(&vl, 1), elem(&vl, 2));
    if !(v1.is_true() && v2.is_true()) {
        return Ok(Scalar::from("inf"));
    }
    numeric_use(env, &v0, "$val[0]", "multiplication (*)")?;
    numeric_use(env, &v0, "$val[0]", "multiplication (*)")?;
    v0.mul(&v0).div(&v1.mul(&v2).mul(&Scalar::Int(1000)))
}

/// Composite DOF ValueConv: the near and far limits, space-separated.
fn dof_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    to_float(&mut vl)?;
    put_list(env, "val", vl.clone());
    let (mut d, f) = (elem(&vl, 3), elem(&vl, 0));
    if d.is_defined() {
        if !d.is_true() {
            d = Scalar::Float(1e10); // (use large number for infinity)
        }
    } else {
        d = [elem(&vl, 4), elem(&vl, 5)]
            .into_iter()
            .find(Scalar::is_true)
            .unwrap_or_else(|| elem(&vl, 6));
        if !d.is_defined() {
            let (v7, v8) = (elem(&vl, 7), elem(&vl, 8));
            if !(v7.is_defined() && v8.is_defined()) {
                return Ok(Scalar::Undef);
            }
            d = v7.add(&v8).div(&Scalar::Int(2))?;
        }
    }
    let v2 = elem(&vl, 2);
    if !(f.is_true() && v2.is_true()) {
        return Ok(Scalar::Int(0));
    }
    let v1 = elem(&vl, 1);
    numeric_use(env, &v1, "$val[1]", "multiplication (*)")?;
    let t = v1
        .mul(&v2)
        .mul(&d.mul(&Scalar::Int(1000)).sub(&f))
        .div(&f.mul(&f))?;
    let near = d.div(&Scalar::Int(1).add(&t))?;
    let mut far = d.div(&Scalar::Int(1).sub(&t))?;
    if far.num_lt(&Scalar::Int(0)) {
        far = Scalar::Int(0); // 0 means 'inf'
    }
    Ok(perl::join(&Scalar::from(" "), &[near, far]))
}

/// `sprintf` with one numeric argument from a split field (`$v[i]`).
fn sprintf_field(
    env: &mut EvalEnv,
    format: &[u8],
    v: &Scalar,
    name: &str,
) -> Result<Scalar, PerlError> {
    numeric_use(env, v, name, "sprintf")?;
    Ok(Scalar::Str(perl::sprintf(format, std::slice::from_ref(v))?))
}

/// Composite DOF PrintConv.
fn dof_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b',', b'.')?; // in case locale is whacky
    put(env, "val", val.clone());
    let v = perl::split_awk(&val, 0);
    let (v0, v1) = (elem(&v, 0), elem(&v, 1));
    if !v1.is_true() {
        return sprintf_field(env, b"inf (%.2f m - inf)", &v0, "$v[0]");
    }
    numeric_use(env, &v1, "$v[1]", "subtraction (-)")?;
    numeric_use(env, &v0, "$v[0]", "subtraction (-)")?;
    let dof = v1.sub(&v0);
    let fmt: &[u8] = if dof.num_gt(&Scalar::Int(0)) && dof.num_lt(&Scalar::Float(0.02)) {
        b"%.3f"
    } else {
        b"%.2f"
    };
    let format = [fmt, &b" m ("[..], fmt, &b" - "[..], fmt, &b" m)"[..]].concat();
    Ok(Scalar::Str(perl::sprintf(&format, &[dof, v0, v1])?))
}

/// Composite FOV ValueConv: the field of view in degrees, and its width at
/// the focus distance.
fn fov_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    to_float(&mut vl)?;
    put_list(env, "val", vl.clone());
    let (v0, v1, v2) = (elem(&vl, 0), elem(&vl, 1), elem(&vl, 2));
    if !(v0.is_true() && v1.is_true()) {
        return Ok(Scalar::Undef);
    }
    let mut corr = Scalar::Int(1);
    if v2.is_true() {
        let d = Scalar::Int(1000).mul(&v2).sub(&v0);
        if d.num_gt(&Scalar::Int(0)) {
            corr = corr.add(&v0.div(&d)?);
        }
    }
    // Perl writes 3.14159, not pi
    #[allow(clippy::approx_constant)]
    let pi = Scalar::Float(3.14159);
    let fd2 = perl::atan2(
        &Scalar::Int(36),
        &Scalar::Int(2).mul(&v0).mul(&v1).mul(&corr),
    );
    let mut fov = vec![fd2.mul(&Scalar::Int(360)).div(&pi)?];
    if v2.is_true() && v2.num_gt(&Scalar::Int(0)) && v2.num_lt(&Scalar::Int(10000)) {
        fov.push(
            Scalar::Int(2)
                .mul(&v2)
                .mul(&perl::sin(&fd2))
                .div(&perl::cos(&fd2))?,
        );
    }
    Ok(perl::join(&Scalar::from(" "), &fov))
}

/// Composite FOV PrintConv.
fn fov_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if !val.is_defined() {
        warn_uninit(env, "$val", "split")?;
    }
    let v = perl::split_awk(&val, 0);
    let mut s = sprintf_field(env, b"%.1f deg", &elem(&v, 0), "$v[0]")?;
    let v1 = elem(&v, 1);
    if v1.is_true() {
        s = s.concat(&sprintf_field(env, b" (%.2f m)", &v1, "$v[1]")?);
    }
    Ok(s)
}

/// The LensID tests for a lens model string: `/(mm|\d\/F)/`.
const LENS_MODEL: &[u8] = br"(mm|\d\/F)";

/// Composite LensID RawConv: valid only when LensType has a lookup or is a
/// model name.
fn lens_id_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let print_conv = member_deep(env, b"TAG_INFO", b"LensType", b"PrintConv")?;
    let first_is_hash = || match &print_conv {
        Scalar::ArrayRef(a) => a.borrow().first().and_then(Scalar::ref_type) == Some("HASH"),
        _ => false,
    };
    let v0 = elem(&get_list(env, "val"), 0);
    if print_conv.ref_type() == Some("HASH")
        || first_is_hash()
        || matches(env, &v0, "$val[0]", LENS_MODEL)?
    {
        return Ok(get(env, "val"));
    }
    Ok(Scalar::Undef)
}

/// `$v & 0x8000` on an element of `@val`.
fn bit_8000(env: &mut EvalEnv, v: &Scalar, name: &str) -> Result<bool, PerlError> {
    numeric_use(env, v, name, "bitwise and (&)")?;
    Ok(v.bit_and(&Scalar::Int(0x8000)).is_true())
}

/// Composite LensID PrintConv: PrintLensID on LensType (or LensType2,
/// LensType3, RFLensType), plus a lens converter.
fn lens_id_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vl = get_list(env, "val");
    let mut prt = get_list(env, "prt");
    let mut pcv = Scalar::Undef;
    // use LensType2 instead of LensType if available and valid (Sony E-mount lenses)
    // (0x8000 or greater; 0 for several older/3rd-party E-mount lenses)
    let v9 = elem(&vl, 9);
    if v9.is_defined() && (bit_8000(env, &v9, "$val[9]")? || v9.num_eq(&Scalar::Int(0))) {
        set_elem(&mut vl, 0, v9.clone());
        let p9 = elem(&prt, 9);
        set_elem(&mut prt, 0, p9);
        // Particularly GM lenses: often LensType2=0 but LensType3 is available and valid: use LensType3.
        if v9.num_eq(&Scalar::Int(0)) && bit_8000(env, &elem(&vl, 10), "$val[10]")? {
            let (v10, p10) = (elem(&vl, 10), elem(&prt, 10));
            set_elem(&mut vl, 0, v10);
            set_elem(&mut prt, 0, p10);
        }
        pcv = member_deep(env, b"TAG_INFO", b"LensType2", b"PrintConv")?;
    }
    // use Canon RFLensType if available
    if elem(&vl, 12).is_true() {
        let (v12, p12) = (elem(&vl, 12), elem(&prt, 12));
        set_elem(&mut vl, 0, v12);
        set_elem(&mut prt, 0, p12);
        pcv = member_deep(env, b"TAG_INFO", b"RFLensType", b"PrintConv")?;
    }
    put_list(env, "val", vl.clone());
    put_list(env, "prt", prt.clone());
    let mut args = vec![elem(&prt, 0), pcv, elem(&prt, 8)];
    args.extend(vl.iter().cloned());
    let mut lens = crate::exif::print_lens_id(env, &args)?;
    // check for use of lens converter (Pentax K-3)
    let (v1, v11) = (elem(&vl, 1), elem(&vl, 11));
    if v11.is_true() && v1.is_true() && lens.is_true() {
        numeric_use(env, &v1, "$val[1]", "division (/)")?;
        numeric_use(env, &v11, "$val[11]", "division (/)")?;
        let conv = v1.div(&v11)?;
        if conv.num_gt(&Scalar::Float(1.1)) {
            lens = lens.concat(&Scalar::Str(perl::sprintf(b" + %.1fx converter", &[conv])?));
        }
    }
    Ok(lens)
}

/// Composite LensID-2 RawConv: a LensModel or Lens that names a lens, when
/// XMP-aux:LensID and Make aren't both present.
fn lens_id2_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    if elem(&vl, 2).is_defined() && elem(&vl, 3).is_defined() {
        return Ok(Scalar::Undef);
    }
    for i in [0, 1] {
        let v = elem(&vl, i);
        if v.is_defined() && regex::find_at(LENS_MODEL, "", &v.to_bytes(), 0)?.is_some() {
            return Ok(get(env, "val"));
        }
    }
    Ok(Scalar::Undef)
}

/// Composite LensID-2 ValueConv.
fn lens_id2_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vl = get_list(env, "val");
    let v0 = elem(&vl, 0);
    if v0.is_defined() && regex::find_at(LENS_MODEL, "", &v0.to_bytes(), 0)?.is_some() {
        return Ok(v0);
    }
    Ok(elem(&vl, 1))
}

/// Composite LensID-2 PrintConv: tidy the lens name's spacing. (Perl works
/// on the global `$_` and leaves the result there, which no table code
/// reads.)
fn lens_id2_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut s = get(env, "val");
    // s/(\d)\/F/$1mm F/; s/(\d) mm/${1}mm/
    let subst_group = |env: &mut EvalEnv,
                       s: &mut Scalar,
                       pattern: &[u8],
                       extra: &[u8]|
     -> Result<(), PerlError> {
        if !s.is_defined() {
            warn_uninit(env, "$_", "substitution (s///)")?;
        }
        let (out, n) =
            crate::expr::port::substitute(pattern, "", false, &s.to_bytes(), &mut |subject, m| {
                Ok([&*group(subject, m, 1).to_bytes(), extra].concat())
            })?;
        if n > 0 {
            *s = Scalar::Str(out);
        }
        Ok(())
    };
    subst_group(env, &mut s, br"(\d)\/F", b"mm F")?;
    subst_literal(env, &mut s, "$_", br"mmF", "", false, b"mm F")?;
    subst_group(env, &mut s, br"(\d) mm", b"mm")?;
    subst_literal(env, &mut s, "$_", br" - ", "", false, b"-")?;
    Ok(s)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$val =~ s/\s+$//; $$self{Make} = $val"#,
        port: make_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$val =~ s/\s+$//; $$self{Model} = $val"#,
        port: model_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$val =~ s/\s+$//; $$self{Software} = $val"#,
        port: software_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$val =~ s/\s+$//; $val"#,
        port: trim_space_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$val=~s/\0+$//; $val"#,
        port: trim_nul_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=~s/ +$//; $val"#,
        port: trim_blank_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=~s/^.*: //;$val"#,
        port: photoshop_raw_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=join(" ",unpack("N*",pack("V*",split(" ",$val))));\$val"#,
        port: a200_strips_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$_=$val;s/^.*: //;$_",
        port: new_photoshop_raw_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @cols = qw(Red Green Blue Cyan Magenta Yellow White);
            my @vals = map { $cols[$_] || "Unknown($_)" } split(' ', $val);
            return join(',', @vals);
        "#,
        port: cfa_plane_color_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @a = split ' ', $val;
            my @v;
            push @v, join('.', map { sprintf('%.2x',$_) } splice(@a,0,8)) while @a >= 8;
            join ' ', @v;
        "#,
        port: time_codes_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @a = map hex, split /[. ]+/, $val;
            my @v;
            while (@a >= 8) {
                my $str = sprintf("%.2x:%.2x:%.2x.%.2x", $a[3]&0x3f,
                                 $a[2]&0x7f, $a[1]&0x7f, $a[0]&0x3f);
                if ($a[3] & 0x80) { # date+timezone exist if BGF2 is set
                    my $tz = $a[7] & 0x3f;
                    my $bz = sprintf('%.2x', $tz);
                    $bz = 100 if $bz =~ /[a-f]/i; # not BCD
                    if ($bz < 26) {
                        $tz = ($bz < 13 ? 0 : 26) - $bz;
                    } elsif ($bz == 32) {
                        $tz = 12.75;
                    } elsif ($bz >= 28 and $bz <= 31) {
                        $tz = 0;    # UTC
                    } elsif ($bz < 100) {
                        undef $tz;  # undefined or user-defined
                    } elsif ($tz < 0x20) {
                        $tz = (($tz < 0x10 ? 10 : 20) - $tz) - 0.5;
                    } else {
                        $tz = (($tz < 0x30 ? 53 : 63) - $tz) + 0.5;
                    }
                    if ($a[7] & 0x80) { # MJD format (/w UTC time)
                        my ($h,$m,$s,$f) = split /[:.]/, $str;
                        my $jday = sprintf('%x%.2x%.2x', reverse @a[4..6]);
                        $str = ConvertUnixTime(($jday - 40587) * 24 * 3600
                                 + ((($h+$tz) * 60) + $m) * 60 + $s) . ".$f";
                        $str =~ s/^(\d+):(\d+):(\d+) /$1-$2-${3}T/;
                    } else { # YYMMDD (Note: CinemaDNG 1.1 example seems wrong)
                        my $yr = sprintf('%.2x',$a[6]) + 1900;
                        $yr += 100 if $yr < 1970;
                        $str = sprintf('%d-%.2x-%.2xT%s',$yr,$a[5],$a[4],$str);
                    }
                    $str .= TimeZoneString($tz*60) if defined $tz;
                }
                push @v, $str;
                splice @a, 0, 8;
            }
            join ' ', @v;
        "#,
        port: time_codes_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            require Image::ExifTool::XMP;
            return Image::ExifTool::XMP::ConvertXMPDate($val);
        "#,
        port: preview_date_time,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val=~s/\s+/, /g; $val"#,
        port: iso_print_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            if ($val == ($val & 0x02)) {
                $self->SetPriorityDir() if $val == 0;
                $$self{PageCount} = ($$self{PageCount} || 0) + 1;
                $$self{MultiPage} = 1 if $val == 2 or $$self{PageCount} > 1;
            }
            $$self{SubfileType} = $val;
        "#,
        port: subfile_type_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            if ($val == 1 or $val == 3) {
                $self->SetPriorityDir() if $val == 1;
                $$self{PageCount} = ($$self{PageCount} || 0) + 1;
                $$self{MultiPage} = 1 if $val == 3 or $$self{PageCount} > 1;
            }
            $val;
        "#,
        port: old_subfile_type_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            Image::ExifTool::Exif::IdentifyRawFile($self, $val);
            return $$self{Compression} = $val;
        "#,
        port: compression_raw_conv,
    },
    HandPort {
        site: EvalSite::Condition,
        text: r#"
                $$self{DIR_NAME} ne 'IFD0' or $$self{FILE_TYPE} ne 'TIFF' or
                $$self{Make} !~ /^SONY/ or
                not $$self{SubfileType} or $$self{SubfileType} != 1 or
                not $$self{Compression} or $$self{Compression} != 6 or
                not require Image::ExifTool::Sony or
                Image::ExifTool::Sony::SetARW($self, $valPt)
            "#,
        port: sub_ifd_condition,
    },
    HandPort {
        site: EvalSite::Condition,
        text: r#"
                # recognize NRW file from a JPEG-compressed thumbnail in IFD0
                if ($$self{TIFF_TYPE} eq 'NEF' and $$self{DIR_NAME} eq 'IFD0' and $$self{Compression} == 6) {
                    $self->OverrideFileType($$self{TIFF_TYPE} = 'NRW');
                }
                $$self{DIR_NAME} eq 'IFD1' or
                ($$self{DIR_NAME} eq 'IFD0' and $$self{FILE_TYPE} =~ /^(RIFF|MOV)$/)
            "#,
        port: thumbnail_offset_condition,
    },
    HandPort {
        site: EvalSite::Condition,
        text: r#"
                $$self{TIFF_TYPE} eq 'SRW' and $$self{DIR_NAME} eq 'SubIFD' and
                $$self{PATH}[-2] eq 'IFD1'
            "#,
        port: srw_thumbnail_condition,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
        my $v;
        if (defined $val[1] and $val[1]=~/^(\d+)/) {
            my $subSec = $1;
            # be careful here just in case the time already contains sub-seconds or a timezone (contrary to spec)
            undef $v unless ($v = $val[0]) =~ s/( \d{2}:\d{2}:\d{2})(?!\.\d+)/$1\.$subSec/;
        }
        if (defined $val[2] and $val[0]!~/[-+]/ and $val[2]=~/^([-+])(\d{1,2}):(\d{2})/) {
            $v = ($v || $val[0]) . sprintf('%s%.2d:%.2d', $1, $2, $3);
        }
        return $v;
    "#,
        port: sub_sec_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return $val[0] if $val[0] and $val[0]=~/ /;
            return "$val[1] $val[2]";
        "#,
        port: date_time_original_value_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            @grps = $self->GetGroup($$val{0});  # set groups from ThumbnailOffsets
            Image::ExifTool::Exif::ExtractImage($self,$val[0],$val[1],"ThumbnailImage");
        "#,
        port: thumbnail_image_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $tiff;
            ($tiff, @grps) = Image::ExifTool::Exif::RebuildTIFF($self, @val);
            return $tiff;
        "#,
        port: thumbnail_tiff_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            @grps = $self->GetGroup($$val{0});
            return Image::ExifTool::Exif::ExtractImage($self,$val[0],$val[1],"JpgFromRaw");
        "#,
        port: jpg_from_raw_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @a = split / /, $val[0];
            my @b = split / /, $val[1];
            return '?' unless @a==2 and @b==$a[0]*$a[1];
            return "$a[0] $a[1] @b";
        "#,
        port: cfa_pattern_value_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            if ($val[3] and $val[4] and $val[0] ne $val[3]) {
                my %val = (
                    0 => 'PreviewImageStart (1)',
                    1 => 'PreviewImageLength (1)',
                    2 => 'PreviewImageValid',
                );
                $self->FoundTag($tagInfo, \%val);
            }
            return undef if defined $val[2] and not $val[2];
            @grps = $self->GetGroup($$val{0});
            return Image::ExifTool::Exif::ExtractImage($self,$val[0],$val[1],'PreviewImage');
        "#,
        port: preview_image_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            if ($val[2] and $val[3]) {
                my $i = 1;
                for (;;) {
                    my %val = ( 0 => $$val{2}, 1 => $$val{3} );
                    $self->FoundTag($tagInfo, \%val);
                    ++$i;
                    $$val{2} = "$$val{0} ($i)";
                    last unless defined $$self{VALUE}{$$val{2}};
                    $$val{3} = "$$val{1} ($i)";
                    last unless defined $$self{VALUE}{$$val{3}};
                }
            }
            @grps = $self->GetGroup($$val{0});
            Image::ExifTool::Exif::ExtractImage($self,$val[0],$val[1],"OtherImage");
        "#,
        port: other_image_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return $val[4] if $val[4];
            return "$val[2] $val[3]" if $val[2] and $val[3] and
                    $$self{TIFF_TYPE} =~ /^(CR2|Canon 1D RAW|IIQ|EIP)$/;
            return "$val[0] $val[1]" if IsFloat($val[0]) and IsFloat($val[1]);
            return undef;
        "#,
        port: image_size_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val =~ tr/ /x/; $val"#,
        port: image_size_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @d = ($val =~ /\d+/g); $d[0] * $d[1] / 1000000"#,
        port: megapixels_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"Image::ExifTool::Exif::CalculateLV($val[0],$val[1],$prt[2])"#,
        port: light_value_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"ToFloat(@val); ($val[0] || 0) * ($val[1] || 1)"#,
        port: focal_length_35efl_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"Image::ExifTool::Exif::CalcScaleFactor35efl($self, @val)"#,
        port: scale_factor_35efl_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            ToFloat(@val);
            return 'inf' unless $val[1] and $val[2];
            return $val[0] * $val[0] / ($val[1] * $val[2] * 1000);
        "#,
        port: hyperfocal_distance_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            ToFloat(@val);
            my ($d, $f) = ($val[3], $val[0]);
            if (defined $d) {
                $d or $d = 1e10;    # (use large number for infinity)
            } else {
                $d = $val[4] || $val[5] || $val[6];
                unless (defined $d) {
                    return undef unless defined $val[7] and defined $val[8];
                    $d = ($val[7] + $val[8]) / 2;
                }
            }
            return 0 unless $f and $val[2];
            my $t = $val[1] * $val[2] * ($d * 1000 - $f) / ($f * $f);
            my @v = ($d / (1 + $t), $d / (1 - $t));
            $v[1] < 0 and $v[1] = 0; # 0 means 'inf'
            return join(' ',@v);
        "#,
        port: dof_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            $val =~ tr/,/./;    # in case locale is whacky
            my @v = split ' ', $val;
            $v[1] or return sprintf("inf (%.2f m - inf)", $v[0]);
            my $dof = $v[1] - $v[0];
            my $fmt = ($dof>0 and $dof<0.02) ? "%.3f" : "%.2f";
            return sprintf("$fmt m ($fmt - $fmt m)",$dof,$v[0],$v[1]);
        "#,
        port: dof_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            ToFloat(@val);
            return undef unless $val[0] and $val[1];
            my $corr = 1;
            if ($val[2]) {
                my $d = 1000 * $val[2] - $val[0];
                $corr += $val[0]/$d if $d > 0;
            }
            my $fd2 = atan2(36, 2*$val[0]*$val[1]*$corr);
            my @fov = ( $fd2 * 360 / 3.14159 );
            if ($val[2] and $val[2] > 0 and $val[2] < 10000) {
                push @fov, 2 * $val[2] * sin($fd2) / cos($fd2);
            }
            return join(' ', @fov);
        "#,
        port: fov_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @v = split(' ',$val);
            my $str = sprintf("%.1f deg", $v[0]);
            $str .= sprintf(" (%.2f m)", $v[1]) if $v[1];
            return $str;
        "#,
        port: fov_print_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $printConv = $$self{TAG_INFO}{LensType}{PrintConv};
            return $val if ref $printConv eq 'HASH' or (ref $printConv eq 'ARRAY' and
                ref $$printConv[0] eq 'HASH') or $val[0] =~ /(mm|\d\/F)/;
            return undef;
        "#,
        port: lens_id_raw_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my $pcv;
            # use LensType2 instead of LensType if available and valid (Sony E-mount lenses)
            # (0x8000 or greater; 0 for several older/3rd-party E-mount lenses)
            if (defined $val[9] and ($val[9] & 0x8000 or $val[9] == 0)) {
                $val[0] = $val[9];
                $prt[0] = $prt[9];
                # Particularly GM lenses: often LensType2=0 but LensType3 is available and valid: use LensType3.
                if ($val[9] == 0 and $val[10] & 0x8000) {
                   $val[0] = $val[10];
                   $prt[0] = $prt[10];
                }
                $pcv = $$self{TAG_INFO}{LensType2}{PrintConv};
            }
            # use Canon RFLensType if available
            if ($val[12]) {
                $val[0] = $val[12];
                $prt[0] = $prt[12];
                $pcv = $$self{TAG_INFO}{RFLensType}{PrintConv};
            }
            my $lens = Image::ExifTool::Exif::PrintLensID($self, $prt[0], $pcv, $prt[8], @val);
            # check for use of lens converter (Pentax K-3)
            if ($val[11] and $val[1] and $lens) {
                my $conv = $val[1] / $val[11];
                $lens .= sprintf(' + %.1fx converter', $conv) if $conv > 1.1;
            }
            return $lens;
        "#,
        port: lens_id_print_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            return undef if defined $val[2] and defined $val[3];
            return $val if defined $val[0] and $val[0] =~ /(mm|\d\/F)/;
            return $val if defined $val[1] and $val[1] =~ /(mm|\d\/F)/;
            return undef;
        "#,
        port: lens_id2_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return $val[0] if defined $val[0] and $val[0] =~ /(mm|\d\/F)/;
            return $val[1];
        "#,
        port: lens_id2_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$_=$val; s/(\d)\/F/$1mm F/; s/mmF/mm F/; s/(\d) mm/${1}mm/; s/ - /-/; $_"#,
        port: lens_id2_print_conv,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Exif.pm", 178),
        port: other_for_writing,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Exif.pm", 1824),
        port: copyright_raw_conv,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Exif.pm", 2314),
        port: components_configuration_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Exif.pm", 2516),
        port: learning_opt_out_in,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Exif.pm", 3080),
        port: exposure_times_raw_conv,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Exif.pm", 3107),
        port: exposure_times_print_conv,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Exif::PrintOpcode"),
        port: print_opcode,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Exif::PrintLensInfo"),
        port: print_lens_info,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Exif::PrintParameter"),
        port: print_parameter,
    },
];
