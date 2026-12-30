//! Ports of subs from `lib/Image/ExifTool/MakerNotes.pm`, in source order.
//!
//! The MakerNotes dispatch itself is data: Exif::Main's tag 0x927c is the
//! list `@MakerNotes::Main`, whose Conditions GetTagInfo evaluates in order.

use std::collections::BTreeMap;

use crate::exif::process_exif;
use crate::exiftool::{
    found_tag, get_int, options_get, set16u, set_byte_order, toggle_byte_order, warn,
};
use crate::expr::{EvalSite, Vars};
use crate::perl::{PerlError, Scalar};
use crate::reader::{as_offset, eval_string, hget, package_var, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `$Image::ExifTool::Exif::formatSize[$format]`
fn exif_format_size(format: i64) -> i64 {
    match package_var("@Image::ExifTool::Exif::formatSize").expect("Exif.pm data") {
        Scalar::ArrayRef(items) => items
            .borrow()
            .get(format as usize)
            .cloned()
            .unwrap_or_default()
            .to_iv(),
        _ => unreachable!("formatSize is an array"),
    }
}

/// `GetMakerNoteOffset($et)`: whether offsets are relative (`None` when
/// undetermined) and the expected offsets of the value data after the IFD,
/// for the camera make.
pub fn get_maker_note_offset(et: &ExifTool) -> Result<(Option<i64>, Vec<i64>), PerlError> {
    let make = et.member(b"Make").to_bytes().into_owned();
    let model = et.member(b"Model").to_bytes().into_owned();
    let mut relative = None;
    let mut offsets = Vec::new();
    if regex::is_match("/^Canon/", &make)? {
        offsets.push(
            if regex::is_match("/\\b(20D|350D|REBEL XT|Kiss Digital N)\\b/", &model)? {
                6
            } else {
                4
            },
        );
        // some Canon models (FV-M30, Optura50, Optura60) leave 24 unused bytes
        if regex::is_match("/\\b(FV\\b|OPTURA)/", &model)? {
            offsets.push(28);
        }
        // some Canon PowerShot models leave 12 unused bytes
        if regex::is_match("/(PowerShot|IXUS|IXY)/", &model)? {
            offsets.push(16);
        }
    } else if regex::is_match("/^CASIO/", &make)? {
        // Casio AVI and MOV images use no padding, and their JPEGs use 4,
        // except some models, which use 16 or 2
        if regex::is_match("/^(RIFF|MOV)$/", &et.member(b"FILE_TYPE").to_bytes())? {
            offsets.push(0);
        } else {
            offsets.extend([4, 16, 2]);
        }
    } else if regex::is_match("/^(General Imaging Co.|GEDSC IMAGING CORP.)/i", &make)? {
        offsets.push(0);
    } else if regex::is_match("/^KYOCERA/", &make)? {
        offsets.push(12);
    } else if regex::is_match("/^Leica Camera AG/", &make)? {
        if model == b"S2" {
            // lots of empty space before first value in S2 images
            let jpeg = et.member(b"FILE_TYPE").to_bytes().as_ref() == b"JPEG";
            offsets.extend([4, if jpeg { 286 } else { 274 }]);
        } else if model == b"LEICA M MONOCHROM (Typ 246)" {
            offsets.extend([4, 130]);
        } else if model == b"LEICA M (Typ 240)" {
            offsets.extend([4, 118]);
        } else if regex::is_match("/^(R8|R9|M8)\\b/", &model)? {
            offsets.push(6);
        } else {
            offsets.push(4);
        }
    } else if regex::is_match("/^OLYMPUS/", &make)?
        && regex::is_match("/^E-(1|300|330)\\b/", &model)?
    {
        offsets.push(16);
    } else if regex::is_match("/^OLYMPUS/", &make)?
        && regex::is_match(
            "/^(C2500L|C-1Z?|C-5000Z|X-2|C720UZ|C725UZ|C150|C2Z|E-10|E-20|FerrariMODEL2003|u20D|u10D)\\b/",
            &model,
        )?
    {
        // no expected offset: FixBase determines it empirically
    } else if regex::is_match("/^(Panasonic|JVC)\\b/", &make)? {
        offsets.push(0);
    } else if regex::is_match("/^SONY/", &make)? {
        // earlier DSLR and "PREMI" models use an offset of 4
        let early = regex::is_match(
            "/^(DSLR-.*|SLT-A(33|35|55V)|NEX-(3|5|C3|VG10E))$/",
            &model,
        )? || et.member(b"OlympusCAMER").is_true();
        offsets.push(if early { 4 } else { 0 });
    } else if et.member(b"TIFF_TYPE").to_bytes().as_ref() == b"SRW"
        && make == b"SAMSUNG"
        && model == b"EK-GN120"
    {
        // reads most of the maker notes, but breaks PreviewIFD
        offsets.push(40);
    } else if make == b"FUJIFILM" {
        // some models have an offset of 6
        offsets.extend([4, 6]);
    } else if regex::is_match("/^TOSHIBA/", &make)? {
        // similar to Canon, can also have 24 bytes of padding
        offsets.extend([0, 24]);
    } else if regex::is_match("/^PENTAX/", &make)? {
        offsets.push(4);
        // Pentax always uses absolute addressing, which FixBase sometimes
        // gets wrong
        relative = Some(0);
    } else if regex::is_match("/^Konica Minolta/i", &make)? {
        // DiMAGE X50, Xg, Z2 and Z10
        offsets.extend([4, -16]);
    } else if regex::is_match("/^Minolta/", &make)? {
        // DiMAGE 7, X20 and Z1
        offsets.extend([4, -8, -12]);
    } else {
        offsets.push(4); // the normal offset
    }
    Ok((relative, offsets))
}

/// `GetValueBlocks($dataPt, $dirStart, \%tagPtr)`: value offsets to block
/// sizes, the same with entry-based adjustment (and its MIN and MAX), and
/// the value offset of each tag.
#[allow(clippy::type_complexity)]
pub fn get_value_blocks(
    et: &ExifTool,
    data: &[u8],
    dir_start: i64,
) -> Result<
    (
        BTreeMap<i64, i64>,
        BTreeMap<i64, i64>,
        Option<(i64, i64)>,
        BTreeMap<i64, i64>,
    ),
    PerlError,
> {
    let num_entries = get_int(et, data, dir_start, 2)?;
    let mut val_block = BTreeMap::new();
    let mut val_blk_adj = BTreeMap::new();
    let mut min_max: Option<(i64, i64)> = None;
    let mut tag_ptr = BTreeMap::new();
    for index in 0..num_entries {
        let entry = dir_start + 2 + 12 * index;
        let format = get_int(et, data, entry + 2, 2)?;
        if !(1..=13).contains(&format) {
            break;
        }
        let count = get_int(et, data, entry + 4, 4)?;
        let size = count * exif_format_size(format);
        if size <= 4 {
            continue;
        }
        let mut val_ptr = get_int(et, data, entry + 8, 4)?;
        tag_ptr.insert(get_int(et, data, entry, 2)?, val_ptr);
        // save location and size of longest block at this offset
        if val_block.get(&val_ptr).is_none_or(|&s| s <= size) {
            val_block.insert(val_ptr, size);
        }
        // adjust for case of value-based offsets
        val_ptr += 12 * index;
        if val_blk_adj.get(&val_ptr).is_none_or(|&s| s <= size) {
            val_blk_adj.insert(val_ptr, size);
            let end = val_ptr + size;
            min_max = Some(match min_max {
                Some((mut min, mut max)) => {
                    // save minimum only if it has a value of 12 or greater
                    if min < 12 || min > val_ptr {
                        min = val_ptr;
                    }
                    if max > end {
                        max = end;
                    }
                    (min, max)
                }
                None => (val_ptr, end),
            });
        }
    }
    Ok((val_block, val_blk_adj, min_max, tag_ptr))
}

/// `FixBase($et, $dirInfo)`: the base shift applied (Base and DataPos are
/// updated; FixedBy, Relative or EntryBased may be set).
pub fn fix_base(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    // don't fix base if fixing offsets individually or if we don't want to fix them
    if dir_info.fix_offsets.as_ref().is_some_and(Scalar::is_true) || dir_info.no_fix_base {
        return Ok(0);
    }
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let data_pos = dir_info.data_pos.unwrap_or(0);
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let mut entry_based = dir_info.entry_based.as_ref().is_some_and(Scalar::is_true);
    let dir_name = dir_info.dir_name.clone().unwrap_or_default();
    let fix_base_opt = options_get(et, "FixBase");
    let set_base = fix_base_opt.is_defined() && !fix_base_opt.to_bytes().is_empty();
    if set_base {
        return unsupported("FixBase option");
    }
    // get hash of value block positions
    let (val_block, _val_blk_adj, min_max, tag_ptr) = get_value_blocks(et, &data, dir_start)?;
    if val_block.is_empty() {
        return Ok(0);
    }
    // get sorted list of value offsets
    let val_ptrs: Vec<i64> = val_block.keys().copied().collect();
    let dir_len = dir_info.dir_len.unwrap_or(0);
    // handle special case of Canon maker notes with TIFF footer containing original offset
    if regex::is_match("/^Canon/", &et.member(b"Make").to_bytes())? && dir_len > 8 {
        let footer_pos = dir_start + dir_len - 8;
        let footer = data
            .get(footer_pos.max(0) as usize..(footer_pos + 8).max(0) as usize)
            .unwrap_or_default()
            .to_vec();
        if (footer.starts_with(b"II\x2a\0") || footer.starts_with(b"MM\0\x2a"))
            && footer[..2] == et.byte_order
        {
            let old_offset = get_int(et, &footer, 4, 4)?;
            let new_offset = dir_start + data_pos;
            let fix = new_offset - old_offset;
            if fix == 0 {
                return Ok(0);
            }
            // validate Canon maker note footer fix by checking offset of last value
            let last = *val_ptrs.last().expect("non-empty");
            let max_pt = last + val_block[&last];
            // compare to end of maker notes, taking 8-byte footer into account
            let end_diff = dir_start + dir_len - (max_pt - data_pos) - 8;
            // ignore footer offset only if end difference is exactly correct
            if end_diff == 0 || end_diff == 1 {
                warn(et, b"Canon maker note footer may be invalid (ignored)", 1)?;
                return Ok(0);
            }
            let mut msg = b"Adjusted ".to_vec();
            msg.extend_from_slice(&dir_name);
            msg.extend_from_slice(format!(" base by {fix}").as_bytes());
            warn(et, &msg, 1)?;
            dir_info.fixed_by = Some(fix);
            dir_info.base = Some(dir_info.base.unwrap_or(0) + fix);
            dir_info.data_pos = Some(data_pos - fix);
            return Ok(fix);
        }
    }
    // analyze value offsets to see if they need fixing
    let mut min_pt = val_ptrs[0];
    dir_info.min_offset = Some(min_pt);
    let ifd_len = 2 + 12 * get_int(et, &data, dir_start, 2)?;
    let ifd_end = dir_start + ifd_len;
    let (mut relative, mut offsets) = get_maker_note_offset(et)?;
    let mut make_diff = offsets.first().copied();
    let verbose = options_get(et, "Verbose");
    // calculate expected minimum value offset
    let expected = data_pos + ifd_end + make_diff.unwrap_or(4);
    let (mut count_neg12, mut count_zero, mut count_overlap) = (0, 0, 0);
    let mut last: Option<i64> = None;
    for &val_ptr in &val_ptrs {
        if let Some(l) = last {
            let gap = val_ptr - l;
            if gap == 0 || gap == 1 {
                count_zero += 1;
            } else if gap == -12 && !entry_based {
                count_neg12 += 1;
            } else if gap < 0 {
                if val_ptr != 0 {
                    count_overlap += 1;
                }
            } else if gap >= ifd_len && (val_ptr - expected).abs() <= 4 {
                min_pt = val_ptr;
            }
            // an offset less than 12 is surely garbage, so ignore it
            if min_pt < 12 {
                min_pt = val_ptr;
            }
        }
        last = Some(val_ptr + val_block[&val_ptr]);
    }
    let (adj_min, adj_max) = min_max.expect("set with any block");
    let mut diff: i64 = 0;
    let mut shift: i64 = 0;
    // could this IFD be using entry-based offsets?
    if ((count_neg12 > count_zero && adj_min >= ifd_len - 2)
        || adj_min == ifd_len - 2
        || adj_min == ifd_len + 2)
        && adj_max <= dir_len - 2
    {
        entry_based = true;
        if verbose.is_true() {
            return unsupported("Verbose option");
        }
    } else {
        // calculate offset difference from end of IFD to first value
        diff = (min_pt - data_pos) - ifd_end;
        if count_overlap != 0 {
            let mut msg = b"Overlapping ".to_vec();
            msg.extend_from_slice(&dir_name);
            msg.extend_from_slice(b" values");
            warn(et, &msg, 1)?;
        }
        if entry_based {
            let mut msg = dir_name.clone();
            msg.extend_from_slice(b" offsets do NOT look entry-based");
            warn(et, &msg, 1)?;
            entry_based = false;
            relative = None;
        }
        // use PrintIM tag to do special check for correct absolute offsets
        if let Some(&p) = tag_ptr.get(&0xe00).filter(|&&p| p != 0) {
            let ptr = p - data_pos;
            if ptr > 0
                && ptr <= data.len() as i64 - 8
                && &data[ptr as usize..ptr as usize + 8] == b"PrintIM\0"
            {
                return Ok(0);
            }
        }
        // allow a range of reasonable differences for Unknown maker notes
        if dir_info
            .fix_base
            .as_ref()
            .is_some_and(|f| f.is_true() && f.to_iv() == 2)
            && (0..=24).contains(&diff)
        {
            return Ok(0);
        }
    }
    // handle entry-based offsets
    if entry_based {
        make_diff = Some(0);
        offsets.push(4);
        let expected = 12 * get_int(et, &data, dir_start, 2)?;
        diff = adj_min - expected;
        shift = data_pos + dir_start + 2;
        dir_info.base = Some(dir_info.base.unwrap_or(0) + shift);
        dir_info.data_pos = Some(data_pos - shift);
        dir_info.entry_based = Some(Scalar::Int(1));
        dir_info.relative = Some(Scalar::Int(1));
        dir_info.fix_base = None;
    }
    // return without doing shift if offsets look OK
    let Some(make_diff_v) = make_diff else {
        return Ok(shift);
    };
    if diff == 0 || diff == 4 || offsets.contains(&diff) {
        return Ok(shift);
    }
    // apply the fix, or issue a warning
    let fix = make_diff_v - diff;
    if dir_info.fix_base.as_ref().is_some_and(Scalar::is_true) {
        // set flag if offsets are relative (base is at or above directory start)
        if data_pos - fix + dir_start <= 0 {
            dir_info.relative = Some(Scalar::Int(relative.unwrap_or(1)));
        }
    } else if fix_base_opt.is_defined() {
        return unsupported("FixBase option");
    } else {
        // print warning unless difference looks reasonable
        if !(0..=16).contains(&diff) || (diff & 0x01) != 0 {
            warn(
                et,
                format!("Possibly incorrect maker notes offsets (fix by {fix}?)").as_bytes(),
                1,
            )?;
        }
        // don't do the fix (but we already adjusted base if entry-based)
        return Ok(shift);
    }
    dir_info.base = Some(dir_info.base.unwrap_or(0) + fix);
    dir_info.data_pos = Some(dir_info.data_pos.unwrap_or(0) - fix);
    Ok(fix + shift)
}

/// `LocateIFD($et, $dirInfo)`: the offset of the IFD within unknown maker
/// notes (updating DirStart, DirLen, Base, DataPos and Relative), or `None`.
/// Changes the byte order.
pub fn locate_ifd(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<Option<i64>, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_start = dir_info.dir_start.unwrap_or(0);
    // (ignore MakerNotes DirLen since sometimes this is incorrect)
    let size = dir_info.data_len.unwrap_or(0) - dir_start;
    let dir_len = dir_info.dir_len.unwrap_or(size);
    let tag_info = dir_info.tag_info.clone();
    let mut ifd_offset_pos: Option<i64> = None;
    let (mut first_try, mut last_try) = (0i64, 32i64);
    // make sure Base and DataPos are defined
    if dir_info.base.is_none_or(|b| b == 0) {
        dir_info.base = Some(0);
    }
    if dir_info.data_pos.is_none_or(|p| p == 0) {
        dir_info.data_pos = Some(0);
    }
    // use tag information (if provided) to determine directory location
    if let Some(ti) = tag_info.filter(|t| hget(t, b"SubDirectory").is_true()) {
        let subdir = hget(&ti, b"SubDirectory");
        let proc_ = hget(&subdir, b"ProcessProc");
        let is_unknown = matches!(&proc_, Scalar::CodeRef(p) if p.as_ref() == "Image::ExifTool::MakerNotes::ProcessUnknown"
            || p.as_ref() == "Image::ExifTool::MakerNotes::ProcessUnknownOrPreview");
        if !(proc_.is_true() && is_unknown) {
            // look for the IFD at the "Start" specified in our SubDirectory information
            let mut new_start = dir_start;
            let start = hget(&subdir, b"Start");
            if start.is_defined() {
                let done = eval_string(
                    et,
                    EvalSite::MakerNotesStart,
                    &start.to_bytes(),
                    Vars::ValuePtr {
                        value_ptr: Scalar::Int(dir_start),
                    },
                )?;
                new_start = as_offset(&done.result.unwrap_or_default())?;
            }
            if hget(&subdir, b"Base").is_true() {
                let start = new_start + dir_info.data_pos.unwrap_or(0);
                let base = dir_info.base.unwrap_or(0);
                let done = eval_string(
                    et,
                    EvalSite::MakerNotesBase,
                    &hget(&subdir, b"Base").to_bytes(),
                    Vars::Base {
                        start: Scalar::Int(start),
                        base: Scalar::Int(base),
                    },
                )?;
                let base_shift = as_offset(&done.result.unwrap_or_default())?;
                dir_info.base = Some(dir_info.base.unwrap_or(0) + base_shift);
                dir_info.data_pos = Some(dir_info.data_pos.unwrap_or(0) - base_shift);
                // this is a relative directory if Base depends on $start
                if contains_var(&hget(&subdir, b"Base").to_bytes(), b"start") {
                    dir_info.relative = Some(Scalar::Int(1));
                    if matches!(&proc_, Scalar::CodeRef(p) if p.as_ref() == "Image::ExifTool::MakerNotes::FixLeicaBase")
                    {
                        // hack to fix Leica quirk
                        let old_start = dir_info.dir_start;
                        dir_info.dir_start = Some(new_start);
                        fix_leica_base(et, dir_info, None)?;
                        dir_info.dir_start = old_start;
                    }
                }
            }
            // add offset to the start of the directory if necessary
            let offset_pt = hget(&subdir, b"OffsetPt");
            if offset_pt.is_true() {
                let bo = hget(&subdir, b"ByteOrder").to_bytes().into_owned();
                if bo.len() >= 6 && bo[..6].eq_ignore_ascii_case(b"little") {
                    set_byte_order(et, b"II");
                } else if bo.len() >= 3 && bo[..3].eq_ignore_ascii_case(b"big") {
                    set_byte_order(et, b"MM");
                } else {
                    return unsupported(
                        "variable byte ordering with OffsetPt (a warning on stderr)",
                    );
                }
                let done = eval_string(
                    et,
                    EvalSite::MakerNotesOffsetPt,
                    &offset_pt.to_bytes(),
                    Vars::ValuePtr {
                        value_ptr: Scalar::Int(dir_start),
                    },
                )?;
                ifd_offset_pos = Some(as_offset(&done.result.unwrap_or_default())? - dir_start);
            }
            // pinpoint position to look for this IFD
            first_try = new_start - dir_start;
            last_try = first_try;
        }
    }
    // scan for something that looks like an IFD
    if dir_len >= 14 + first_try {
        let mut offset = first_try;
        'ifd_try: while offset <= last_try {
            if offset + 14 > dir_len {
                break;
            }
            let pos = dir_start + offset;
            // look for a standard TIFF header (Nikon uses it, others may as well),
            let hdr = data_pt
                .borrow()
                .get(pos.max(0) as usize..(pos + 2).max(0) as usize)
                .unwrap_or_default()
                .to_vec();
            if set_byte_order(et, &hdr) && get_int(et, &data_pt.borrow(), pos + 2, 2)? == 0x2a {
                ifd_offset_pos = Some(4);
            }
            if let Some(iop) = ifd_offset_pos {
                // get pointer to IFD
                let ptr = get_int(et, &data_pt.borrow(), pos + iop, 4)?;
                if ptr >= iop + 4 && ptr + offset + 14 <= dir_len {
                    // shift directory start and shorten dirLen accordingly
                    dir_info.dir_start = Some(dir_start + ptr + offset);
                    dir_info.dir_len = Some(dir_info.dir_len.unwrap_or(0) - (ptr + offset));
                    // shift pointer base to the start of the TIFF header
                    let shift = dir_info.data_pos.unwrap_or(0) + dir_start + offset;
                    dir_info.base = Some(dir_info.base.unwrap_or(0) + shift);
                    dir_info.data_pos = Some(dir_info.data_pos.unwrap_or(0) - shift);
                    dir_info.relative = Some(Scalar::Int(1));
                    return Ok(Some(ptr + offset));
                }
                ifd_offset_pos = None;
            }
            // look for a standard IFD (starts with 2-byte entry count)
            let mut num = get_int(et, &data_pt.borrow(), pos, 2)?;
            if num == 0 {
                offset += 2;
                continue;
            }
            // number of entries in an IFD should be between 1 and 255
            if num & 0xff == 0 {
                // lower byte is zero -- byte order could be wrong
                toggle_byte_order(et);
                num >>= 8;
            } else if num & 0xff00 != 0 {
                // upper byte isn't zero -- not an IFD
                offset += 2;
                continue;
            }
            let bytes_from_end = size - (offset + 2 + 12 * num);
            if bytes_from_end < 4 && !(bytes_from_end == 2 || bytes_from_end == 0) {
                offset += 2;
                continue;
            }
            // do a quick validation of all format types
            for index in 0..num {
                let entry = pos + 2 + 12 * index;
                let format = get_int(et, &data_pt.borrow(), entry + 2, 2)?;
                let count = get_int(et, &data_pt.borrow(), entry + 4, 4)?;
                if format == 0 {
                    // patch for buggy Samsung NX200 JPEG MakerNotes entry count
                    if num == 23
                        && index == 21
                        && et.member(b"Make").to_bytes().as_ref() == b"SAMSUNG"
                    {
                        set16u(et, 21, &mut data_pt.borrow_mut(), pos); // really 21 IFD entries
                        warn(et, b"Fixed incorrect Makernote entry count", 1)?;
                        break;
                    }
                    // allow everything to be zero if not first entry
                    if count != 0 || index == 0 {
                        // (falls through to the format check below)
                    } else {
                        continue;
                    }
                    // patch for Canon EOS 40D firmware 1.0.4 bug: allow zero format for last entry
                    if index == num - 1
                        && et
                            .member(b"Model")
                            .to_bytes()
                            .windows(7)
                            .any(|w| w == b"EOS 40D")
                    {
                        continue;
                    }
                }
                // patch for Sony cameras like the DSC-P10 that have invalid MakerNote entries
                if num == 12 && et.member(b"Make").to_bytes().as_ref() == b"SONY" && index >= 8 {
                    continue;
                }
                // patch for Apple ProRaw DNG which uses format 16 in the maker notes
                if format == 16 && et.member(b"Make").to_bytes().as_ref() == b"Apple" {
                    continue;
                }
                // verify format
                if !(1..=13).contains(&format) {
                    offset += 2;
                    continue 'ifd_try;
                }
                // count must be reasonable
                if count & 0xff000000 != 0 {
                    offset += 2;
                    continue 'ifd_try;
                }
                // extra tests to avoid mis-identifying Samsung makernotes (GT-I9000, etc)
                if num != 1 {
                    continue;
                }
                let value_size = count * exif_format_size(format);
                if value_size > 4 {
                    if value_size > size {
                        offset += 2;
                        continue 'ifd_try;
                    }
                    let value_ptr = get_int(et, &data_pt.borrow(), entry + 8, 4)?;
                    if value_ptr > 0x10000 {
                        offset += 2;
                        continue 'ifd_try;
                    }
                }
            }
            dir_info.dir_start = Some(dir_start + offset); // update directory start
            dir_info.dir_len = Some(dir_info.dir_len.unwrap_or(0) - offset);
            return Ok(Some(offset)); // success!!
        }
    }
    Ok(None)
}

/// `/\$NAME\b/` on Perl source text.
fn contains_var(text: &[u8], name: &[u8]) -> bool {
    text.windows(name.len() + 1).enumerate().any(|(i, w)| {
        w[0] == b'$'
            && &w[1..] == name
            && !text
                .get(i + 1 + name.len())
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    })
}

/// `FixLeicaBase($et, $dirInfo, $tagTablePtr)`: Leica maker notes whose
/// offsets are from the start of the IFD, or of the 8-byte header before it.
/// LocateIFD calls it without a table.
pub fn fix_leica_base(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_start = dir_info.dir_start.unwrap_or(0);
    // get hash of value block positions
    let (val_block, ..) = get_value_blocks(et, &data_pt.borrow(), dir_start)?;
    if let Some(first) = val_block.keys().next() {
        let num_entries = get_int(et, &data_pt.borrow(), dir_start, 2)?;
        let diff = first - (num_entries * 12 + 4);
        if diff > 8 {
            dir_info.base = Some(dir_info.base.unwrap_or(0) - 8);
            dir_info.data_pos = Some(dir_info.data_pos.unwrap_or(0) + 8);
        }
    }
    match table {
        Some(table) => process_exif(et, dir_info, table),
        None => Ok(1),
    }
}

/// `ProcessCanon($et, $dirInfo, $tagTablePtr)`: Canon maker notes are a
/// standard IFD (the footer note is for HtmlDump only).
pub fn process_canon(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    if et.member(b"HTML_DUMP").is_true() {
        return unsupported("HtmlDump");
    }
    // process as normal
    process_exif(et, dir_info, table)
}

/// `ProcessUnknownOrPreview($et, $dirInfo, $tagTablePtr)`
pub fn process_unknown_or_preview(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = dir_info.dir_len.unwrap_or(0);
    // check to see if this is a preview image
    let is_preview = dir_len > 6
        && data_pt
            .borrow()
            .get(dir_start as usize..dir_start as usize + 3)
            == Some(b"\xff\xd8\xff".as_slice());
    if is_preview {
        if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
            return unsupported("Verbose or HtmlDump");
        }
        let d = data_pt.borrow();
        let end = (dir_start + dir_len).min(d.len() as i64) as usize;
        let preview = Scalar::Str(d[dir_start as usize..end].to_vec());
        drop(d);
        found_tag(et, &Scalar::from("PreviewImage"), preview, &[])?;
        return Ok(1);
    }
    process_unknown(et, dir_info, table)
}

/// `ProcessUnknown($et, $dirInfo, $tagTablePtr)`
pub fn process_unknown(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut success = 0;
    let loc = locate_ifd(et, dir_info)?;
    if loc.is_some() {
        et.set_member(b"UnknownByteOrder", Scalar::Str(et.byte_order.to_vec()));
        if options_get(et, "Verbose").num_gt(&Scalar::Int(1)) {
            return unsupported("Verbose option");
        }
        success = process_exif(et, dir_info, table)?;
    } else {
        et.set_member(b"UnknownByteOrder", Scalar::from(""));
        let mut msg = b"Unrecognized ".to_vec();
        msg.extend_from_slice(&dir_info.dir_name.clone().unwrap_or_default());
        warn(et, &msg, 1)?;
    }
    Ok(success)
}

/// `ProcessGE2($et, $dirInfo, $tagTablePtr)`: GE type 2 maker notes, an IFD
/// without its entry count.
pub fn process_ge2(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_start = dir_info.dir_start.unwrap_or(0);

    // these maker notes are missing the IFD entry count, but they
    // always have 25 entries, so write the entry count manually
    if dir_start < 0 || dir_start + 2 > data_pt.borrow().len() as i64 {
        // (a pointer to notes that ProcessExif has yet to read from the file)
        return unsupported("GE type 2 maker notes outside the data");
    }
    set16u(et, 25, &mut data_pt.borrow_mut(), dir_start);
    process_exif(et, dir_info, table)
}

/// `ProcessKodakPatch($et, $dirInfo, $tagTablePtr)`: Kodak maker notes with
/// 2 extra null bytes before or after the entry count.
pub fn process_kodak_patch(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_start = dir_info.dir_start.unwrap_or(0);

    // make a 2-byte entry count just before the first IFD entry
    if dir_info.dir_len.expect("DirLen") < 4 {
        return Ok(0);
    }
    if dir_start < 0 || dir_start + 4 > data_pt.borrow().len() as i64 {
        // (a pointer to notes that ProcessExif has yet to read from the file)
        return unsupported("Kodak maker notes outside the data");
    }
    let t1 = get_int(et, &data_pt.borrow(), dir_start, 2)?;
    let t2 = get_int(et, &data_pt.borrow(), dir_start + 2, 2)?;
    let count = if t1 != 0 { t1 } else { t2 };
    set16u(et, count as u16, &mut data_pt.borrow_mut(), dir_start + 2);
    dir_info.dir_start = Some(dir_start + 2);
    process_exif(et, dir_info, table)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::exiftool::{get_tag_info, get_tag_table};

    /// Milestone 1 item 7: GetTagInfo picks the MakerNote's variant by
    /// signature and Make in the order of `@MakerNotes::Main`, evaluating the
    /// Conditions Perl evaluates. The Nikon signature comes before Make: Nikon
    /// Capture NX writes Nikon maker notes into other makes' files. The older
    /// `Nikon\0\x01` signature comes after Canon's Make test.
    #[test]
    fn maker_note_variant_matches_perl() {
        // Exif::Main 0x927c
        const MAKER_NOTE: &str = "37500";
        // the start of the MakerNote in t/images/Canon.jpg: an IFD
        let ifd = b"\x1a\0\x01\0\x03\0\x2e\0\0\0\xdc\x03";
        for (make, data, expected) in [
            (
                "Canon",
                &b"Nikon\0\x02\x10\0\0MM\0\x2a"[..],
                "MakerNoteNikon",
            ),
            ("Canon", b"Nikon\0\x02", "MakerNoteNikon"),
            ("Canon", ifd, "MakerNoteCanon"),
            ("Canon", b"Nikon\0\x01\0", "MakerNoteCanon"),
            ("Canon", b"Nikon\0", "MakerNoteCanon"),
            ("Canon", b"nikon\0\x02\x10", "MakerNoteCanon"),
            ("Canon", b"\0Nikon\0\x02", "MakerNoteCanon"),
            ("Canon", b"", "MakerNoteCanon"),
            ("Canon", b"Apple iOS\0\0\x01MM", "MakerNoteApple"),
            (
                "NIKON CORPORATION",
                b"Nikon\0\x02\x10\0\0",
                "MakerNoteNikon",
            ),
            ("NIKON CORPORATION", b"Nikon\0\x01\0", "MakerNoteNikon2"),
            ("NIKON CORPORATION", b"Nikon\0", "MakerNoteNikon3"),
            ("NIKON CORPORATION", ifd, "MakerNoteNikon3"),
        ] {
            let case = format!("Make {make}, {:?}", data.escape_ascii().to_string());
            let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
            let perl = crate::perl_oracle::harness(&json!({
                "id": 1,
                "sub": "Image::ExifTool::GetTagInfo",
                "members": {"Make": make},
                "args": [
                    {"object": "Image::ExifTool"},
                    {"table": "Image::ExifTool::Exif::Main"},
                    MAKER_NOTE,
                    {"scalar_ref": {"bytes": hex}},
                    "undef",
                    data.len(),
                ],
            }));
            assert_eq!(perl["result"]["tag_info"]["name"], expected, "Perl: {case}");

            let conditions: Vec<String> = perl["evals"]
                .as_array()
                .expect("evals")
                .iter()
                .map(|e| e.to_string())
                .collect();
            crate::trace_check::start(&conditions.join("\n"), std::path::Path::new("/nonexistent"));
            let mut et = crate::exiftool::new().expect("reader");
            et.set_member(b"Make", Scalar::from(make));
            let table = get_tag_table(b"Image::ExifTool::Exif::Main")
                .expect("embedded")
                .expect("Exif::Main");
            let found = get_tag_info(
                &mut et,
                &table,
                MAKER_NOTE.as_bytes(),
                Some((
                    Scalar::new_scalar_ref(Scalar::Str(data.to_vec())),
                    Scalar::from("undef"),
                    Scalar::Int(data.len() as i64),
                )),
            )
            .expect("GetTagInfo");
            let checked = crate::trace_check::finish();
            let name = hget(found.info().expect("a variant"), b"Name");
            assert_eq!(name.to_bytes().as_ref(), expected.as_bytes(), "{case}");
            assert!(checked.wrong.is_empty(), "{case}: {:#?}", checked.wrong);
            assert!(
                checked.not_reached.is_empty(),
                "{case}: {:#?}",
                checked.not_reached
            );
        }
    }
}
