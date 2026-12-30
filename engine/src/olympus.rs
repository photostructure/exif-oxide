//! Ports of subs from `lib/Image/ExifTool/Olympus.pm`, in source order.

use crate::exiftool::process_tiff;
use crate::expr::port::{arg, group, numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{DirInfo, ExifTool};
use crate::regex;

/// Olympus.pm `ExtenderStatus($extender, $lensType, $maxAperture)`: whether
/// the extender (EX-25/EC-14) was really attached. 0=not attached,
/// 1=attached, 2=could have been removed.
fn extender_status(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (extender, lens_type, max_aperture) = (arg(args, 0), arg(args, 1), arg(args, 2));
    string_use(env, &extender, "$extender", "split")?;
    let info = perl::split_awk(&extender, 0);
    // validate that extender identifier is reasonable
    if info.len() < 2 {
        return Ok(Scalar::Int(0));
    }
    let id = info[1].to_bytes();
    if id.len() > 8 || !id.iter().all(u8::is_ascii_hexdigit) {
        // (Perl warns about an illegal digit or a large number)
        return Err(PerlError::Unsupported(
            "hex of an extender ID that isn't up to 8 hex digits".into(),
        ));
    }
    if !perl::hex(&info[1]).is_true() {
        return Ok(Scalar::Int(0));
    }
    // if it's not an EC-14 (id '0 04') then assume it was really attached
    // (other extenders don't seem to affect the reported max aperture)
    if [&info[0].to_bytes()[..], b" ", &id].concat() != b"0 04" {
        return Ok(Scalar::Int(1));
    }
    // get the maximum aperture for this lens (in $1)
    string_use(env, &lens_type, "$lensType", "pattern match (m//)")?;
    let lens = lens_type.to_bytes();
    let Some(m) = regex::find_at(br" F(\d+(\.\d+)?)", "", &lens, 0)? else {
        return Ok(Scalar::Int(1));
    };
    // If the maximum aperture at the maximum focal length is greater than the
    // known max/max aperture of the lens, then the extender must be attached
    numeric_use(env, &max_aperture, "$maxAperture", "subtraction (-)")?;
    let over = max_aperture.sub(&group(&lens, &m, 1));
    Ok(Scalar::Int(if over.num_gt(&Scalar::Float(0.2)) {
        1
    } else {
        2
    }))
}

/// Olympus.pm `PrintAFAreas($val)`: the AF areas in a string of integers,
/// each as the corners packed in its four bytes.
fn print_af_areas(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$val", "split")?;
    let af_point_names: [(i64, &str); 3] = [
        (0x36794285, "Left"),
        (0x79798585, "Center"),
        (0xBD79C985, "Right"),
    ];
    let mut out = Vec::new();
    for pt in perl::split_awk(&val, 0) {
        if !pt.is_true() {
            continue;
        }
        if !out.is_empty() {
            out.extend(b", ");
        }
        for (point, name) in af_point_names {
            if pt.to_bytes().as_ref() == point.to_string().as_bytes() {
                out.extend(name.as_bytes());
                out.push(b' ');
            }
        }
        numeric_use(env, &pt, "$pt", "pack")?;
        let c = perl::pack(b"N", &[pt])?;
        out.extend(format!("({},{})-({},{})", c[0], c[1], c[2], c[3]).as_bytes());
    }
    if out.is_empty() {
        out.extend(b"none");
    }
    Ok(Scalar::Str(out))
}

/// `ProcessORF($et, $dirInfo)`. Returns 1 if this looked like a valid ORF
/// file, 0 otherwise.
pub(crate) fn process_orf(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    process_tiff(et, dir_info, None)
}

/// The Olympus.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[
    Helper {
        name: "Image::ExifTool::Olympus::ExtenderStatus",
        port: extender_status,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Olympus::PrintAFAreas",
        port: print_af_areas,
        takes_reader: false,
        one_value: true,
    },
];
