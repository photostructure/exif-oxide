//! Hand-ported table code from Minolta.pm's, MinoltaRaw.pm's and Sony.pm's
//! tables and Sony.pm's Composite tags, in source order.

use crate::exiftool::{do_unpack_std, require_module};
use crate::expr::binding::{array_var, scalar_var};
use crate::expr::port::{
    arg, group, numeric_use, reader_call, string_use, subst_literal, substitute, tr_one,
};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{hget, package_var};
use crate::regex;
use crate::writer::make_tiff_header;

/// The site's `$val`.
fn val<'a>(env: &'a mut EvalEnv<'_>) -> &'a mut Scalar {
    scalar_var(&mut env.vars, "val").expect("the site declares $val")
}

/// The code refs' `$inv`, which GetValue never passes.
pub(super) fn reading(args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 1).is_true() {
        return Err(PerlError::Unsupported("inverse conversion".into()));
    }
    Ok(arg(args, 0))
}

/// `%minoltaLensTypes` OTHER sub (`%sonyLensTypes` has it too): a Canon
/// lens on a Metabones adapter, or a Sigma SA lens on an MC-11.
fn minolta_lens_types_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 1).is_true() {
        return Ok(Scalar::Undef);
    }
    let val = arg(args, 0);
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let metabones_id = package_var("%Image::ExifTool::Minolta::metabonesID")?;
    let mut id = val.bit_and(&Scalar::Int(0xff00));
    // Note: Metabones Smart Adapter firmware versions before 31 kill
    // the high byte for 2-byte Canon LensType values, so the reported lens
    // will be incorrect for these
    let mut mb = hget(&metabones_id, &id.to_bytes());
    let (types, adapter) = if mb.is_true() {
        if mb.ref_type().is_none() {
            id = mb;
            mb = hget(&metabones_id, &id.to_bytes());
        }
        let Scalar::ScalarRef(name) = mb else {
            unreachable!("%metabonesID gives a name or the ID of one")
        };
        require_module("Image::ExifTool::Canon")?;
        let types = package_var("%Image::ExifTool::Canon::canonLensTypes")?;
        let adapter = name.borrow().clone();
        (types, adapter)
    } else if val.num_cmp(&Scalar::Int(0x4900)).is_some_and(|o| o.is_ge()) {
        // test for Sigma MC-11 SA-E adapter with Sigma SA-mount lens
        require_module("Image::ExifTool::Sigma")?;
        id = Scalar::Int(0x4900);
        let types = package_var("%Image::ExifTool::Sigma::sigmaLensTypes")?;
        (types, Scalar::from("MC-11 SA-E"))
    } else {
        return Ok(Scalar::Undef);
    };
    let lens = hget(&types, &val.sub(&id).to_bytes());
    if !lens.is_true() {
        return Ok(Scalar::Undef);
    }
    Ok(lens.concat(&Scalar::from(" + ")).concat(&adapter))
}

/// `%afStatusInfo` OTHER sub.
fn af_status_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    numeric_use(env, &val, "$val", "numeric lt (<)")?;
    let text = val.to_bytes();
    Ok(Scalar::Str(if val.num_lt(&Scalar::Int(0)) {
        [b"Front Focus (", &text[..], b")"].concat()
    } else {
        [b"Back Focus (+", &text[..], b")"].concat()
    }))
}

/// Minolta::WBInfoA100 AEMeteringSegments ValueConv sub.
fn ae_metering_segments(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$_[0]", "split")?;
    let mut segments = Vec::new();
    for v in perl::split_awk(&val, 0) {
        numeric_use(env, &v, "$_", "subtraction (-)")?;
        segments.push(v.sub(&Scalar::Int(106)).div(&Scalar::Int(8))?);
    }
    Ok(perl::join(&Scalar::from(" "), &segments))
}

/// MinoltaRaw::PRD FirmwareID RawConv.
fn mrw_firmware_id_raw(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let file_type = env.reader.member(b"FILE_TYPE").unwrap_or_default();
    string_use(env, &file_type, "", "string eq")?;
    if file_type.to_bytes().as_ref() == b"MRW" {
        env.reader.set_member(b"MinoltaPRD", Scalar::Int(1));
    }
    Ok(val(env).clone())
}

/// MinoltaRaw::RIF ISOSetting PrintConv OTHER sub.
fn mrw_iso_setting_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    numeric_use(env, &val, "$val", "subtraction (-)")?;
    let power = val.sub(&Scalar::Int(48)).div(&Scalar::Int(8))?;
    Ok(Scalar::Int(2)
        .pow(&power)
        .mul(&Scalar::Int(100))
        .add(&Scalar::Float(0.5))
        .int())
}

/// The TiffMeteringImage ValueConv subs, which build a TIFF image only for
/// the Binary option: 16-bit RGB at 10 dpi, `width` by 30 pixels, from the
/// 16-bit integers that `int16u` reads. `pixel` gives the red, green and blue
/// of the pixel at an index (pack 'v' keeps the low 16 bits).
fn tiff_metering_image(
    env: &mut EvalEnv,
    args: &[Scalar],
    min_len: usize,
    text: &str,
    int16u: fn([u8; 2]) -> u16,
    width: usize,
    pixel: fn(&[u16], usize) -> [i64; 3],
) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &perl::length(&val), "length($val)", "numeric ge (>=)")?;
    let val = val.to_bytes();
    if val.len() < min_len {
        return Ok(Scalar::Undef);
    }
    if !env.reader.option("Binary").is_true() {
        return Ok(Scalar::new_scalar_ref(Scalar::from(text)));
    }
    let dat: Vec<u16> = val.chunks_exact(2).map(|b| int16u([b[0], b[1]])).collect();
    // TIFF header for a 16-bit RGB 10dpi image
    let mut tiff = make_tiff_header(width as i64, 30, 3, 16, Some(10), b"");
    for i in 0..width * 30 {
        for v in pixel(&dat, i) {
            tiff.extend((v as u16).to_le_bytes()); // add TIFF strip data
        }
    }
    Ok(Scalar::new_scalar_ref(Scalar::Str(tiff)))
}

/// `int(5041.1*log($dat+1)/log(2))`: 13-bit data (max 8191) in 16 bits.
fn metering_level(dat: u16) -> i64 {
    (5041.1 * (f64::from(dat) + 1.0).ln() / 2_f64.ln()) as i64
}

/// Minolta::WBInfoA100 and Sony::FocusInfo TiffMeteringImage.
fn tiff_metering_image_9600(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let text = "Binary data 7404 bytes";
    tiff_metering_image(env, args, 9600, text, u16::from_be_bytes, 40, |dat, i| {
        [i, i + 2400, i + 1200].map(|i| metering_level(dat[i]))
    })
}

/// Sony::MoreInfo TiffMeteringImage.
fn tiff_metering_image_7200(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let text = "Binary data 7404 bytes";
    tiff_metering_image(env, args, 7200, text, u16::from_le_bytes, 40, |dat, i| {
        // data is 10-bit (max 1023), shift left to fill 16 bits
        [i, i + 1200, i + 2400].map(|i| i64::from(dat[i]) << 6)
    })
}

/// Sony::Tag940e TiffMeteringImage.
fn tiff_metering_image_2640(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let text = "Binary data 2640 bytes";
    tiff_metering_image(env, args, 2640, text, u16::from_le_bytes, 44, |dat, i| {
        // use same value for R, G and B
        [metering_level(dat[i]); 3]
    })
}

/// Sony::Tag9050a, Tag9050b and Tag9050c Shutter PrintConv OTHER sub.
fn shutter_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    string_use(env, &val, "$val", "concatenation (.) or string")?;
    Ok(Scalar::Str(
        [b"Mechanical (", &val.to_bytes()[..], b")"].concat(),
    ))
}

/// `sub { shift }`: pass other values straight through.
pub(super) fn pass_through(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    Ok(arg(args, 0))
}

/// `%faceInfo` ValueConv: a face position reordered and scaled.
fn face_position(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = split_val(env)?;
    for x in &mut v {
        numeric_use(env, x, "$_", "multiplication (*)")?;
        *x = x.mul(&Scalar::Int(15));
    }
    let v = [1, 0, 3, 2].map(|i| arg(&v, i));
    for x in &v {
        string_use(env, x, "", "concatenation (.) or string")?;
    }
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// `split ' ', $val`
fn split_val(env: &mut EvalEnv) -> Result<Vec<Scalar>, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$val", "split")?;
    Ok(perl::split_awk(&v, 0))
}

/// Sony::Main PreviewImage RawConv: the JPEG after a 32-byte header, whose
/// first byte is restored.
fn preview_image_raw(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = val(env).clone();
    string_use(env, &v, "$val", "pattern match (m//)")?;
    if regex::is_match_at(b"^Binary", "", &v.to_bytes())? {
        return Ok(Scalar::new_scalar_ref(v));
    }
    if v.to_bytes().len() > 0x20 {
        v = Scalar::Str(v.to_bytes()[0x20..].to_vec());
    }
    let (out, n) = substitute(
        br"^.(\xd8\xff[\xdb\xe1])",
        "s",
        false,
        &v.to_bytes(),
        &mut |s, m| Ok([b"\xff", &group(s, m, 1).to_bytes()[..]].concat()),
    )?;
    if n > 0 {
        v = Scalar::Str(out);
    }
    *val(env) = v.clone();
    if n > 0 {
        return Ok(Scalar::new_scalar_ref(v));
    }
    if !matches!(&v.to_bytes()[..], b"none" | b"") {
        env.reader.set_member(b"PreviewError", Scalar::Int(1));
    }
    Ok(Scalar::Undef)
}

/// Sony::Main 0x2026 (WBShiftAB_GM_Precise) PrintConv.
fn wb_shift_precise(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = split_val(env)?;
    for x in &mut v {
        numeric_use(env, x, "$_", "division (/)")?;
        *x = x.div(&Scalar::Int(1000))?;
    }
    let (a, b) = (arg(&v, 0), arg(&v, 1));
    numeric_use(env, &a, "", "sprintf")?;
    numeric_use(env, &b, "", "sprintf")?;
    Ok(Scalar::Str(perl::sprintf(b"%.2f %.2f", &[a, b])?))
}

/// Sony::Main 0x202f (PixelShiftInfo) RawConv.
fn pixel_shift_info_raw(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let data = Scalar::new_scalar_ref(val(env).clone());
    let a = do_unpack_std(env, b'L', &data, &Scalar::Int(0))?;
    let b = do_unpack_std(env, b'C', &data, &Scalar::Int(4))?;
    let c = do_unpack_std(env, b'C', &data, &Scalar::Int(5))?;
    if ![&a, &b, &c].iter().all(|v| v.is_defined()) {
        return Err(PerlError::Unsupported(
            "PixelShiftInfo shorter than 6 bytes".into(),
        ));
    }
    let bits = |shift: i64, mask: i64| {
        a.shift_right(&Scalar::Int(shift))
            .bit_and(&Scalar::Int(mask))
    };
    Ok(Scalar::Str(perl::sprintf(
        b"%.2d%.2d%.2d%.2d %d %d 0x%x",
        &[
            bits(17, 0x1f),
            bits(12, 0x1f),
            bits(6, 0x3f),
            a.bit_and(&Scalar::Int(0x3f)),
            b,
            c,
            a.shift_right(&Scalar::Int(22)),
        ],
    )?))
}

/// Sony::Main 0x202f (PixelShiftInfo) PrintConv OTHER sub.
fn pixel_shift_info_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    string_use(env, &val, "$val", "substitution (s///)")?;
    let (text, n) = substitute(
        br"(\d+) (\d+) (\d+) (\w+)",
        "",
        false,
        &val.to_bytes(),
        &mut |s, m| {
            let g = |n| group(s, m, n).to_bytes().into_owned();
            Ok([
                b"Group ",
                &g(1)[..],
                b", Shot ",
                &g(2),
                b"/",
                &g(3),
                b" (",
                &g(4),
                b")",
            ]
            .concat())
        },
    )?;
    if n == 0 {
        return Ok(Scalar::Undef);
    }
    let (text, _) = substitute(br"Shot 0+/0*(\d+)\b", "i", false, &text, &mut |s, m| {
        Ok([b"Composed ", &group(s, m, 1).to_bytes()[..], b"-shot"].concat())
    })?;
    Ok(Scalar::Str(text))
}

/// Sony::Main 0x2031 (SerialNumber) ValueConv.
fn serial_number(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = val(env).clone();
    string_use(env, &v, "$val", "substitution (s///)")?;
    let (out, n) = substitute(
        br"(\d{2})(\d{2})(\d{2})(\d{2})",
        "",
        false,
        &v.to_bytes(),
        &mut |s, m| {
            Ok([4, 3, 2, 1]
                .map(|n| group(s, m, n).to_bytes().into_owned())
                .concat())
        },
    )?;
    if n > 0 {
        v = Scalar::Str(out);
    }
    subst_literal(env, &mut v, "$val", b"^0", "", false, b"")?;
    *val(env) = v.clone();
    Ok(v)
}

/// Sony::Main FocusFrameSize PrintConv.
fn focus_frame_size(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let a = split_val(env)?;
    if !arg(&a, 2).is_true() {
        return Ok(Scalar::from("n/a"));
    }
    for x in &a[..2] {
        numeric_use(env, x, "", "sprintf")?;
    }
    Ok(Scalar::Str(perl::sprintf(b"%3dx%3d", &a[..2])?))
}

/// Sony::Main FileFormat RawConv: dynamically set the file type to SR2
/// because we could have assumed ARW up till now.
fn file_format_raw(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$val", "string eq")?;
    if v.to_bytes().as_ref() == b"1 0 0 0" {
        env.reader.set_member(b"TIFF_TYPE", Scalar::from("SR2"));
        reader_call(
            env,
            "Image::ExifTool::OverrideFileType",
            &[Scalar::from("SR2")],
        )?;
    }
    Ok(v)
}

/// Sony::CameraInfo LensSpec ValueConv sub: the A700/A850/A900 use a
/// different int16 byte ordering.
fn camera_info_lens_spec(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$val", "unpack")?;
    let swapped = perl::pack(b"v*", &perl::unpack(b"n*", &val.to_bytes())?)?;
    crate::sony::conv_lens_spec(env, &[Scalar::Str(swapped)])
}

/// `$$self{NAME} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val`
fn unknown_data_member(env: &mut EvalEnv, name: &[u8]) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    env.reader.set_member(name, v.clone());
    let unknown = env.reader.option("Unknown");
    numeric_use(env, &unknown, "", "numeric lt (<)")?;
    Ok(if unknown.num_lt(&Scalar::Int(2)) {
        Scalar::Undef
    } else {
        v
    })
}

/// Sony::FaceInfo FacesDetected RawConv.
fn faces_detected(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    numeric_use(env, &v, "$val", "numeric eq (==)")?;
    let faces = if v.num_eq(&Scalar::Int(-1)) {
        Scalar::Int(0)
    } else {
        v.clone()
    };
    env.reader.set_member(b"FacesDetected", faces);
    Ok(v)
}

/// Sony::FaceInfoA FacesDetected RawConv.
fn faces_detected_a(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    numeric_use(env, &v, "$val", "numeric gt (>)")?;
    let faces = if v.num_gt(&Scalar::Int(8)) {
        Scalar::Int(0)
    } else {
        v.clone()
    };
    env.reader.set_member(b"FacesDetected", faces);
    Ok(v)
}

/// Sony::FaceInfoA FaceTest2 RawConv.
fn face_test2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"FaceTest2")
}

/// Sony::FaceInfoA FaceTest8 RawConv.
fn face_test8(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"FaceTest8")
}

/// `$$self{Model} =~ PATTERN`
fn model_matches(env: &mut EvalEnv, pattern: &[u8]) -> Result<bool, PerlError> {
    let model = env.reader.member(b"Model").unwrap_or_default();
    string_use(env, &model, "", "pattern match (m//)")?;
    regex::is_match_at(pattern, "", &model.to_bytes())
}

/// `$$self{LensMount} = $val; $$self{Model} =~ PATTERN ? undef : $val`, for
/// cameras with a fixed lens.
fn lens_mount(env: &mut EvalEnv, pattern: &[u8]) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    env.reader.set_member(b"LensMount", v.clone());
    Ok(if model_matches(env, pattern)? {
        Scalar::Undef
    } else {
        v
    })
}

/// Sony::Tag2010g, Tag2010h, Tag2010i and Tag9405b LensMount RawConv.
fn lens_mount_dsc(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    lens_mount(env, b"^DSC-")
}

/// Sony::Tag2010e and Tag9405a LensMount RawConv.
fn lens_mount_dsc_stellar(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    lens_mount(env, b"^(DSC-|Stellar)")
}

/// Sony::Tag9416 LensMount RawConv.
fn lens_mount_9416(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    lens_mount(env, b"^(DSC-)")
}

/// `%sonyDateTime2010` ValueConv.
fn sony_date_time_2010(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$val", "unpack")?;
    let v = perl::unpack(b"vC*", &v.to_bytes())?;
    date_text(b"%.4d:%.2d:%.2d %.2d:%.2d:%.2d", &v)
}

/// Sony::Tag9050a SonyDateTime2 ValueConv.
fn sony_date_time_9050a(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$val", "unpack")?;
    let v = perl::unpack(b"C*", &v.to_bytes())?;
    let year = arg(&v, 0);
    numeric_use(env, &year, "$v[0]", "numeric gt (>)")?;
    if !year.num_gt(&Scalar::Int(0)) {
        return Ok(Scalar::Undef);
    }
    date_text(b"20%.2d:%.2d:%.2d %.2d:%.2d:%.2d", &v)
}

/// Sony::Tag9050b SonyTimeMinSec ValueConv.
fn sony_time_min_sec(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$val", "unpack")?;
    date_text(b"%.2d:%.2d", &perl::unpack(b"C*", &v.to_bytes())?)
}

/// `sprintf($format, @v)`, where every format takes one value.
fn date_text(format: &[u8], v: &[Scalar]) -> Result<Scalar, PerlError> {
    let formats = format.iter().filter(|&&c| c == b'%').count();
    if v.len() != formats {
        return Err(PerlError::Unsupported(format!(
            "sprintf with {} values for {formats} formats (Perl warns of the missing or redundant argument)",
            v.len()
        )));
    }
    Ok(Scalar::Str(perl::sprintf(format, v)?))
}

/// Sony::Tag9401 Ver9401 RawConv.
fn ver_9401(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"Ver9401")
}

/// Sony::Tag9402 TempTest1 RawConv.
fn temp_test1(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"TempTest1")
}

/// Sony::Tag9403 TempTest2 RawConv.
fn temp_test2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"TempTest2")
}

/// Sony::Tag9406b Battery2 RawConv.
fn battery2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"Battery2")
}

/// Sony::Tag9406b BatteryStatus1 RawConv.
fn battery_status1(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"BatteryStatus1")
}

/// Sony::Tag9406b BatteryStatus2 RawConv.
fn battery_status2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    unknown_data_member(env, b"BatteryStatus2")
}

/// Sony::Tag9416 TagVersion RawConv (used only to set TagVersion).
fn tag_version(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    env.reader.set_member(b"TagVersion", v);
    Ok(Scalar::Undef)
}

/// A Hook `$varSize += delta if $$self{Model} =~ PATTERN` (`-=` as a
/// negative delta).
fn model_hook(env: &mut EvalEnv, delta: i64, pattern: &[u8]) -> Result<Scalar, PerlError> {
    if model_matches(env, pattern)? {
        let vs = scalar_var(&mut env.vars, "varSize").expect("Hook declares $varSize");
        *vs = vs.add(&Scalar::Int(delta));
    }
    Ok(Scalar::Undef)
}

/// Sony::Tag9400c Hook.
fn hook_9400c(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    model_hook(env, -1, b"^(ILCE-(7M5|7RM6))")
}

/// Sony::Tag9416 Hook (0x0000).
fn hook_9416_plus4(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    model_hook(env, 4, b"^(ILCE-(7M5|7RM6))")
}

/// Sony::Tag9416 Hook (0x002b).
fn hook_9416_minus2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    model_hook(env, -2, b"^(ILCE-(7M5|7RM6))")
}

/// Sony::Tag9416 Hook (0x0037).
fn hook_9416_plus1(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    model_hook(env, 1, b"^(ILME-FX2|ILCE-(7M5|7RM6))")
}

/// Sony::CameraSettings3 ISOSetting PrintConv OTHER sub.
fn iso_setting_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    numeric_use(env, &val, "$val", "addition (+)")?;
    Ok(val.add(&Scalar::Float(0.5)).int())
}

/// Sony::ExtraInfo 0x1a PrintConv.
fn spaces_to_dots(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = val(env).clone();
    tr_one(env, &mut v, "$val", b' ', b'.')?;
    *val(env) = v.clone();
    Ok(v)
}

/// Sony::PIC Barcode (BC:) ValueConv.
fn barcode(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = val(env).clone();
    subst_literal(env, &mut v, "$val", b"IP1.*", "", false, b"")?;
    *val(env) = v.clone();
    Ok(v)
}

/// Sony Composite HiddenData RawConv.
fn hidden_data_raw(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let lookup = env.reader.member(b"REQ_TAG_LOOKUP").unwrap_or_default();
    if hget(&lookup, b"hiddendata").is_true()
        || env.reader.option("Validate").is_true()
        || env.reader.option("HtmlDump").is_true()
    {
        return Err(PerlError::Unsupported("Sony ReadHiddenData".into()));
    }
    Ok(Scalar::Undef)
}

/// Sony Composite FocusDistance2 ValueConv.
fn focus_distance2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    if !v.is_true() {
        return Ok(Scalar::Undef);
    }
    numeric_use(env, &v, "$val", "numeric ge (>=)")?;
    if v.num_cmp(&Scalar::Int(255)).is_some_and(|o| o.is_ge()) {
        return Ok(Scalar::from("inf"));
    }
    let focal = arg(
        array_var(&mut env.vars, "val").expect("the site declares @val"),
        1,
    );
    numeric_use(env, &focal, "$val[1]", "multiplication (*)")?;
    let power = v.div(&Scalar::Int(16))?.sub(&Scalar::Int(5));
    Scalar::Int(2)
        .pow(&power)
        .add(&Scalar::Int(1))
        .mul(&focal)
        .div(&Scalar::Int(1000))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{MinoltaPRD} = 1 if $$self{FILE_TYPE} eq "MRW"; $val"#,
        port: mrw_firmware_id_raw,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @v=split(" ",$val); $_*=15 foreach @v; "$v[1] $v[0] $v[3] $v[2]""#,
        port: face_position,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            return \$val if $val =~ /^Binary/;
            $val = substr($val,0x20) if length($val) > 0x20;
#            return \$val if $val =~ s/^.(\xd8\xff\xdb)/\xff$1/s;
            return \$val if $val =~ s/^.(\xd8\xff[\xdb\xe1])/\xff$1/s;
            $$self{PreviewError} = 1 unless $val eq 'none' or $val eq '';
            return undef;
        "#,
        port: preview_image_raw,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"my @v=split(" ",$val); $_/=1000 foreach @v; sprintf("%.2f %.2f",$v[0],$v[1])"#,
        port: wb_shift_precise,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my ($a,$b,$c) = (Get32u(\$val,0), Get8u(\$val,4), Get8u(\$val,5));
            sprintf("%.2d%.2d%.2d%.2d %d %d 0x%x",($a>>17)&0x1f,($a>>12)&0x1f,($a>>6)&0x3f,$a&0x3f,$b,$c,$a>>22);
        "#,
        port: pixel_shift_info_raw,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=~s/(\d{2})(\d{2})(\d{2})(\d{2})/$4$3$2$1/; $val=~s/^0//; $val"#,
        port: serial_number,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @a = split ' ', $val;
            return $a[2] ? sprintf('%3dx%3d', $a[0], $a[1]) : 'n/a';
        "#,
        port: focus_frame_size,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            $self->OverrideFileType($$self{TIFF_TYPE} = 'SR2') if $val eq '1 0 0 0';
            return $val;
        "#,
        port: file_format_raw,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{FacesDetected} = ($val == -1 ? 0 : $val); $val"#,
        port: faces_detected,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{FaceTest2} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: face_test2,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{FacesDetected} = ($val > 8 ? 0 : $val); $val"#,
        port: faces_detected_a,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{FaceTest8} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: face_test8,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val=~tr/ /./; $val"#,
        port: spaces_to_dots,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
        my @v = unpack('vC*', $val);
        return sprintf("%.4d:%.2d:%.2d %.2d:%.2d:%.2d", @v)
    "#,
        port: sony_date_time_2010,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{LensMount} = $val; $$self{Model} =~ /^(DSC-|Stellar)/ ? undef : $val"#,
        port: lens_mount_dsc_stellar,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{LensMount} = $val; $$self{Model} =~ /^DSC-/ ? undef : $val"#,
        port: lens_mount_dsc,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @v = unpack('C*', $val);
            return undef unless $v[0] > 0;
            return sprintf("20%.2d:%.2d:%.2d %.2d:%.2d:%.2d", @v)
        "#,
        port: sony_date_time_9050a,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @v = unpack('C*', $val);
            return sprintf("%.2d:%.2d", @v)
        "#,
        port: sony_time_min_sec,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize -= 1 if $$self{Model} =~ /^(ILCE-(7M5|7RM6))/"#,
        port: hook_9400c,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{Ver9401} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: ver_9401,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{TempTest1}=$val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: temp_test1,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{TempTest2}=$val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: temp_test2,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{Battery2} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: battery2,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{BatteryStatus1} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: battery_status1,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{BatteryStatus2} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val"#,
        port: battery_status2,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += 4 if $$self{Model} =~ /^(ILCE-(7M5|7RM6))/"#,
        port: hook_9416_plus4,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{TagVersion} = $val; undef"#,
        port: tag_version,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize -= 2 if $$self{Model} =~ /^(ILCE-(7M5|7RM6))/"#,
        port: hook_9416_minus2,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += 1 if $$self{Model} =~ /^(ILME-FX2|ILCE-(7M5|7RM6))/"#,
        port: hook_9416_plus1,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{LensMount} = $val; $$self{Model} =~ /^(DSC-)/ ? undef : $val"#,
        port: lens_mount_9416,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=~s/IP1.*//; $val"#,
        port: barcode,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $hdOff = $val[0];
            my $reqTag = $$self{REQ_TAG_LOOKUP}{hiddendata};
            my $hDump = $self->Options('HtmlDump');
            return undef unless $reqTag or $self->Options('Validate') or $hDump;
            my $dataPt = Image::ExifTool::Sony::ReadHiddenData($self, $hdOff, $val[1]);
            if ($dataPt and $hDump) {
                my $msg = '(Sony HiddenData)';
                $msg .= ' <span class=V>(fixed)</span>' if $hdOff != $val[0];
                $self->HDump($hdOff, $val[1], $msg, undef, 0x08);
            }
            return $reqTag ? $dataPt : undef;
        "#,
        port: hidden_data_raw,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return undef unless $val;
            return 'inf' if $val >= 255;
            return (2**($val/16-5) + 1) * $val[1] / 1000;
        "#,
        port: focus_distance2,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Minolta.pm", 187),
        port: minolta_lens_types_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Minolta.pm", 655),
        port: af_status_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Minolta.pm", 2639),
        port: ae_metering_segments,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Minolta.pm", 2662),
        port: tiff_metering_image_9600,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/MinoltaRaw.pm", 189),
        port: mrw_iso_setting_other,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Sony::ConvLensSpec"),
        port: crate::sony::conv_lens_spec,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Sony::PrintLensSpec"),
        port: crate::sony::print_lens_spec,
    },
    // Sony::Main AFPointSelected
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 1380),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 1666),
        port: pixel_shift_info_other,
    },
    // Sony::Main CreativeStyle
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 2279),
        port: pass_through,
    },
    // Sony::Main SequenceNumber
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 2604),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 2755),
        port: camera_info_lens_spec,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 3359),
        port: tiff_metering_image_9600,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 3419),
        port: tiff_metering_image_7200,
    },
    // Sony::FaceInfo FacesDetected
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 4073),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 5166),
        port: iso_setting_other,
    },
    // Sony::CameraSettings3 0x010c and 0x030c
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 5634),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 5741),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 7625),
        port: shutter_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 7902),
        port: shutter_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 8223),
        port: shutter_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Sony.pm", 9779),
        port: tiff_metering_image_2640,
    },
];
