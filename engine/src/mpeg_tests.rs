//! MPEG.pm's files (MPG, MPEG, M2V and VOB) against vendored ExifTool. The
//! files are made here.

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::rejected_file_tests::{check, Case};

/// A pack header, which starts a file of MPEG streams.
const PACK: &[u8] = b"\0\0\x01\xba\x44\0\x04\0\x04\x01\x01\x89\xc3\xf8";

/// A video sequence header: size, codes of the aspect ratio and frame rate,
/// and the bit rate in units of 400 bits per second.
fn video(width: u32, height: u32, aspect: u32, rate: u32, bitrate: u32) -> Vec<u8> {
    let first = width << 20 | height << 8 | aspect << 4 | rate;
    let second = bitrate << 14 | 0x2381;
    [
        &b"\0\0\x01\xb3"[..],
        &first.to_be_bytes(),
        &second.to_be_bytes(),
    ]
    .concat()
}

/// An audio stream's start code, then `data`.
fn audio(data: &[u8]) -> Vec<u8> {
    [b"\0\0\x01\xc0", data].concat()
}

fn file(streams: &[Vec<u8>]) -> Vec<u8> {
    [PACK, &streams.concat()].concat()
}

/// A layer 3 audio frame of MPEG version 1 in stereo, then a header with this
/// name and flags, 32 bytes on.
fn vbr(name: &[u8; 4], flags: u32, rest: &[u8]) -> Vec<u8> {
    [
        &b"\xff\xfb\x90\x04"[..],
        &[0; 32],
        name,
        &flags.to_be_bytes(),
        rest,
    ]
    .concat()
}

/// The numbers of frames and bytes, the table of contents, and the scale.
fn vbr_numbers(scale: u32) -> Vec<u8> {
    let mut out = [1000u32, 400_000].map(u32::to_be_bytes).concat();
    out.extend([9; 100]);
    out.extend(scale.to_be_bytes());
    out
}

/// A Lame header of this version.
fn lame(version: &[u8; 9]) -> Vec<u8> {
    let mut out = version.to_vec();
    out.extend([
        0x34, 190, 1, 2, 3, 4, 5, 6, 7, 8, 9, 128, 1, 2, 3, 0x2d, 4, 5, 6,
    ]);
    out
}

#[test]
fn video_files_match_perl() {
    let one = |aspect, rate| file(&[video(720, 576, aspect, rate, 15_000)]);
    let mut cases: Vec<(String, Vec<u8>, String)> = (1..15)
        .map(|n| {
            let name = format!("ratio_{n}.mpg");
            (name, one(n, n % 8 + 1), "MPEG:AspectRatio".into())
        })
        .collect();
    let is_type = |name: &str| format!("\"File:FileType\": \"{name}\"");
    let error = "\"File format error\"";
    let m2v = video(1920, 1080, 3, 5, 0x3ffff);
    let far = |start: usize| file(&[vec![1; start - PACK.len()], m2v.clone()]);
    cases.extend(
        [
            (
                "variable.m2v",
                m2v.clone(),
                "\"MPEG:VideoBitrate\": \"Variable\"",
            ),
            ("an.mpeg", one(2, 3), &is_type("MPEG")),
            ("a.vob", one(2, 3), &is_type("VOB")),
            ("a.jpg", one(2, 3), &is_type("MPEG")),
            ("a.wmv", one(2, 3), &is_type("MPEG")),
            ("a", one(2, 3), &is_type("MPEG")),
            ("no_size.mpg", file(&[video(0, 0, 1, 1, 0)]), "ImageWidth"),
            // (each of these has a type, and an error)
            ("bad_ratio.mpg", one(0, 3), error),
            ("bad_ratio_2.mpg", one(15, 3), error),
            ("bad_rate.mpg", one(1, 0), error),
            ("bad_rate_2.mpg", one(1, 9), error),
            ("pack.mpg", PACK.to_vec(), error),
            ("start_code.mpg", PACK[..4].to_vec(), error),
            ("cut_video.mpg", file(&[m2v[..7].to_vec()]), error),
            // (these aren't MPEG)
            ("three.mpg", PACK[..3].to_vec(), error),
            ("mp4_video.mpg", b"\0\0\x01\xc0 data".to_vec(), error),
            (
                "second.mpg",
                file(&[video(1, 1, 0, 0, 1), m2v.clone()]),
                "\"MPEG:ImageWidth\": 1920",
            ),
            (
                "two.mpg",
                file(&[video(16, 16, 1, 1, 1), m2v.clone()]),
                "\"MPEG:ImageWidth\": 16",
            ),
            // (ProcessMPEG reads 256 KiB)
            ("last.mpg", far(262_144 - 12), "\"MPEG:ImageWidth\": 1920"),
            ("far.mpg", far(262_144 - 3), error),
        ]
        .map(|(name, data, expected)| (name.to_string(), data, expected.to_string())),
    );
    let cases: Vec<Case> = cases
        .iter()
        .map(|(name, data, expected)| (&name[..], data.clone(), &expected[..]))
        .collect();
    check(&cases);
}

#[test]
fn audio_streams_match_perl() {
    // every version, layer and bit rate, with the other bits in turn
    let mut frames = Vec::new();
    for version in [0, 2, 3] {
        for layer in 1..4 {
            for bitrate in 1..15u32 {
                let rate = bitrate % 3;
                let rest = [0u32, 0x51, 0xa9, 0xff][bitrate as usize % 4];
                let word = 0xffe1_0000 | version << 19 | layer << 17 | bitrate << 12;
                frames.push((word | rate << 10 | rest).to_be_bytes());
            }
        }
    }
    let names: Vec<String> = (0..frames.len()).map(|n| format!("{n}.mpg")).collect();
    let picture = video(352, 288, 8, 3, 2875);
    let mut cases: Vec<Case> = names
        .iter()
        .zip(&frames)
        .map(|(name, frame)| (&name[..], file(&[audio(frame)]), "\"MPEG:SampleRate\""))
        .collect();
    let frame = b"\xff\xfd\x90\x04rest";
    let error = "\"File format error\"";
    cases.extend([
        (
            "both.mpg",
            file(&[audio(frame), picture.clone()]),
            "\"Composite:Duration\"",
        ),
        (
            "both_2.mpg",
            file(&[picture.clone(), audio(frame)]),
            "\"Composite:Duration\"",
        ),
        // (audio before the first start code of a stream)
        (
            "before.mpg",
            file(&[frame.to_vec(), picture.clone(), audio(b"\xff\xfb\x90\xc4")]),
            "\"MPEG:AudioLayer\": 2",
        ),
        (
            "only_before.mpg",
            file(&[frame.to_vec(), audio(b"no sync")]),
            error,
        ),
        (
            "bad_then_good.mpg",
            file(&[audio(b"\xff\xfd\xf0\x04"), audio(frame)]),
            "\"MPEG:AudioLayer\": 2",
        ),
        // (a frame is looked for in 256 bytes)
        (
            "last.mpg",
            file(&[audio(&[&[0; 252][..], frame].concat())]),
            "\"MPEG:AudioLayer\": 2",
        ),
        (
            "far.mpg",
            file(&[audio(&[&[0; 253][..], frame].concat())]),
            error,
        ),
        ("cut.mpg", file(&[audio(b"\xff\xfd\x90")]), error),
    ]);
    check(&cases);
}

#[test]
fn vbr_headers_match_perl() {
    let numbers = vbr_numbers(57);
    let with = |more: &[u8]| [&numbers[..], more].concat();
    let one = |data: Vec<u8>| file(&[audio(&data)]);
    let xing = |flags, rest: &[u8]| one(vbr(b"Xing", flags, rest));
    let frames = "\"MPEG:VBRFrames\": 1000";
    let encoder = |name: &str| format!("\"MPEG:Encoder\": \"{name}\"");
    let layer = "\"MPEG:AudioLayer\": 3";
    let new = lame(b"LAME3.98r");
    // the same header in the other places: mono, and versions 2 and 2.5
    let at = |header: &[u8; 4], zeros: usize| {
        let data = vbr(b"Xing", 0x0f, &with(&new));
        one([&header[..], &vec![0; zeros], &data[36..]].concat())
    };
    // before the first start code, where there is room for all of a Lame header
    let before = |flags, version: &[u8; 9], len: usize| {
        let mut data = vbr(b"Xing", flags, &with(&lame(version)));
        data.resize(len, 0);
        file(&[data, video(16, 16, 1, 1, 1)])
    };
    // (8 bytes to the numbers, and 112 of those, from byte 36)
    let whole = 36 + 8 + 112 + 348;
    let cases: Vec<Case> = vec![
        (
            "all.mpg",
            xing(0x0f, &with(&new)),
            "\"Composite:AudioBitrate\"",
        ),
        (
            "info.mpg",
            one(vbr(b"Info", 0x0f, &with(&new))),
            "\"MPEG:LameQuality\": 3",
        ),
        ("no_flags.mpg", xing(0, b""), layer),
        ("frames.mpg", xing(1, &numbers[..4]), frames),
        (
            "bytes.mpg",
            xing(2, &numbers[4..8]),
            "\"MPEG:VBRBytes\": 400000",
        ),
        ("cut_frames.mpg", xing(1, &numbers[..3]), layer),
        ("cut_bytes.mpg", xing(3, &numbers[..7]), frames),
        ("cut_contents.mpg", xing(7, &numbers[..107]), frames),
        ("cut_scale.mpg", xing(15, &numbers[..111]), frames),
        (
            "scale.mpg",
            xing(8, &numbers[108..]),
            "\"MPEG:VBRScale\": 57",
        ),
        ("no_frames.mpg", xing(3, &[0; 8]), "\"MPEG:VBRFrames\": 0"),
        (
            "cut_header.mpg",
            one(vbr(b"Xing", 0, b"")[..43].to_vec()),
            layer,
        ),
        ("another_name.mpg", one(vbr(b"XinG", 1, &numbers)), layer),
        ("mono.mpg", at(b"\xff\xfb\x90\xc4", 17), frames),
        ("version_2.mpg", at(b"\xff\xf3\x90\x04", 17), frames),
        ("version_2_mono.mpg", at(b"\xff\xf3\x90\xc4", 9), frames),
        ("version_2_5_mono.mpg", at(b"\xff\xe3\x90\xc4", 9), frames),
        // (a scale above 100 has no quality)
        (
            "high_scale.mpg",
            xing(8, &[&vbr_numbers(101)[108..], &new].concat()),
            "\"MPEG:LameMethod\"",
        ),
        (
            "lame_cut.mpg",
            xing(15, &with(&new[..12])),
            "\"MPEG:LameLowPassFilter\"",
        ),
        ("lame_8.mpg", xing(15, &with(b"LAME3.98")), frames),
        (
            "old_lame.mpg",
            xing(15, &with(b"LAME3.89 and then more")),
            "LAME3.89 and then mo",
        ),
        (
            "old_lame_cut.mpg",
            xing(15, &with(b"LAME3.89 end")),
            "LAME3.89 end",
        ),
        (
            "gogo.mpg",
            xing(15, &with(b"GOGO3.13 and then more")),
            "GOGO3.13 and then mo",
        ),
        ("three.mpg", xing(15, &with(b"LAM")), frames),
        (
            "another.mpg",
            xing(15, &with(b"none of the known encoders")),
            frames,
        ),
        (
            "flag.mpg",
            before(0x1f, b"LAME3.90 ", whole),
            "\"MPEG:LameBitrate\"",
        ),
        (
            "flag_cut.mpg",
            before(0x1f, b"LAME3.90 ", whole - 1),
            frames,
        ),
        (
            "flag_other.mpg",
            before(0x1f, b"none\0\0\0\0\0", whole),
            "\"MPEG:LameStereoMode\"",
        ),
        (
            "flag_old.mpg",
            before(0x1f, b"GOGO\0\0\0\0\0", whole),
            "\"MPEG:Encoder\": \"GOGO",
        ),
    ];
    check(&cases);
    let known = [
        (
            "rca.mpg",
            &b"by the RCA mp3PRO Encoder"[..],
            encoder("RCA mp3PRO"),
        ),
        (
            "thomson.mpg",
            b"by the THOMSON mp3PRO Encoder v1.23, and MPGE",
            encoder("Thomson mp3PRO  v1.23"),
        ),
        (
            "thomson_cut.mpg",
            b"THOMSON mp3PRO Encoder12345",
            encoder("Thomson mp3PRO"),
        ),
        ("old_gogo.mpg", b"by an MPGE", encoder("Gogo (<3.0)")),
    ];
    let cases = known
        .each_ref()
        .map(|(name, text, expected)| -> Case { (*name, xing(15, &with(text)), &expected[..]) });
    check(&cases);
}

#[test]
fn requests_match_perl() {
    let dir = Scratch::new();
    let data = vbr(
        b"Xing",
        0x0f,
        &[vbr_numbers(20), lame(b"LAME3.99r")].concat(),
    );
    let streams = [video(720, 480, 2, 4, 20_000), audio(&data)];
    let vbr = dir.write("vbr.mpg", &file(&streams));
    let picture = dir.write("picture.m2v", &streams[0]);
    let commands: Vec<Vec<String>> = [
        "-j -struct -G -n",
        "-Duration# -AudioBitrate#",
        "-a -G1 -s",
        "-j -MPEG:all -Composite:Duration",
        "-b -Encoder",
        "-b",
        "-g",
    ]
    .iter()
    .flat_map(|request| {
        let paths = [&vbr, &picture].map(|file| file.to_str().expect("path"));
        let command = |files: &[&str]| -> Vec<String> {
            let args = request.split_whitespace().chain(files.iter().copied());
            args.map(String::from).collect()
        };
        [command(&paths[..1]), command(&paths[1..]), command(&paths)]
    })
    .collect();
    check_commands(&commands);
}

#[test]
fn what_perl_warns_about_is_unsupported() {
    let dir = Scratch::new();
    let short = file(&[video(16, 16, 1, 1, 1)[..11].to_vec()]);
    let no_scale = [&vbr_numbers(1)[..108], &lame(b"LAME3.98r")].concat();
    let no_scale = file(&[audio(&vbr(b"Xing", 7, &no_scale))]);
    for (name, data, cause) in [
        ("short.mpg", short, "MPEG video header cut short"),
        (
            "no_scale.mpg",
            no_scale,
            "a Lame header without a VBR scale",
        ),
    ] {
        let found = unsupported_cause(&dir.write(name, &data));
        assert!(found.contains(cause), "{name}: {found}");
    }
}
