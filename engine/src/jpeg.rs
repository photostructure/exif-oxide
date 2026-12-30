//! Ports of subs from `lib/Image/ExifTool/JPEG.pm`, which hold the tables of
//! the uncommon JPEG segments.

use crate::exiftool::{add_tag_to_table, handle_tag, HandleParms};
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};
use crate::regex;

/// `ProcessOcad($et, $dirInfo, $tagTablePtr)`: the `$Name: value` pairs of
/// an APP0 "Ocad" segment. Returns 1.
pub fn process_ocad(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    for m in regex::find_all(br"\$(\w+):([^\0\$]+)", "", &data)? {
        let tag = regex::group(&data, &m, 1).expect("group 1");
        let val = regex::group(&data, &m, 2).expect("group 2");
        // remove leading/trailing spaces
        let (val, _) = regex::replace_all(br"^\s+", "", val, |_, _| Ok(Vec::new()))?;
        let val = match regex::find_at(br"\s+$", "", &val, 0)? {
            Some(m) => [&val[..m.start], &val[m.end..]].concat(),
            None => val,
        };
        if !hget(table, tag).is_true() {
            add_tag_to_table(table, tag, Scalar::Undef, false)?;
        }
        handle_tag(
            et,
            table,
            tag,
            Some(Scalar::Str(val)),
            HandleParms::default(),
        )?;
    }
    Ok(1)
}
