//! Hand-ported table code from Nikon.pm's tables, in source order.

use crate::exif::print_exposure_time;
use crate::exiftool::decode_bits;
use crate::expr::binding::scalar_var;
use crate::expr::port::{arg, group, numeric_use, reader_call, string_use, substitute};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{perl_warn, EvalEnv, EvalSite};
use crate::nikon::{
    format_string, get_af_point_grid, lens_id_conv, print_af_points, print_af_points_grid,
    print_af_points_left_right, print_af_points_up_down,
};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{hget, package_var};
use crate::regex;

use super::exif::{elem, get, hash_elem, matches, member_matches, put, set_elem, subst_val};

/// `%flashFirmware`'s `OTHER` sub, for reading: an unknown flash firmware.
fn flash_firmware_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$val", "split")?;
    let parts = perl::split_awk(&val, 0);
    if parts.len() != 2 {
        return Err(PerlError::Unsupported(format!(
            "sprintf with {} values for 2 formats (Perl warns of the missing or redundant argument)",
            parts.len()
        )));
    }
    for part in &parts {
        numeric_use(env, part, "", "sprintf")?;
    }
    Ok(Scalar::Str(perl::sprintf(
        b"%d.%.2d (Unknown model)",
        &parts,
    )?))
}

/// `%cropHiSpeed`'s `OTHER` sub, for reading: the crop and its geometry.
fn crop_hi_speed_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, conv) = (arg(args, 0), arg(args, 2));
    string_use(env, &val, "$val", "split")?;
    let parts = perl::split_awk(&val, 0);
    let unknown = |v: &Scalar| [b"Unknown (", v.to_bytes().as_ref(), b")"].concat();
    let [crop, w0, h0, w1, h1, x, y] = parts.as_slice() else {
        string_use(env, &val, "$val", "concatenation (.) or string")?;
        return Ok(Scalar::Str(unknown(&val)));
    };
    let name = hget(&conv, &crop.to_bytes());
    let name = if name.is_true() {
        name.to_bytes().into_owned()
    } else {
        unknown(crop)
    };
    let size = |w: &Scalar, h: &Scalar| [&w.to_bytes()[..], b"x", &h.to_bytes()].concat();
    let text = [
        &name[..],
        b" (",
        &size(w0, h0),
        b" cropped to ",
        &size(w1, h1),
        b" at pixel ",
        &x.to_bytes(),
        b",",
        &y.to_bytes(),
        b")",
    ];
    Ok(Scalar::Str(text.concat()))
}

/// `$_ =~ s/pattern/replacement/` on a copy of the site's `$val` (`$_` is
/// Perl's global, which no site records); `kept` puts `$1` between `before`
/// and `after`.
fn subst_topic(
    env: &mut EvalEnv,
    topic: &mut Scalar,
    pattern: &[u8],
    global: bool,
    before: &[u8],
    after: &[u8],
) -> Result<bool, PerlError> {
    string_use(env, topic, "$_", "substitution (s///)")?;
    let (out, count) = substitute(pattern, "", global, &topic.to_bytes(), &mut |s, m| {
        let kept = m.groups.first().copied().flatten();
        Ok([before, kept.map_or(&b""[..], |(a, b)| &s[a..b]), after].concat())
    })?;
    if count > 0 {
        *topic = Scalar::Str(out);
    }
    Ok(count > 0)
}

/// Nikon::Main MakerNoteVersion ValueConv: a version stored as four small
/// numbers instead of digits.
fn maker_note_version_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if !matches(env, &val, "$_", br"^[\x00-\x09]")? {
        return Ok(val);
    }
    let digits = perl::unpack(b"CCCC", &val.to_bytes())?;
    Ok(perl::join(&Scalar::from(""), &digits))
}

/// Nikon::Main MakerNoteVersion PrintConv.
fn maker_note_version_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut topic = get(env, "val");
    subst_topic(env, &mut topic, br"^(\d{2})", false, b"", b".")?;
    subst_topic(env, &mut topic, b"^0", false, b"", b"")?;
    Ok(topic)
}

/// Nikon::Main ISO PrintConv.
fn iso_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut topic = get(env, "val");
    subst_topic(env, &mut topic, b"^0 ", false, b"", b"")?;
    subst_topic(env, &mut topic, br"^1 (\d+)", false, b"Hi ", b"")?;
    Ok(topic)
}

/// Nikon::Main ISOSetting PrintConv.
fn iso_setting_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut topic = get(env, "val");
    subst_topic(env, &mut topic, b"^0 ", false, b"", b"")?;
    Ok(topic)
}

/// `my ($a,$b,$c)=unpack(TEMPLATE,$val); $c ? $a*($b/$c) : 0`
fn fraction(env: &mut EvalEnv, template: &[u8]) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "unpack")?;
    let v = perl::unpack(template, &val.to_bytes())?;
    if !arg(&v, 2).is_true() {
        return Ok(Scalar::Int(0));
    }
    Ok(v[0].mul(&v[1].div(&v[2])?))
}

/// Nikon::Main ProgramShift, ExposureDifference, FlashExposureComp,
/// ExternalFlashExposureComp, FlashExposureBracketValue and ExposureTuning
/// ValueConv.
fn signed_fraction_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    fraction(env, b"c3")
}

/// Nikon::Main LensFStops ValueConv.
fn unsigned_fraction_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    fraction(env, b"C3")
}

/// A DecodeBits lookup: names by bit number.
fn bit_names(names: &[(u32, &str)]) -> Scalar {
    let mut hash = PerlHash::new();
    for (bit, name) in names {
        hash.insert(bit.to_string().into_bytes(), Scalar::from(*name));
    }
    Scalar::new_hash(hash)
}

/// `Image::ExifTool::DecodeBits($val, {...})`
fn decode(env: &mut EvalEnv, val: &Scalar, names: &[(u32, &str)]) -> Result<Scalar, PerlError> {
    decode_bits(val, &bit_names(names), &Scalar::Undef, &mut |w| {
        perl_warn(env, w)
    })
}

/// Nikon::Main LensType PrintConv.
fn lens_type_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let names = [
        (0, "MF"),
        (1, "D"),
        (2, "G"),
        (3, "VR"),
        (4, "1"),
        (5, "FT-1"),
        (6, "E"), // (electromagnetic aperture mechanism)
        (7, "AF-P"),
    ];
    let mut topic = if val.is_true() {
        decode(env, &val, &names)?
    } else {
        Scalar::from("AF")
    };
    // remove commas and change "D G" to just "G"
    subst_topic(env, &mut topic, b",", true, b"", b"")?;
    subst_topic(env, &mut topic, br"\bD G\b", false, b"G", b"")?;
    // put "E" at the start instead of "G"
    if subst_topic(env, &mut topic, br" E\b", false, b"", b"")? {
        let (out, _) = substitute(b"^(G )?", "", false, &topic.to_bytes(), &mut |_, _| {
            Ok(b"E ".to_vec())
        })?;
        topic = Scalar::Str(out);
    }
    // put "1" at start
    if subst_topic(env, &mut topic, b" 1", false, b"", b"")? {
        topic = Scalar::from("1 ").concat(&topic);
    }
    // put "FT-1" at end
    if subst_topic(env, &mut topic, b"FT-1 ", false, b"", b"")? {
        topic = topic.concat(&Scalar::from(" FT-1"));
    }
    Ok(topic)
}

/// Nikon::Main ShootingMode PrintConv.
fn shooting_mode_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let mut start = Scalar::from("");
    if !val.bit_and(&Scalar::Int(0x87)).is_true() {
        if !val.is_true() {
            return Ok(Scalar::from("Single-Frame"));
        }
        start = Scalar::from("Single-Frame, ");
    }
    let d70 = member_matches(env, b"Model", br"D70\b")?;
    let names = [
        (0, "Continuous"),
        (1, "Delay"),
        (2, "PC Control"),
        (3, "Self-timer"),
        (4, "Exposure Bracketing"),
        (
            5,
            if d70 {
                "Unused LE-NR Slowdown"
            } else {
                "Auto ISO"
            },
        ),
        (6, "White-Balance Bracketing"),
        (7, "IR Control"),
        (8, "D-Lighting Bracketing"),
        (11, "Pre-capture"),
    ];
    Ok(start.concat(&decode(env, &val, &names)?))
}

/// Nikon::Main SensorPixelSize PrintConv.
fn sensor_pixel_size_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = subst_val(env, b" ", false, b" x ")?;
    string_use(env, &val, "$val", "concatenation (.) or string")?;
    Ok(val.concat(&Scalar::from(" um")))
}

/// Nikon::Main RetouchHistory ValueConv: trim off extra "None" values.
fn retouch_history_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, b"( 0)+$", false, b"")
}

/// Nikon::Main PowerUpTime RawConv: the date and time in the byte order of
/// the directory.
fn power_up_time_raw_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let data = val.to_bytes().into_owned();
    if data.len() < 7 {
        return Ok(val);
    }
    let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
    let template: &[u8] = if order.to_bytes().as_ref() == b"II" {
        b"vC5"
    } else {
        b"nC5"
    };
    let date = perl::unpack(template, &data)?;
    Ok(Scalar::Str(perl::sprintf(
        b"%.4d:%.2d:%.2d %.2d:%.2d:%.2d",
        &date,
    )?))
}

/// Nikon::Main FileInfo Condition: whether the directory and file numbers
/// make sense in little-endian order but not in big-endian order, or the
/// camera model when that doesn't settle it.
fn file_info_condition(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let data = match get(env, "valPt") {
        Scalar::ScalarRef(data) => data.borrow().to_bytes().into_owned(),
        other => {
            return Err(PerlError::Unsupported(format!(
                "$valPt is not a scalar reference: {other:?}"
            )))
        }
    };
    // ($dir >= 100 and $dir <= 999 and $file <= 9999)
    let sensible = |env: &mut EvalEnv, template: &[u8]| -> Result<bool, PerlError> {
        let v = perl::unpack(template, &data)?;
        let (dir, file) = (arg(&v, 0), arg(&v, 1));
        numeric_use(env, &dir, "$dir", "numeric ge (>=)")?;
        if dir.num_lt(&Scalar::Int(100)) || dir.num_gt(&Scalar::Int(999)) {
            return Ok(false);
        }
        numeric_use(env, &file, "$file", "numeric le (<=)")?;
        Ok(!file.num_gt(&Scalar::Int(9999)))
    };
    let little_endian = sensible(env, b"x6vv")?;
    let big_endian = sensible(env, b"x6nn")?;
    if little_endian != big_endian {
        return Ok(Scalar::from_bool(little_endian));
    }
    let models = b"^NIKON (D4S|D750|D810|D3300|D5200|D5300|D5500|D7100)$";
    Ok(Scalar::from_bool(member_matches(env, b"Model", models)?))
}

/// Nikon::MakerNotes0x51 FirmwareVersion51 ValueConv.
fn firmware_version_51_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes();
    let pairs: Vec<Scalar> = regex::find_all(b"..", "", &text)?
        .iter()
        .map(|m| Scalar::from(&text[m.start..m.end]))
        .collect();
    Ok(perl::join(&Scalar::from("."), &pairs))
}

/// Nikon::MakerNotes0x56 FirmwareVersion56 ValueConv.
fn firmware_version_56_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let (out, count) = substitute(br"(\d{2})", "", false, &val.to_bytes(), &mut |s, m| {
        Ok([&group(s, m, 1).to_bytes()[..], b"."].concat())
    })?;
    if count > 0 {
        val = Scalar::Str(out);
        put(env, "val", val.clone());
    }
    Ok(val)
}

/// Nikon::MakerNotes0x56 BurstFlag RawConv.
fn burst_flag_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    env.reader.set_member(b"BurstFlag", val);
    Ok(Scalar::Undef)
}

/// Nikon::ShotInfo ShotInfoVersion RawConv.
fn shot_info_version_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    env.reader.set_member(b"ShotInfoVersion", val.clone());
    Ok(if matches(env, &val, "$val", br"^\d+$")? {
        val
    } else {
        Scalar::Undef
    })
}

/// Nikon::WorldTime TimeZone PrintConv.
fn time_zone_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric lt (<)")?;
    let sign = if val.num_lt(&Scalar::Int(0)) {
        "-"
    } else {
        "+"
    };
    numeric_use(env, &val, "$val", "abs")?;
    let sixty = Scalar::Int(60);
    let h = val.abs().div(&sixty)?.int();
    numeric_use(env, &val, "$val", "abs")?;
    let m = val.abs().sub(&sixty.mul(&h));
    Ok(Scalar::Str(perl::sprintf(
        b"%s%.2d:%.2d",
        &[Scalar::from(sign), h, m],
    )?))
}

/// Nikon::LocationInfo TextEncoding RawConv.
fn text_encoding_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if val.is_true() {
        let encodings = package_var("%Image::ExifTool::Nikon::nikonTextEncoding")?;
        let encoding = hget(&encodings, &val.to_bytes());
        env.reader.set_member(b"TextEncoding", encoding);
    }
    Ok(val)
}

/// Nikon::LocationInfo CountryCode ValueConv: `$val=~s/\0.*//s; $val`.
fn text_to_null_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let (out, count) = substitute(br"\0.*", "s", false, &val.to_bytes(), &mut |_, _| {
        Ok(Vec::new())
    })?;
    if count > 0 {
        put(env, "val", Scalar::Str(out));
    }
    Ok(get(env, "val"))
}

/// The PrintConv of the manual flash output tags in NikonCustom.pm.
fn flash_output_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric gt (>)")?;
    if val.num_gt(&Scalar::Float(0.99)) {
        return Ok(Scalar::from("Full"));
    }
    print_exposure_time(env, &[val])
}

/// `%nrwLevels`' ValueConv, for the white balance levels of NRW images.
fn nrw_levels_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut a = perl::split_awk(&val, 0);
    for (i, name) in [(0, "$a[0]"), (3, "$a[3]")] {
        let v = elem(&a, i);
        numeric_use(env, &v, name, "multiplication (*)")?;
        set_elem(&mut a, i, v.mul(&Scalar::Int(2)));
    }
    for v in &a {
        string_use(env, v, "", "join or string")?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// `$$self{member} = 1 unless $val =~ /^.\0+$/s; undef`
fn lens_data_flag(env: &mut EvalEnv, member: &[u8]) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    if regex::find_at(br"^.\0+$", "s", &val.to_bytes(), 0)?.is_none() {
        env.reader.set_member(member, Scalar::Int(1));
    }
    Ok(Scalar::Undef)
}

/// Nikon::LensData0800 OldLensData RawConv.
fn old_lens_data_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    lens_data_flag(env, b"OldLensData")
}

/// Nikon::LensData0800 NewLensData RawConv.
fn new_lens_data_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    lens_data_flag(env, b"NewLensData")
}

/// Nikon::LensData0800 LensFirmwareVersion PrintConv.
fn lens_firmware_version_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "division (/)")?;
    let n = Scalar::Int;
    let version = val.div(&n(256))?.int();
    numeric_use(env, &val, "$val", "subtraction (-)")?;
    let release = val.sub(&n(256).mul(&version)).div(&n(16))?.int();
    numeric_use(env, &val, "$val", "subtraction (-)")?;
    let modification = val.sub(&n(256).mul(&version).add(&n(16).mul(&release)));
    let fields = [version, release, modification];
    Ok(Scalar::Str(perl::sprintf(b"%.0f.%.0f.%.0f", &fields)?))
}

/// Nikon::LensData0800 LensDriveEnd RawConv: the value of the assignment
/// that ran.
fn lens_drive_end_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let width = env.reader.member(b"FocusDistanceRangeWidth");
    let end = if width.is_some_and(|w| w.is_defined() && !w.is_true()) {
        "Inf"
    } else {
        let val = get(env, "val");
        numeric_use(env, &val, "$val", "numeric eq (==)")?;
        if val.num_eq(&Scalar::Int(0)) {
            "No"
        } else {
            "CFD"
        }
    };
    env.reader.set_member(b"LensDriveEnd", Scalar::from(end));
    Ok(Scalar::from(end))
}

/// `$$self{member} || 0`
fn member_or_zero(env: &mut EvalEnv, member: &[u8]) -> Scalar {
    let v = env.reader.member(member).unwrap_or_default();
    if v.is_true() {
        v
    } else {
        Scalar::Int(0)
    }
}

/// The IntervalShooting PrintConv of Nikon::SeqInfoD6, IntervalInfoZ7II and
/// SeqInfoZ9: something like "On: Interval 1 of 3 Frame 1 of 3".
fn interval_shooting_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric eq (==)")?;
    if val.num_eq(&Scalar::Int(0)) {
        return Ok(Scalar::from("Off"));
    }
    let intervals = member_or_zero(env, b"IntervalShootingIntervals");
    let mut out = b"On: ".to_vec();
    out.extend(perl::sprintf(b"Interval %.0f of %.0f", &[val, intervals])?);
    let shots = member_or_zero(env, b"IntervalShootingShotsPerInterval");
    if shots.num_gt(&Scalar::Int(1)) {
        let frame = member_or_zero(env, b"IntervalFrame");
        out.extend(perl::sprintf(b" Frame %.0f of %.0f", &[frame, shots])?);
    }
    Ok(Scalar::Str(out))
}

/// The PortraitImpressionBalance PrintConv: something like "Magenta: 1.0
/// Brightness: Neutral".
fn portrait_impression_balance_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    for off in [b"0 0", &b"255 255"[..]] {
        string_use(env, &val, "$val", "string eq")?;
        if val.to_bytes().as_ref() == off {
            return Ok(Scalar::from("Off"));
        }
    }
    string_use(env, &val, "$val", "split")?;
    let v = perl::split_awk(&val, 0);
    let (color, brightness) = (elem(&v, 0), elem(&v, 1));
    let neutral = Scalar::Int(128);
    numeric_use(env, &brightness, "$v[1]", "numeric eq (==)")?;
    let brightness = if brightness.num_eq(&neutral) {
        b"Brightness: Neutral".to_vec()
    } else {
        numeric_use(env, &brightness, "$v[1]", "subtraction (-)")?;
        let steps = brightness.sub(&neutral).div(&Scalar::Int(4))?;
        perl::sprintf(b"Brightness: %+.1f", &[steps])?
    };
    numeric_use(env, &color, "$v[0]", "numeric eq (==)")?;
    let color = if color.num_eq(&neutral) {
        b"Color: Neutral".to_vec()
    } else {
        numeric_use(env, &color, "$v[0]", "numeric gt (>)")?;
        let name = if color.num_gt(&neutral) {
            "Yellow"
        } else {
            "Magenta"
        };
        numeric_use(env, &color, "$v[0]", "subtraction (-)")?;
        let steps = color.sub(&neutral).abs().div(&Scalar::Int(4))?;
        perl::sprintf(b"%s: %.1f", &[Scalar::from(name), steps])?
    };
    Ok(Scalar::Str([&color[..], b" ", &brightness].concat()))
}

/// Nikon::SeqInfoZ9 FocusShiftShooting PrintConv: something like "On: Frame 1
/// of 100".
fn focus_shift_shooting_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric eq (==)")?;
    if val.num_eq(&Scalar::Int(0)) {
        return Ok(Scalar::from("Off"));
    }
    let shots = env.reader.member(b"FocusShiftNumberShots");
    let shots = shots.unwrap_or_default();
    numeric_use(env, &shots, "", "sprintf")?;
    let mut frame = perl::sprintf(b"Frame %.0f of %.0f", &[val.clone(), shots])?;
    // for the Z8 fw3 with PixelShift Enabled, the frame count is correct, but the frame
    // total needs to be multiplied by the number of PixelShift frames
    let pixel_shift = env.reader.member(b"PixelShiftActive").unwrap_or_default();
    if pixel_shift.to_bytes().as_ref() == b"1" {
        frame = perl::sprintf(b"Frame %.0f", &[val])?;
    }
    Ok(Scalar::Str([b"On: ", &frame[..]].concat()))
}

/// `$$self{ImageArea}` and `$$self{VALUE}{AFAreaMode}` in the PrintConvs
/// below, compared as Perl's `==` does.
struct AfArea {
    image_area: Scalar,
    af_area_mode: Scalar,
}

impl AfArea {
    fn new(env: &mut EvalEnv) -> Result<AfArea, PerlError> {
        let values = env.reader.member(b"VALUE").unwrap_or_default();
        Ok(AfArea {
            image_area: env.reader.member(b"ImageArea").unwrap_or_default(),
            af_area_mode: hash_elem(&values, b"AFAreaMode")?,
        })
    }

    fn image_is(&self, env: &mut EvalEnv, area: i64) -> Result<bool, PerlError> {
        numeric_use(env, &self.image_area, "$imageArea", "numeric eq (==)")?;
        Ok(self.image_area.num_eq(&Scalar::Int(area)))
    }

    fn mode_is(&self, env: &mut EvalEnv, mode: i64) -> Result<bool, PerlError> {
        numeric_use(env, &self.af_area_mode, "$afAreaMode", "numeric eq (==)")?;
        Ok(self.af_area_mode.num_eq(&Scalar::Int(mode)))
    }
}

// The image areas and AF area modes that the two PrintConvs below name and use
const FX: i64 = 0; // image size 8256 x 5504
const DX: i64 = 1; // image size 5392 x 3592
const WIDE_SCREEN: i64 = 4; // 16:9 image area, image size 8256x4640
const ONE_TO_ONE: i64 = 8; // 1:1 image area, image size 5504x5504
const WIDE_S: i64 = 3;
const AUTO: i64 = 6;

/// `$start + $increment * (sprintf("%.0f", $val / $divisor) + int($size / 2)
/// - 1)`: the end of the two PrintConvs below.
fn af_area_position(
    val: &Scalar,
    divisor: f64,
    size: &Scalar,
    start: i64,
    increment: i64,
) -> Result<Scalar, PerlError> {
    let n = Scalar::Int;
    let quotient = val.div(&Scalar::Float(divisor))?;
    let rounded = Scalar::Str(perl::sprintf(b"%.0f", &[quotient])?);
    let skip_positions = size.div(&n(2))?.int(); // jump over half the size of the focus box
    let positions = rounded.add(&skip_positions).sub(&n(1));
    Ok(n(start).add(&n(increment).mul(&positions)))
}

/// AFAreaInitialXPosition PrintConv.
fn af_area_initial_x_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let area = AfArea::new(env)?;
    let mut start = 502; // FX, 16:9 & 1:1 formats
    let mut increment = 259; // FX & 16:9 formats
    if area.image_is(env, ONE_TO_ONE)? {
        // need to provide additional offset for the cropped horizontal pixels in 1:1
        start += 5 * increment;
    }
    // calculations for the left side of the frames are offset by 1 position from the right side
    numeric_use(env, &val, "$val", "numeric lt (<)")?;
    if val.num_lt(&Scalar::Int(49))
        && (area.image_is(env, FX)? || area.image_is(env, WIDE_SCREEN)?)
    {
        start -= increment;
    }
    if area.image_is(env, ONE_TO_ONE)? && area.mode_is(env, AUTO)? {
        start -= increment;
    }
    if area.image_is(env, DX)? {
        // DX results are in FX coordinate system to match reporting of
        // ($AFAreaXPosition , $AFAreaYPosition)
        (start, increment) = (636, 388);
        if area.mode_is(env, WIDE_S)? {
            // Wide S focus box width is an unusual size
            (start, increment) = (591, 393);
        }
        if area.mode_is(env, AUTO)? {
            start -= increment;
        }
    }
    let mut divisor = 3.99; // subtract .01 to ensure $val of 2n+2 rounds up
    numeric_use(env, &val, "$val", "numeric ge (>=)")?;
    if !val.num_lt(&Scalar::Int(50)) {
        divisor = 4.01; // ...but round up on the right side of the frame
    }
    if area.image_is(env, DX)? || area.image_is(env, ONE_TO_ONE)? {
        divisor = 6.0;
    }
    numeric_use(env, &val, "$val", "division (/)")?;
    // wider focus boxes (e.g., DynM, DynL and some Wide C1/C2) will start and end closer to
    // the center of the frame
    let mut width = env.reader.member(b"AFAreaInitialWidth").unwrap_or_default();
    if area.image_is(env, DX)? || area.image_is(env, ONE_TO_ONE)? {
        numeric_use(env, &width, "$focusBoxWidth", "multiplication (*)")?;
        width = width.mul(&Scalar::Int(2)).div(&Scalar::Int(3))?.int();
    }
    numeric_use(env, &width, "$focusBoxWidth", "division (/)")?;
    af_area_position(&val, divisor, &width, start, increment)
}

/// AFAreaInitialYPosition PrintConv.
fn af_area_initial_y_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let area = AfArea::new(env)?;
    let mut start = 424; // FX, 16:9 & 1:1 formats
    let mut increment = 291; // FX, & 16:9 formats
    if area.image_is(env, WIDE_SCREEN)? {
        numeric_use(env, &val, "$val", "numeric gt (>)")?;
        if val.num_gt(&Scalar::Int(0)) {
            start += increment;
        }
    }
    if area.image_is(env, DX)? {
        // DX results are in FX coordinate system to match reporting of
        // ($AFAreaXPosition , $AFAreaYPosition)
        (start, increment) = (572, 436);
        if area.mode_is(env, WIDE_S)? {
            // Wide S focus box is a strange size
            (start, increment) = (542, 442);
        }
    }
    let mut divisor = 6.67;
    if area.image_is(env, DX)? {
        divisor = 10.01; // extra .01 to ensure $val of 10*n+5 rounds down
    }
    if area.image_is(env, WIDE_SCREEN)? {
        divisor = 8.01;
    }
    numeric_use(env, &val, "$val", "division (/)")?;
    let height = env.reader.member(b"AFAreaInitialHeight");
    let mut height = height.unwrap_or_default();
    if area.image_is(env, DX)? {
        numeric_use(env, &height, "$focusBoxHeight", "multiplication (*)")?;
        height = height.mul(&Scalar::Int(2)).div(&Scalar::Int(3))?.int();
    }
    numeric_use(env, &height, "$focusBoxHeight", "division (/)")?;
    af_area_position(&val, divisor, &height, start, increment)
}

/// AutoCaptureCriteria PrintConv.
fn auto_capture_criteria_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let names = [(0, "Distance"), (1, "Motion"), (2, "Subject Detection")];
    decode(env, &val, &names)
}

/// AutoCaptureCriteriaMotionDirection PrintConv.
fn motion_direction_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "string eq")?;
    if val.to_bytes().as_ref() == b"255" {
        return Ok(Scalar::from("All"));
    }
    let names = [
        (0, "Top Left"),
        (1, "Top Right"),
        (2, "Bottom Left"),
        (3, "Bottom Right"),
        (4, "Left"),
        (5, "Right"),
        (6, "Top Center"),
        (7, "Bottom Center"),
    ];
    decode(env, &val, &names)
}

/// `$varSize += delta if $$self{FirmwareVersion} and $$self{FirmwareVersion}
/// ge "version"`: a Hook on the offsets of a binary table.
fn firmware_hook(env: &mut EvalEnv, delta: i64, version: &[u8]) -> Scalar {
    let firmware = env.reader.member(b"FirmwareVersion").unwrap_or_default();
    if firmware.is_true() && firmware.to_bytes().as_ref() >= version {
        let var_size = scalar_var(&mut env.vars, "varSize").expect("Hook declares $varSize");
        *var_size = var_size.add(&Scalar::Int(delta));
    }
    Scalar::Undef
}

/// Nikon::SeqInfoZ9 FocusShiftShooting Hook.
fn seq_info_z9_hook(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    if !member_matches(env, b"Model", b"^NIKON Z 8")? {
        return Ok(Scalar::Undef);
    }
    Ok(firmware_hook(env, 2, b"03.00"))
}

/// The Hook for tables that grew by 4 bytes with firmware 2.10.
fn firmware_2_10_hook(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    Ok(firmware_hook(env, 4, b"02.10"))
}

/// The Hook for tables that grew by 4 bytes with firmware 3.00.
fn firmware_3_00_hook(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    Ok(firmware_hook(env, 4, b"03.00"))
}

/// The Hook for tables that grew by 4 bytes with firmware 5.10.
fn firmware_5_10_hook(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    Ok(firmware_hook(env, 4, b"05.10"))
}

/// The Hook of the MenuSettingsZ8 tag for firmware 2.00 and 2.10.
fn menu_settings_z8v2_hook(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let firmware = env.reader.member(b"FirmwareVersion").unwrap_or_default();
    if regex::find_at(br"^02\.10", "", &firmware.to_bytes(), 0)?.is_some() {
        return Ok(firmware_hook(env, 4, b"02.10"));
    }
    Ok(firmware_hook(env, 8, b"03.0"))
}

/// NikonCustom.pm's FlashShutterSpeed ValueConv for the Z cameras.
fn flash_shutter_speed_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "subtraction (-)")?;
    let n = Scalar::Int;
    let t = val.sub(&n(16)).modulo(&n(24))?;
    if t.is_true() {
        numeric_use(env, &val, "$val", "division (/)")?;
        return val.div(&n(24));
    }
    numeric_use(env, &val, "$val", "subtraction (-)")?;
    Ok(n(2).add(&val.sub(&n(16)).div(&n(24))?))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @a=split " ",$val;$a[0]*=2;$a[3]*=2;"@a""#,
        port: nrw_levels_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my $version = int($val / 256);
            my $release =  int(($val - 256 * $version)/16);
            my $modification = $val - (256 * $version + 16 * $release);
            return sprintf("%.0f.%.0f.%.0f", $version,$release,$modification);
        "#,
        port: lens_firmware_version_print_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"unless (defined $$self{FocusDistanceRangeWidth} and not $$self{FocusDistanceRangeWidth}) { if ($val == 0 ) {$$self{LensDriveEnd} = "No"} else { $$self{LensDriveEnd} = "CFD"} } else{ $$self{LensDriveEnd} = "Inf"}"#,
        port: lens_drive_end_raw_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return 'Off' if $val eq '0 0' or $val eq '255 255';
            my @v = split ' ', $val;
            my $brightness = $v[1]==128 ? 'Brightness: Neutral' : sprintf('Brightness: %+.1f',($v[1]-128)/4);
            my $color = $v[0]==128 ? 'Color: Neutral' : sprintf('%s: %.1f', $v[0]>128 ? 'Yellow' : 'Magenta', abs($v[0]-128)/4);
            # will return something like: 'Magenta: 1.0  Brightness: Neutral'
            return "$color $brightness"
        "#,
        port: portrait_impression_balance_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return 'Off' if $val == 0 ;
            my $i = sprintf("Frame %.0f of %.0f",$val, $$self{FocusShiftNumberShots}); # something like Frame 1 of 100"
            if ($$self{PixelShiftActive} and $$self{PixelShiftActive} eq 1) {$i = sprintf("Frame %.0f",$val);}   #for the Z8 fw3 with PixelShift Enabled, the frame count is correct, but the frame total needs to be multiplied by the number of PixelShift frames (which I cannot find)
            return "On: $i"
        "#,
        port: focus_shift_shooting_print_conv,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += 2 if $$self{Model} =~ /^NIKON Z 8/ and $$self{FirmwareVersion} and $$self{FirmwareVersion} ge "03.00""#,
        port: seq_info_z9_hook,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += 4 if $$self{FirmwareVersion} and $$self{FirmwareVersion} ge "02.10""#,
        port: firmware_2_10_hook,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += 4 if $$self{FirmwareVersion} and $$self{FirmwareVersion} ge "03.00""#,
        port: firmware_3_00_hook,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += 4 if $$self{FirmwareVersion} and $$self{FirmwareVersion} ge "05.10""#,
        port: firmware_5_10_hook,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"
            if ($$self{FirmwareVersion}) {
                if ($$self{FirmwareVersion} =~ /^02\.10/) {
                    $varSize += 4;
                } elsif ($$self{FirmwareVersion} ge "03.0") {
                    $varSize += 8
                }
            }
        "#,
        port: menu_settings_z8v2_hook,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$$self{OldLensData} = 1 unless $val =~ /^.\0+$/s; undef",
        port: old_lens_data_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$$self{NewLensData} = 1 unless $val =~ /^.\0+$/s; undef",
        port: new_lens_data_raw_conv,
    },
    // (SeqInfoD6's text differs from the other two only in its comments)
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return 'Off' if $val == 0 ;
            my $i = sprintf("Interval %.0f of %.0f",$val, $$self{IntervalShootingIntervals}||0);    #something like "Interval 1 of 3"
            my $f = ($$self{IntervalShootingShotsPerInterval}||0) > 1 ? sprintf(" Frame %.0f of %.0f",$$self{IntervalFrame}||0, $$self{IntervalShootingShotsPerInterval}||0): '' ;  #something like "Frame 1 of 3" or blank
            return "On: $i$f"
            #$val == 0 ? 'Off' : sprintf("On: Interval %.0f of %.0f Frame %.0f of %.0f",$val, $$self{IntervalShootingIntervals}||0, $$self{IntervalFrame}||0, $$self{IntervalShootingShotsPerInterval}||0),
        "#,
        port: interval_shooting_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return 'Off' if $val == 0 ;
            my $i = sprintf("Interval %.0f of %.0f",$val, $$self{IntervalShootingIntervals}||0); # something like "Interval 1 of 3"
            my $f = ($$self{IntervalShootingShotsPerInterval}||0) > 1 ? sprintf(" Frame %.0f of %.0f",$$self{IntervalFrame}||0, $$self{IntervalShootingShotsPerInterval}||0): '' ;  # something like "Frame 1 of 3" or blank
            return "On: $i$f"
            #$val == 0 ? 'Off' : sprintf("On: Interval %.0f of %.0f Frame %.0f of %.0f",$val, $$self{IntervalShootingIntervals}||0, $$self{IntervalFrame}||0, $$self{IntervalShootingShotsPerInterval}||0),
        "#,
        port: interval_shooting_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my $imageArea = $$self{ImageArea};
            my $afAreaMode = $$self{VALUE}{AFAreaMode};
            my $dynamicAFAreaSize = ( defined $$self{DynamicAFAreaSize} ? $$self{DynamicAFAreaSize} : 0 );

            my $FX = 0;            #image size 8256 x 5504
            my $DX = 1;            #image size 5392 x 3592
            my $WideScreen = 4;    #16:9 image area, image size 8256x4640
            my $OneToOne = 8;      #1:1 image area, image size 5504x5504

            my $Single = 1;
            my $Dynamic = 2;
            my $WideS = 3;
            my $WideL = 4;
            my $ThreeD = 5;
            my $Auto = 6;
            my $WideC1 = 12;

            my $DynamicS = 0;
            my $DynamicM = 1;
            my $DynamicL = 2;

            my $start = 502;           #FX, 16:9 & 1:1 formats
            my $increment = 259;       #FX & 16:9 formats

            $start = $start + 5 * $increment if $imageArea == $OneToOne;  # need to provide additional offset for the cropped horizontal pixels in 1:1 (19 vs 29 horizontal focus positions)
            $start = $start - $increment if $val < 49 and ($imageArea == $FX or $imageArea == $WideScreen);   #calculations for the left side of the frames are offset by 1 position from the right side
            $start = $start - $increment if $imageArea == $OneToOne and $afAreaMode == $Auto;

            if ($imageArea == $DX) {    # DX results are in FX coordinate system to match reporting of ($AFAreaXPosition , $AFAreaYPosition)
                $start = 636;
                $increment = 388;
                if ( $afAreaMode == $WideS ) {  #Wide S focus box width is an unusual size
                    $start = 591;
                    $increment = 393;
                }
                $start = $start - $increment if $afAreaMode == $Auto ;
            }

            my $divisor = 3.99;     #subtract .01 to ensure $val of 2n+2 rounds up
            $divisor = 4.01 if $val >= 50;        #...but round up on the right side of the frame
            $divisor = 6 if $imageArea == $DX or $imageArea == $OneToOne;

            my $roundedValOverDivisor = sprintf("%.0f", $val / $divisor);   #round to nearest int

            my $focusBoxWidth = $$self{AFAreaInitialWidth}  ;     #wider focus boxes (e.g., DynM, DynL and some Wide C1/C2) will start and end closer to the center of the frame
            $focusBoxWidth = int($focusBoxWidth * 2 / 3) if $imageArea == $DX or $imageArea == $OneToOne ;

            my $skipPositions = int($focusBoxWidth / 2);   #jump over half the width of the focus box

            my $result =  $start + $increment * ($roundedValOverDivisor + $skipPositions  - 1 ) ;

            return $result;
        "#,
        port: af_area_initial_x_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my $imageArea = $$self{ImageArea};
            my $afAreaMode = $$self{VALUE}{AFAreaMode};

            my $FX = 0;            #image size 8256 x 5504
            my $DX = 1;            #image size 5392 x 3592
            my $WideScreen = 4;    #16:9 image area, image size 8256x4640
            my $OneToOne = 8;      #1:1 image area, image size 5504x5504

            my $Single = 1;
            my $Dynamic = 2;
            my $WideS = 3;
            my $WideL = 4;
            my $ThreeD = 5;
            my $Auto = 6;
            my $WideC1 = 12;

            my $DynamicS = 0;
            my $DynamicM = 1;
            my $DynamicL = 2;

            my $start = 424;           #FX, 16:9 & 1:1 formats
            my $increment = 291;       #FX, & 16:9 formats
            $start = $start + $increment if $imageArea == $WideScreen and $val > 0;

            if ($imageArea == $DX) {    # DX results are in FX coordinate system to match reporting of ($AFAreaXPosition , $AFAreaYPosition)
                $start = 572;
                $increment = 436;
                if ( $afAreaMode == $WideS ) {  #Wide S focus box is a strange size
                    $start = 542;
                    $increment = 442;
                }
            }

            my $divisor = 6.67;
            $divisor = 10.01 if $imageArea == $DX ;   #extra .01 to ensure $val of 10*n+5 rounds down
            $divisor = 8.01 if $imageArea == $WideScreen ;

            my $roundedValOverDivisor = sprintf("%.0f", $val / $divisor);   #round to nearest int

            my $focusBoxHeight = $$self{AFAreaInitialHeight}  ;    #wider focus boxes (e.g., DynM, DynL and some Wide C1/C2) will start and end closer to the center of the frame
            $focusBoxHeight = int($focusBoxHeight * 2 / 3) if $imageArea == $DX ;

            my $skipPositions = int($focusBoxHeight / 2);   #jump over half the height of the focus box

            my $result =  $start + $increment * ($roundedValOverDivisor + $skipPositions  - 1 ) ;
            return $result;
        "#,
        port: af_area_initial_y_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            $_ = '';
            return $_ . Image::ExifTool::DecodeBits($val,
            {
                0 => 'Distance',
                1 => 'Motion',
                2 => 'Subject Detection',
            });
        ",
        port: auto_capture_criteria_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            return 'All' if $val eq 255;
            $_ = '';
            return $_ . Image::ExifTool::DecodeBits($val,
            {
                0 => 'Top Left',
                1 => 'Top Right',
                2 => 'Bottom Left',
                3 => 'Bottom Right',
                4 => 'Left',
                5 => 'Right',
                6 => 'Top Center',
                7 => 'Bottom Center',
            });
        ",
        port: motion_direction_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"my $t = ($val - 16) % 24; $t ? $val / 24  : 2 + ($val - 16) / 24",
        port: flash_shutter_speed_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$_=$val; /^[\x00-\x09]/ and $_=join("",unpack("CCCC",$_)); $_"#,
        port: maker_note_version_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$_=$val;s/^(\d{2})/$1\./;s/^0//;$_",
        port: maker_note_version_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$_=$val;s/^0 //;s/^1 (\d+)/Hi $1/;$_",
        port: iso_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$_=$val;s/^0 //;$_",
        port: iso_setting_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my ($a,$b,$c)=unpack("c3",$val); $c ? $a*($b/$c) : 0"#,
        port: signed_fraction_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my ($a,$b,$c)=unpack("C3",$val); $c ? $a*($b/$c) : 0"#,
        port: unsigned_fraction_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$_ = $val ? Image::ExifTool::DecodeBits($val,
            {
                0 => 'MF',
                1 => 'D',
                2 => 'G',
                3 => 'VR',
                4 => '1', #PH
                5 => 'FT-1', #PH/IB
                6 => 'E', #PH (electromagnetic aperture mechanism)
                7 => 'AF-P', #PH/IB
            }) : 'AF';
            # remove commas and change "D G" to just "G"
            s/,//g; s/\bD G\b/G/;
            s/ E\b// and s/^(G )?/E /;      # put "E" at the start instead of "G"
            s/ 1// and $_ = "1 $_";         # put "1" at start
            s/FT-1 // and $_ .= ' FT-1';    # put "FT-1" at end
            return $_;
        "#,
        port: lens_type_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            $_ = '';
            unless ($val & 0x87) {
                return 'Single-Frame' unless $val;
                $_ = 'Single-Frame, ';
            }
            return $_ . Image::ExifTool::DecodeBits($val,
            {
                0 => 'Continuous',
                1 => 'Delay',
                2 => 'PC Control',
                3 => 'Self-timer', #forum6281 (NC)
                4 => 'Exposure Bracketing',
                5 => $$self{Model}=~/D70\b/ ? 'Unused LE-NR Slowdown' : 'Auto ISO',
                6 => 'White-Balance Bracketing',
                7 => 'IR Control',
                8 => 'D-Lighting Bracketing', #forum6281 (NC)
                11 => 'Pre-capture', #28  Z9 pre-release burst
            });
        ",
        port: shooting_mode_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val=~s/ / x /;"$val um""#,
        port: sensor_pixel_size_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/( 0)+$//; $val",
        port: retouch_history_value_conv,
    },
    HandPort {
        site: EvalSite::Condition,
        text: r"
            if (length($$valPt) >= 0) {
                my ($dir, $file) = unpack('x6vv', $$valPt);
                my $littleEndian = ($dir >= 100 and $dir <= 999 and $file <= 9999);
                ($dir, $file) = unpack('x6nn', $$valPt);
                my $bigEndian = ($dir >= 100 and $dir <= 999 and $file <= 9999);
                return $littleEndian if $littleEndian xor $bigEndian;
            }
            return $$self{Model} =~ /^NIKON (D4S|D750|D810|D3300|D5200|D5300|D5500|D7100)$/;
        ",
        port: file_info_condition,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val =~ s/(\d{2})/$1./; $val",
        port: firmware_version_56_value_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$$self{BurstFlag} = $val; undef",
        port: burst_flag_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$$self{ShotInfoVersion} = $val; $val =~ /^\d+$/ ? $val : undef",
        port: shot_info_version_raw_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my $sign = $val < 0 ? '-' : '+';
            my $h = int(abs($val) / 60);
            sprintf("%s%.2d:%.2d", $sign, $h, abs($val)-60*$h);
        "#,
        port: time_zone_print_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            $$self{TextEncoding} = $Image::ExifTool::Nikon::nikonTextEncoding{$val} if $val;
            return $val;
        ",
        port: text_encoding_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"join ".", $val =~ /../g"#,
        port: firmware_version_51_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/\0.*//s; $val",
        port: text_to_null_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            return 'Full' if $val > 0.99;
            Image::ExifTool::Exif::PrintExposureTime($val);
        ",
        port: flash_output_print_conv,
    },
];

/// `sub { PrintAFPoints(shift, \%NAME) }` (or `\@NAME`), the PrintConvs of
/// the AFPointsUsed, AFPointsSelected and AFPointsInFocus tags.
macro_rules! print_af_points {
    ($name:ident, $var:literal) => {
        fn $name(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
            let af_points = package_var(concat!("my ", $var))?;
            print_af_points(env, &arg(args, 0), &af_points)
        }
    };
}

print_af_points!(af_points_39, "%Image::ExifTool::Nikon::afPoints39");
print_af_points!(af_points_51, "%Image::ExifTool::Nikon::afPoints51");
print_af_points!(af_points_81, "%Image::ExifTool::Nikon::afPoints81");
print_af_points!(af_points_105, "%Image::ExifTool::Nikon::afPoints105");
print_af_points!(af_points_135, "%Image::ExifTool::Nikon::afPoints135");
print_af_points!(af_points_153, "%Image::ExifTool::Nikon::afPoints153");
print_af_points!(af_points_231, "@Image::ExifTool::Nikon::afPoints231");
print_af_points!(af_points_299, "@Image::ExifTool::Nikon::afPoints299");
print_af_points!(af_points_405, "@Image::ExifTool::Nikon::afPoints405");

/// `GetAFPointGrid($val, NCOL)`: the PrimaryAFPoint `OTHER` subs, for reading.
fn grid_point<const NCOL: i64>(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    get_af_point_grid(env, &arg(args, 0), NCOL)
}

/// `sub { PrintAFPointsGrid(shift, NCOL) }`
fn grid_points<const NCOL: i64>(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    print_af_points_grid(env, &arg(args, 0), NCOL)
}

/// `PrintAFPointsLeftRight($val, NCOL)`: the FocusPositionHorizontal
/// PrintConvs.
fn left_right<const NCOL: i64>(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    print_af_points_left_right(env, &arg(args, 0), NCOL)
}

/// `PrintAFPointsUpDown($val, NROW)`: the FocusPositionVertical PrintConvs.
fn up_down<const NROW: i64>(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    print_af_points_up_down(env, &arg(args, 0), NROW)
}

/// An anonymous sub of Nikon.pm, by the line of its first statement.
const fn anon(
    line: u32,
    port: fn(&mut EvalEnv, &[Scalar]) -> Result<Scalar, PerlError>,
) -> CodePort {
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Nikon.pm", line),
        port,
    }
}

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Nikon::LensIDConv"),
        port: lens_id_conv,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Nikon::FormatString"),
        port: format_string,
    },
    anon(784, flash_firmware_other),
    anon(1709, crop_hi_speed_other),
    anon(3080, power_up_time_raw_conv),
    // AFInfo2V0100
    anon(4240, af_points_51),
    anon(4280, af_points_39),
    anon(4339, af_points_153),
    // AFInfo2V0101
    anon(4405, af_points_51),
    anon(4444, af_points_153),
    anon(4465, af_points_51),
    anon(4476, af_points_153),
    anon(4488, af_points_51),
    anon(4497, af_points_153),
    // AFInfo2V0200
    anon(4660, grid_point::<15>),
    anon(4681, grid_point::<21>),
    anon(4699, af_points_135),
    anon(4712, grid_points::<15>),
    anon(4725, grid_points::<21>),
    // AFInfo2V0300
    anon(4788, af_points_51),
    anon(4799, af_points_81),
    anon(4807, af_points_105),
    anon(4832, left_right::<19>),
    anon(4837, left_right::<21>),
    anon(4842, left_right::<29>),
    anon(4857, up_down::<11>),
    anon(4862, up_down::<13>),
    anon(4867, up_down::<17>),
    // AFInfo2V0400
    anon(4971, af_points_405),
    anon(4979, af_points_299),
    anon(4987, af_points_231),
    anon(5011, left_right::<19>),
    anon(5016, left_right::<21>),
    anon(5021, left_right::<29>),
    anon(5035, up_down::<11>),
    anon(5040, up_down::<13>),
    anon(5045, up_down::<17>),
];
