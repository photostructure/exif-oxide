//! Ports of subs from `lib/Image/ExifTool/Apple.pm`, in source order.

use crate::exiftool::{options_get, require_module};
use crate::perl::{PerlError, Scalar};
use crate::plist::process_binary_plist;
use crate::reader::{new_data_pt, DirInfo, ExifTool};
use crate::xmpstruct::serialize_struct;

/// `ConvertPLIST($val, $et)`: the value a binary property list holds, undef if
/// it isn't one.
pub(crate) fn convert_plist(et: &mut ExifTool, val: &Scalar) -> Result<Scalar, PerlError> {
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(val.to_bytes().into_owned())),
        ..DirInfo::default()
    };
    let old_order = (et.byte_order, et.byte_order_set);
    process_binary_plist(et, &mut dir_info, None)?;
    let mut val = dir_info.value.unwrap_or_default();
    if val.ref_type() == Some("HASH") && !options_get(et, "Struct").is_true() {
        // require 'Image/ExifTool/XMPStruct.pl'; (which uses XMP.pm)
        require_module("Image::ExifTool::XMP")?;
        val = Scalar::Str(serialize_struct(&val, None)?);
    }
    (et.byte_order, et.byte_order_set) = old_order;
    Ok(val)
}
