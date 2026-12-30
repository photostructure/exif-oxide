//! Ports of subs from `lib/Image/ExifTool/Photoshop.pm`, in source order.
//! PSD and PSB files, the APP13 segment of a JPEG and the Photoshop IFD0 tag
//! of a TIFF hold Photoshop image resource blocks, which ProcessPhotoshop
//! walks. PSD and PSB files also hold layers, as the ImageSourceData tag of a
//! TIFF does.

use std::collections::BTreeMap;

use crate::exiftool::{
    get16s, get16u, get32u, get64, get8u, get_tag_info, get_tag_table, handle_tag,
    identify_trailer, metadata_path, process_binary_data, process_directory, process_trailers,
    set_byte_order, set_file_type, substr_bytes, warn, Found, HandleParms,
};
use crate::expr::port::reader_call;
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{as_offset, hdelete, hget, hset, new_data_pt, DataPt, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `$Image::ExifTool::MWG::strict`: undef until MWG::Load sets it. Loading
/// MWG.pm for its XMP tables doesn't call that sub, and the requests that do
/// (`-use MWG`, an MWG tag) are Unsupported, so it is never true here.
const MWG_STRICT: bool = false;

fn raf(et: &mut ExifTool) -> &mut RandomAccess {
    et.raf.as_mut().expect("open file")
}

/// `$raf->Read($buff, $len) == $len`
fn read_all(et: &mut ExifTool, buff: &mut Vec<u8>, len: i64) -> bool {
    raf(et).read(buff, len) as i64 == len
}

/// `$psb ? Get64u(\$data, $pos) : Get32u(\$data, $pos)`
fn get_size(et: &ExifTool, data: &[u8], pos: i64, psb: bool) -> Result<i64, PerlError> {
    as_offset(&if psb {
        get64(et, data, pos, false)?
    } else {
        get32u(et, data, pos)?
    })
}

/// The blocks whose size takes 8 bytes in a PSB file.
fn has_long_size(tag: &[u8]) -> Result<bool, PerlError> {
    regex::is_match_at(
        b"^(LMsk|Lr16|Lr32|Layr|Mt16|Mt32|Mtrn|Alph|FMsk|lnk2|FEid|FXid|PxSD)$",
        "",
        tag,
    )
}

/// `pack 'N*', unpack 'V*', $data`: each 4 bytes reversed.
fn swap_words(data: &[u8]) -> Vec<u8> {
    let (words, _) = data.as_chunks::<4>();
    words
        .iter()
        .flat_map(|[a, b, c, d]| [*d, *c, *b, *a])
        .collect()
}

/// `ConvertPascalString($et, $inStr)`: the Pascal strings, joined with ', '
/// and decoded.
pub(crate) fn convert_pascal_string(
    env: &mut EvalEnv,
    args: &[Scalar],
) -> Result<Scalar, PerlError> {
    let in_str = args[0].to_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < in_str.len() {
        let n = usize::from(in_str[i]);
        if i + n >= in_str.len() {
            break;
        }
        if i != 0 {
            out.extend_from_slice(b", ");
        }
        out.extend_from_slice(&in_str[i + 1..i + 1 + n]);
        i += n + 1;
    }
    decode_text(env, Scalar::Str(out))
}

/// `$et->Decode($val, $et->Options('CharsetPhotoshop') || 'Latin')`
pub(crate) fn decode_text(env: &mut EvalEnv, val: Scalar) -> Result<Scalar, PerlError> {
    let mut charset = env.reader.option("CharsetPhotoshop");
    if !charset.is_true() {
        charset = Scalar::from("Latin");
    }
    reader_call(env, "Image::ExifTool::Decode", &[val, charset])
}

/// `ProcessLayersAndMask($et, $dirInfo, $tagTablePtr)`: the layer and mask
/// information section of a PSD or PSB file. True on success, at the end of
/// the section.
fn process_layers_and_mask(et: &mut ExifTool, table: &Scalar) -> Result<bool, PerlError> {
    let mut data = Vec::new();
    // (no layer section in CS1 files)
    // (some words are 4 bytes in PSD files and 8 bytes in PSB)
    let (psb, psiz) = match et.member(b"FileType").to_bytes().as_ref() {
        b"PSD" => (false, 4),
        b"PSB" => (true, 8),
        _ => return Ok(false),
    };

    // read the layer information header
    if !read_all(et, &mut data, psiz * 2 + 2) {
        return Ok(false);
    }
    let tot = get_size(et, &data, 0, psb)?; // length of layer and mask info
    if tot == 0 {
        return Ok(true);
    }
    let end = raf(et).tell() as i64 - psiz - 2 + tot;
    let mut len = get_size(et, &data, psiz, psb)?; // length of layer info section
    let num = get16s(et, &data, psiz * 2)?.to_iv();
    // check for Lr16 block if layers length is 0
    if len == 0 && num == 0 {
        if !read_all(et, &mut data, 10) {
            return Ok(false);
        }
        if &data[2..] == b"8BIMLr16" {
            if !read_all(et, &mut data, psiz + 2) {
                return Ok(false);
            }
            len = get_size(et, &data, 0, psb)?;
        } else if &data[2..] == b"8BIMMt16" {
            // (have seen Mt16 before Lr16)
            if !read_all(et, &mut data, psiz) || !read_all(et, &mut data, 8) {
                return Ok(false);
            }
            if data == b"8BIMLr16" {
                if !read_all(et, &mut data, psiz + 2) {
                    return Ok(false);
                }
                len = get_size(et, &data, 0, psb)?;
            } else if !raf(et).seek(-18 - psiz, 1) {
                return Ok(false);
            }
        } else if !raf(et).seek(-10, 1) {
            return Ok(false);
        }
    }
    len += 2; // include layer count with layer info section
    if !raf(et).seek(-2, 1) {
        return Ok(false);
    }
    let mut dir_info = DirInfo {
        raf: true,
        dir_len: Some(len),
        ..DirInfo::default()
    };
    et.set_member(b"IsPSB", Scalar::from_bool(psb)); // set PSB flag
    process_layers(et, &mut dir_info, table)?;

    // seek to the end of this section and return success flag
    Ok(raf(et).seek(end, 0))
}

/// `ProcessChannelOptions($et, $dirInfo, $tagTablePtr)`: 13 bytes for each
/// channel, whose tags go in the group `Channel#`.
pub(crate) fn process_channel_options(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut start = dir_info.dir_start.unwrap_or(0);
    let end = start + dir_info.dir_len.unwrap_or(0);
    dir_info.dir_len = Some(13);
    let mut i = 0;
    while start + 13 <= end {
        let group = format!("Channel{i}");
        et.set_member(b"SET_GROUP1", Scalar::Str(group.into_bytes()));
        process_binary_data(et, dir_info, table)?;
        start += 13;
        dir_info.dir_start = Some(start);
        i += 1;
    }
    et.delete_member(b"SET_GROUP1");
    Ok(1)
}

/// `ProcessLayers($et, $dirInfo, $tagTablePtr)`: the layers, from the file
/// position on, starting with their count. `$$et{IsPSB}` says whether some
/// sizes take 8 bytes.
pub(crate) fn process_layers(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    // the number of entries for each tag of the additional layer information
    let mut count: BTreeMap<Vec<u8>, i64> = BTreeMap::new();
    let (mut buff, mut buf2) = (Vec::new(), Vec::new());
    let dir_len = dir_info.dir_len.unwrap_or(0);
    // %dinfo, and Start and Size
    let base = Some(raf(et).tell() as i64);
    let value = |buff: &[u8], data_pos: i64, start: i64, size: i64| HandleParms {
        data_pt: Some(new_data_pt(buff.to_vec())),
        base,
        data_pos: Some(data_pos),
        start: Some(start),
        size: Some(size),
        ..HandleParms::default()
    };
    // an entry for a layer that doesn't have the tag
    let blank = |tag: &[u8]| {
        Some(if tag == b"lsct" {
            Scalar::Int(0)
        } else {
            Scalar::from("")
        })
    };
    let mut pos = 0;
    if dir_len < 2 {
        return Ok(0);
    }
    if !read_all(et, &mut buff, 2) {
        return Ok(0);
    }
    // number of layers (first channel is transparency data if negative)
    let num = get16s(et, &buff, 0)?.to_iv().abs();
    let num_val = Some(Scalar::Int(num));
    handle_tag(et, table, b"_xcnt", num_val, HandleParms::default())?; // LayerCount
    pos += 2;
    let psb = et.member(b"IsPSB").is_true(); // is PSB format?
    let psiz = if psb { 8 } else { 4 };
    for i in 0..num {
        // process each layer
        if pos + 18 > dir_len || !read_all(et, &mut buff, 18) {
            break;
        }
        // save the layer rectangle
        handle_tag(et, table, b"_xrct", None, value(&buff, pos, 0, 16))?;
        let num_channels = get16u(et, &buff, 16)?.to_iv();
        let mut n = (2 + psiz) * num_channels; // size of channel information
        if !raf(et).seek(n, 1) {
            break;
        }
        pos += 18 + n;
        if pos + 20 > dir_len || !read_all(et, &mut buff, 20) {
            break;
        }
        // verify signature (/^(8BIM|MIB8)$/, and 4 bytes can't end with an
        // extra newline)
        if !matches!(&buff[..4], b"8BIM" | b"MIB8") {
            break;
        }
        handle_tag(et, table, b"_xbnd", None, value(&buff, pos, 4, 4))?;
        handle_tag(et, table, b"_xopc", None, value(&buff, pos, 8, 1))?;
        handle_tag(et, table, b"_xvis", None, value(&buff, pos, 10, 1))?;
        let nxt = pos + 16 + get32u(et, &buff, 12)?.to_iv();
        n = get32u(et, &buff, 16)?.to_iv(); // get size of layer mask data
        pos += 20 + n; // skip layer mask data
        if pos + 4 > dir_len || !(raf(et).seek(n, 1) && read_all(et, &mut buff, 4)) {
            break;
        }
        n = get32u(et, &buff, 0)?.to_iv(); // get size of layer blending ranges
        pos += 4 + n; // skip layer blending ranges data
        if pos + 1 > dir_len || !(raf(et).seek(n, 1) && read_all(et, &mut buff, 1)) {
            break;
        }
        n = buff[0].into(); // get length of layer name
        if pos + 1 + n > dir_len || !read_all(et, &mut buff, n) {
            break;
        }
        handle_tag(et, table, b"_xnam", None, value(&buff, pos + 1, 0, n))?;
        let mut frag = (n + 1) & 0x3;
        if frag != 0 && !raf(et).seek(4 - frag, 1) {
            break;
        }
        n = (n + 4) & 0xfffffffc; // +1 for length byte then pad to multiple of 4 bytes
        pos += n;
        // process additional layer info
        while pos + 12 <= nxt {
            if !read_all(et, &mut buff, 12) {
                break;
            }
            let mut dat = buff[..8].to_vec();
            if et.byte_order == *b"II" {
                dat = swap_words(&dat);
            }
            let (sig, tag) = dat.split_at(4);
            if !matches!(sig, b"8BIM" | b"8B64") {
                break; // verify signature
            }
            // (some structures have an 8-byte size word)
            if psb && has_long_size(tag)? {
                if pos + 16 > nxt || !read_all(et, &mut buf2, 4) {
                    break;
                }
                buff.extend_from_slice(&buf2);
                n = get_size(et, &buff, 8, true)?;
                pos += 4;
            } else {
                n = get_size(et, &buff, 8, false)?;
            }
            pos += 12;
            if pos + n > nxt {
                break;
            }
            frag = n & 0x3;
            if hget(table, tag).is_true() {
                // pad with empty entries if necessary to keep the same index for each item in the layer
                let entries = count.entry(tag.to_vec()).or_default();
                if !read_all(et, &mut buff, n) {
                    break;
                }
                while *entries < i {
                    handle_tag(et, table, tag, blank(tag), HandleParms::default())?;
                    *entries += 1;
                }
                handle_tag(et, table, tag, None, value(&buff, pos, 0, n))?;
                *entries += 1;
                if frag != 0 {
                    if !raf(et).seek(4 - frag, 1) {
                        break;
                    }
                    n += 4 - frag; // pad to multiple of 4 bytes
                }
            } else {
                if frag != 0 {
                    n += 4 - frag;
                }
                if !raf(et).seek(n, 1) {
                    break;
                }
            }
            pos += n; // step to start of next structure
        }
        pos = nxt;
    }
    // pad lists if necessary to have an entry for each layer
    for (tag, entries) in count {
        for _ in entries..num {
            handle_tag(et, table, &tag, blank(&tag), HandleParms::default())?;
        }
    }
    Ok(1)
}

/// `ProcessDocumentData($et, $dirInfo, $tagTablePtr)`: Photoshop's blocks in
/// the ImageSourceData tag of a TIFF. `$$dirInfo{RAF}` is at the start of the
/// data. Without it, the data is in `$$dirInfo{DataPt}`.
pub(crate) fn process_document_data(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    if dir_info.raf {
        return read_document_data(et, dir_info.dir_len.unwrap_or(0), table);
    }
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let start = dir_info.dir_start.unwrap_or(0);
    let len = data_pt.borrow().len() as i64;
    let mut data = RandomAccess::from_data_pt(data_pt);
    if start != 0 {
        data.seek(start, 0);
    }
    let dir_len = dir_info.dir_len.unwrap_or(len - start);
    // (nothing that reads the blocks uses $$et{RAF})
    let file = et.raf.replace(data);
    let result = read_document_data(et, dir_len, table);
    et.raf = file;
    result
}

/// ProcessDocumentData once it has its `$raf` and `$dirLen`.
fn read_document_data(et: &mut ExifTool, dir_len: i64, table: &Scalar) -> Result<i64, PerlError> {
    let mut pos = 36; // length of header
    let mut buff = Vec::new();
    let mut err: Option<&[u8]> = None;
    let psb = match read_all(et, &mut buff, pos).then_some(&buff[..]) {
        Some(b"Adobe Photoshop Document Data Block\0") => false,
        Some(b"Adobe Photoshop Document Data V0002\0") => true,
        _ => {
            warn(et, b"Invalid Photoshop Document Data", 0)?;
            return Ok(0);
        }
    };
    // set PSB flag (needed when handling Layers directory)
    et.set_member(b"IsPSB", Scalar::from_bool(psb));
    while pos + 12 <= dir_len {
        if !read_all(et, &mut buff, 8) {
            err = Some(b"Error reading document data");
            break;
        }
        // set byte order according to byte order of first signature
        if pos == 36 {
            let big = matches!(&buff[..4], b"8BIM" | b"8B64");
            set_byte_order(et, if big { b"MM" } else { b"II" });
        }
        if et.byte_order == *b"II" {
            buff = swap_words(&buff);
        }
        let (sig, tag) = buff.split_at(4);
        if !matches!(sig, b"8BIM" | b"8B64") {
            err = Some(b"Bad photoshop resource"); // verify signature
            break;
        }
        let tag = tag.to_vec();
        let n = if psb && has_long_size(&tag)? {
            if pos + 16 > dir_len {
                err = Some(b"Short PSB resource");
                break;
            }
            if !read_all(et, &mut buff, 8) {
                err = Some(b"Error reading PSB resource");
                break;
            }
            pos += 4;
            get_size(et, &buff, 0, true)?
        } else {
            if !read_all(et, &mut buff, 4) {
                err = Some(b"Error reading PSD resource");
                break;
            }
            get_size(et, &buff, 0, false)?
        };
        pos += 12;
        if pos + n > dir_len {
            err = Some(b"Truncated photoshop resource");
            break;
        }
        let pad = (4 - (n & 3)) & 3; // number of padding bytes
        let tag_info = hget(table, &tag);
        let fpos = raf(et).tell() as i64 + n + pad;
        if tag_info.is_true() {
            let subdir = hget(&tag_info, b"SubDirectory");
            if !subdir.is_true() {
                return unsupported("a Photoshop document data tag without a SubDirectory");
            }
            let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?
                .expect("GetTagTable gives a table or is Unsupported");
            let mut dir_info = DirInfo {
                raf: true,
                dir_len: Some(n),
                ..DirInfo::default()
            };
            process_directory(et, &mut dir_info, &sub_table, None)?;
        }
        if !raf(et).seek(fpos, 0) {
            err = Some(b"Seek error");
            break;
        }
        pos += n + pad; // step to start of next structure
    }
    if let Some(err) = err {
        warn(et, err, 0)?;
    }
    Ok(1)
}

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

/// `ProcessPSD($et, $dirInfo)`, reading: a PSD or PSB file.
pub(crate) fn process_psd(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut data = Vec::new();

    if !read_all(et, &mut data, 30) {
        return Ok(0);
    }
    let file_type: &[u8] = match &data[..6] {
        b"8BPS\0\x01" => b"PSD",
        b"8BPS\0\x02" => b"PSB",
        _ => return Ok(0),
    };
    set_byte_order(et, b"MM");
    set_file_type(et, Some(file_type), None, None)?; // set the FileType tag
    let dir_info = |data: &DataPt, len| DirInfo {
        data_pt: Some(data.clone()),
        dir_start: Some(0),
        dir_len: Some(len),
        dir_name: Some(b"Photoshop".to_vec()),
        ..DirInfo::default()
    };
    let mut len = get32u(et, &data, 26)?.to_iv();
    // process the header
    let table = get_tag_table(b"Image::ExifTool::Photoshop::Header")?.expect("Photoshop::Header");
    process_directory(et, &mut dir_info(&new_data_pt(data), 30), &table, None)?;
    // skip over color mode data
    let mut err = !raf(et).seek(len, 1);
    // read image resource section
    let mut data = Vec::new();
    if !read_all(et, &mut data, 4) {
        // ($err = 1, and then Read of an undefined length)
        return unsupported("Photoshop file that ends in its header (a Perl warning)");
    }
    len = get32u(et, &data, 0)?.to_iv();
    if !read_all(et, &mut data, len) {
        err = true;
    }
    let table = get_tag_table(b"Image::ExifTool::Photoshop::Main")?.expect("Photoshop::Main");
    if err {
        warn(et, b"File format error", 0)?;
        return Ok(1);
    }
    // read IRB resources
    process_photoshop(et, &mut dir_info(&new_data_pt(data), len), &table)?;
    // read layer and mask information section
    let table = get_tag_table(b"Image::ExifTool::Photoshop::Layers")?.expect("Photoshop::Layers");
    let mut data = Vec::new();
    if process_layers_and_mask(et, &table)?
        // read compression mode from image data section
        && read_all(et, &mut data, 2)
    {
        let mut dir_info = DirInfo {
            data_pt: Some(new_data_pt(data)),
            data_pos: Some(raf(et).tell() as i64 - 2),
            ..DirInfo::default()
        };
        let table =
            get_tag_table(b"Image::ExifTool::Photoshop::ImageData")?.expect("Photoshop::ImageData");
        process_directory(et, &mut dir_info, &table, None)?;
    }
    // process trailers if they exist
    if let Some(trailer) = identify_trailer(et, &mut None, 0)? {
        process_trailers(et, &mut None, trailer)?;
    }
    Ok(1)
}

/// The Photoshop.pm sub that table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::Photoshop::ConvertPascalString",
    port: convert_pascal_string,
    takes_reader: true,
    one_value: true,
}];
