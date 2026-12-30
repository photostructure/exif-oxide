//! Ports of subs from `lib/Image/ExifTool/ID3.pm`, in source order, as far as
//! a file without ID3 information or MPEG audio goes.

use crate::exiftool::require_module;
use crate::mpeg::{parse_mpeg_audio, parse_mpeg_audio_video};
use crate::perl::{PerlError, Scalar};
use crate::reader::ExifTool;
use crate::regex;

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `ProcessID3($et, $dirInfo)`: whether the file starts or ends with ID3
/// information. (A file that has some, or Lyrics3 text, is Unsupported.)
fn process_id3(et: &mut ExifTool) -> Result<i64, PerlError> {
    // avoid infinite recursion
    et.set_member(b"DoneID3", Scalar::Int(1));
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    // read first 3 bytes of file
    raf.seek(0, 0);
    if raf.read(&mut buff, 3) != 3 {
        return Ok(0);
    }
    // identify ID3v2 header
    if buff == b"ID3" {
        return unsupported("ID3v2 header");
    }
    // read ID3v1 trailer if it exists
    if raf.seek(-128, 2) && raf.read(&mut buff, 128) == 128 && buff.starts_with(b"TAG") {
        return unsupported("ID3v1 trailer");
    }
    // read Lyrics3 trailer if it exists
    if raf.seek(-15, 2)
        && raf.read(&mut buff, 15) == 15
        && regex::is_match_at(b"^(.{6})LYRICS(END|200)$", "", &buff)?
    {
        return unsupported("Lyrics3 trailer");
    }
    // return file pointer to start of file to read audio data if necessary
    raf.seek(0, 0);
    Ok(0)
}

/// `ProcessMP3($et, $dirInfo)`: whether this is an MP3 file, or another one
/// that starts with MPEG data. ExtractInfo tries it for every file that its own
/// type's reader refuses.
pub(crate) fn process_mp3(et: &mut ExifTool) -> Result<i64, PerlError> {
    // must first check for leading/trailing ID3 information
    if !et.member(b"DoneID3").is_true() {
        process_id3(et)?;
    }
    // scan further into a file that should be an MP3
    let ext = et.member(b"FILE_EXT");
    let scan_len = if ext.to_bytes().as_ref() == b"MP3" {
        8192
    } else {
        256
    };
    let mut buff = Vec::new();
    if et
        .raf
        .as_mut()
        .expect("open file")
        .read(&mut buff, scan_len)
        == 0
    {
        return Ok(0);
    }
    require_module("Image::ExifTool::MPEG")?;
    if regex::is_match_at(br"\0\0\x01(\xb3|\xc0)", "", &buff)? {
        // look for A/V headers in first 64kB
        let raf = et.raf.as_mut().expect("open file");
        let mut buf2 = Vec::new();
        raf.read(&mut buf2, 0x10000 - scan_len);
        buff.extend(buf2);
        if parse_mpeg_audio_video(et, &buff)? != 0 {
            return unsupported("MPEG audio or video headers");
        }
        return Ok(0);
    }
    // look for audio frame sync in first $scanLen bytes
    // (set MP3 flag to 1 so this will fail unless layer 3 audio)
    let mp3 = ext.to_bytes().as_ref() != b"MUS"; // MUS files are MP2
    if parse_mpeg_audio(et, &buff, mp3)? != 0 {
        return unsupported("MPEG audio");
    }
    Ok(0)
}
