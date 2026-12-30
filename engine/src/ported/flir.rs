//! Hand-ported table code from FLIR.pm's tables, in source order.

use crate::exiftool::{convert_unix_time, do_unpack_std, time_zone_string};
use crate::expr::port::{numeric_use, reader_call, string_use, subst_literal, tr_one};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::regex;

use super::exif::{get, put, subst_val};

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// FFF EmbeddedAudioFile RawConv: the value from its RIFF header.
fn embedded_audio_file(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    if subst_literal(
        env,
        &mut val,
        "$val",
        br"^.{0,16}?RIFF",
        "s",
        false,
        b"RIFF",
    )? > 0
    {
        put(env, "val", val.clone());
        return Ok(Scalar::new_scalar_ref(val));
    }
    let msg = Scalar::from("Unknown EmbeddedAudioFile format");
    reader_call(env, "Image::ExifTool::Warn", &[msg])?;
    Ok(Scalar::Undef)
}

/// RawData RawDataByteOrder RawConv, and those of the other tables' byte
/// orders: `ToggleByteOrder() if $val >= 0x0100; undef`.
fn check_byte_order(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric ge (>=)")?;
    if val.num_cmp(&Scalar::Int(0x100)).is_some_and(|o| o.is_ge()) {
        let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
        let other = if order.to_bytes().as_ref() == b"II" {
            "MM"
        } else {
            "II"
        };
        reader_call(env, "Image::ExifTool::SetByteOrder", &[Scalar::from(other)])?;
    }
    Ok(Scalar::Undef)
}

/// RawData RawThermalImage RawConv: a copy of the image GetImageType stored.
fn raw_thermal_image(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let image = env.reader.member(b"RawThermalImage").unwrap_or_default();
    Ok(Scalar::new_scalar_ref(image))
}

/// GainDeadData, CoarseData and PaintData image RawConv: a reference to a
/// reference to the image GetImageType stored in member `name`.
fn image_reference(env: &mut EvalEnv, name: &[u8]) -> Result<Scalar, PerlError> {
    let image = env.reader.member(name).unwrap_or_default();
    Ok(Scalar::new_scalar_ref(Scalar::new_scalar_ref(image)))
}

/// CameraInfo DateTimeOriginal RawConv: seconds, milliseconds and time zone.
fn date_time_original(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if val.to_bytes().len() < 10 {
        return unsupported("a short FLIR DateTimeOriginal (Perl warns)");
    }
    let val = Scalar::new_scalar_ref(val);
    let tm = do_unpack_std(env, b'L', &val, &Scalar::Int(0))?;
    let ss = do_unpack_std(env, b'L', &val, &Scalar::Int(4))?;
    let ss = ss.bit_and(&Scalar::Int(0xffff));
    // Get16s(\$val, 8)
    let tz = do_unpack_std(env, b'S', &val, &Scalar::Int(8))?.to_iv() as u16 as i16;
    let time = tm.sub(&Scalar::Int(i64::from(tz) * 60));
    let date = convert_unix_time(env, &time, &Scalar::Undef, &Scalar::Undef)?;
    let ms = Scalar::Str(perl::sprintf(b".%.3d", &[ss])?);
    let zone = time_zone_string(env, &Scalar::Int(-i64::from(tz)), None)?;
    Ok(date.concat(&ms).concat(&zone))
}

/// PaletteInfo PaletteFileName and PaletteName RawConv: the text before the
/// first null, unless it isn't printable.
fn palette_name(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = subst_val(env, br"\0.*", false, b"")?;
    string_use(env, &val, "$val", "pattern match (m//)")?;
    if regex::is_match_at(br"^[\x20-\x7e]{3,31}$", "", &val.to_bytes())? {
        Ok(val)
    } else {
        Ok(Scalar::Undef)
    }
}

/// ParamInfo DateTimeGenerated ValueConv: `$val =~ tr/-/:/; $val`.
fn date_time_generated(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b'-', b':')?;
    put(env, "val", val.clone());
    Ok(val)
}

/// MeterLink's ReadingNValue ValueConv: Kelvin to Celsius, and kg/kg to g/kg.
fn meter_reading(env: &mut EvalEnv, n: &str) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let member = |env: &mut EvalEnv, name: &str| {
        let name = format!("Reading{n}{name}").into_bytes();
        env.reader.member(&name).unwrap_or_default()
    };
    let units = member(env, "Units");
    numeric_use(env, &units, "", "numeric eq (==)")?;
    if units.num_eq(&Scalar::Int(0x0d)) {
        let description = member(env, "Description");
        numeric_use(env, &description, "", "numeric ne (!=)")?;
        if !description.num_eq(&Scalar::Int(11)) {
            numeric_use(env, &val, "$val", "subtraction (-)")?;
            return Ok(val.sub(&Scalar::Float(273.15)));
        }
    }
    if units.num_eq(&Scalar::Int(0x24)) {
        numeric_use(env, &val, "$val", "multiplication (*)")?;
        let val = val.mul(&Scalar::Int(1000));
        put(env, "val", val.clone());
        return Ok(val);
    }
    Ok(val)
}

/// UserData Units RawConv: a list of null-separated strings.
fn units(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let val = val.to_bytes();
    let Some(text) = val.get(20..) else {
        return unsupported("short FLIR Units (Perl warns)");
    };
    let list = regex::split(br"\0", "", &Scalar::from(text), 0)?;
    Ok(Scalar::new_array(list))
}

/// GPS_UUID GPSAltitude PrintConv: metres to two decimal places.
fn gps_altitude(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "multiplication (*)")?;
    let cm = val.mul(&Scalar::Int(100)).add(&Scalar::Float(0.5)).int();
    let val = cm.div(&Scalar::Int(100))?;
    put(env, "val", val.clone());
    Ok(val.concat(&Scalar::from(" m")))
}

/// The ReadingNValue ValueConv of MeterLink's Nth reading.
macro_rules! meter_reading {
    ($n:literal) => {
        HandPort {
            site: EvalSite::ValueConv,
            text: concat!(
                "\n            return $val - 273.15 if $$self{Reading",
                $n,
                "Units} == 0x0d and $$self{Reading",
                $n,
                "Description} != 11;\n            return $val *= 1000 if $$self{Reading",
                $n,
                "Units} == 0x24;\n            return $val;\n        "
            ),
            port: |env| meter_reading(env, $n),
        }
    };
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return \$val if $val =~ s/^.{0,16}?RIFF/RIFF/s;
            $self->Warn('Unknown EmbeddedAudioFile format');
            return undef;
        ",
        port: embedded_audio_file,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "ToggleByteOrder() if $val >= 0x0100; undef",
        port: check_byte_order,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"my $copy = $$self{RawThermalImage}; \$copy",
        port: raw_thermal_image,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"my $copy = \$$self{GainDeadMapImage}; \$copy",
        port: |env| image_reference(env, b"GainDeadMapImage"),
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"my $copy = \$$self{CoarseMapImage}; \$copy",
        port: |env| image_reference(env, b"CoarseMapImage"),
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"my $copy = \$$self{PaintImage}; \$copy",
        port: |env| image_reference(env, b"PaintImage"),
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            my $tm = Get32u(\$val, 0);
            my $ss = Get32u(\$val, 4) & 0xffff;
            my $tz = Get16s(\$val, 8);
            ConvertUnixTime($tm - $tz * 60) . sprintf('.%.3d', $ss) . TimeZoneString(-$tz);
        ",
        port: date_time_original,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            $val =~ s/\0.*//;
            $val =~ /^[\x20-\x7e]{3,31}$/ ? $val : undef;
        ",
        port: palette_name,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ tr/-/:/; $val",
        port: date_time_generated,
    },
    meter_reading!("1"),
    meter_reading!("2"),
    meter_reading!("3"),
    meter_reading!("4"),
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"my @a = split "\0", substr($val, 20); \@a"#,
        port: units,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val=int($val*100+0.5)/100;"$val m""#,
        port: gps_altitude,
    },
];
