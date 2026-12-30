//! Ports of subs from `lib/Image/ExifTool/GeoTiff.pm`, in source order.

use crate::exiftool::{
    delete_tag, format_size, found_tag, get_int, get_tag_info, get_tag_table, get_value,
    options_get, read_value, warn,
};
use crate::expr::port::substitute;
use crate::expr::Context;
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, package_var, same_ref, ExifTool};

/// `$et->GetValue($tag, 'ValueConv')`
fn value_of(et: &mut ExifTool, tag: &[u8]) -> Result<Scalar, PerlError> {
    let mut values = get_value(et, tag, Some(b"ValueConv"), Context::Scalar)?;
    Ok(values.pop().unwrap_or_default())
}

/// The bytes a reference to binary data holds.
fn data_of(value: &Scalar) -> Result<Option<Vec<u8>>, PerlError> {
    match value {
        Scalar::ScalarRef(data) => Ok(Some(data.borrow().to_bytes().into_owned())),
        Scalar::Undef => Ok(None),
        _ => Err(PerlError::Unsupported(
            "GeoTiff parameters that aren't binary data".into(),
        )),
    }
}

/// `ProcessGeoTiff($et)`: read the keys of the GeoTiff directory that
/// ProcessExif stored.
pub(crate) fn process_geo_tiff(et: &mut ExifTool) -> Result<(), PerlError> {
    let dir_ref = value_of(et, b"GeoTiffDirectory")?;
    if !dir_ref.is_true() {
        return Ok(());
    }

    // avoid re-processing if another EXIF directory is found
    let done = et.member(b"DidGeoTiff");
    if done.is_true() && same_ref(&done, &dir_ref) {
        return Ok(());
    }
    et.set_member(b"DidGeoTiff", dir_ref.clone());

    let dir_data = data_of(&dir_ref)?.expect("a true value");
    let double_data = data_of(&value_of(et, b"GeoTiffDoubleParams")?)?;
    let ascii_data = data_of(&value_of(et, b"GeoTiffAsciiParams")?)?;

    let dir_len = dir_data.len() as i64;
    if dir_len >= 8 && dir_len >= 8 * (get_int(et, &dir_data, 6, 2)? + 1) {
        let version = get_int(et, &dir_data, 0, 2)?;
        let revision = get_int(et, &dir_data, 2, 2)?;
        let minor_rev = get_int(et, &dir_data, 4, 2)?;
        let num_entries = get_int(et, &dir_data, 6, 2)?;

        // generate version number tag (not a real GeoTiff tag)
        let table = get_tag_table(b"Image::ExifTool::GeoTiff::Main")?.expect("GeoTiff::Main");
        if let Some(info) = get_tag_info(et, &table, b"1", None)?.info() {
            let version = Scalar::from(&format!("{version}.{revision}.{minor_rev}")[..]);
            found_tag(et, info, version, &[])?;
        }

        let formats = package_var("my %Image::ExifTool::GeoTiff::geoTiffFormat")?;
        for i in 0..num_entries {
            let pt = 8 * (i + 1);
            let tag = get_int(et, &dir_data, pt, 2)?;
            let Some(info) = get_tag_info(et, &table, tag.to_string().as_bytes(), None)?
                .info()
                .cloned()
            else {
                continue;
            };
            let loc = get_int(et, &dir_data, pt + 2, 2)?;
            let mut count = get_int(et, &dir_data, pt + 4, 2)?;
            let mut offset = get_int(et, &dir_data, pt + 6, 2)?;
            let name = hget(&info, b"Name");
            let name = String::from_utf8_lossy(&name.to_bytes()).into_owned();
            let format = hget(&formats, loc.to_string().as_bytes());
            let format = format.to_bytes();
            let data = match &format[..] {
                b"" => {
                    let msg = format!("Unknown GeoTiff location ({loc}) for {name}");
                    warn(et, msg.as_bytes(), 0)?;
                    continue;
                }
                // in the double parms
                b"double" => double_data.as_ref(),
                // in the ASCII parms
                b"string" => ascii_data.as_ref(),
                // in the GeoTiffDirectory data
                _ => {
                    if loc == 0 {
                        // is value is stored in offset?
                        count = 1; // (implied by location of 0)
                        offset = (pt + 6) / 2; // offset of the "offset" value
                    }
                    Some(&dir_data)
                }
            };
            let size = format_size(&format).expect("a format of %geoTiffFormat");
            let Some(data) = data.filter(|d| d.len() as i64 >= size * (offset + count)) else {
                let format = String::from_utf8_lossy(&format);
                let msg = format!("Missing {format} data for {name}");
                warn(et, msg.as_bytes(), 0)?;
                continue;
            };
            offset *= size;
            let rest = data.len() as i64 - offset;
            let mut val = read_value(et, data, offset, &format, Some(count), Some(rest), false)?.0;
            // remove trailing terminator (NULL or '|') from string value
            if &format[..] == b"string" {
                let (text, _) =
                    substitute(br"(\0|\|)$", "", false, &val.to_bytes(), &mut |_, _| {
                        Ok(Vec::new())
                    })?;
                val = Scalar::Str(text);
            }
            found_tag(et, &info, val, &[])?;
        }
    } else {
        warn(et, b"Bad GeoTIFF directory", 0)?;
    }
    // extract block tags only if requested
    if !options_get(et, "RequestAll").is_true() {
        for tag in [
            &b"GeoTiffDirectory"[..],
            b"GeoTiffDoubleParams",
            b"GeoTiffAsciiParams",
        ] {
            if !hget(&et.member(b"REQ_TAG_LOOKUP"), &tag.to_ascii_lowercase()).is_true() {
                delete_tag(et, tag);
            }
        }
    }
    Ok(())
}
