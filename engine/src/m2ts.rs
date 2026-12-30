//! Ports of subs from `lib/Image/ExifTool/M2TS.pm`, in source order, as far as
//! they go without the ExtractEmbedded option.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::exiftool::{
    get16u, get32u, get8u, get_int, get_tag_table, handle_tag, options_get, require_module,
    set_byte_order, set_file_type, substr_bytes, warn, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hget, package_var, ExifTool};
use crate::regex;

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

fn raf(et: &mut ExifTool) -> &mut RandomAccess {
    et.raf.as_mut().expect("open file")
}

/// `$et->HandleTag($tagTablePtr, $tag, $val)`
fn tag(et: &mut ExifTool, table: &Scalar, tag: &str, val: i64) -> Result<(), PerlError> {
    let val = Some(Scalar::Int(val));
    handle_tag(et, table, tag.as_bytes(), val, HandleParms::default())?;
    Ok(())
}

/// `ParseAC3Audio($et, $dataPt)`
fn parse_ac3_audio(et: &mut ExifTool, data: &[u8]) -> Result<(), PerlError> {
    if let Some(m) = regex::find_at(br"\x0b\x77..(.)", "s", data, 0)? {
        let sample_rate = data[m.end - 1] >> 6;
        let table = get_tag_table(b"Image::ExifTool::M2TS::AC3")?.expect("M2TS::AC3");
        tag(et, &table, "AudioSampleRate", sample_rate.into())?;
    }
    Ok(())
}

/// `ParseAC3Descriptor($et, $dataPt)`
fn parse_ac3_descriptor(et: &mut ExifTool, data: &[u8]) -> Result<(), PerlError> {
    let &[_, v1, v2, ..] = data else {
        return Ok(());
    };
    let table = get_tag_table(b"Image::ExifTool::M2TS::AC3")?.expect("M2TS::AC3");
    tag(et, &table, "AudioBitrate", (v1 >> 2).into())?;
    tag(et, &table, "SurroundMode", (v1 & 0x03).into())?;
    tag(et, &table, "AudioChannels", ((v2 >> 1) & 0x0f).into())
}

/// `ParsePID($et, $pid, $type, $pidName, $dataPt)`: 0 = stream parsed OK, 1 =
/// stream parsed but we want to parse more of these, -1 = can't parse yet
/// because we don't know the type. (A type below 0, for a dashcam's GPS
/// program that isn't in the Program Map Table, needs ExtractEmbedded.)
fn parse_pid(
    et: &mut ExifTool,
    pid: i64,
    type_: Option<i64>,
    data: &[u8],
) -> Result<i64, PerlError> {
    // can't parse until we know the type (Program Map Table may be later in the stream)
    let Some(type_) = type_ else {
        return Ok(-1);
    };
    match type_ {
        0x01 | 0x02 => {
            // MPEG-1/MPEG-2 Video
            require_module("Image::ExifTool::MPEG")?;
            crate::mpeg::parse_mpeg_audio_video(et, data)?;
        }
        0x03 | 0x04 => {
            // MPEG-1/MPEG-2 Audio
            require_module("Image::ExifTool::MPEG")?;
            crate::mpeg::parse_mpeg_audio(et, data, false)?;
        }
        6 if pid == 0x0300 => {
            let viidure = br"^Viidure(20\d{2})/(\d{2})/(\d{2}) (\d{2}:\d{2}:\d{2}) ([NS]):(\S+) ([EW]):(\S+) (\S+) km/h (\S+) (\S+) (\S+) x:(\S+) y:(\S+) z:(\S+)";
            if data.starts_with(b"LIGOGPSINFO") || regex::is_match_at(viidure, "s", data)? {
                return unsupported("dashcam GPS in an M2TS file");
            }
        }
        0x1b => {
            // H.264 Video
            require_module("Image::ExifTool::H264")?;
            let more = crate::h264::parse_h264_video(et, data)?;
            if !options_get(et, "Validate").is_true() {
                let msg = b"The ExtractEmbedded option may find more tags in the video data";
                warn(et, msg, 7)?;
            }
            return Ok(more);
        }
        0x81 | 0x87 | 0x91 => parse_ac3_audio(et, data)?, // AC-3 audio
        // packetized metadata (look for MISB code starting after 5-byte header)
        0x15 if regex::is_match_at(br"^.{5}\x06\x0e\x2b\x34", "s", data)? => {
            return unsupported("MISB metadata in an M2TS file");
        }
        _ => {}
    }
    Ok(0)
}

/// PID's that may contain GPS info (`%gpsPID`)
const GPS_PID: [i64; 4] = [0x0300, 0x01e4, 0x0e1b, 0x0e1a];

/// `ProcessM2TS($et, $dirInfo)`: 1 on success, 0 if this wasn't a valid M2TS
/// file.
pub(crate) fn process_m2ts(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut buff = Vec::new();

    // read enough to guarantee 2 sync bytes
    if raf(et).read(&mut buff, 383) != 383 {
        return Ok(0);
    }
    // test for magic number (sync byte is the only thing we can safely check)
    let sync = |i: usize| buff[i] == 0x47;
    let Some(first) = (0..=190).find(|&i| sync(i) && (sync(i + 188) || sync(i + 192))) else {
        return Ok(0);
    };
    // (length of timecode = 0 or 4 bytes)
    let mut tc_len = if sync(first + 188) { 0 } else { 4 };
    let mut start = first as i64 - tc_len;
    // we may need to try the validation twice to handle the edge case
    // where the first byte of a timecode is 0x47 and we were fooled
    // into thinking there was no timecode
    let (p_len, read_size) = 'try_: loop {
        if start < 0 {
            start += 192; // (if all or part of first timecode was missing)
        }
        let p_len = 188 + tc_len;
        let read_size = 64 * p_len; // size of our read buffer
        raf(et).seek(start, 0); // rewind to start
        if (raf(et).read(&mut buff, read_size) as i64) < p_len * 4 {
            return Ok(0); // require at least 4 packets
        }
        // validate the sync byte in the next 3 packets
        for j in 1..4 {
            if buff[(tc_len + p_len * j) as usize] == b'G' {
                continue;
            }
            if tc_len != 0 {
                return Ok(0);
            }
            tc_len = 4;
            start -= 4;
            continue 'try_;
        }
        break (p_len, read_size); // success!
    };
    // (use M2T instead of M2TS just as an indicator that there is no timecode)
    let file_type: &[u8] = if tc_len != 0 { b"M2TS" } else { b"M2T" };
    set_file_type(et, Some(file_type), None, None)?;
    if start != 0 {
        warn(et, b"File doesn't begin with the start of a packet", 0)?;
    }
    set_byte_order(et, b"MM");
    let table = get_tag_table(b"Image::ExifTool::M2TS::Main")?.expect("M2TS::Main");
    let table_ids = package_var("my %Image::ExifTool::M2TS::tableID")?;
    let stream_types = package_var("my %Image::ExifTool::M2TS::streamType")?;
    let no_syntax = package_var("my %Image::ExifTool::M2TS::noSyntax")?;
    if options_get(et, "ExtractEmbedded").is_true() {
        return unsupported("ExtractEmbedded option for an M2TS file");
    }

    // PIDs in the PID lookup (the keys of %pidName)
    let mut named = HashSet::from([0, 1, 2, 0x1fff]);
    let mut did_pid = HashMap::from([(1, false), (2, false), (0x1fff, false)]);
    // lookup for stream PID's that we still need to parse
    let mut need_pid = HashSet::from([0]);
    let mut pmt = HashSet::new();
    let mut pid_type: HashMap<i64, i64> = HashMap::new();
    let mut data: HashMap<i64, Vec<u8>> = HashMap::new();
    let mut sect_len: HashMap<i64, i64> = HashMap::new();
    let mut pack_len: HashMap<i64, i64> = HashMap::new();
    let mut from_start: HashSet<i64> = HashSet::new();
    let (mut start_time, mut end_time, mut fwd_time) = (None, None, None);
    // the position in the file to scan back from, and how far back we will
    // go, both relative to the EOF
    let mut back_scan: Option<i64> = None;
    let mut max_back = 0;
    let mut p_end: i64 = 0;

    // parse packets from MPEG-2 Transport Stream
    loop {
        if need_pid.is_empty() {
            if start_time.is_none() {
                break;
            }
            // reconfigure to seek backwards for last PCR
            if back_scan.is_none() {
                let save_time: Option<i64> = end_time.take();
                if options_get(et, "FastScan").is_true() {
                    break;
                }
                // remember how far we got when reading forward through the file
                let fwd_pos = raf(et).tell() as i64 - buff.len() as i64 + p_end;
                // determine the position of the last packet relative to the EOF
                if !raf(et).seek(0, 2) {
                    break;
                }
                let fsize = raf(et).tell() as i64;
                let back = fsize / p_len * p_len - fsize;
                // set limit on how far back we will go
                max_back = fwd_pos - fsize;
                // scan back a maximum of 512k (have seen last PCR at -276k)
                let n_max = 512000 / p_len; // max packets to backscan
                if n_max < -max_back / p_len {
                    max_back = back - n_max * p_len;
                } else {
                    // use this time if none found in all remaining packets
                    fwd_time = save_time;
                }
                p_end = 0;
                back_scan = Some(back);
            }
        }
        let mut pos;
        // read more if necessary
        if let Some(back) = &mut back_scan {
            if end_time.is_some() {
                break;
            }
            p_end -= 2 * p_len; // step back to previous packet
            pos = p_end;
            if pos < 0 {
                // read another buffer from end of file
                if *back <= max_back {
                    break;
                }
                let buff_len = (*back - max_back).min(read_size);
                *back -= buff_len;
                if !raf(et).seek(*back, 2) || raf(et).read(&mut buff, buff_len) as i64 != buff_len {
                    break;
                }
                p_end = buff_len - p_len;
                pos = p_end;
            }
        } else {
            pos = p_end;
            if pos + p_len > buff.len() as i64 {
                if (raf(et).read(&mut buff, read_size) as i64) < p_len {
                    break;
                }
                p_end = 0;
                pos = 0;
            }
        }
        p_end += p_len;
        // decode the packet prefix
        pos += tc_len;
        let prefix = get_int(et, &buff, pos, 4)?;
        // validate sync byte
        if prefix & 0xff00_0000 != 0x4700_0000 {
            if back_scan.is_none() {
                warn(et, b"M2TS synchronization error", 0)?;
            }
            break;
        }
        let payload_unit_start_indicator = prefix & 0x0040_0000 != 0;
        let pid = (prefix & 0x001f_ff00) >> 8; // packet ID
        let adaptation_field_exists = prefix & 0x0000_0020 != 0;
        let payload_data_exists = prefix & 0x0000_0010 != 0;

        pos += 4;
        // handle adaptation field
        if adaptation_field_exists {
            let len = get_int(et, &buff, pos, 1)?;
            pos += 1;
            if pos + len > p_end {
                warn(et, b"Invalid adaptation field length", 0)?;
                break;
            }
            // read PCR value for calculation of Duration
            if len > 6 {
                let flags = get_int(et, &buff, pos, 1)?;
                if flags & 0x10 != 0 {
                    // PCR_flag
                    // combine 33-bit program_clock_reference_base and 9-bit extension
                    let pcr_base = get32u(et, &buff, pos + 1)?.to_iv();
                    let pcr_ext = get16u(et, &buff, pos + 5)?.to_iv();
                    // ignore separate programs (PID's) and store just the
                    // first and last timestamps found in the file (is this OK?)
                    let time = 300 * (2 * pcr_base + (pcr_ext >> 15)) + (pcr_ext & 0x01ff);
                    end_time = Some(time);
                    start_time.get_or_insert(time);
                }
            }
            pos += len;
        }

        // all done with this packet unless it carries a payload
        // or if we are just looking for the last timestamp
        if !payload_data_exists || back_scan.is_some() {
            continue;
        }

        // decode payload data
        if pid == 0 || pmt.contains(&pid) {
            // program association table, program map table(s)
            // must interpret pointer field if payload_unit_start_indicator is set
            let buf2;
            if payload_unit_start_indicator {
                // skip to start of section
                let pointer_field = get8u(&buff, pos)?;
                if !pointer_field.is_defined() {
                    return unsupported("M2TS section cut short (Perl warns)");
                }
                pos += 1 + pointer_field.to_iv();
                if pos >= p_end {
                    warn(et, b"Bad pointer field", 0)?;
                    break;
                }
                buf2 = substr_bytes(&buff, p_end - p_len, p_len);
                pos -= p_end - p_len;
            } else {
                // not the start of a section
                let Some(&sect) = sect_len.get(&pid) else {
                    continue;
                };
                let section = data.entry(pid).or_default();
                let more = sect - section.len() as i64;
                // (Perl takes $pos, which counts from the start of $buff, from
                // the length of a packet, so this is often negative: then
                // substr leaves out that many bytes at the end of $buff)
                let size = (p_len - pos).min(more);
                let len = match size {
                    0.. => size,
                    _ => buff.len() as i64 + size - pos,
                };
                section.extend(substr_bytes(&buff, pos, len));
                if size != more {
                    continue;
                }
                // we have the complete section now, so put into $buf2 for parsing
                buf2 = data.remove(&pid).expect("a section");
                pos = 0;
                from_start.remove(&pid);
                sect_len.remove(&pid);
            }
            let slen = buf2.len() as i64; // section length
            if pos + 8 > slen {
                warn(et, b"Truncated payload", 0)?;
                break;
            }
            // validate table ID
            let table_id = get_int(et, &buf2, pos, 1)?;
            let expected_id = if pid == 0 { 0x00 } else { 0x02 };
            if table_id != expected_id {
                need_pid.remove(&pid);
                did_pid.insert(pid, true);
                continue;
            }
            let name = hget(&table_ids, table_id.to_string().as_bytes());
            let name = format!("{} Table", String::from_utf8_lossy(&name.to_bytes()));
            // validate section syntax indicator for parsed tables (PAT, PMT)
            let section_syntax_indicator = get_int(et, &buf2, pos + 1, 1)? & 0xc0;
            if section_syntax_indicator != 0x80 {
                warn(et, format!("Bad {name}").as_bytes(), 0)?;
                break;
            }
            let section_length = get_int(et, &buf2, pos + 1, 2)? & 0x0fff;
            if section_length > 1021 {
                warn(et, format!("Invalid {name} length").as_bytes(), 0)?;
                break;
            }
            // (3 bytes for table_id + section_length)
            if slen < section_length + 3 {
                // must wait until we have the full section
                data.insert(pid, substr_bytes(&buf2, pos, slen));
                sect_len.insert(pid, section_length + 3);
                continue;
            }
            let end = pos + section_length + 3 - 4; // (don't read 4-byte CRC)
            pos += 8;
            if pid == 0 {
                // decode PAT (Program Association Table)
                while pos <= end - 4 {
                    if pos + 4 > slen {
                        return unsupported("M2TS section cut short (Perl warns)");
                    }
                    let program_map_pid = get_int(et, &buf2, pos + 2, 2)? & 0x1fff;
                    pmt.insert(program_map_pid); // save our PMT PID's
                    named.insert(program_map_pid);
                    if !did_pid.get(&program_map_pid).is_some_and(|&did| did) {
                        need_pid.insert(program_map_pid);
                    }
                    pos += 4;
                }
            } else {
                // decode PMT (Program Map Table)
                if pos + 4 > slen {
                    warn(et, b"Truncated PMT", 0)?;
                    break;
                }
                let pcr_pid = get_int(et, &buf2, pos, 2)? & 0x1fff;
                let program_info_length = get_int(et, &buf2, pos + 2, 2)? & 0x0fff;
                named.insert(pcr_pid);
                pos += 4;
                if pos + program_info_length > slen {
                    warn(et, b"Truncated program info", 0)?;
                    break;
                }
                pos += program_info_length; // skip descriptors (for now)
                while pos <= end - 5 {
                    if pos + 5 > slen {
                        return unsupported("M2TS section cut short (Perl warns)");
                    }
                    let stream_type = get_int(et, &buf2, pos, 1)?;
                    let elementary_pid = get_int(et, &buf2, pos + 1, 2)? & 0x1fff;
                    let es_info_length = get_int(et, &buf2, pos + 3, 2)? & 0x0fff;
                    // (undef for a reserved or private type)
                    let str_ = hget(&stream_types, stream_type.to_string().as_bytes());
                    let str_ = str_.to_bytes();
                    if let Some(m) = regex::find_at(b"(Audio|Video)", "", &str_, 0)? {
                        if !named.contains(&elementary_pid) {
                            let kind = String::from_utf8_lossy(&str_[m.start..m.end]);
                            tag(et, &table, &format!("{kind}StreamType"), stream_type)?;
                        }
                        // we want to parse all Audio and Video streams
                        if !did_pid.get(&elementary_pid).is_some_and(|&did| did) {
                            need_pid.insert(elementary_pid);
                        }
                    }
                    // save PID type and name string
                    named.insert(elementary_pid);
                    pid_type.insert(elementary_pid, stream_type);
                    pos += 5;
                    if pos + es_info_length > slen {
                        warn(et, b"Truncated ES info", 0)?;
                        break;
                    }
                    // parse elementary stream descriptors
                    let mut j = 0;
                    while j < es_info_length - 2 {
                        let descriptor_tag = get_int(et, &buf2, pos + j, 1)?;
                        let descriptor_length = get_int(et, &buf2, pos + j + 1, 1)?;
                        j += 2;
                        if j + descriptor_length > es_info_length {
                            break;
                        }
                        let desc = substr_bytes(&buf2, pos + j, descriptor_length);
                        j += descriptor_length;
                        // parse type-specific descriptor information (once)
                        if !did_pid.get(&pid).is_some_and(|&did| did) && descriptor_tag == 0x81 {
                            parse_ac3_descriptor(et, &desc)?; // AC-3
                        }
                    }
                    pos += es_info_length;
                }
            }
        } else if !did_pid.contains_key(&pid) {
            let type_ = pid_type.get(&pid).copied();
            // save data from the start of each elementary stream
            if payload_unit_start_indicator {
                // we must have a whole section, so parse now
                // (start fresh even if we couldn't process this PID yet)
                if let Some(section) = data.remove(&pid) {
                    let more = parse_pid(et, pid, type_, &section)?;
                    from_start.remove(&pid);
                    if more == 0 {
                        need_pid.remove(&pid);
                        did_pid.insert(pid, true);
                        continue;
                    }
                    // we found this PID but we still want more
                    need_pid.insert(pid);
                }
                // check for a PES header
                if pos + 6 > p_end {
                    continue;
                }
                let start_code = get_int(et, &buff, pos, 4)?;
                if start_code & 0xffff_ff00 != 0x0000_0100 {
                    continue;
                }
                let stream_id = start_code & 0xff;
                let pes_packet_length = get_int(et, &buff, pos + 4, 2)?;
                pos += 6;
                if !hget(&no_syntax, stream_id.to_string().as_bytes()).is_true() {
                    if pos + 3 > p_end {
                        continue;
                    }
                    // validate PES syntax
                    let syntax = get_int(et, &buff, pos, 1)? & 0xc0;
                    if syntax != 0x80 {
                        warn(et, b"Bad PES syntax", 0)?;
                        continue;
                    }
                    // skip PES header
                    let pes_header_data_length = get_int(et, &buff, pos + 2, 1)?;
                    pos += 3 + pes_header_data_length;
                    if pos >= p_end {
                        continue;
                    }
                }
                data.insert(pid, substr_bytes(&buff, pos, p_end - pos));
                // set flag that we read this payload from the start
                from_start.insert(pid);
                // save the packet length
                if pes_packet_length > 8 {
                    pack_len.insert(pid, pes_packet_length - 8);
                } else {
                    pack_len.remove(&pid);
                }
            } else {
                // (vsys a6l dashcam GPS record doesn't have a start indicator)
                if !data.contains_key(&pid) && !GPS_PID.contains(&pid) {
                    continue;
                }
                // accumulate data for each elementary stream
                let part = &buff[pos as usize..p_end as usize];
                data.entry(pid).or_default().extend(part);
            }
            // save only the first 256 bytes of most streams, except for
            // unknown, H.264 or metadata streams where we save up to 1 kB
            let save_len = match type_ {
                None | Some(0 | 0x1b) => 1024,
                // use 1024 or actual size of metadata packet if smaller
                Some(0x15) => pack_len.get(&pid).map_or(1024, |&len| len.min(1024)),
                Some(_) => 256,
            };
            if data[&pid].len() as i64 >= save_len {
                let more = parse_pid(et, pid, type_, &data[&pid])?;
                if more < 0 {
                    continue; // wait for program map table (hopefully not too long)
                }
                data.remove(&pid);
                // don't stop parsing if we weren't successful and may have missed the start
                if !from_start.remove(&pid) || more != 0 {
                    need_pid.insert(pid); // parse more of these
                    continue;
                }
                need_pid.remove(&pid);
                did_pid.insert(pid, true);
            }
            continue;
        }
        if need_pid.remove(&pid) {
            // we found and parsed a section with this PID, so
            // delete from the lookup of PID's we still need to parse
            did_pid.insert(pid, true);
        }
    }

    // calculate Duration if available
    if let (Some(start_time), Some(mut end_time)) = (start_time, end_time.or(fwd_time)) {
        if start_time > end_time {
            end_time += 0x8000_0000 * 1200; // handle 33-bit wrap
        }
        tag(et, &table, "Duration", end_time - start_time)?;
    }

    // parse any remaining partial PID streams
    let data: BTreeMap<String, (i64, Vec<u8>)> = data
        .into_iter()
        .map(|(pid, data)| (pid.to_string(), (pid, data)))
        .collect();
    for (pid, data) in data.values() {
        parse_pid(et, *pid, pid_type.get(pid).copied(), data)?;
    }
    Ok(1)
}
