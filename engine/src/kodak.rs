//! Ports of subs from `lib/Image/ExifTool/Kodak.pm`, in source order.

use crate::exif::process_exif;
use crate::exiftool::{
    add_tag_to_table, found_tag, get_tag_info, handle_tag, set_byte_order, substr_bytes, warn,
    Found, HandleParms,
};
use crate::expr::port::{arg, group, numeric_use, substitute};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};
use crate::regex;

/// `CalculateRGBLevels(@val)`: the RGB levels from KodakIFD:WhiteBalance,
/// WB_RGBMul0-3, WB_RGBCoeffs0-3, and KodakIFD:ColorTemperature and
/// Kodak:WB_RGBLevels if they exist, or undef.
fn calculate_rgb_levels(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 10).is_true() {
        return Ok(Scalar::Undef); // use existing software levels if they exist
    }
    let wbi = arg(args, 0);
    numeric_use(env, &wbi, "$wbi", "numeric lt (<)")?;
    if wbi.num_lt(&Scalar::Int(0)) || wbi.num_gt(&Scalar::Int(3)) {
        return Ok(Scalar::Undef);
    }
    let wbi = wbi.to_iv() as usize;
    let mul = perl::split_awk(&arg(args, wbi + 1), 13); // (only use the first 12 coeffs)
    let Scalar::ScalarRef(coefs) = arg(args, wbi + 5) else {
        return Err(PerlError::Unsupported(
            "WB_RGBCoeffs that isn't Binary data (Perl dies)".into(),
        ));
    };
    let coefs = perl::split_awk(&coefs.borrow(), 0);
    let mut temp = arg(args, 9);
    if !temp.is_true() {
        temp = Scalar::Int(6500);
    }
    numeric_use(env, &temp, "", "division (/)")?;
    let wbtemp100 = temp.div(&Scalar::Int(100))?;
    if mul.len() < 3 || coefs.len() < 12 {
        return Ok(Scalar::Undef);
    }
    let mut cam_mul = Vec::new();
    for (mul, coefs) in mul.iter().take(3).zip(coefs.chunks_exact(4)) {
        let mut num = Scalar::Int(0);
        for (i, coef) in coefs.iter().enumerate() {
            numeric_use(env, coef, "", "multiplication (*)")?;
            num = num.add(&coef.mul(&wbtemp100.pow(&Scalar::Int(i as i64))));
        }
        numeric_use(env, mul, "", "multiplication (*)")?;
        cam_mul.push(Scalar::Int(2048).div(&num.mul(mul))?);
    }
    Ok(perl::join(&Scalar::from(" "), &cam_mul))
}

/// `ProcessKodakText($et, $dirInfo, $tagTablePtr)`: the textual TextualInfo,
/// lines of "name: value".
pub(crate) fn process_kodak_text(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data.len() as i64 - dir_start,
    };
    let mut data = substr_bytes(&data, dir_start, dir_len);
    // truncate at null if it exists
    if let Some(end) = data.iter().position(|b| *b == 0) {
        data.truncate(end);
    }
    let mut other = Vec::new();
    let mut success = 0;
    for line in data.split(|b| matches!(b, b'\n' | b'\r')) {
        if let Some(m) = regex::find_at(br"(.*?):\s*(.*)", "", line, 0)? {
            let (tag, val) = (group(line, &m, 1), group(line, &m, 2));
            let tag = tag.to_bytes();
            let tag_info = if hget(table, &tag).is_true() {
                match get_tag_info(et, table, &tag, None)? {
                    Found::Info(info) => Some(info),
                    _ => None,
                }
            } else {
                let mut tag_info = PerlHash::new();
                tag_info.insert(b"Name".to_vec(), Scalar::Str(kodak_tag_name(&tag)?));
                let tag_info = Scalar::new_hash(tag_info);
                Some(add_tag_to_table(table, &tag, tag_info, false)?)
            };
            let parms = HandleParms {
                tag_info,
                ..HandleParms::default()
            };
            handle_tag(et, table, &tag, Some(val), parms)?;
            success = 1;
        } else if let Some(m) = regex::find_at(br"^\s*(\S.*?)\s*$", "", line, 0)? {
            // strip off leading/trailing white space and ignore blank lines
            other.push(group(line, &m, 1));
        }
    }
    if success == 0 {
        warn(et, b"Can't parse Kodak TextualInfo data", 1)?;
    } else if !other.is_empty() {
        let Found::Info(tag_info) = get_tag_info(et, table, b"_other_info", None)? else {
            unreachable!("Kodak::TextualInfo has _other_info");
        };
        found_tag(et, &tag_info, Scalar::new_array(other), &[])?;
    }
    Ok(success)
}

/// ProcessKodakText's name for a tag that isn't in the table.
fn kodak_tag_name(tag: &[u8]) -> Result<Vec<u8>, PerlError> {
    let pair = |separator: &'static [u8]| {
        move |s: &[u8], m: &perl::Match| {
            let second = group(s, m, 2).to_bytes().to_ascii_uppercase();
            Ok([&group(s, m, 1).to_bytes()[..], separator, &second].concat())
        }
    };
    let (name, _) = substitute(br"([A-Z])\s+([A-Za-z])", "", true, tag, &mut pair(b"_"))?;
    let camel = br"([a-z])\s+([A-Za-z0-9])";
    let (name, _) = substitute(camel, "", true, &name, &mut pair(b""))?;
    let (name, _) = substitute(br"\s+", "", true, &name, &mut |_, _| Ok(Vec::new()))?;
    // delete remaining invalid characters
    let (name, _) = substitute(br"[^-\w]+", "", true, &name, &mut |_, _| Ok(Vec::new()))?;
    if name.is_empty() || name == b"0" {
        return Ok(b"NoName".to_vec());
    }
    Ok(name)
}

/// `ProcessKodakIFD($et, $dirInfo, $tagTablePtr)`: an IFD after a byte order
/// mark.
pub(crate) fn process_kodak_ifd(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let dir_start = dir_info.dir_start.unwrap_or(0);
    if dir_start <= 0 || dir_start + 2 > dir_info.data_len.expect("DataLen") {
        return Ok(1);
    }
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let byte_order = substr_bytes(&data_pt.borrow(), dir_start, 2);
    if !set_byte_order(et, &byte_order) {
        let name = dir_info.name.clone().expect("Name");
        warn(
            et,
            &[b"Invalid Kodak ", &name[..], b" directory"].concat(),
            0,
        )?;
        return Ok(1);
    }
    dir_info.dir_start = Some(dir_start + 2); // skip byte order mark
    dir_info.dir_len = Some(dir_info.dir_len.expect("DirLen") - 2);
    process_exif(et, dir_info, table)
}

/// The Kodak.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::Kodak::CalculateRGBLevels",
    port: calculate_rgb_levels,
    takes_reader: false,
    one_value: true,
}];
