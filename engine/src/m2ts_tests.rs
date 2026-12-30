//! M2TS.pm, H264.pm and MPEG.pm ports against vendored ExifTool: ExifTool's
//! own M2TS.mts, and transport streams made here.

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::replay::tests::repo;

/// The PIDs of the streams made here.
const PMT: u16 = 0x100;
const VIDEO: u16 = 0x1011;
const AUDIO: u16 = 0x1100;

/// Read each (name, file, expected text) in one session with the image data
/// hash, and require the text in ExifTool's output for that file; then read
/// them all again in the reverse order with -fast.
fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let command = |options: &str, (name, data, _): &(&str, Vec<u8>, &str)| -> Vec<String> {
        let file = dir.write(&format!("{}.ts", name.replace(' ', "_")), data);
        let args = options.split(' ').map(String::from);
        args.chain([file.to_str().expect("path").into()]).collect()
    };
    let hash = "-j -struct -G -all -api requesttags=imagedatahash";
    let mut commands: Vec<_> = cases.iter().map(|case| command(hash, case)).collect();
    let rest = cases.iter().rev();
    commands.extend(rest.map(|case| command("-j -struct -G -all -fast", case)));
    let out = check_commands(&commands);
    for ((name, _, expected), out) in cases.iter().zip(out.split("}]\n")) {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

/// A packet of 188 bytes: `payload` at its end, after an adaptation field that
/// holds this program clock reference and fills the packet.
fn packet(pid: u16, start: bool, pcr: Option<u64>, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x47, (pid >> 8) as u8 | u8::from(start) << 6, pid as u8, 0];
    if !payload.is_empty() {
        out[3] |= 0x10;
    }
    let room = 184 - payload.len();
    if room > 0 {
        out[3] |= 0x20;
        out.push(room as u8 - 1);
        if let Some(pcr) = pcr {
            let (base, ext) = (pcr / 300, pcr % 300);
            out.push(0x10);
            out.extend(((base >> 1) as u32).to_be_bytes());
            out.extend(((base as u16 & 1) << 15 | ext as u16).to_be_bytes());
        } else if room > 1 {
            out.push(0);
        }
        out.resize(188 - payload.len(), 0xff);
    }
    out.extend(payload);
    out
}

/// The packets with a 4-byte time code before each.
fn with_time_codes(packets: &[Vec<u8>]) -> Vec<u8> {
    let codes = packets.iter().map(|p| [&[1, 2, 3, 4][..], p].concat());
    codes.collect::<Vec<_>>().concat()
}

/// A section of a table after its pointer field.
fn section(table_id: u8, number: u16, body: &[u8]) -> Vec<u8> {
    let len = (body.len() + 9) as u16;
    let mut out = vec![0, table_id];
    out.extend((0xb000 | len).to_be_bytes());
    out.extend(number.to_be_bytes());
    out.extend([0xc1, 0, 0]);
    out.extend(body);
    out.extend(b"CRC.");
    out
}

/// The Program Association Table.
fn pat() -> Vec<u8> {
    let body = [0, 1, 0xe0 | (PMT >> 8) as u8, PMT as u8];
    packet(0, true, None, &section(0, 1, &body))
}

/// A Program Map Table's section of these streams: type, PID, descriptors.
fn pmt_section(streams: &[(u8, u16, &[u8])]) -> Vec<u8> {
    // (the clock's PID, and one program descriptor)
    let mut body = vec![0xf0, 1, 0xf0, 4, 5, 2, b'H', b'D'];
    for (type_, pid, descriptors) in streams {
        body.push(*type_);
        body.extend((0xe000 | pid).to_be_bytes());
        body.extend((0xf000 | descriptors.len() as u16).to_be_bytes());
        body.extend(*descriptors);
    }
    section(2, 1, &body)
}

fn pmt(streams: &[(u8, u16, &[u8])]) -> Vec<u8> {
    packet(PMT, true, None, &pmt_section(streams))
}

/// The packets of an elementary stream packet with this data.
fn pes(pid: u16, id: u8, data: &[u8]) -> Vec<Vec<u8>> {
    let len = (data.len() + 3) as u16;
    let header = [&[0, 0, 1, id][..], &len.to_be_bytes(), &[0x80, 0, 0]].concat();
    let data = [header, data.to_vec()].concat();
    let chunks = data.chunks(184).enumerate();
    chunks.map(|(i, c)| packet(pid, i == 0, None, c)).collect()
}

/// A file with one stream of this type and data, and two clock references.
fn one_stream(type_: u8, descriptors: &[u8], id: u8, data: &[u8]) -> Vec<u8> {
    let mut packets = vec![packet(0x1001, false, Some(27_000_000), b""), pat()];
    // (ExifTool stops reading when it has all audio and video, so another
    // type of stream needs one that never comes)
    let streams = [(type_, VIDEO, descriptors), (3, AUDIO, &b""[..])];
    let count = if type_ == 0x15 { 2 } else { 1 };
    packets.push(pmt(&streams[..count]));
    packets.extend(pes(VIDEO, id, data));
    packets.extend(pes(VIDEO, id, b"end"));
    packets.push(packet(0x1001, false, Some(270_000_123), b""));
    packets.concat()
}

/// H.264 data of these NAL units, with the bytes that keep a start code out
/// of them.
fn nal_units(units: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (type_, data) in units {
        out.extend([0, 0, 0, 1, *type_]);
        let mut zeros = 0;
        for &b in data {
            if zeros == 2 && b <= 3 {
                out.push(3);
                zeros = 0;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            out.push(b);
        }
    }
    out.extend([0, 0, 1, 9, 0x10]);
    out
}

/// An SEI message of this type.
fn sei(type_: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![type_];
    out.extend(vec![255; data.len() / 255]);
    out.push((data.len() % 255) as u8);
    out.extend(data);
    out
}

/// The SEI message of an AVCHD video with these entries.
fn mdpm(entries: &[(u8, [u8; 4])]) -> Vec<u8> {
    let mut data = b"\x17\xee\x8c\x60\xf8\x4d\x11\xd9\x8c\xd6\x08\0\x20\x0c\x9a\x66MDPM".to_vec();
    data.push(entries.len() as u8);
    for (tag, value) in entries {
        data.push(*tag);
        data.extend(value);
    }
    [sei(1, b"timing"), sei(5, &data), vec![0x80]].concat()
}

fn h264(units: &[(u8, Vec<u8>)]) -> Vec<u8> {
    one_stream(0x1b, b"", 0xe0, &nal_units(units))
}

/// Bits, and Exp-Golomb integers, written in order.
#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn int(mut self, bits: u32, val: u64) -> Bits {
        self.0.extend((0..bits).rev().map(|i| val >> i & 1 != 0));
        self
    }

    fn golomb(self, vals: &[u64]) -> Bits {
        vals.iter().fold(self, |bits, val| {
            let len = (val + 1).ilog2();
            bits.int(len, 0).int(len + 1, val + 1)
        })
    }

    fn bytes(self) -> Vec<u8> {
        let byte =
            |bits: &[bool]| (0..8).fold(0, |b, i| b << 1 | u8::from(bits.get(i) == Some(&true)));
        self.0.chunks(8).map(byte).collect()
    }
}

/// The end of a sequence parameter set: a size in macroblocks, whether the
/// picture isn't interlaced, and the cropping.
fn size(bits: Bits, w: u64, h: u64, frame: bool, crop: Option<[u64; 4]>) -> Vec<u8> {
    // reference frames, gaps, size
    let bits = bits.golomb(&[2]).int(1, 0).golomb(&[w - 1, h - 1]);
    let bits = if frame {
        bits.int(1, 1)
    } else {
        bits.int(2, 1)
    };
    let bits = bits.int(1, 1); // direct 8x8 inference
    let bits = match crop {
        Some(crop) => bits.int(1, 1).golomb(&crop),
        None => bits.int(1, 0),
    };
    bits.int(16, 0x8000).bytes()
}

/// The start of a sequence parameter set for this profile.
fn profile(profile: u64) -> Bits {
    Bits::default().int(8, profile).int(16, 40).golomb(&[0])
}

#[test]
fn exiftools_own_file_reads_like_perl() {
    let file = repo().join("third-party/exiftool/t/images/M2TS.mts");
    let files = [file.clone(), file];
    for tag in ["-all", "-duration#", "-H264:all", "-fast"] {
        check_session(&files, tag);
    }
}

#[test]
fn avchd_information_reads_like_perl() {
    let make = |id: u16| {
        let [a, b] = id.to_be_bytes();
        (0xe0, [a, b, 0x30, 1])
    };
    let date = [
        (0x18, [0x71, 0x20, 0x26, 0x12]),
        (0x19, [0x28, 0x17, 0x04, 0x59]),
    ];
    let common = |rest: &[(u8, [u8; 4])]| {
        let mut entries = vec![(0x13, [0x12, 0x34, 0x56, 0x23])];
        entries.extend(date);
        entries.extend(rest);
        h264(&[(9, vec![0x10]), (6, mdpm(&entries))])
    };
    // the values of every tag from 0xa0 to 0xdf that aren't text
    let numbers: Vec<_> = (0xa0..=0xc6).map(|tag| (tag, [0, 3, 0, 2])).collect();
    let zeros: Vec<_> = (0xa0..=0xc6).map(|tag| (tag, [0; 4])).collect();
    let camera = |a: [u8; 4], b: [u8; 4], shutter: [u8; 4]| {
        common(&[(0x70, a), (0x71, b), (0x7f, shutter), make(0x0103)])
    };
    check(&[
        ("date", common(&[]), "\"2026:12:28 17:04:59-08:30 DST\""),
        ("numbers", common(&numbers), "\"H264:FNumber\": 1.5"),
        ("zeros", common(&zeros), "\"H264:FNumber\""),
        (
            "gps text",
            common(&[
                (0xb0, *b"\x02\x03\0\0"),
                (0xb1, *b"N\0\0\0"),
                (0xb2, [0, 45, 0, 1]),
                (0xb3, [0, 30, 0, 1]),
                (0xb4, [0, 15, 0, 1]),
                (0xb5, *b"W\0\0\0"),
                (0xb6, [0, 122, 0, 1]),
                (0xb7, [0, 30, 0, 1]),
                (0xb8, [0, 15, 0, 1]),
                (0xc7, *b"WGS-"),
                (0xc8, *b"84\0\0"),
                (0xca, *b"2026"),
                (0xcb, *b":12:"),
                (0xcc, *b"28\0\0"),
            ]),
            "WGS-84",
        ),
        (
            "camera",
            camera([0x9a, 0x34, 0x3f, 0x81], [0, 0xff, 0, 0], [0, 0, 0x65, 4]),
            "\"H264:Focus\": \"Manual (0)\"",
        ),
        (
            "camera auto",
            camera(
                [0xff, 0xff, 0xff, 0xff],
                [0, 0x3f, 0, 0],
                [0, 0, 0xff, 0x7f],
            ),
            "\"H264:ApertureSetting\": \"Auto\"",
        ),
        (
            "camera other",
            camera([0xfe, 0x0f, 0x7f, 0x7e], [0, 0x31, 0, 0], [0, 0, 0, 0]),
            "\"H264:ImageStabilization\": \"On (0x31)\"",
        ),
        (
            "canon",
            common(&[
                make(0x1011),
                (0xe1, [6, 0, 0, 0]),
                (0xe4, *b"HF10"),
                (0xee, [60, 25, 0, 0]),
            ]),
            "\"H264:RecordingMode\": \"FXP\"",
        ),
        (
            "sony",
            common(&[
                make(0x0108),
                (0xe1, [6, 0, 0, 0]),
                (0xe4, *b"DSC-"),
                (0xe5, *b"HX7V"),
                (0xe6, [0; 4]),
                (0xee, [60, 25, 0, 0]),
            ]),
            "\"H264:Model\": \"DSC-HX7V\"",
        ),
        (
            "sony without model",
            common(&[make(0x0108), (0xe4, [0; 4])]),
            "\"H264:Make\": \"Sony\"",
        ),
        ("unknown make", common(&[make(0x7777)]), "\"H264:Make\""),
        (
            "out of order",
            common(&[(0x71, [0; 4]), (0x70, [0; 4])]),
            "Entries in MDPM directory are out of sequence",
        ),
        (
            "tag 0",
            h264(&[(6, mdpm(&[(0, [0; 4])]))]),
            "out of sequence",
        ),
    ]);
}

#[test]
fn h264_streams_read_like_perl() {
    let hd = |crop| size(profile(66).golomb(&[0, 0, 0]), 120, 68, true, crop);
    // every scaling list: a delta that ends it, one that doesn't, none
    let lists = (0..8).fold(profile(100).golomb(&[3]).int(1, 0), |bits, i| match i {
        0 => bits.golomb(&[0, 0]).int(2, 1).int(1, 1).golomb(&[16]),
        1 => bits.int(1, 1).golomb(&[1, 2, 16]),
        2 => bits.int(1, 1).golomb(&[0; 16]),
        6 => bits.int(1, 1).golomb(&[3; 64]),
        _ => bits.int(1, 0),
    });
    let order = profile(77)
        .golomb(&[0, 1])
        .int(1, 0)
        .golomb(&[4, 5, 3, 7, 8, 9]);
    let endless = profile(77)
        .golomb(&[0, 1])
        .int(1, 0)
        .golomb(&[4, 5, 1 << 16]);
    let date = [
        (0x18, [1, 0x20, 0x26, 0x12]),
        (0x19, [0x28, 0x17, 0x04, 0x59]),
    ];
    let mut cut = hd(None);
    cut.truncate(6);
    // (no size and no camera information)
    let stream = "\"M2TS:VideoStreamType\": \"H.264 (AVC) Video\"";
    let cases = [
        ("hd", h264(&[(7, hd(None))]), "\"H264:ImageHeight\": 1088"),
        (
            "cropped",
            h264(&[(0x67, hd(Some([1, 1, 2, 2])))]),
            "\"H264:ImageHeight\": 1080",
        ),
        (
            "interlaced",
            h264(&[(
                7,
                size(
                    profile(66).golomb(&[0, 0, 0]),
                    90,
                    18,
                    false,
                    Some([0, 0, 0, 1]),
                ),
            )]),
            "\"H264:ImageHeight\": 572",
        ),
        (
            "lists",
            h264(&[(7, size(lists.golomb(&[0, 2]), 45, 30, true, None))]),
            "\"H264:ImageWidth\": 720",
        ),
        (
            "order",
            h264(&[(7, size(order, 45, 30, true, None))]),
            "\"H264:ImageWidth\": 720",
        ),
        (
            "endless",
            h264(&[(7, endless.int(16, 0x8000).bytes())]),
            stream,
        ),
        ("cut", h264(&[(7, cut)]), stream),
        ("no data", h264(&[(7, vec![]), (7, hd(None))]), stream),
        (
            "zeros",
            h264(&[(7, vec![66, 0, 40, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])]),
            stream,
        ),
        (
            "small",
            h264(&[(7, size(profile(66).golomb(&[0, 0, 0]), 5, 5, true, None))]),
            stream,
        ),
        (
            "two sizes",
            h264(&[(7, hd(None)), (7, hd(Some([1; 4])))]),
            "1088",
        ),
        (
            "forbidden",
            h264(&[(0x87, hd(None))]),
            "H264 forbidden bit error",
        ),
        (
            "second message",
            h264(&[
                (6, sei(4, b"GA94")),
                (6, mdpm(&date)),
                (6, mdpm(&[(0x13, [1; 4])])),
            ]),
            "\"2026:12:28 17:04:59+00:30\"",
        ),
        (
            "long message",
            h264(&[(6, [sei(4, &[7; 600]), mdpm(&date)].concat())]),
            "17:04:59",
        ),
        (
            "other data",
            h264(&[(6, sei(5, &[7; 30])), (6, vec![5]), (6, vec![5, 40, 1])]),
            stream,
        ),
        (
            "extended type",
            h264(&[(6, vec![255, 255, 1, 1, 0, 0x80])]),
            stream,
        ),
        ("no units", one_stream(0x1b, b"", 0xe0, &[7; 1200]), stream),
        (
            "start code only",
            one_stream(0x1b, b"", 0xe0, &[0, 0, 1]),
            stream,
        ),
        (
            "last byte",
            one_stream(0x1b, b"", 0xe0, &[0, 0, 1, 7]),
            stream,
        ),
    ];
    check(&cases);
}

#[test]
fn audio_and_mpeg_video_read_like_perl() {
    let ac3 = |id| {
        one_stream(
            id,
            &[5, 1, 0, 0x81, 3, 0x08, 0x3a, 0x05],
            0xbd,
            b"..\x0b\x77..\x40..",
        )
    };
    let video = |rest: &[u8]| {
        let data = [&b"\0\0\x01\xb3\x2d\x02\x40\x33\x24\x9f\x23\x81"[..], rest].concat();
        one_stream(2, b"", 0xe0, &data)
    };
    let audio = |header: &[u8]| one_stream(3, b"", 0xc0, &[header, &[7; 60]].concat());
    check(&[
        ("ac3", ac3(0x81), "\"M2TS:AudioSampleRate\": 44100"),
        (
            "eac3",
            ac3(0x87),
            "\"M2TS:SurroundMode\": \"Dolby surround\"",
        ),
        (
            "no sync",
            one_stream(0x81, &[0x81, 2, 1, 1], 0xbd, b"none"),
            "A52",
        ),
        (
            "dts",
            one_stream(0x82, &[0x81, 9, 1], 0xbd, &[1; 400]),
            "HDMV DTS Audio",
        ),
        ("mpeg video", video(b""), "\"MPEG:ImageWidth\": 720"),
        (
            "variable",
            video(b"\0\0\x01\xb3\x2d\x02\x40\x33\xff\xff\xff\x81\0\0\x01\xc0\xff\xfb\x90\x64"),
            "\"MPEG:AudioLayer\": 3",
        ),
        (
            "bad video",
            one_stream(1, b"", 0xe0, b"\0\0\x01\xb3\x2d\x02\x40\x03"),
            "MPEG-1 Video",
        ),
        (
            "short video",
            one_stream(1, b"", 0xe0, b"\0\0\x01\xb3\x2d\x02\x40\x33\0\0\0\0"),
            "720",
        ),
        (
            "cut video",
            one_stream(1, b"", 0xe0, b"\0\0\x01\xb3\x2d"),
            "MPEG-1 Video",
        ),
        (
            "mp3",
            audio(b"\xff\xfb\x90\x64"),
            "\"MPEG:MPEGAudioVersion\": 1",
        ),
        (
            "mono",
            audio(b"\xff\x10\0\xff\xfb\x90\xc4"),
            "\"MPEG:ChannelMode\": \"Single Channel\"",
        ),
        (
            "version 2",
            audio(b"\xff\xf5\x90\x54"),
            "\"MPEG:MPEGAudioVersion\": 2",
        ),
        (
            "version 2.5",
            audio(b"\xff\xe3\x90\x04"),
            "\"MPEG:MPEGAudioVersion\": 2.5",
        ),
        (
            "layer 1",
            audio(b"\xff\xff\x90\x64"),
            "\"MPEG:AudioLayer\": 1",
        ),
        (
            "bad audio",
            audio(b"\xff\xfb\xf0\x64\xff\xfb\x90\x64"),
            "MPEG-1 Audio",
        ),
        (
            "variable audio",
            audio(
                &[
                    &b"\xff\xfb\x90\x64"[..],
                    &[0; 32],
                    b"Xing\0\0\0\x01\0\0\x01\0",
                ]
                .concat(),
            ),
            "\"MPEG:VBRFrames\": 256",
        ),
    ]);
}

#[test]
fn transport_streams_read_like_perl() {
    let video = &nal_units(&[(6, sei(4, b"none"))])[..];
    let start = [packet(0x1001, false, Some(27_000_000), b""), pat()];
    let end = |pcr| packet(0x1001, false, Some(pcr), b"");
    let null = packet(0x1fff, false, None, &[0xff; 184]);
    let file = |middle: &[Vec<u8>], pcr| [&start[..], middle, &[end(pcr)]].concat().concat();
    let h264 = pmt(&[(0x1b, VIDEO, b"")]);
    let streams = [
        vec![h264.clone()],
        pes(VIDEO, 0xe0, video),
        pes(VIDEO, 0xe0, video),
    ]
    .concat();
    let normal = file(&streams, 270_000_000);
    let many = |n: usize| vec![null.clone(); n];
    let short = |pid, start, payload: &[u8]| packet(pid, start, None, payload);

    // a map with 60 streams, in packets that follow each other or don't
    let pids: Vec<(u8, u16, &[u8])> = (0..60)
        .map(|i| (0x10 + i as u8, 0x200 + i, &b""[..]))
        .collect();
    let long = pmt_section(&pids);
    let parts = long.chunks(184).enumerate();
    let parts: Vec<_> = parts.map(|(i, c)| short(PMT, i == 0, c)).collect();
    let padded: Vec<_> = parts
        .iter()
        .flat_map(|p| [vec![p.clone()], many(70)].concat())
        .collect();
    let two = pmt(&[
        (0x81, AUDIO, b""),
        (0x1b, VIDEO, b""),
        (0, 0x300, b""),
        (0x06, 0x301, b""),
    ]);

    let with_codes: Vec<_> = normal.chunks(188).map(<[u8]>::to_vec).collect();
    let mut sync_in_code = with_time_codes(&with_codes);
    for i in 0..with_codes.len() {
        sync_in_code[i * 192] = 0x47;
    }
    let mut bad_sync = normal.clone();
    bad_sync[188 * 4] = 0;
    let mut bad_length = normal.clone();
    bad_length[188 * 4 + 3] = 0x30;
    bad_length[188 * 4 + 4] = 190;
    let section_with = |at: usize, byte: u8| {
        let mut data = pmt_section(&[(0x1b, VIDEO, b"")]);
        data[at] = byte;
        file(&[short(PMT, true, &data)], 270_000_000)
    };
    let tail = |n: usize| [&normal[..], &vec![0x47; n]].concat();
    check(&[
        ("normal", normal.clone(), "\"M2TS:Duration\": \"9.00 s\""),
        (
            "time codes",
            with_time_codes(&with_codes),
            "\"File:FileType\": \"M2TS\"",
        ),
        (
            "sync in time codes",
            sync_in_code,
            "\"File:FileType\": \"M2TS\"",
        ),
        (
            "cut before",
            [&[1; 100][..], &normal].concat(),
            "begin with the start of a packet",
        ),
        (
            "cut inside",
            normal[60..].to_vec(),
            "begin with the start of a packet",
        ),
        (
            "cut time code",
            with_time_codes(&with_codes)[3..].to_vec(),
            "\"M2TS\"",
        ),
        ("bytes after", tail(100), "\"9.00 s\""),
        ("one byte after", tail(1), "\"9.00 s\""),
        ("wrap", file(&streams, 5), "\"M2TS:Duration\": \"1 days 2:"),
        ("same time", file(&streams, 27_000_000), "\"0 s\""),
        (
            "far end",
            file(&[streams.clone(), many(3000)].concat(), 270_000_000),
            "\"9.00 s\"",
        ),
        (
            "clock too far back",
            [file(&streams, 270_000_000), many(3000).concat()].concat(),
            "M2TS:Video",
        ),
        (
            "clock before the streams end",
            [file(&streams, 270_000_000), many(80).concat()].concat(),
            "\"9.00 s\"",
        ),
        (
            "no clock",
            [&[pat()][..], &streams].concat().concat(),
            "M2TS:Video",
        ),
        (
            "no tables",
            [vec![end(5)], many(200)].concat().concat(),
            "\"0 s\"",
        ),
        (
            "streams missing",
            file(&[vec![two], many(200)].concat(), 54_000_000),
            "\"1.00 s\"",
        ),
        (
            "map first",
            [&streams[..], &start, &streams].concat().concat(),
            "M2TS:Video",
        ),
        (
            "untyped stream",
            file(&[pes(VIDEO, 0xe0, video), many(3)].concat(), 6),
            "Duration",
        ),
        (
            "untyped data",
            file(&[pes(0x1e4, 0xe0, &[9; 3000]), many(3)].concat(), 6),
            "Duration",
        ),
        (
            "map in parts",
            file(&parts, 270_000_000),
            "\"M2TS:Duration\"",
        ),
        (
            "map far apart",
            file(&padded, 270_000_000),
            "\"M2TS:Duration\"",
        ),
        (
            "map at the start",
            [vec![pat()], parts, many(9)].concat().concat(),
            "M2T",
        ),
        (
            "part of a map",
            file(&[short(PMT, false, &long[..184])], 6),
            "Duration",
        ),
        ("sync lost", bad_sync, "M2TS synchronization error"),
        (
            "adaptation field",
            bad_length,
            "Invalid adaptation field length",
        ),
        ("pointer", section_with(0, 200), "Bad pointer field"),
        (
            "pointer to the end",
            section_with(0, 21),
            "Truncated payload",
        ),
        ("table ID", section_with(1, 0x42), "Duration"),
        ("syntax", section_with(2, 0x30), "Bad Program Map Table"),
        (
            "section length",
            section_with(2, 0xbf),
            "Invalid Program Map Table length",
        ),
        ("short section", section_with(3, 0), "Duration"),
        (
            "program info",
            section_with(11, 0xff),
            "Truncated program info",
        ),
        ("stream info", section_with(20, 0xff), "Truncated ES info"),
        (
            "headers",
            file(
                &[
                    h264.clone(),
                    short(VIDEO, true, &[0, 0, 1]),
                    short(VIDEO, true, &[0, 0, 2, 0xe0, 0, 0, 0x80, 0, 0]),
                    short(VIDEO, true, &[0, 0, 1, 0xe0, 0, 0, 0x80]),
                    short(VIDEO, true, &[0, 0, 1, 0xe0, 0, 0, 0x80, 0, 9]),
                    short(VIDEO, true, &[0, 0, 1, 0xe0, 0, 0, 0x10, 0, 0, 1]),
                    short(VIDEO, true, &[0, 0, 1, 0xbf, 0, 0, 0x10, 0, 0, 1]),
                    short(VIDEO, false, &[]),
                ],
                270_000_000,
            ),
            "Bad PES syntax",
        ),
        (
            "metadata",
            one_stream(
                0x15,
                b"",
                0xfc,
                &[&[0, 0, 0, 1, 2][..], &[6; 1200]].concat(),
            ),
            "Duration",
        ),
        (
            "short metadata",
            one_stream(0x15, b"", 0xfc, b"0123456789"),
            "Duration",
        ),
        (
            "private data",
            file(
                &[
                    vec![pmt(&[(6, 0x300, b""), (3, AUDIO, b"")])],
                    pes(0x300, 0xbd, &[1; 300]),
                ]
                .concat(),
                6,
            ),
            "Duration",
        ),
    ]);
}

#[test]
fn dashcam_and_drone_data_is_unsupported() {
    let dir = Scratch::new();
    let private = |data: &[u8]| {
        let map = pmt(&[(6, 0x300, b""), (3, AUDIO, b"")]);
        let start = [vec![pat(), map], pes(0x300, 0xbd, data)].concat();
        [start, vec![packet(0x1fff, false, None, &[0xff; 184]); 4]]
            .concat()
            .concat()
    };
    let viidure = b"Viidure2026/04/16 01:01:02 N:42.2 W:88.3 89.1 km/h 267.38 237.80 10 x:-0.001 y:-0.001 z:-0.001";
    // a section that starts late, so that its last entry runs past its packet
    // (Perl prints a warning: "Use of uninitialized value in bitwise and")
    let late = |pid: u16, table_id: u8| {
        let mut section = vec![17; 18];
        section.extend([table_id, 0xb0, 169, 0, 1, 0xc1, 0, 0]);
        section.resize(184, 0);
        let null = packet(0x1fff, false, None, &[0xff; 184]);
        [pat(), packet(pid, true, None, &section), null.clone(), null].concat()
    };
    let gps = "dashcam GPS in an M2TS file";
    let misb = one_stream(0x15, b"", 0xfc, b"\0\0\0\0\0\x06\x0e\x2b\x34\x02\x0b");
    for (name, data, cause) in [
        ("ligo.ts", private(b"LIGOGPSINFO\0"), gps),
        ("viidure.ts", private(viidure), gps),
        ("misb.ts", misb, "MISB metadata in an M2TS file"),
        (
            "date.ts",
            h264(&[(6, mdpm(&[(0x18, [0; 4])]))]),
            "H.264 DateTimeOriginal cut short",
        ),
        ("late_pat.ts", late(0, 0), "M2TS section cut short"),
        ("late_pmt.ts", late(PMT, 2), "M2TS section cut short"),
        // (Perl prints a warning)
        (
            "short.ts",
            one_stream(1, b"", 0xe0, b"\0\0\x01\xb3\x2d\x02\x40\x33"),
            "MPEG video header cut short",
        ),
    ] {
        let found = unsupported_cause(&dir.write(name, &data));
        assert!(found.contains(cause), "{name}: {found}");
    }
}
