//! Ports of subs from `lib/Image/ExifTool/KyoceraRaw.pm`, in source order.

use crate::exiftool::{get_tag_table, process_directory, set_byte_order, set_file_type};
use crate::expr::port::arg;
use crate::expr::registry::{CodeKey, CodePort};
use crate::expr::EvalEnv;
use crate::perl::{PerlError, Scalar};
use crate::reader::{new_data_pt, DirInfo, ExifTool};

/// `ReverseString($val)`: the bytes of a value in reverse order.
fn reverse_string(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut bytes = arg(args, 0).to_bytes().into_owned();
    bytes.reverse();
    Ok(Scalar::Str(bytes))
}

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Named("Image::ExifTool::KyoceraRaw::ReverseString"),
    port: reverse_string,
}];

/// `ProcessRAW($et, $dirInfo)`: whether the file is a Contax N Digital raw
/// file, whose tags are all in its header. ExtractInfo tries it for every
/// .RAW file before TIFF.
pub(crate) fn process_raw(et: &mut ExifTool) -> Result<i64, PerlError> {
    let size = 156; // size of header
    let mut buff = Vec::new();
    let raf = et.raf.as_mut().expect("open file");
    if raf.read(&mut buff, size) as i64 != size {
        return Ok(0);
    }
    // validate Make string ('KYOCERA' reversed)
    if &buff[0x19..0x20] != b"ARECOYK" {
        return Ok(0);
    }
    set_file_type(et, None, None, None)?;
    set_byte_order(et, b"MM");
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(buff)),
        data_pos: Some(0),
        data_len: Some(size),
        dir_start: Some(0),
        dir_len: Some(size),
        ..DirInfo::default()
    };
    let table = get_tag_table(b"Image::ExifTool::KyoceraRaw::Main")?.expect("KyoceraRaw::Main");
    process_directory(et, &mut dir_info, &table, None)?;
    Ok(1)
}
