//! Ports of subs from `lib/Image/ExifTool/Pentax.pm`, in source order.

use crate::expr::port::{arg, numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{aitems, hget, package_var};

/// `PrintFilter($val, $inv, $conv)`: the name of a digital filter and its
/// settings.
pub(crate) fn print_filter(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 1).is_true() {
        return Err(PerlError::Unsupported("inverse conversion".into()));
    }
    let (val, conv) = (arg(args, 0), arg(args, 2));
    // forward conversion (reading):
    string_use(env, &val, "$val", "split")?;
    let vals = perl::split_awk(&val, 0);
    let mut vals = vals.iter().map(|v| v.to_bytes().into_owned());
    let Some(t) = vals.next() else {
        return Err(PerlError::Unsupported("an empty digital filter".into()));
    };
    let name = hget(&conv, &t);
    let mut cval = vec![if name.is_true() {
        name
    } else {
        Scalar::Str([b"Unknown (", &t[..], b")"].concat())
    }];
    let filter_settings = package_var("my %Image::ExifTool::Pentax::filterSettings")?;
    while let Some(t) = vals.next() {
        let v = vals.next();
        if !Scalar::from(&t[..]).is_true() {
            continue;
        }
        let Some(mut v) = v.map(Scalar::Str) else {
            break;
        };
        let c = hget(&filter_settings, &t);
        cval.push(Scalar::Str(if c.is_true() {
            let c = aitems(&c);
            let c1 = &c[1];
            if c1.ref_type().is_some() {
                let name = hget(c1, &v.to_bytes());
                v = if name.is_true() {
                    name
                } else {
                    Scalar::Str([b"Unknown(", &v.to_bytes()[..], b")"].concat())
                };
            } else if v.is_true() {
                numeric_use(env, &v, "$v", "sprintf")?;
                v = Scalar::Str(perl::sprintf(&c1.to_bytes(), &[v])?);
            }
            [&c[0].to_bytes()[..], b"=", &v.to_bytes()].concat()
        } else {
            [b"Unknown(", &t[..], b")=", &v.to_bytes()].concat()
        }));
    }
    Ok(Scalar::new_array(cval))
}

/// `DecodeAFPoints($val, $num, $bits, $mask, $bitVal)`: the AF points, from
/// 1, whose bits in a mask are set, or equal a value.
fn decode_af_points(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, num) = (arg(args, 0), arg(args, 1));
    let (bits, mask, bit_val) = (arg(args, 2).to_iv(), arg(args, 3), arg(args, 4));
    string_use(env, &val, "$val", "split")?;
    let mut bytes = perl::split_awk(&val, 0).into_iter();
    let Some(mut byte) = bytes.next() else {
        return Ok(Scalar::from("(none)"));
    };
    let mut i = 1; // (starts at AF point number 1)
    let mut shift = 8 - bits;
    let mut bit_list = Vec::new();
    loop {
        numeric_use(env, &byte, "$byte", "right bitshift (>>)")?;
        let set = byte.shift_right(&Scalar::Int(shift)).bit_and(&mask);
        let listed = if bit_val.is_true() {
            set.num_eq(&bit_val)
        } else {
            set.is_true()
        };
        if listed {
            bit_list.push(Scalar::Int(i));
        }
        i += 1;
        numeric_use(env, &num, "$num", "numeric gt (>)")?;
        if Scalar::Int(i).num_gt(&num) {
            break;
        }
        shift -= bits;
        if shift < 0 {
            let Some(next) = bytes.next() else {
                break;
            };
            byte = next;
            shift += 8;
        }
    }
    Ok(perl::join(&Scalar::from(","), &bit_list))
}

/// `@k3iiiAF`: the names of the K-3 III's AF points.
fn k3iii_af() -> Result<Vec<Scalar>, PerlError> {
    Ok(aitems(&package_var(
        "my @Image::ExifTool::Pentax::k3iiiAF",
    )?))
}

/// `@list ? join ',', sort @list : '(none)'`
fn sorted_or_none(list: &[Scalar]) -> Scalar {
    if list.is_empty() {
        return Scalar::from("(none)");
    }
    perl::join(&Scalar::from(","), &perl::sort_str(list))
}

/// `AFPointNamesK3III($val, $et, $match)`: the names of the AF points with a
/// true value, or one equal to `$match`. (No table passes `$match`.)
pub(crate) fn af_point_names_k3iii(
    env: &mut EvalEnv,
    args: &[Scalar],
) -> Result<Scalar, PerlError> {
    let (val, match_) = (arg(args, 0), arg(args, 1));
    string_use(env, &val, "$_[0]", "split")?;
    let names = k3iii_af()?;
    let mut pts = Vec::new();
    for (i, a) in perl::split_awk(&val, 0).iter().enumerate() {
        let selected = if match_.is_true() {
            numeric_use(env, a, "", "numeric eq (==)")?;
            numeric_use(env, &match_, "$match", "numeric eq (==)")?;
            a.num_eq(&match_)
        } else {
            a.is_true()
        };
        if selected {
            let unknown = || Scalar::from(&format!("Unknown({i})")[..]);
            pts.push(names.get(i).cloned().unwrap_or_else(unknown));
        }
    }
    Ok(sorted_or_none(&pts))
}

/// `AFPointValuesK3III($val, $et)`: the AF points with a true value, their
/// values, and the values 28 further on.
pub(crate) fn af_point_values_k3iii(
    env: &mut EvalEnv,
    args: &[Scalar],
) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "shift", "split")?;
    let mut a = perl::split_awk(&val, 0);
    let names = k3iii_af()?;
    let mut vals = Vec::new();
    for i in 0..a.len() {
        if !a[i].is_true() {
            continue;
        }
        let mut text = if let Some(name) = names.get(i) {
            [&name.to_bytes()[..], b"="].concat()
        } else if let Some(name) = names.get(i - 28) {
            [&name.to_bytes()[..], b"=/"].concat()
        } else {
            return Err(PerlError::Unsupported(
                "a K-3 III AF point without a name (Perl warns)".into(),
            ));
        };
        text.extend_from_slice(&a[i].to_bytes());
        if let Some(second) = a.get_mut(i + 28).filter(|v| v.is_true()) {
            text.push(b'/');
            text.extend_from_slice(&second.to_bytes());
            *second = Scalar::Undef;
        }
        vals.push(Scalar::Str(text));
    }
    Ok(sorted_or_none(&vals))
}

/// `AFAreasK3III($val, $et)`: the position and flags of each AF area.
pub(crate) fn af_areas_k3iii(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    if !val.is_true() {
        return Ok(Scalar::from("(none)"));
    }
    let vals = perl::split_awk(&val, 0);
    // flags bits: [mask, value, description]
    let flags = [
        (0x10, 0x10, "central"),
        (0x08, 0, "peripheral"),
        (0x04, 0x04, "in-focus"),
    ];
    let mut strs = Vec::new();
    for area in vals.chunks_exact(7) {
        numeric_use(env, &area[6], "", "bitwise and (&)")?;
        let a: Vec<&str> = flags
            .iter()
            .filter(|(mask, value, _)| area[6].to_iv() & mask == *value)
            .map(|(.., text)| *text)
            .collect();
        let mut text = [&area[2].to_bytes()[..], b",", &area[3].to_bytes()].concat();
        if !a.is_empty() {
            text.extend(format!("({})", a.join(",")).bytes());
        }
        strs.push(Scalar::Str(text));
    }
    Ok(Scalar::new_array(strs))
}

/// `PentaxEv($val)`: a Pentax hex-based EV (modulo 8) as a real number.
/// 0x00 is 0, 0x03 0.33333, 0x04 0.5, 0x05 0.66666, 0x08 1.
fn pentax_ev(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = arg(args, 0);
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    if val.bit_and(&Scalar::Int(1)).is_true() {
        let sign = Scalar::Int(if val.num_lt(&Scalar::Int(0)) { -1 } else { 1 });
        let frac = val.mul(&sign).bit_and(&Scalar::Int(7));
        let third = |n: i64| -> Result<Scalar, PerlError> {
            let n = Scalar::Int(n).div(&Scalar::Int(3))?;
            Ok(sign.mul(&n.sub(&frac)))
        };
        if frac.num_eq(&Scalar::Int(3)) {
            val = val.add(&third(8)?);
        } else if frac.num_eq(&Scalar::Int(5)) {
            val = val.add(&third(16)?);
        }
    }
    numeric_use(env, &val, "$val", "division (/)")?;
    val.div(&Scalar::Int(8))
}

/// `CryptShutterCount($val, $et)`: the shutter count, which the camera
/// encrypts with the date and time.
pub(crate) fn crypt_shutter_count(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let date = env.reader.member(b"PentaxDate").unwrap_or_default();
    let time = env.reader.member(b"PentaxTime").unwrap_or_default();
    // Pentax Date and Time values are used in the encryption
    if !(date.is_true()
        && time.is_true()
        && date.to_bytes().len() == 4
        && time.to_bytes().len() >= 3)
    {
        return Ok(Scalar::Undef);
    }
    // get Date and Time as integers (after padding Time with a null byte)
    let date = perl::unpack_scalar(b"N", &date.to_bytes())?;
    let time = perl::unpack_scalar(b"N", &[&time.to_bytes()[..], b"\0"].concat())?;
    numeric_use(env, &val, "$val", "bitwise xor (^)")?;
    let time = Scalar::Int(0xffff_ffff).sub(&time);
    Ok(val.bit_xor(&date).bit_xor(&time))
}

/// The Pentax.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[
    Helper {
        name: "Image::ExifTool::Pentax::DecodeAFPoints",
        port: decode_af_points,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Pentax::PentaxEv",
        port: pentax_ev,
        takes_reader: false,
        one_value: true,
    },
];
