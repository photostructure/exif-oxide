//! Ports of subs from `lib/Image/ExifTool/MPF.pm`, in source order. The
//! APP2 "MPF" segment of a JPEG is an EXIF-format IFD (Exif.pm's
//! ProcessExif reads MPF::Main); its MPImageList entry is read by
//! ProcessMPImageList, and the MPImage Composite tag's RawConv calls
//! ExtractMPImages.

use crate::exiftool::{
    add_tag_to_table, found_tag, get_group_list, get_value, options_set, process_binary_data,
};
use crate::expr::Context;
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{hget, package_var, DirInfo, ExifTool};

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `$et->GetValue($tag, 'ValueConv')` in scalar context.
fn value_conv(et: &mut ExifTool, tag: &[u8]) -> Result<Scalar, PerlError> {
    Ok(get_value(et, tag, Some(b"ValueConv"), Context::Scalar)?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// MPF.pm `ExtractMPImages`: extract every MP image the MPF segment points
/// to, the first "Large Thumbnail" as PreviewImage and the others as
/// MPImage1, MPImage2, .... Returns undef (the Composite tag's RawConv
/// value, so MPImage itself is never stored).
pub fn extract_mp_images(et: &mut ExifTool) -> Result<Scalar, PerlError> {
    let ee = et.option("ExtractEmbedded");
    let save_binary = et.option("Binary");
    let mut did_preview = false;
    let mut xtra: Option<String> = None;

    let mut i = 1;
    // for ($i=1; $xtra or not defined $xtra; ++$i)
    while xtra.as_deref().is_none_or(|x| !x.is_empty()) {
        // run through MP images in the same order they were extracted
        let copy_key = format!("MPImageStart ({i})");
        let x = if hget(&et.member_hash(b"VALUE"), copy_key.as_bytes()).is_defined() {
            format!(" ({i})")
        } else {
            String::new()
        };
        xtra = Some(x.clone());
        let off = value_conv(et, format!("MPImageStart{x}").as_bytes())?;
        let len = value_conv(et, format!("MPImageLength{x}").as_bytes())?;
        if off.is_true() && len.is_true() {
            let type_ = value_conv(et, format!("MPImageType{x}").as_bytes())?;
            let mut tag = format!("MPImage{i}");
            // store first "Large Thumbnail" as a PreviewImage
            if !did_preview
                && type_.is_true()
                && type_
                    .bit_and(&Scalar::Int(0x0f0000))
                    .num_eq(&Scalar::Int(0x010000))
            {
                tag = "PreviewImage".to_owned();
                did_preview = true;
            }
            if ee.is_true() {
                options_set(et, "Binary", Scalar::Int(1))?;
            }
            let val = crate::exif::extract_image(et, &off, &len, Some(tag.as_bytes()))?;
            if ee.is_true() {
                options_set(et, "Binary", save_binary.clone())?;
            }
            if val.is_defined() {
                let extra = package_var("%Image::ExifTool::Extra")?;
                if !hget(&extra, tag.as_bytes()).is_true() {
                    let mut groups = PerlHash::new();
                    groups.insert(b"0".to_vec(), Scalar::from("Composite"));
                    groups.insert(b"1".to_vec(), Scalar::from("Composite"));
                    groups.insert(b"2".to_vec(), Scalar::from("Preview"));
                    let mut info = PerlHash::new();
                    info.insert(b"Name".to_vec(), Scalar::from(tag.as_str()));
                    info.insert(b"Groups".to_vec(), Scalar::new_hash(groups));
                    add_tag_to_table(&extra, tag.as_bytes(), Scalar::new_hash(info), false)?;
                }
                let grps = get_group_list(et, format!("MPImageStart{x}").as_bytes())?;
                found_tag(et, &Scalar::from(tag.as_str()), val, &grps)?;
                // extract information from MP images if ExtractEmbedded option used
                if ee.is_true() {
                    return unsupported("ExtractEmbedded option (ExtractInfo of an MP image)");
                }
            }
        }
        i += 1;
    }
    Ok(Scalar::Undef)
}

/// MPF.pm `ProcessMPImageList`: read each 16-byte MP Entry with
/// ProcessBinaryData, numbering the family 1 groups MPImage1, MPImage2, ....
/// Returns the last entry's result.
pub fn process_mp_image_list(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    // int($$dirInfo{DirLen} / 16) (16 bytes per MP Entry)
    let num = dir_info.dir_len.unwrap_or(0) / 16;
    dir_info.dir_len = Some(16);
    let mut success = None;
    let old_g1 = et.member(b"SET_GROUP1");
    for i in 0..num {
        et.set_member(b"SET_GROUP1", Scalar::from(format!("+{}", i + 1).as_str()));
        success = Some(process_binary_data(et, dir_info, table)?);
        dir_info.dir_start = Some(dir_info.dir_start.unwrap_or(0) + 16);
    }
    et.set_member(b"SET_GROUP1", old_g1);
    // (no entries leaves $success undef, which the caller tests for truth)
    Ok(success.unwrap_or(0))
}
