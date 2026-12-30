//! What ExtractInfo does with a file that no type's reader accepts, against
//! vendored ExifTool: the other types it tries, the scan for a JPEG or TIFF
//! after an unknown header, and its errors. The files are made here.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::photostructure;
use crate::replay::tests::repo;

pub(crate) type Case<'a> = (&'a str, Vec<u8>, &'a str);

/// Read each case's file in one session with one of ExifTool's own photos
/// after it, then in the other order in another, and look for its expected
/// text. (Trying the other types loads their modules, which can reorder a
/// later file's Composite tags.)
pub(crate) fn check(cases: &[Case]) {
    let dir = Scratch::new();
    let own = |name: &str| repo().join("third-party/exiftool/t/images").join(name);
    let mut files: Vec<PathBuf> = cases
        .iter()
        .map(|(name, data, _)| dir.write(name, data))
        .collect();
    files.push(own("Canon.jpg"));
    let out = check_session(&files, "-all");
    let answers: Vec<&str> = out.split("\"SourceFile\"").skip(1).collect();
    assert_eq!(answers.len(), cases.len() + 1);
    for ((name, _, expected), answer) in cases.iter().zip(answers) {
        assert!(answer.contains(expected), "{name}: {answer}");
    }
    files.reverse();
    check_session(&files, "-all");
    // (PhotoStructure's request has -fast, which changes some errors)
    let commands: Vec<_> = files.iter().rev().map(|f| photostructure(f)).collect();
    check_commands(&commands);
}

/// `len` bytes that look like no type.
fn noise(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| [0x11, 0x92, 0x05, 0xe3, 0x7b, 0x01][i % 6] ^ (i / 251) as u8 & 0x0f)
        .collect()
}

#[test]
fn unreadable_files_read_like_perl() {
    let filled = |byte: u8, len: usize| vec![byte; len];
    let then = |mut data: Vec<u8>, more: &[u8]| {
        data.extend(more);
        data
    };
    check(&[
        ("empty.jpg", vec![], "\"File is empty\""),
        ("empty", vec![], "\"File is empty\""),
        ("noise.jpg", noise(40000), "\"File format error\""),
        ("noise.png", noise(3000), "\"File format error\""),
        ("noise.mov", noise(3000), "\"File format error\""),
        ("noise.mp3", noise(9000), "\"File format error\""),
        ("noise.raw", noise(3000), "\"Unsupported RAW file type\""),
        ("noise.xyz", noise(3000), "\"Unknown file type\""),
        ("noise", noise(3000), "\"Unknown file type\""),
        ("short.jpg", filled(0, 15), "\"File format error\""),
        (
            "sixteen.jpg",
            filled(0, 16),
            "\"Entire file is binary zeros\"",
        ),
        (
            "zeros.jpg",
            filled(0, 200_000),
            "\"Entire file is binary zeros\"",
        ),
        ("ones.jpg", filled(1, 300), "binary 0x01's\""),
        ("deletes.jpg", filled(0x7f, 70_000), "binary 0x7f's\""),
        (
            // (text, until past what ExtractInfo's first test looks at)
            "late_control.jpg",
            then(b"text\n".repeat(400), b"\x01"),
            "\"File format error\"",
        ),
        (
            "some_zeros.jpg",
            then(filled(0, 70_000), b"\x01 data"),
            "\"First 70 kB of file is binary zeros\"",
        ),
        (
            "few_zeros.jpg",
            then(filled(0, 1500), b"\x01 data"),
            "\"First 1500 bytes of file is binary zeros\"",
        ),
        (
            // (the zeros end where a block of 64 KiB does)
            "a_block.jpg",
            then(filled(0, 65536), b"\x01"),
            "\"First 66 kB of file is binary zeros\"",
        ),
        (
            "zeros.foo",
            filled(0, 5000),
            "\"Entire file is binary zeros\"",
        ),
    ]);
}

// JPEG or TIFF data that starts within the first 1024 bytes, after a header
// that isn't known.
#[test]
fn unknown_headers_read_like_perl() {
    let jpeg = jpeg_with(&[]);
    // (one entry: Make)
    let tiff = b"II*\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x02\0\0\0A\0\0\0\0\0\0\0";
    let after = |header: &[u8], data: &[u8]| [header, data].concat();
    let far = noise(1022);
    check(&[
        (
            "header.jpg",
            after(&noise(100), &jpeg),
            "Processing JPEG-like data after unknown 100-byte header",
        ),
        (
            "header.foo",
            after(b"\x01", tiff),
            "Processing TIFF-like data after unknown 1-byte header",
        ),
        (
            // (the start of the JPEG is past what ExtractInfo looks at)
            "far.jpg",
            after(&far, &jpeg),
            "\"File format error\"",
        ),
        (
            // (the start of a JPEG and nothing more)
            "marker.jpg",
            after(&noise(50), b"\xff\xd8\xff"),
            "after unknown 50-byte header",
        ),
    ]);
}

// Files that another type's reader accepts need that reader.
#[test]
fn files_of_other_types_are_unsupported() {
    let dir = Scratch::new();
    let at = |at: usize, data: &[u8], len: usize| {
        let mut out = noise(len);
        out[at..at + data.len()].copy_from_slice(data);
        out
    };
    let mut mp3 = noise(3000);
    mp3[..4].copy_from_slice(b"\xff\xfb\x90\x00");
    for (name, data, expected) in [
        (
            "wavpack.jpg",
            at(0, b"wvpk\x01\x02\x03\x04\x10\x04", 99),
            "WavPack",
        ),
        (
            "mxf.jpg",
            at(9000, b"\x06\x0e\x2b\x34\x02\x05\x01\x01\x0d\x01\x02", 9999),
            "MXF",
        ),
        ("dv.jpg", at(100, b"\x1f\x07\0\x3f", 12000), "DV file"),
        ("seven.jpg", at(0, b"7z\xbc\xaf\x27\x1c", 99), "7z"),
        ("disk.jpg", at(32768, b"\x01CD001", 40000), "ISO"),
        ("photo.jpg", at(2048, b"PCD_IPI", 5000), "Photo CD"),
        // (Ogg.pm is the first to look for ID3v2)
        ("start.jpg", at(0, b"ID3", 300), "module Ogg"),
        ("end.jpg", at(172, b"TAG", 300), "ID3v1"),
        ("lyrics.jpg", at(285, b"000123LYRICS200", 300), "Lyrics3"),
        ("audio.jpg", mp3, "MPEG audio"),
        (
            "video.jpg",
            at(9, b"\0\0\x01\xb3\x2d\x02\x40\x33", 300),
            "MPEG",
        ),
        ("text.jpg", b"plain text\n".to_vec(), "text file"),
        ("utf16.jpg", b"\xff\xfea\0\n\0".to_vec(), "text file"),
    ] {
        let file = dir.write(name, &data);
        let cause = unsupported_cause(&file);
        assert!(cause.contains(expected), "{name}: {cause}");
    }
}

// Files that another type's reader accepts, and that the engine has.
#[test]
fn files_of_other_types_read_like_perl() {
    let then_noise = |header: &[u8]| [header, &noise(300)].concat();
    check(&[
        (
            "map.jpg",
            then_noise(b"PF\n12 5\n-1.0\n"),
            "\"File:FileType\": \"PFM\"",
        ),
        (
            "pixels.jpg",
            then_noise(b"P6\n12 5\n255\n"),
            "\"File:FileType\": \"PPM\"",
        ),
    ]);
}

// Near misses of those types.
#[test]
fn files_like_other_types_read_like_perl() {
    let at = |at: usize, data: &[u8], len: usize| {
        let mut out = noise(len);
        out[at..at + data.len()].copy_from_slice(data);
        out
    };
    let error = "\"File format error\"";
    check(&[
        (
            "wavpack.jpg",
            at(0, b"wvpk\x01\x02\x03\x04\x10\x05", 99),
            error,
        ),
        (
            "wavpack_short.jpg",
            at(0, b"wvpk\x01\x02\x03\x04\x10\x04", 31),
            error,
        ),
        (
            "mxf.jpg",
            at(
                65537,
                b"\x06\x0e\x2b\x34\x02\x05\x01\x01\x0d\x01\x02",
                65600,
            ),
            error,
        ),
        // (less than a whole DIF header, and no room before the second kind)
        ("dv.jpg", at(100, b"\x1f\x07\0\x3f", 579), error),
        (
            "dv_early.jpg",
            {
                let mut data = at(0, b"\0\x3f\x07\0", 700);
                data[80..84].copy_from_slice(b"\xff\x3f\x07\x01");
                data
            },
            error,
        ),
        ("map.jpg", at(0, b"PF\n12 5\n-1,0\n", 300), error),
        ("pixels.jpg", at(0, b"P6\n12 5\n2x5\n", 300), error),
        ("disk.jpg", at(32768, b"\x01CD001", 34815), error),
        ("photo.jpg", at(2048, b"PCD_IPI", 4095), error),
        // (frame headers with a reserved version, layer 2 and a free bit rate)
        ("audio_1.jpg", at(5, b"\xff\xeb\x90\x00", 300), error),
        ("audio_2.jpg", at(5, b"\xff\xfd\x90\x00", 300), error),
        ("audio_3.mp3", at(5, b"\xff\xff\xfb\x00\x00", 300), error),
        // (a video header with a forbidden aspect ratio, and no audio header)
        (
            "video.jpg",
            at(9, b"\0\0\x01\xb3\x2d\x02\x40\x03", 300),
            error,
        ),
        ("stream.jpg", at(9, b"\0\0\x01\xc0", 70000), error),
        ("lyrics.jpg", at(285, b"000123LYRICS100", 300), error),
        (
            "control.jpg",
            b"text \x01 with a control character".to_vec(),
            error,
        ),
    ]);
}
