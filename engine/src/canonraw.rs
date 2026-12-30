//! Ports of subs from `lib/Image/ExifTool/CanonRaw.pm`, in source order.

use crate::exif::format_entry;
use crate::exiftool::{
    found_tag, get16u, get32u, get_tag_info, get_tag_table, identify_trailer, options_get,
    process_directory, process_trailers, read_value, set_byte_order, set_file_type, substr_bytes,
    the_raf, warn,
};
use crate::expr::{EvalSite, Vars};
use crate::perl::{sprintf, PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{
    aitems, as_offset, eval_string, hdelete, hget, hset, needs_known_tables, new_data_pt,
    package_var, DirInfo, ExifTool,
};
use crate::regex;
use crate::writer::image_data_hash;

fn unsupported<T>(why: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// ProcessCanonRaw deletes the RawConv of a tag whose value is too large to
/// read, for the rest of the session.
pub(crate) fn known_raw_conv(tag_info: &Scalar) -> Result<(), PerlError> {
    if hget(tag_info, b"RawConv").is_defined() {
        needs_known_tables("a Canon raw tag with its own RawConv")?;
    }
    Ok(())
}

/// Whether the tag's name is among GetRequestedTags:
/// `grep(/^$$tagInfo{Name}$/i, $et->GetRequestedTags())`
fn is_requested(et: &ExifTool, tag_info: &Scalar) -> Result<bool, PerlError> {
    let name = [b"^", &hget(tag_info, b"Name").to_bytes()[..], b"$"].concat();
    for tag in aitems(&et.member(b"REQUESTED_TAGS")) {
        if regex::is_match_at(&name, "i", &tag.to_bytes())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `ProcessCanonRaw($et, $dirInfo, $rawTagTable)`: the tags in a CIFF heap
/// and the heaps inside it.
pub(crate) fn process_canon_raw(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let block_start = dir_info.dir_start.expect("DirStart");
    let block_size = dir_info.dir_len.expect("DirLen");
    for option in ["Verbose", "MakerNotes"] {
        if options_get(et, option).is_true() {
            return unsupported(format!("{option} option on a CIFF directory"));
        }
    }
    // Perl warns on stderr at the 100th nested call
    if dir_info.nesting >= 99 {
        return unsupported("deep recursion in a CRW file (a Perl warning)");
    }
    let raf_data = dir_info.raf_data.take();
    let mut data = raf_data.clone().map(RandomAccess::from_data);
    let mut buff = Vec::new();

    // 4 bytes at end of block give directory position within block
    let raf = the_raf(et, &mut data);
    if !raf.seek(block_start + block_size - 4, 0) || raf.read(&mut buff, 4) != 4 {
        return Ok(0);
    }
    let dir_offset = get32u(et, &buff, 0)?.to_iv() + block_start;
    // avoid infinite recursion
    let processed = et.member_hash(b"ProcessedCanonRaw");
    let key = dir_offset.to_string();
    if hget(&processed, key.as_bytes()).is_true() {
        let Some(name) = &dir_info.dir_name else {
            return unsupported(
                "second CIFF block with its directory at the same place (Perl warns)",
            );
        };
        let msg = [
            b"Not processing double-referenced ",
            &name[..],
            b" directory",
        ]
        .concat();
        warn(et, &msg, 0)?;
        return Ok(0);
    }
    hset(&processed, key.as_bytes(), Scalar::Int(1));
    let raf = the_raf(et, &mut data);
    if !raf.seek(dir_offset, 0) || raf.read(&mut buff, 2) != 2 {
        return Ok(0);
    }
    // get number of entries in directory
    let entries = get16u(et, &buff, 0)?.to_iv();
    // read the directory (10 bytes per entry)
    let raf = the_raf(et, &mut data);
    if raf.read(&mut buff, 10 * entries) as i64 != 10 * entries {
        return Ok(0);
    }
    let tag_format = package_var("%Image::ExifTool::CanonRaw::crwTagFormat")?;
    for index in 0..entries {
        let pt = 10 * index;
        let tag = get16u(et, &buff, pt)?.to_iv();
        let mut size = get32u(et, &buff, pt + 2)?.to_iv();
        let value_ptr = get32u(et, &buff, pt + 6)?.to_iv();
        let ptr = value_ptr + block_start; // all pointers relative to block start
        if tag & 0x8000 != 0 {
            warn(et, b"Bad CRW directory entry", 0)?;
            return Ok(1);
        }
        let tag_id = tag & 0x3fff; // get tag ID
        let tag_type = (tag >> 8) & 0x38; // get tag type
        let value_in_dir = tag & 0x4000 != 0; // flag for value in directory
        let tag_info = get_tag_info(et, table, tag_id.to_string().as_bytes(), None)?;
        let tag_info = tag_info.info().cloned();
        let name = tag_info
            .as_ref()
            .map(|info| hget(info, b"Name").to_bytes().into_owned());
        if (tag_type == 0x28 || tag_type == 0x30) && !value_in_dir {
            // this type of tag specifies a raw subdirectory
            let name = match name {
                Some(name) => name,
                None => sprintf(b"CanonRaw_0x%.4x", &[Scalar::Int(tag)])?,
            };
            let mut subdir_info = DirInfo {
                dir_name: Some(name),
                data_len: Some(0),
                dir_start: Some(ptr),
                dir_len: Some(size),
                nesting: dir_info.nesting + 1,
                raf: dir_info.raf,
                raf_data: raf_data.clone(),
                parent: dir_info.dir_name.clone(),
                ..DirInfo::default()
            };
            process_directory(et, &mut subdir_info, table, None)?;
            continue;
        }
        let info = |key: &[u8]| {
            tag_info
                .as_ref()
                .map_or(Scalar::Undef, |info| hget(info, key))
        };
        let subdir = info(b"SubDirectory");
        let mut format = hget(&tag_format, tag_type.to_string().as_bytes());
        if info(b"Format").is_true() {
            format = info(b"Format");
        }
        let mut count = info(b"Count");
        // get value data
        let mut value = Vec::new();
        let value_data_pos;
        let mut del_raw_conv = false;
        if value_in_dir {
            // is the value data in the directory?
            // this type of tag stores the value in the 'size' and 'ptr' fields
            value_data_pos = dir_offset + pt + 4; // (remember, +2 for the entry count)
            size = 8;
            value = substr_bytes(&buff, pt + 2, size);
            // set count to 1 by default for normal values in directory
            if !count.is_defined()
                && format.is_true()
                && format.to_bytes().as_ref() != b"string"
                && !subdir.is_true()
            {
                count = Scalar::Int(1);
            }
        } else {
            value_data_pos = ptr;
            // do hash of image data if requested
            if et.image_data_hash.is_some() && tag_id == 0x2005 {
                if data.is_some() {
                    return unsupported("ImageDataHash of raw data in a CIFF segment");
                }
                let raf = et.raf.as_mut().expect("open file");
                if raf.seek(ptr, 0) && !image_data_hash(et, size as u64) {
                    warn(et, b"Error reading raw data", 0)?;
                }
            }
            let wanted = match &tag_info {
                _ if size <= 512 => true,
                Some(info) => subdir.is_true() || is_requested(et, info)?,
                None => false,
            };
            // read value if size is small or specifically requested
            // or if this is a SubDirectory
            // (or, for a known tag, with the Binary option)
            let binary = !wanted && tag_info.is_some();
            if wanted || (binary && options_get(et, "Binary").is_true()) {
                let raf = the_raf(et, &mut data);
                if !raf.seek(ptr, 0) || raf.read(&mut value, size) as i64 != size {
                    let args = [Scalar::Int(size), Scalar::Int(ptr)];
                    let msg = sprintf(b"Error reading %d bytes from 0x%x", &args)?;
                    warn(et, &msg, 0)?;
                    continue;
                }
            } else {
                value = format!("Binary data {size} bytes").into_bytes();
            }
            if let Some(info) = tag_info.as_ref().filter(|_| binary) {
                // force this to be a binary (scalar reference)
                // (deleting it below also drops the tag's own RawConv, in this
                // file and in later ones)
                hset(info, b"RawConv", Scalar::from(r"\$val"));
                del_raw_conv = true;
            }
            if !wanted {
                size = value.len() as i64;
                format = Scalar::Undef;
            }
        }
        // set count from tagInfo count if necessary
        if format.is_true() && !count.is_true() {
            // set count according to format and size
            let numbers = package_var("%Image::ExifTool::Exif::formatNumber")?;
            let fnum = hget(&numbers, &format.to_bytes()).to_iv();
            count = Scalar::Int(size / format_entry("@formatSize", fnum).to_iv());
        }
        let Some(tag_info) = &tag_info else {
            continue;
        };

        if subdir.is_true() {
            let name = name.expect("a tag's name");
            let table_name = hget(&subdir, b"TagTable");
            if !table_name.is_true() {
                return unsupported("CIFF directory stored as a value (Perl warns)");
            }
            let new_table = get_tag_table(&table_name.to_bytes())?
                .expect("GetTagTable gives a table or is Unsupported");
            // (no SubDirectory in CanonRaw::Main has a Start)
            let data_pt = new_data_pt(value);
            let mut subdir_info = DirInfo {
                name: Some(name.clone()),
                data_pt: Some(data_pt.clone()),
                data_len: Some(size),
                data_pos: Some(value_data_pos),
                dir_start: Some(0),
                dir_len: Some(size),
                raf: dir_info.raf,
                raf_data: raf_data.clone(),
                dir_name: Some(name.clone()),
                parent: dir_info.dir_name.clone(),
                ..DirInfo::default()
            };
            let validate = hget(&subdir, b"Validate");
            let valid = !validate.is_defined() || {
                let dir_data = Scalar::Str(data_pt.borrow().clone());
                let vars = Vars::CanonRawValidate {
                    dir_data: Scalar::new_scalar_ref(dir_data),
                    subdir_start: Scalar::Int(0),
                    size: Scalar::Int(size),
                };
                let done = eval_string(et, EvalSite::CanonRawValidate, &validate.to_bytes(), vars)?;
                done.result.unwrap_or_default().is_true()
            };
            if valid {
                let proc_ = hget(&subdir, b"ProcessProc");
                process_directory(et, &mut subdir_info, &new_table, Some(&proc_))?;
            } else {
                warn(et, &[b"Invalid ", &name[..], b" data"].concat(), 0)?;
            }
        } else {
            // convert to specified format if necessary
            let mut value = Scalar::Str(value);
            if format.is_true() {
                let count = Some(as_offset(&count)?);
                let bytes = value.to_bytes().into_owned();
                let format = format.to_bytes();
                (value, _) = read_value(et, &bytes, 0, &format, count, Some(size), false)?;
            }
            if !del_raw_conv {
                known_raw_conv(tag_info)?;
            }
            // save the information
            found_tag(et, tag_info, value, &[])?;
            if del_raw_conv {
                hdelete(tag_info, b"RawConv");
            }
        }
    }
    Ok(1)
}

/// `ProcessCRW($et, $dirInfo)`: 1, or 0 if this isn't a Canon raw file.
/// `segment` is a JPEG APP0 segment's data, where Perl gives a new
/// `File::RandomAccess` over it instead of the file's.
pub(crate) fn process_crw(et: &mut ExifTool, segment: Option<Vec<u8>>) -> Result<i64, PerlError> {
    let mut data = segment.clone().map(RandomAccess::from_data);
    let (mut buff, mut sig) = (Vec::new(), Vec::new());
    if options_get(et, "MakerNotes").is_true() {
        return unsupported("MakerNotes option on a CRW file");
    }
    if the_raf(et, &mut data).read(&mut buff, 2) != 2 || !set_byte_order(et, &buff) {
        return Ok(0);
    }
    let raf = the_raf(et, &mut data);
    if raf.read(&mut buff, 4) != 4 || raf.read(&mut sig, 8) != 8 {
        return Ok(0); // get file signature
    }
    if !regex::is_match_at(b"^HEAP(CCDR|JPGM)", "", &sig)? {
        return Ok(0); // validate signature
    }
    let hlen = get32u(et, &buff, 0)?.to_iv();

    let raf = the_raf(et, &mut data);
    if !raf.seek(0, 2) {
        return Ok(0); // seek to end of file
    }
    let file_size = raf.tell() as i64;

    // set the FileType tag unless already done (eg. APP0 CIFF record in JPEG image)
    set_file_type(et, None, None, None)?;

    // build directory information for main raw directory
    let mut dir_info = DirInfo {
        data_len: Some(0),
        dir_start: Some(hlen),
        dir_len: Some(file_size - hlen),
        raf: segment.is_none(),
        raf_data: segment,
        parent: Some(b"CRW".to_vec()),
        ..DirInfo::default()
    };

    // process the raw directory
    let table = get_tag_table(b"Image::ExifTool::CanonRaw::Main")?.expect("CanonRaw::Main");
    if process_canon_raw(et, &mut dir_info, &table)? == 0 {
        warn(et, b"CRW file format error", 0)?;
    }

    // process trailers if they exist in CRW file (not in CIFF information!)
    if et.member(b"FILE_TYPE").to_bytes().as_ref() == b"CRW" {
        if let Some(mut info) = identify_trailer(et, &mut data, 0)? {
            process_trailers(et, &mut data, &mut info)?;
        }
    }

    Ok(1)
}
