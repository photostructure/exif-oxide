//! Ports of subs from `lib/Image/ExifTool/H264.pm`, in source order.

use crate::exiftool::{
    get_tag_info, get_tag_table, handle_tag, options_get, substr_bytes, warn, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, new_data_pt, ExifTool};
use crate::regex;

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// The hash NewBitStream returns.
struct BitStream<'a> {
    /// `DataPt` and `Len`
    data: &'a [u8],
    /// `Pos`: byte offset of next word to read
    pos: usize,
    /// `Mask`: mask for next bit to read (0 when all data has been read)
    mask: u32,
    /// `Word`: current data word
    word: u32,
}

/// `ReadNextWord($bstr)`: whether there is more data.
fn read_next_word(bstr: &mut BitStream) -> bool {
    let rest = &bstr.data[bstr.pos..];
    let bytes = &rest[..rest.len().min(4)];
    if bytes.is_empty() {
        return false;
    }
    bstr.word = bytes.iter().fold(0, |word, &b| word << 8 | u32::from(b));
    bstr.mask = 1 << (bytes.len() * 8 - 1);
    bstr.pos += bytes.len();
    true
}

/// `NewBitStream($dataPt)`: `None` if data is empty.
fn new_bit_stream(data: &[u8]) -> Option<BitStream<'_>> {
    let mut bstr = BitStream {
        data,
        pos: 0,
        mask: 0,
        word: 0,
    };
    read_next_word(&mut bstr).then_some(bstr)
}

/// `GetIntN($bstr, $bits)`
fn get_int_n(bstr: &mut BitStream, bits: usize) -> u64 {
    let mut val: u64 = 0;
    for _ in 0..bits {
        // (Perl's shift loses the top bit of 64, too)
        val <<= 1;
        if bstr.mask & bstr.word != 0 {
            val += 1;
        }
        bstr.mask >>= 1;
        if bstr.mask == 0 && !read_next_word(bstr) {
            break;
        }
    }
    val
}

/// `GetGolomb($bstr)`: an unsigned Exp-Golomb integer, or -1 past the end.
fn get_golomb(bstr: &mut BitStream) -> i128 {
    // first, count the number of zero bits to get the integer bit width
    let mut count = 0;
    while bstr.mask & bstr.word == 0 {
        count += 1;
        bstr.mask >>= 1;
        if bstr.mask == 0 && !read_next_word(bstr) {
            break;
        }
    }
    // then return the adjusted integer
    i128::from(get_int_n(bstr, count + 1)) - 1
}

/// `GetGolombS($bstr)`: a signed Exp-Golomb integer.
fn get_golomb_s(bstr: &mut BitStream) -> i128 {
    let val = get_golomb(bstr) + 1;
    if val & 1 != 0 {
        -(val >> 1)
    } else {
        val >> 1
    }
}

/// `DecodeScalingMatrices($bstr)`: read past the H.264 scaling matrices.
fn decode_scaling_matrices(bstr: &mut BitStream) {
    if get_int_n(bstr, 1) == 0 {
        return;
    }
    for i in 0..8 {
        let size = if i < 6 { 16 } else { 64 };
        if get_int_n(bstr, 1) == 0 {
            continue;
        }
        let (last, mut next) = (8, 8);
        for j in 0..size {
            if next != 0 {
                next = (last + get_golomb_s(bstr)) & 0xff;
            }
            if j == 0 && next == 0 {
                break;
            }
        }
    }
}

/// `ParseSeqParamSet($et, $tagTablePtr, $dataPt)`: the image size in a
/// sequence parameter set. (Perl reads the rest of it only for a test flag.)
fn parse_seq_param_set(et: &mut ExifTool, table: &Scalar, data: &[u8]) -> Result<(), PerlError> {
    // initialize our bitstream object
    let Some(mut stream) = new_bit_stream(data) else {
        return Ok(());
    };
    let bstr = &mut stream;
    let profile_idc = get_int_n(bstr, 8);
    get_int_n(bstr, 16); // constraints and level_idc
    get_golomb(bstr); // seq_parameter_set_id
    if profile_idc >= 100 {
        let chroma_format_idc = get_golomb(bstr);
        if chroma_format_idc == 3 {
            get_int_n(bstr, 1); // separate_colour_plane_flag
        }
        get_golomb(bstr); // bit_depth_luma_minus8
        get_golomb(bstr); // bit_depth_chroma_minus8
        get_int_n(bstr, 1); // qpprime_y_zero_transform_bypass_flag
        decode_scaling_matrices(bstr);
    }
    get_golomb(bstr); // log2_max_frame_num_minus4
    let pic_order_cnt_type = get_golomb(bstr);
    if pic_order_cnt_type == 0 {
        get_golomb(bstr); // log2_max_pic_order_cnt_lsb_minus4
    } else if pic_order_cnt_type == 1 {
        get_int_n(bstr, 1); // delta_pic_order_always_zero_flag
        get_golomb(bstr); // offset_for_non_ref_pic
        get_golomb(bstr); // offset_for_top_to_bottom_field
        let n = get_golomb(bstr); // num_ref_frames_in_pic_order_cnt_cycle
        for _ in 0..n {
            // (past the end, Perl goes on counting to $n without effect)
            if bstr.mask == 0 {
                break;
            }
            get_golomb(bstr); // offset_for_ref_frame[i]
        }
    }
    get_golomb(bstr); // num_ref_frames
    get_int_n(bstr, 1); // gaps_in_frame_num_value_allowed_flag
    let mut w = get_golomb(bstr); // pic_width_in_mbs_minus1
    let mut h = get_golomb(bstr); // pic_height_in_map_units_minus1
    let f = i128::from(get_int_n(bstr, 1)); // frame_mbs_only_flag
    if f == 0 {
        get_int_n(bstr, 1); // mb_adaptive_frame_field_flag
    }
    get_int_n(bstr, 1); // direct_8x8_inference_flag
    let mut largest = w.max(h);
    // convert image size to pixels
    w = (w + 1) * 16;
    h = (2 - f) * (h + 1) * 16;
    // account for cropping (if any)
    if get_int_n(bstr, 1) != 0 {
        let m = 4 - f * 2;
        let mut crop = |scale: i128| {
            let offset = get_golomb(bstr);
            largest = largest.max(offset);
            scale * offset
        };
        w -= crop(4); // frame_crop_left_offset
        w -= crop(4); // frame_crop_right_offset
        h -= crop(m); // frame_crop_top_offset
        h -= crop(m); // frame_crop_bottom_offset
    }
    // quick validity checks (just in case)
    if bstr.mask == 0 {
        return Ok(());
    }
    // (above this, Perl rounds the products)
    if largest >= 1 << 48 {
        return unsupported("H.264 image size in floating point");
    }
    if (160..=4096).contains(&w) && (120..=3072).contains(&h) {
        for (tag, val) in [(&b"ImageWidth"[..], w), (b"ImageHeight", h)] {
            let val = Some(Scalar::Int(val as i64));
            handle_tag(et, table, tag, val, HandleParms::default())?;
        }
    }
    Ok(())
}

/// `ProcessSEI($et, $dirInfo)`: whether H.264 Supplementary Enhancement
/// Information holds the MDPM records of an AVCHD video.
fn process_sei(et: &mut ExifTool, data: &[u8]) -> Result<bool, PerlError> {
    let end = data.len();
    let mut pos = 0;

    // scan through SEI payload for type 5 (the unregistered user data)
    let size = loop {
        // (a payload type or length: the sum of the bytes up to the first
        // that isn't 255)
        let mut number = || {
            let mut sum = 0;
            loop {
                let t = usize::from(*data.get(pos)?);
                pos += 1;
                sum += t;
                if t != 255 {
                    return Some(sum);
                }
            }
        };
        let Some(type_) = number() else {
            return Ok(false);
        };
        if type_ == 0x80 {
            return Ok(false); // terminator
        }
        let Some(size) = number() else {
            return Ok(false);
        };
        if pos + size > end {
            return Ok(false);
        }
        if type_ == 5 {
            break size; // exit loop to process user data now
        }
        pos += size;
    };

    // look for our 16-byte UUID
    // - plus "MDPM" for "ModifiedDVPackMeta"
    let uuid = b"\x17\xee\x8c\x60\xf8\x4d\x11\xd9\x8c\xd6\x08\0\x20\x0c\x9a\x66MDPM";
    if size <= 20 || !data[pos..].starts_with(uuid) {
        return Ok(false);
    }
    // parse the MDPM records in the UUID 17ee8c60f84d11d98cd60800200c9a66
    // unregistered user data payload
    let table = get_tag_table(b"Image::ExifTool::H264::MDPM")?.expect("H264::MDPM");
    let end = pos + size; // end of payload
    pos += 20; // skip UUID + "MDPM"
    let num = usize::from(data[pos]); // get entry count
    pos += 1;
    let mut last_tag = 0;
    // walk through entries in the MDPM payload
    let mut index = 0;
    while index < num && pos < end {
        let tag = data[pos];
        if tag <= last_tag {
            // should be in numerical order
            warn(et, b"Entries in MDPM directory are out of sequence", 0)?;
            break;
        }
        last_tag = tag;
        let mut buff = substr_bytes(data, pos as i64 + 1, 4);
        let id = tag.to_string().into_bytes();
        // (its own print conversion is only for tags of the Unknown option)
        if let Some(tag_info) = get_tag_info(et, &table, &id, None)?.info().cloned() {
            // combine with next value(s) if necessary
            let mut combine = hget(&hget(&table, &id), b"Combine").to_iv();
            while combine != 0 {
                if pos + 5 >= end {
                    break;
                }
                // must be consecutive tag ID's
                if u16::from(data[pos + 5]) != u16::from(last_tag) + 1 {
                    break;
                }
                pos += 5;
                buff.extend(substr_bytes(data, pos as i64 + 1, 4));
                index += 1;
                last_tag += 1;
                combine -= 1;
            }
            let parms = HandleParms {
                tag_info: Some(tag_info),
                size: Some(buff.len() as i64),
                data_pt: Some(new_data_pt(buff)),
                ..HandleParms::default()
            };
            handle_tag(et, &table, &id, None, parms)?;
        }
        pos += 5;
        index += 1;
    }
    Ok(true)
}

/// `ParseH264Video($et, $dataPt)`: 1 if we want to parse more of these. (Only
/// ParsePID calls it, which leaves the ExtractEmbedded option Unsupported.)
pub(crate) fn parse_h264_video(et: &mut ExifTool, data: &[u8]) -> Result<i64, PerlError> {
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option");
    }
    let table = get_tag_table(b"Image::ExifTool::H264::Main")?.expect("H264::Main");
    let mut parse_nal_unit = vec![0x06, 0x07]; // NAL unit types to parse
    let mut found_user_data = false;
    let len = data.len();
    let (mut pos, mut search) = (0, 0);
    while pos < len {
        // find start of next NAL unit
        let (next_pos, end) = match regex::find_at(br"(\0{2,3}\x01)", "", data, search)? {
            Some(m) => {
                search = m.end;
                if pos == 0 {
                    pos = m.end;
                    continue;
                }
                (m.end, m.start)
            }
            None if pos == 0 => break,
            None => (len, len),
        };
        // parse NAL unit from $pos to $end
        let nal_unit_type = data[pos];
        pos += 1;
        // check forbidden_zero_bit
        if nal_unit_type & 0x80 != 0 {
            warn(et, b"H264 forbidden bit error", 0)?;
            break;
        }
        let nal_unit_type = nal_unit_type & 0x1f;
        // ignore this NAL unit unless we will parse it
        if !parse_nal_unit.contains(&nal_unit_type) {
            pos = next_pos;
            continue;
        }
        // read NAL unit (and convert all 0x000003's to 0x0000 as per spec.)
        let mut buff = Vec::new();
        let mut from = (pos + 1).min(len);
        while let Some(m) = regex::find_at(br"\0\0\x03", "", data, from)? {
            if m.end > end {
                break;
            }
            buff.extend(&data[pos..m.end - 1]);
            pos = m.end;
            from = m.end;
        }
        buff.extend(&data[pos..end]);
        pos = next_pos;
        search = next_pos;

        if nal_unit_type == 0x06 {
            // sei_rbsp (supplemental enhancement info)
            // process only the first SEI unless ExtractEmbedded is set
            if et.member(b"GotNAL06").is_true() {
                continue;
            }
            found_user_data = process_sei(et, &buff)?;
            // keep parsing SEI's until we find the user data
            if !found_user_data {
                continue;
            }
            et.set_member(b"GotNAL06", Scalar::Int(1));
        } else {
            // sequence_parameter_set_rbsp
            // process this NAL unit type only once
            if et.member(b"GotNAL07").is_true() {
                continue;
            }
            et.set_member(b"GotNAL07", Scalar::Int(1));
            parse_seq_param_set(et, &table, &buff)?;
        }
        // we were successful, so don't parse this NAL unit type again
        parse_nal_unit.retain(|&t| t != nal_unit_type);
    }
    // parse one extra H264 frame if we didn't find the user data in this one
    // (Panasonic cameras don't put the SEI in the first frame)
    if found_user_data || et.member(b"ParsedH264").is_true() {
        return Ok(0);
    }
    et.set_member(b"ParsedH264", Scalar::Int(1));
    Ok(1)
}
