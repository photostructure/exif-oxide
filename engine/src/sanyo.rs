//! Ports of subs from `lib/Image/ExifTool/Sanyo.pm`.

/// `FixOffsets($valuePtr, $valEnd, $size, $tagID, $wFlag)`: ignore the
/// offsets of the J1, J2, J4, S1, S3 and S4, and calculate reasonable values
/// instead. Perl sets its first two arguments in place. (`$wFlag` is only
/// set when writing.)
pub(crate) fn fix_offsets(value_ptr: &mut i64, val_end: &mut i64, mut size: i64, tag_id: i64) {
    if tag_id != 0x100 {
        *value_ptr = *val_end; // set value pointer to next logical location
        if size & 0x01 != 0 {
            size += 1;
        }
        *val_end += size; // update end-of-value pointer
    }
}
