//! Ports of subs from `lib/Image/ExifTool/DJI.pm`, in source order. The
//! Protobuf telemetry and ProcessSettings, which only videos reach, are not
//! ported.

use crate::exiftool::{handle_tag, substr_bytes, HandleParms};
use crate::perl::{PerlError, Scalar};
use crate::reader::{DirInfo, ExifTool};
use crate::regex;

/// `ProcessDJIInfo($et, $dirInfo, $tagTbl)`: `[name:value]` entries, one after
/// the other. A value that isn't text is binary data.
pub(crate) fn process_dji_info(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    if dir_start != 0 {
        let dir_len = match dir_info.dir_len.unwrap_or(0) {
            0 => data.len() as i64 - dir_start,
            len => len,
        };
        data = substr_bytes(&data, dir_start, dir_len);
    }
    let mut pos = 0;
    while let Some(m) = regex::find_at(br"\G\[(.*?)\](?=(\[|$))", "s", &data, pos)? {
        pos = m.end;
        let (a, b) = m.groups[0].expect("a group that always matches");
        // my ($tag, $val) = split /:/, $1, 2; both must be defined
        let Some(colon) = data[a..b].iter().position(|&c| c == b':') else {
            continue;
        };
        let (tag, val) = (&data[a..a + colon], &data[a + colon + 1..b]);
        let val = match regex::find_at(br"^([\x20-\x7e]+)\0*$", "", val, 0)? {
            Some(m) => {
                let (a, b) = m.groups[0].expect("a group that always matches");
                Scalar::Str(val[a..b].to_vec())
            }
            None => Scalar::new_scalar_ref(Scalar::Str(val.to_vec())),
        };
        let parms = HandleParms {
            make_tag_info: true,
            ..HandleParms::default()
        };
        handle_tag(et, table, tag, Some(val), parms)?;
    }
    Ok(1)
}
