//! Ports of subs from `lib/Image/ExifTool/MinoltaRaw.pm`, in source order.

use crate::exiftool::{
    get_int, get_tag_info, get_tag_table, process_directory, set_byte_order, set_file_type,
    the_raf, warn,
};
use crate::expr::port::{arg, numeric_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hget, new_data_pt, DirInfo, ExifTool};
use crate::writer::image_data_hash_to_end;

/// MinoltaRaw.pm `ConvertWBMode`: the white balance's name, with its shift.
fn convert_wb_mode(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let lo = val.bit_and(&Scalar::Int(0x0f)).to_iv();
    let mut wb_str = match lo {
        0 => "Auto",
        1 => "Daylight",
        2 => "Cloudy",
        3 => "Tungsten",
        4 => "Flash/Fluorescent",
        5 => "Fluorescent",
        6 => "Shade",
        7 => "User 1",
        8 => "User 2",
        9 => "User 3",
        10 => "Temperature",
        _ => "",
    }
    .to_string();
    if wb_str.is_empty() {
        wb_str = format!("Unknown ({lo})");
    }
    numeric_use(env, &val, "$val", "right bitshift (>>)")?;
    let hi = val.shift_right(&Scalar::Int(4));
    if (6..=12).contains(&hi.to_iv()) {
        wb_str += &format!(" ({})", hi.to_iv() - 8);
    }
    Ok(Scalar::from(wb_str.as_str()))
}

/// The MinoltaRaw.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::MinoltaRaw::ConvertWBMode",
    port: convert_wb_mode,
    takes_reader: false,
    one_value: true,
}];

/// `ProcessMRW($et, $dirInfo)`, reading: an MRW file, or MRW information in
/// another file type (the MRWInfo of an ARW), which `DataPt` holds.
pub fn process_mrw(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    // make a RAF object for MRW information extracted from other file types
    let mut data = dir_info.data_pt.clone().map(RandomAccess::from_data_pt);
    if let (Some(raf), Some(start)) = (&mut data, dir_info.dir_start) {
        // MRW information in DNG images may not start at beginning of data block
        raf.seek(start, 0);
    }
    let mut header = Vec::new();
    if the_raf(et, &mut data).read(&mut header, 8) != 8 {
        return Ok(0);
    }
    // "\0MRM" for big-endian (MRW images), and
    // "\0MRI" for little-endian (MRWInfo in ARW images)
    let order = match &header[..4] {
        b"\0MRM" => b"MM",
        b"\0MRI" => b"II",
        _ => return Ok(0),
    };
    set_byte_order(et, order);
    set_file_type(et, None, None, None)?;
    let table = get_tag_table(b"Image::ExifTool::MinoltaRaw::Main")?.expect("MinoltaRaw::Main");
    let mut pos = the_raf(et, &mut data).tell() as i64;
    let offset = get_int(et, &header, 4, 4)? + pos;
    // loop through MRW segments (ref 1)
    let mut err = false;
    while pos < offset {
        let mut segment = Vec::new();
        if the_raf(et, &mut data).read(&mut segment, 8) != 8 {
            err = true;
            break;
        }
        pos += 8;
        let len = get_int(et, &segment, 4, 4)?;
        let tag_info = get_tag_info(et, &table, &segment[..4], None)?;
        let subdir = tag_info
            .info()
            .map(|info| (hget(info, b"Name"), hget(info, b"SubDirectory")))
            .filter(|(_, subdir)| subdir.is_true());
        if let Some((name, subdir)) = subdir {
            let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?
                .expect("a MinoltaRaw or Exif table");
            // save shift for values stored with wrong base offset
            let tell = the_raf(et, &mut data).tell() as i64;
            et.set_member(b"MRW_WrongBase", Scalar::Int(-tell));
            let mut buff = Vec::new();
            if the_raf(et, &mut data).read(&mut buff, len) as i64 != len {
                err = true;
                break;
            }
            let mut subdir_info = DirInfo {
                data_pt: Some(new_data_pt(buff)),
                data_len: Some(len),
                data_pos: Some(pos),
                dir_start: Some(0),
                dir_len: Some(len),
                dir_name: Some(name.to_bytes().into_owned()),
                parent: Some(b"MRW".to_vec()),
                ..DirInfo::default()
            };
            let process_proc = hget(&subdir, b"ProcessProc");
            process_directory(et, &mut subdir_info, &sub_table, Some(&process_proc))?;
        } else if !the_raf(et, &mut data).seek(pos + len, 0) {
            // skip this segment
            err = true;
            break;
        }
        pos += len;
    }
    if err || pos != offset {
        // meta information length check
        warn(et, b"MRW format error", 0)?;
    }
    if !et.member(b"A100DataOffset").is_true() {
        image_data_hash_to_end(et, &mut data);
    }
    Ok(1)
}
