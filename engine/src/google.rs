//! Google.pm: the HDR+ maker notes, which are encrypted and compressed.

use crate::exiftool::{found_tag, get_tag_table, substr_bytes};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{hget, read_past, DirInfo, ExifTool};
use crate::xmp::decode_base64;

/// The tables of the XMP properties that hold HDR+ data. Google.pm's
/// ProcessHDRP reads them all.
pub(crate) const HDRP_TABLES: [&[u8]; 3] = [
    b"Image::ExifTool::Google::HDRPlusMakerNote",
    HDRP_TEXT,
    b"Image::ExifTool::Google::ShotLogData",
];

/// ProcessHDRPMakerNote's table, for version 2 data.
const HDRP_TEXT: &[u8] = b"Image::ExifTool::Google::HDRPMakerNote";

/// Google.pm `ProcessHDRP($et, $dirInfo, $tagTbl)`, as far as the version of the
/// data. The engine doesn't unpack it, so the file has no answer, but it reads
/// on: ProcessHDRP, ProcessHDRPMakerNote and Protobuf.pm's ProcessProtobuf only
/// warn, find tags, and add tags to [`HDRP_TABLES`], which only they use.
/// No tag there has a SubDirectory, a Condition or a RawConv. The byte order
/// that ProcessProtobuf sets is ProcessDirectory's to restore. The one change
/// that can reach the rest of the file is a tag's name, which version 2 takes
/// from the text. HasExtendedXMP is the only name that decides what else is read
/// into a table, so such data finds a tag with that name here, and FoundTag
/// settles which tag keeps it (see [`may_be_hdrp_text`]).
pub(crate) fn process_hdrp(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    if let Some(start) = dir_info.dir_start.filter(|&start| start != 0) {
        data = substr_bytes(&data, start, dir_info.dir_len.unwrap_or(0));
    }
    if !(data.starts_with(b"HDRP\x02") || data.starts_with(b"HDRP\x03")) {
        data = decode_base64(&data)?;
    }
    let protobuf = dir_info
        .tag_info
        .as_ref()
        .is_some_and(|info| hget(info, b"IsProtobuf").is_true());
    if data.starts_with(b"HDRP\x02") && !protobuf {
        // (the tag HandleTag makes for a name that isn't in the table)
        let table = get_tag_table(HDRP_TEXT)?.expect("Google::HDRPMakerNote");
        let mut info = PerlHash::new();
        info.insert(b"Name".to_vec(), Scalar::from("HasExtendedXMP"));
        info.insert(b"Table".to_vec(), table);
        found_tag(et, &Scalar::new_hash(info), Scalar::from(""), &[])?;
    }
    let table = hget(table, b"TABLE_NAME").to_bytes().into_owned();
    read_past(format!("HDR+ data ({})", String::from_utf8_lossy(&table)));
    Ok(0)
}

/// Whether `$$self{VALUE}{$tag}` can be a tag that ExifTool found in HDR+ text.
/// If it can't, it is the same tag as ExifTool's: one that takes the name from
/// the tag [`process_hdrp`] makes also takes or keeps it without that tag.
pub(crate) fn may_be_hdrp_text(et: &ExifTool, tag: &[u8]) -> bool {
    let table = hget(&hget(&et.member(b"TAG_INFO"), tag), b"Table");
    hget(&table, b"TABLE_NAME").to_bytes().as_ref() == HDRP_TEXT
}
