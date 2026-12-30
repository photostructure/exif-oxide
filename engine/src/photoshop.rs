//! Ports of subs from `lib/Image/ExifTool/Photoshop.pm`, in source order.
//! Only the subs the read path reaches are here: the APP13 segment of a JPEG
//! and the Photoshop IFD0 tag of a TIFF hold Photoshop image resource
//! blocks, which ProcessPhotoshop walks.

use crate::exiftool::{
    get16u, get32u, get8u, get_tag_info, get_tag_table, handle_tag, metadata_path, set_byte_order,
    substr_bytes, warn, Found, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::reader::{hdelete, hget, hset, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `$Image::ExifTool::MWG::strict`: undef until MWG::Load sets it. Loading
/// MWG.pm for its XMP tables doesn't call that sub, and the requests that do
/// (`-use MWG`, an MWG tag) are Unsupported, so it is never true here.
const MWG_STRICT: bool = false;

/// Photoshop.pm `ProcessPhotoshop`: read Photoshop image resource blocks.
/// Returns 1 if any block was read (`$success`).
pub fn process_photoshop(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    // (an undef DirStart or DirLen numifies to 0)
    let mut pos = dir_info.dir_start.unwrap_or(0);
    let dir_end = pos + dir_info.dir_len.unwrap_or(0);
    let verbose = et.option("Verbose");
    let mut success = 0;

    // ignore non-standard XMP while in strict MWG compatibility mode
    if (MWG_STRICT || et.option("Validate").is_true())
        && regex::is_match_at(
            b"^(JPEG|TIFF|PSD)$",
            "",
            &et.member(b"FILE_TYPE").to_bytes(),
        )?
    {
        let path = metadata_path(et);
        if !regex::is_match_at(
            b"^(JPEG-APP13-Photoshop|TIFF-IFD0-Photoshop|PSD)$",
            "",
            &path,
        )? {
            let mut msg = if MWG_STRICT {
                b"Ignored non-standard Photoshop at ".to_vec()
            } else {
                b"Non-standard Photoshop at ".to_vec()
            };
            msg.extend_from_slice(&path);
            if MWG_STRICT {
                warn(et, &msg, 0)?;
                return Ok(1);
            } else {
                warn(et, &msg, 1)?;
            }
        }
    }
    if et.member(b"FILE_TYPE").to_bytes().as_ref() == b"JPEG"
        && dir_info.parent.as_deref() != Some(b"APP13".as_slice())
    {
        // lower priority of all these tags
        hset(&et.member_hash(b"LOW_PRIORITY_DIR"), b"*", Scalar::Int(1));
    }
    set_byte_order(et, b"MM"); // Photoshop is always big-endian
    if verbose.is_true() {
        return unsupported("Verbose option (VerboseDir)");
    }

    // scan through resource blocks:
    // Format: 0) Type, 4 bytes - '8BIM' (or the rare 'PHUT', 'DCSR', 'AgHg' or 'MeSa')
    //         1) TagID,2 bytes
    //         2) Name, pascal string padded to even no. bytes
    //         3) Size, 4 bytes - N
    //         4) Data, N bytes
    while pos + 8 < dir_end {
        let type_ = substr_bytes(&data, pos, 4);
        let tt_ptr = if type_ == b"8BIM" {
            table.clone()
        } else if regex::is_match_at(b"^(PHUT|DCSR|AgHg|MeSa)$", "", &type_)? {
            // (PHUT~ImageReady, MeSa~PhotoDeluxe)
            get_tag_table(b"Image::ExifTool::Photoshop::Unknown")?
                .expect("Photoshop::Unknown is a Photoshop.pm table")
        } else {
            // $type =~ s/([^\w])/sprintf("\\x%.2x",ord($1))/ge;
            let (shown, _) = regex::replace_all(b"([^\\w])", "", &type_, |s, m| {
                Ok(format!("\\x{:02x}", s[m.start]).into_bytes())
            })?;
            let mut msg = b"Bad Photoshop IRB resource \"".to_vec();
            msg.extend_from_slice(&shown);
            msg.push(b'"');
            warn(et, &msg, 0)?;
            break;
        };
        let tag = get16u(et, &data, pos + 4)?.to_bytes().into_owned();
        pos += 6; // point to start of name
        let name_len = get8u(&data, pos)?.to_iv();
        pos += 1;
        let name_pos = pos;
        // skip resource block name (pascal string, padded to an even # of bytes)
        pos += name_len;
        if name_len & 0x01 == 0 {
            pos += 1;
        }
        if pos + 4 > dir_end {
            warn(et, b"Bad Photoshop resource block", 0)?;
            break;
        }
        let mut size = get32u(et, &data, pos)?.to_iv();
        pos += 4;
        if size + pos > dir_end {
            warn(
                et,
                format!("Bad Photoshop resource data size {size}").as_bytes(),
                0,
            )?;
            break;
        }
        success = 1;
        // ($extra, the resource name for the verbose output, is read only by
        //  VerboseInfo, and Verbose is Unsupported above)
        let name = if name_len != 0 {
            substr_bytes(&data, name_pos, name_len)
        } else {
            Vec::new()
        };
        let tag_info = get_tag_info(et, &tt_ptr, &tag, None)?;
        // append resource name to value if requested (braced by "/#...#/")
        let mut val = None;
        if let Found::Info(info) = &tag_info {
            let set_name = hget(info, b"SetResourceName");
            if set_name.is_defined()
                && set_name.to_bytes().as_ref() == b"1"
                && !regex::is_match_at(b"/#", "", &name)?
            {
                let mut v = substr_bytes(&data, pos, size);
                v.extend_from_slice(b"/#");
                v.extend_from_slice(&name);
                v.extend_from_slice(b"#/");
                val = Some(Scalar::Str(v));
            }
        }
        handle_tag(
            et,
            &tt_ptr,
            &tag,
            val,
            HandleParms {
                tag_info: match tag_info {
                    Found::Info(info) => Some(info),
                    // GetTagInfo's '' (a Condition needs the value)
                    Found::NeedValue => Some(Scalar::no()),
                    Found::None => None,
                },
                data_pt: Some(data_pt.clone()),
                data_pos: dir_info.data_pos,
                size: Some(size),
                start: Some(pos),
                base: dir_info.base,
                parent: dir_info.dir_name.clone(),
                ..HandleParms::default()
            },
        )?;
        if size & 0x01 != 0 {
            size += 1; // size is padded to an even # bytes
        }
        pos += size;
    }
    // warn about incorrect IPTCDigest
    let value = et.member_hash(b"VALUE");
    let digest = hget(&value, b"IPTCDigest");
    let current = hget(&value, b"CurrentIPTCDigest");
    if digest.is_true() && current.is_true() && digest.to_bytes() != current.to_bytes() {
        warn(et, b"IPTCDigest is not current. XMP may be out of sync", 0)?;
    }
    hdelete(&et.member_hash(b"LOW_PRIORITY_DIR"), b"*");
    Ok(success)
}
