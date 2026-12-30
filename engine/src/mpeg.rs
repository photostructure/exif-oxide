//! Ports of subs from `lib/Image/ExifTool/MPEG.pm`, in source order.

use crate::exiftool::{get_tag_table, handle_tag, process_directory, set_file_type, HandleParms};
use crate::perl::{PerlError, Scalar};
use crate::reader::{hkeys, new_data_pt, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `ProcessFrameHeader($et, $tagTablePtr, @data)`: the bit fields of an audio
/// or video frame header.
fn process_frame_header(et: &mut ExifTool, table: &Scalar, data: &[u32]) -> Result<(), PerlError> {
    let mut tags = hkeys(table);
    tags.sort();
    for tag in tags {
        let Some(m) = regex::find_at(br"^Bit(\d{2})-?(\d{2})?", "", &tag, 0)? else {
            continue;
        };
        let number = |n| -> Option<usize> {
            let digits = regex::group(&tag, &m, n)?;
            std::str::from_utf8(digits).ok()?.parse().ok()
        };
        let b1 = number(1).expect("two digits");
        let b2 = number(2).filter(|&b2| b2 != 0).unwrap_or(b1);
        let index = b1 / 32;
        let Some(word) = data.get(index) else {
            return unsupported("MPEG video header cut short (Perl warns)");
        };
        let mask = (1 << (b2 - b1 + 1)) - 1;
        let val = (word >> (31 + 32 * index - b2)) & mask;
        let val = Some(Scalar::Int(i64::from(val)));
        handle_tag(et, table, &tag, val, HandleParms::default())?;
    }
    Ok(())
}

/// `ParseMPEGAudio($et, $buffPt, $mp3)`: 1 if there is an audio frame header,
/// of layer 3 if `mp3`.
pub(crate) fn parse_mpeg_audio(
    et: &mut ExifTool,
    buff: &[u8],
    mp3: bool,
) -> Result<i64, PerlError> {
    let is_mp3_file = et.member(b"FILE_EXT").to_bytes().as_ref() == b"MP3";
    let mut pos = 0;
    // find frame sync
    while let Some(m) = regex::find_at(br"\xff.{3}", "s", buff, pos)? {
        let header = buff[m.start..m.end].try_into().expect("four bytes");
        let word = u32::from_be_bytes(header); // get audio frame header word
        if word & 0xffe0_0000 != 0xffe0_0000 {
            pos = m.end - 2; // next possible location for frame sync
            continue;
        }
        // validate header as much as possible
        if word & 0x18_0000 == 0x08_0000 // 01 is a reserved version ID
            || word & 0x06_0000 == 0 // 00 is a reserved layer description
            || word & 0x00_f000 == 0 // 0000 is the "free" bitrate index
            || word & 0x00_f000 == 0x00_f000 // 1111 is a bad bitrate index
            || word & 0x00_0c00 == 0x00_0c00 // 11 is a reserved sampling frequency
            || word & 0x00_0003 == 0x00_0002 // 10 is a reserved emphasis
            || (mp3 && word & 0x06_0000 != 0x02_0000)
        // must be layer 3 for MP3
        {
            // give up easily unless this really should be an MP3 file
            if !is_mp3_file {
                return Ok(0);
            }
            pos = m.end - 1;
            continue;
        }
        // set file type if not done already
        set_file_type(et, None, None, None)?;

        let table = get_tag_table(b"Image::ExifTool::MPEG::Audio")?.expect("MPEG::Audio");
        process_frame_header(et, &table, &[word])?;

        let [vers, mode] = [&b"MPEG_Vers"[..], b"MPEG_Mode"].map(|name| et.member(name));
        if vers.is_defined() && mode.is_defined() {
            extract_vbr_info(et, buff, m.end, vers.to_iv(), mode.to_iv())?;
        }
        return Ok(1);
    }
    Ok(0)
}

/// ParseMPEGAudio's `while` loop that extracts the VBR information (ref
/// MP3::Info), from the Xing or Info header if the audio frame, whose header
/// ends at `pos`, has one. (The loop runs once: each `last` is a return here.)
fn extract_vbr_info(
    et: &mut ExifTool,
    buff: &[u8],
    mut pos: usize,
    v: i64,
    m: i64,
) -> Result<(), PerlError> {
    let len = buff.len();
    pos += match (v == 3, m == 3) {
        (true, true) => 17,
        (true, false) => 32,
        (false, true) => 9,
        (false, false) => 17,
    };
    if pos + 8 > len {
        return Ok(());
    }
    let header = &buff[pos..pos + 8];
    let is_vbr = !header.starts_with(b"Info"); // Info frame is not VBR (ref 5)
    if is_vbr && !header.starts_with(b"Xing") {
        return Ok(());
    }
    let xing_table = get_tag_table(b"Image::ExifTool::MPEG::Xing")?.expect("MPEG::Xing");
    let tag = |et: &mut ExifTool, id: &[u8], val: Scalar| {
        handle_tag(et, &xing_table, id, Some(val), HandleParms::default())
    };
    let int32 = |pos: usize| u32::from_be_bytes(buff[pos..pos + 4].try_into().expect("four bytes"));
    let mut vbr_scale = None;
    let flags = int32(pos + 4);
    pos += 8;
    // VBRFrames, VBRBytes
    for (flag, id) in [(0x01, b"1"), (0x02, b"2")] {
        if flags & flag != 0 {
            if pos + 4 > len {
                return Ok(());
            }
            if is_vbr {
                tag(et, id, Scalar::Int(int32(pos).into()))?;
            }
            pos += 4;
        }
    }
    if flags & 0x04 != 0 {
        // VBR_TOC (ignore toc for now)
        if pos + 100 > len {
            return Ok(());
        }
        pos += 100;
    }
    if flags & 0x08 != 0 {
        // VBRScale
        if pos + 4 > len {
            return Ok(());
        }
        let scale = i64::from(int32(pos));
        vbr_scale = Some(scale);
        if is_vbr {
            tag(et, b"3", Scalar::Int(scale))?;
        }
        pos += 4;
    }
    // process Lame header (ref 5)
    if flags & 0x10 != 0 {
        // Lame
        if pos + 348 > len {
            return Ok(());
        }
    } else if pos + 4 <= len && !matches!(&buff[pos..pos + 4], b"LAME" | b"GOGO") {
        // attempt to identify other encoders
        let index = |text: &[u8]| buff.windows(text.len()).position(|part| part == text);
        let lib = if index(b"RCA mp3PRO Encoder").is_some() {
            b"RCA mp3PRO".to_vec()
        } else if let Some(n) = index(b"THOMSON mp3PRO Encoder") {
            let mut lib = b"Thomson mp3PRO".to_vec();
            if let Some(version) = buff.get(n + 22..n + 28) {
                lib.push(b' ');
                lib.extend(version);
            }
            lib
        } else if index(b"MPGE").is_some() {
            b"Gogo (<3.0)".to_vec()
        } else {
            return Ok(());
        };
        tag(et, b"4", Scalar::Str(lib))?;
        return Ok(());
    }
    if len - pos < 9 {
        return Ok(());
    }
    let enc = &buff[pos..pos + 9];
    if enc >= &b"LAME3.90"[..] {
        tag(et, b"4", Scalar::from(enc))?;
        let Some(vbr_scale) = vbr_scale else {
            return unsupported("a Lame header without a VBR scale (Perl warns)");
        };
        if vbr_scale <= 100 {
            tag(et, b"5", Scalar::Int((100 - vbr_scale) / 10))?;
            tag(et, b"6", Scalar::Int((100 - vbr_scale) % 10))?;
        }
        let mut dir_info = DirInfo {
            data_pt: Some(new_data_pt(buff.to_vec())),
            dir_start: Some(pos as i64),
            dir_len: Some((len - pos) as i64),
            ..DirInfo::default()
        };
        let table = get_tag_table(b"Image::ExifTool::MPEG::Lame")?.expect("MPEG::Lame");
        process_directory(et, &mut dir_info, &table, None)?;
    } else {
        tag(et, b"4", Scalar::from(&buff[pos..len.min(pos + 20)]))?;
    }
    Ok(())
}

/// `ProcessMPEGVideo($et, $buffPt)`: 1 if this is a video frame header.
fn process_mpeg_video(et: &mut ExifTool, buff: &[u8]) -> Result<i64, PerlError> {
    let words: Vec<u32> = buff
        .chunks_exact(4)
        .take(2)
        .map(|word| u32::from_be_bytes(word.try_into().expect("four bytes")))
        .collect();
    let Some(&w1) = words.first() else {
        return Ok(0);
    };
    // validate as much as possible
    if w1 & 0x0000_00f0 == 0x0000_0000 // 0000 is a forbidden aspect ratio
        || w1 & 0x0000_00f0 == 0x0000_00f0 // 1111 is a reserved aspect ratio
        || w1 & 0x0000_000f == 0 // frame rate must be 1-8
        || w1 & 0x0000_000f > 8
    {
        return Ok(0);
    }
    // set file type if not done already
    if !et.member(b"FileType").is_true() {
        set_file_type(et, Some(b"MPEG"), None, None)?;
    }

    let table = get_tag_table(b"Image::ExifTool::MPEG::Video")?.expect("MPEG::Video");
    process_frame_header(et, &table, &words)?;
    Ok(1)
}

/// `ParseMPEGAudioVideo($et, $buffPt)`: 1 if an audio or video frame header
/// was found.
pub(crate) fn parse_mpeg_audio_video(et: &mut ExifTool, buff: &[u8]) -> Result<i64, PerlError> {
    let (mut found_audio, mut found_video, mut did_hdr) = (false, false, false);
    let mut rtn_val = 0;

    et.delete_member(b"AudioBitrate");
    et.delete_member(b"VideoBitrate");

    for m in regex::find_all(br"\0\0\x01(\xb3|\xc0)", "", buff)? {
        let video = buff[m.end - 1] == 0xb3;
        if !did_hdr {
            // make sure we didn't miss an audio frame sync before this (eg. MP3 file)
            // (the last byte of the 4-byte MP3 audio frame header word may be zero,
            // but the 2nd last must be non-zero, so we need only check to pos-3)
            if parse_mpeg_audio(et, &buff[..m.end - 3], false)? != 0 {
                found_audio = true;
            }
            did_hdr = true;
        }
        if if video { found_video } else { found_audio } {
            continue;
        }
        let dat = &buff[m.end..];
        if dat.len() < 4 {
            break;
        }
        let dat = &dat[..dat.len().min(256)];
        // process MPEG audio or video
        let found = if video {
            process_mpeg_video(et, dat)?
        } else {
            parse_mpeg_audio(et, dat, false)?
        };
        if found != 0 {
            rtn_val = 1;
            if video {
                found_video = true;
            } else {
                found_audio = true;
            }
            // done if we found audio and video
            if found_audio && found_video {
                break;
            }
        }
    }
    Ok(rtn_val)
}

/// `ProcessMPEG($et, $dirInfo)`: whether this is an MPEG file.
pub(crate) fn process_mpeg(et: &mut ExifTool) -> Result<i64, PerlError> {
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    if raf.read(&mut buff, 4) != 4 {
        return Ok(0);
    }
    if !regex::is_match_at(br"^\0\0\x01[\xb0-\xbf]", "", &buff)? {
        return Ok(0);
    }
    set_file_type(et, None, None, None)?;

    let raf = et.raf.as_mut().expect("open file");
    raf.seek(0, 0);
    if raf.read(&mut buff, 65536 * 4) == 0 {
        return Ok(0);
    }
    parse_mpeg_audio_video(et, &buff)
}
