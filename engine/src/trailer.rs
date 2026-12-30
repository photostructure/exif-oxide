//! Ports of subs from `lib/Image/ExifTool/Trailer.pm`.

use crate::perl::{PerlError, Scalar};
use crate::reader::{depends_on_hash_order, hget, ExifTool};

/// `ProcessGoogle($et, $dirInfo)` for the Struct option's value 1, which every
/// ported command has. This sub reads the trailer with lists of the Container
/// Items' fields, and with that option ProcessXMP makes none (`NO_LIST`) and
/// RestoreStruct deletes the fields' tags. So it finds no trailer and returns
/// 0. With the lists, it is Unsupported.
pub(crate) fn process_google(et: &mut ExifTool) -> Result<i64, PerlError> {
    let info = et.member(b"VALUE");
    // (HDR+ text can only replace a list with one value, not make one)
    let both_lists = |tag: &[u8], mime: &[u8]| {
        [tag, mime].iter().all(|name| {
            matches!(hget(&info, name), Scalar::ArrayRef(_)) || depends_on_hash_order(name)
        })
    };
    if both_lists(b"DirectoryItemSemantic", b"DirectoryItemMime")
        || both_lists(
            b"ContainerDirectoryItemDataURI",
            b"ContainerDirectoryItemMime",
        )
    {
        return Err(PerlError::Unsupported("Google trailer".into()));
    }
    et.delete_member(b"ProcessGoogleTrailer");
    Ok(0)
}
