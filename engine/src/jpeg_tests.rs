//! ProcessJPEG's APP0 and APP3 to APP15 segments against vendored ExifTool:
//! the ones it reads through JPEG.pm, Scalado.pm and APP12.pm, previews split
//! over APP3 to APP5, and the ones it ignores. Each case is a whole JPEG with
//! the segments before its own and read by both sides (`check_session`).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::perl::{PerlError, Scalar};
use crate::quicktime_tests::{literal, photostructure};
use crate::reader::{new_data_pt, DirInfo};
use crate::request_tests::{command, unsupported, vendored};
use crate::segment_ports_tests::{both, hex, perl_tags, rust_tags};
use crate::{exiftool, scalado};

type Segments = Vec<(u8, Vec<u8>)>;

/// What a case's segments leave of `jpeg_with`'s file: its own tags.
const CANON: &str = "\"EXIF:Make\": \"Canon\"";

/// Read each case's file, in one session, and require its expected text.
fn check(cases: &[(&str, Segments, &str)]) {
    let dir = Scratch::new();
    let files: Vec<_> = cases
        .iter()
        .map(|(name, segments, _)| dir.write(&format!("{name}.jpg"), &jpeg_with(segments)))
        .collect();
    let out = check_session(&files, "-all");
    // (each answer starts with its SourceFile)
    let answers: Vec<&str> = out.split("\"SourceFile\"").skip(1).collect();
    assert_eq!(answers.len(), cases.len());
    for ((name, _, expected), answer) in cases.iter().zip(answers) {
        assert!(answer.contains(expected), "{name}: {answer}");
    }
}

fn segment(marker: u8, data: &[u8]) -> (u8, Vec<u8>) {
    (marker, data.to_vec())
}

// Segments no branch of ProcessJPEG claims: signatures cameras write that
// ExifTool ignores, and near misses of the ones it reads.
#[test]
fn unclaimed_segments_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (i, (marker, data)) in [
        (0xe0, &b"JFXX\0\x12\xff\xd8"[..]),
        (0xe0, b"AVI"),
        (0xe3, b"SAMSUNG MOBILE J"),
        (0xe3, b"Meta\0"),
        (0xe3, b"\xff\xd8\xff\xe0"),
        (0xe4, b"H3X0\0\0\0\x04"),
        (0xe4, b"\xff\xd8\xff\xdb"),
        (0xe4, b"SCALADO\0\0\x01\0\0"),
        (0xe4, b"Qualcomm Camera Attributes\0"),
        (0xe4, b"QTI Debug Metadata\0"),
        (0xe5, b"MEDIABIN_DIDB #M"),
        (0xe5, b""),
        (0xe6, b"MMIMETA\0AL3A"),
        (0xe6, b"TDHD\x01\0\0\0\0\0\0\0"),
        (0xe7, b"HUAWEI\0II"),
        (0xe8, b"SPIFF\0\x01\x02\0\x03"),
        (0xe9, b"Media Jukebox\0<MJMD>\0\0"),
        (0xea, b"NVIDIA\0\0\0"),
        (0xea, b"AROT\0\0\x01\0\0"),
        (0xeb, b"JP\0\x01\0\0\0\x01\0\0\0"),
        (0xef, b"TEXT\0\0\xff\xff"),
        (0xef, b"Q 100"),
        (0xef, b"\xff"),
    ]
    .into_iter()
    .enumerate()
    {
        let file = jpeg_with(&[segment(marker, data)]);
        files.push(dir.write(&format!("{i}.jpg"), &file));
    }
    let out = check_session(&files, "-all");
    assert!(
        !out.contains("\"APP") && !out.contains(":Warning\""),
        "{out}"
    );
}

const SPIFF: &[u8; 32] =
    b"SPIFF\0\x01\x02\x01\x03\0\0\0\0\0\x20\0\0\0\x40\x03\x08\x05\x01\0\0\0\x48\0\0\0\x60";

// The segments that need a module or a branch the engine doesn't have, or
// (SPIFF, AROT and GoPro before anything sets a byte order) the session's last file.
#[test]
fn unported_segments_are_unsupported() {
    let dir = Scratch::new();
    for (i, (marker, data)) in [
        (0xe3, &b"Stim\0\0II*\0"[..]),
        (0xe6, b"GoPro\0"),
        (0xe8, SPIFF),
        (0xe8, b"SEAL\0"),
        (0xe9, b"SEAL\0"),
        (0xea, b"AROT\0\0\0\0\0\0"),
    ]
    .into_iter()
    .enumerate()
    {
        let file = dir.write(&format!("{i}.jpg"), &jpeg_with(&[segment(marker, data)]));
        let cause = unsupported_cause(&file);
        assert!(cause.contains("segment"), "{marker:x} {data:?}: {cause}");
    }
}

// An APP6 NITF segment, whole, cut short and empty.
#[test]
fn nitf_segments_read_like_perl() {
    let dir = Scratch::new();
    let whole = b"NITF\0\x02\x05B\0\x01\0\x02\0\x08\x04\x01\x4b\0\x08\x12\x34\x56\x78";
    let files: Vec<_> = [
        ("whole", &whole[..]),
        ("cut", &whole[..9]),
        ("empty", &whole[..5]),
    ]
    .iter()
    .map(|(name, data)| {
        let file = jpeg_with(&[segment(0xe6, data)]);
        dir.write(&format!("{name}.jpg"), &file)
    })
    .collect();
    let out = check_session(&files, "-all");
    assert!(out.contains("\"APP6:NITFVersion\": 2.05"), "{out}");
    let reversed: Vec<_> = files.into_iter().rev().collect();
    check_session(&reversed, "-all");
}

pub(crate) fn unsupported_cause(file: &Path) -> String {
    let file = file.to_str().unwrap().as_bytes();
    match crate::json::exiftool_main(&[b"-j", b"-struct", b"-G", b"-all", file]) {
        Err(PerlError::Unsupported(cause)) => cause,
        Err(error) => panic!("{error}"),
        Ok(output) => panic!("{}", String::from_utf8_lossy(&output.stdout)),
    }
}

// A preview that starts in APP3 goes on in the next APP4 and then the next
// APP5; any other order ends it, and only APP3 starts one.
#[test]
fn split_previews_read_like_perl() {
    let start = segment(0xe3, b"\xff\xd8\xff\xdbabc");
    let app3 = segment(0xe3, b"abcd");
    let app4 = segment(0xe4, b"defgh");
    let app5 = segment(0xe5, b"ijklmn");
    let app6 = segment(0xe6, b"opq");
    let size = |n: usize| -> &'static str {
        match n {
            7 => "\"File:PreviewImage\": \"(Binary data 7 bytes",
            12 => "\"File:PreviewImage\": \"(Binary data 12 bytes",
            18 => "\"File:PreviewImage\": \"(Binary data 18 bytes",
            _ => unreachable!(),
        }
    };
    let cases =
        |parts: &[&(u8, Vec<u8>)]| -> Segments { parts.iter().map(|p| (*p).clone()).collect() };
    check(&[
        ("app3", cases(&[&start]), size(7)),
        ("app3_3", cases(&[&start, &app3]), size(7)),
        ("app3_4", cases(&[&start, &app4]), size(12)),
        ("app3_4_4", cases(&[&start, &app4, &app4]), size(12)),
        ("app3_4_5", cases(&[&start, &app4, &app5]), size(18)),
        (
            "app3_4_5_5",
            cases(&[&start, &app4, &app5, &app5]),
            size(18),
        ),
        ("app3_5", cases(&[&start, &app5]), size(7)),
        (
            "app3_4_6_5",
            cases(&[&start, &app4, &app6, &app5]),
            size(12),
        ),
        ("app4_5", cases(&[&app4, &app5]), CANON),
        ("app5_3", cases(&[&app5, &start]), size(7)),
    ]);
}

// APP0 JFXX thumbnails, AVI1 and Ocad; APP6 EPPIM, APP7 HUAWEI, APP8 SPIFF
// and APP10 AROT.
#[test]
fn small_segments_read_like_perl() {
    let print_im = b"PrintIM\x000300\0\0\0\0";
    let eppim = [
        &b"EPPIM\0II*\0\x08\0\0\0\x01\0\xa5\xc4\x07\0\x10\0\0\0\x1a\0\0\0\0\0\0\0"[..],
        print_im,
    ]
    .concat();
    let huawei = |order: &[u8], ifd: &[u8]| {
        segment(0xe7, &[b"HUAWEI\0\0", order, b"*\0\0\0\0\0", ifd].concat())
    };
    let ifd_ii = b"\x02\0\x01\0\x03\0\x01\0\0\0\x05\0\0\0\x02\0\x02\0\x02\0\0\0ab\0\0\0\0\0\0";
    let ifd_mm = b"\0\x01\0\x01\0\x03\0\0\0\x01\0\x05\0\0\0\0\0\0";
    let arot = b"AROT\0\0\0\0\0\x02\0\0\0\x01\0\0\0\x02\x09\x09\x09\x09";
    // (SPIFF and AROT are read in the byte order an earlier segment set)
    let ii = huawei(b"II", b"");
    let mm = segment(0xe0, b"AVI1\x01");
    let jfxx = |kind: u8, data: &[u8]| segment(0xe0, &[&b"JFXX\0"[..], &[kind], data].concat());
    check(&[
        (
            "jfxx",
            vec![jfxx(0x10, b"\xff\xd8\xff\xdb1234")],
            "\"JFIF:ThumbnailImage\": \"(Binary data 8 bytes",
        ),
        (
            "jfxx_bad",
            vec![jfxx(0x10, b"not a jpeg")],
            "\"JFIF:ThumbnailImage\": \"(Binary data 10 bytes",
        ),
        (
            "jfxx_nulls",
            vec![jfxx(0x11, b"\0\0"), jfxx(0x13, b"\0\0abc")],
            CANON,
        ),
        (
            "ocad",
            vec![segment(0xe0, b"Ocad$Rev: 14797 $\0\0\0\0\0\0\0\0\0")],
            "\"APP0:OcadRevision\": 14797",
        ),
        (
            "ocad_more",
            vec![segment(0xe0, b"Ocad$Rev:1$$Date:\t2009 01 $Id:$ $Rev: 2")],
            "\"APP0:OcadRevision\": 2",
        ),
        (
            "avi1",
            vec![segment(0xe0, b"AVI1\x01\0")],
            "\"APP0:InterleavedField\": \"Odd\"",
        ),
        (
            "avi1_even",
            vec![segment(0xe0, b"AVI1\x02")],
            "\"APP0:InterleavedField\": \"Even\"",
        ),
        ("avi1_empty", vec![segment(0xe0, b"AVI1")], CANON),
        (
            "eppim",
            vec![segment(0xe6, &eppim)],
            "\"PrintIM:PrintIMVersion\": \"0300\"",
        ),
        ("huawei", vec![huawei(b"II", ifd_ii)], CANON),
        ("huawei_mm", vec![huawei(b"MM", ifd_mm)], CANON),
        ("huawei_empty", vec![huawei(b"II", b"")], CANON),
        (
            "spiff",
            vec![mm.clone(), segment(0xe8, SPIFF)],
            "\"APP8:ImageHeight\": 32",
        ),
        (
            "spiff_ii",
            vec![ii.clone(), segment(0xe8, SPIFF)],
            "\"APP8:ImageHeight\": 536870912",
        ),
        (
            "arot_ii",
            vec![ii, segment(0xea, arot)],
            "\"APP10:HDRGainCurveSize\": 33554432",
        ),
        (
            "arot",
            vec![mm.clone(), segment(0xea, arot)],
            "\"APP10:HDRGainCurveSize\": 2",
        ),
        (
            "arot_cut",
            vec![mm, segment(0xea, &arot[..12])],
            "\"APP10:HDRGainCurveSize\": 2",
        ),
    ]);
}

// ProcessScalado: one directory, one split over segments, a total length that
// doesn't match, segments that never complete it, both meanings of SPMO's
// value, a value of 0, and data that ends early.
#[test]
fn scalado_segments_read_like_perl() {
    let entry = |tag: &[u8], version: u32, value: i32| {
        [tag, &version.to_be_bytes()[..], &value.to_be_bytes()[..]].concat()
    };
    let part = |count: u16, index: u16, len: usize, data: &[u8]| {
        let header = [
            &b"SCALADO\0"[..],
            &count.to_be_bytes(),
            &index.to_be_bytes(),
            &(len as u32).to_be_bytes(),
        ];
        segment(0xe4, &[&header.concat()[..], data].concat())
    };
    let tags = [
        entry(b"WDTH", 1, -640),
        entry(b"CHKH", 1, 7),
        entry(b"HGHT", 1, 480),
        entry(b"QUAL", 1, 0),
    ]
    .concat();
    // (version 2: the length of the trailer; version 5: of the directory)
    let trailer = [&entry(b"SPMO", 2, 12)[..], &tags, &[0; 12]].concat();
    let directory = [
        &entry(b"SPMO", 5, 48)[..],
        &tags,
        b"QUAL\0\0\0\x01\0\0\0\x09",
    ]
    .concat();
    let one = |data: &[u8]| vec![part(1, 0, data.len(), data)];
    let width = "\"APP4:PreviewImageWidth\": 640";
    check(&[
        ("trailer", one(&trailer), width),
        ("directory", one(&directory), width),
        ("cut", one(&tags[..30]), width),
        (
            "split",
            vec![
                part(3, 0, tags.len(), &tags[..17]),
                part(3, 1, tags.len(), &tags[17..30]),
                part(3, 2, tags.len(), &tags[30..]),
            ],
            "\"APP4:PreviewImageHeight\": 480",
        ),
        (
            "wrong_length",
            vec![part(1, 0, 5, &tags)],
            "Possibly corrupted APP4 SCALADO data",
        ),
        ("incomplete", vec![part(2, 0, 96, &tags)], CANON),
        ("empty", one(b""), CANON),
    ]);
    // (a directory longer than its data: Perl warns on stderr)
    let dir = Scratch::new();
    let file = dir.write("long.jpg", &jpeg_with(&one(&entry(b"SPMO", 5, 480))));
    unsupported_cause(&file);
}

// ProcessScalado through the function harness (the CLI doesn't take -u): with
// the Unknown option it adds the tags the table lacks, and a tag without a
// letter, digit, `-` or `_` ends the directory. Without it, both are skipped,
// also after the first call has added them.
#[test]
fn scalado_unknown_option_matches_perl() {
    let table = exiftool::get_tag_table(b"Image::ExifTool::Scalado::Main")
        .unwrap()
        .unwrap();
    let data = [
        &b"CHKH\0\0\0\x01\0\0\0\x07"[..],
        b"S X.\0\0\0\x01\0\0\0\x08",
        b"WDTH\0\0\0\x01\xff\xff\xfd\x80",
        b"\0\x01.\xff\0\0\0\x01\0\0\0\x09",
        b"HGHT\0\0\0\x01\0\0\x01\xe0",
    ]
    .concat();
    for (unknown, tags) in [(0, 2), (1, 3), (0, 2)] {
        let mut et = exiftool::new().unwrap();
        exiftool::options_set(&mut et, "Unknown", Scalar::Int(unknown)).unwrap();
        let mut dir_info = DirInfo {
            data_pt: Some(new_data_pt(data.clone())),
            parent: Some(b"APP4".to_vec()),
            ..DirInfo::default()
        };
        let request = json!({
            "sub": "Image::ExifTool::Scalado::ProcessScalado",
            "options": {"Unknown": unknown},
            "args": [
                {"object": "Image::ExifTool"},
                {"hash": [["DataPt", {"scalar_ref": {"bytes": hex(&data)}}], ["Parent", "APP4"]]},
                {"table": "Image::ExifTool::Scalado::Main"},
            ],
        });
        let (rust, perl, unused) = both(request, || {
            scalado::process_scalado(&mut et, &mut dir_info, &table)
        });
        assert_eq!(rust.unwrap(), 1);
        assert_eq!(perl["warnings"], json!([]));
        assert_eq!(unused, Vec::<Value>::new());
        let found = rust_tags(&et);
        assert_eq!(found, perl_tags(&perl), "Unknown {unknown}");
        assert_eq!(found.len(), tags, "{found:?}");
    }
}

// ProcessAPP12 and ProcessDucky: sections, tags the table has and lacks,
// values with spaces, separators and a segment with neither; each Ducky block
// type, an unknown one, and a length past the end.
#[test]
fn app12_segments_read_like_perl() {
    let info = |text: &str| vec![segment(0xec, text.as_bytes())];
    let ducky = |blocks: &[&[u8]]| vec![segment(0xec, &[b"Ducky", &blocks.concat()[..]].concat())];
    let quality = b"\0\x01\0\x04\0\0\0\x3c";
    let comment = b"\0\x02\0\x0a\0\0\0\x03\0a\0\xe9\0c";
    let copyright = b"\0\x03\0\x08\0\0\0\x02\0m\0e";
    check(&[
        (
            "agfa",
            info(
                "[picture info]\r\nTimeDate=936230400\r\nShutter=32048\r\nFNumber=F2.8\r\n\
                 Protect=0\r\nFlash=1\r\nMacro=0\r\nImageSize=1024-768\r\nResolution=1\r\n\
                 [Camera Info]\r\nType=AGFA  1280\r\nSerial#=12 3\r\nnewTag=a b=c\r\n\
                 [Diag Info]\r\nother-tag=5\r\n[end]\r\n\0\0",
            ),
            "\"APP12:CameraType\": \"AGFA  1280\"",
        ),
        (
            "olympus",
            info("OLYMPUS OPTICAL CO.,LTD.\0[picture info] Resolution=1 [Camera Info] Type=SR84 ID=OLYMPUS"),
            "\"APP12:CameraType\": \"SR84\"",
        ),
        ("date", info("TimeDate=1999:01:02 03:04:05"), "\"APP12:DateTimeOriginal\""),
        ("neither", info("no information here"), CANON),
        ("nothing", info(""), CANON),
        (
            "ducky",
            ducky(&[quality, comment, copyright, b"\0\x09\0\x01x", b"\0\0\0\0"]),
            "\"Ducky:Quality\": \"60%\"",
        ),
        (
            "ducky_length",
            ducky(&[quality, b"\0\x02\0\x20ab"]),
            "Invalid Ducky block length",
        ),
        ("ducky_empty", ducky(&[]), CANON),
    ]);
}

// An APP3 JPS segment: the four media types and layouts, a header block of
// another length, which moves the type and the comment, and one cut short at
// each length. Only a JPEG file becomes a JPS file.
#[test]
fn jps_segments_read_like_perl() {
    let jps = |header_len: u16, descriptor: [u8; 4], rest: &[u8]| {
        let len = header_len.to_be_bytes();
        vec![segment(
            0xe3,
            &[&b"_JPSJPS_"[..], &len, &descriptor, rest].concat(),
        )]
    };
    let comment = b"\0\x0bA test file";
    let stereo = [0x10, 0x02, 0x05, 0x01];
    check(&[
        (
            "stereo",
            jps(4, stereo, comment),
            "\"APP3:JPSComment\": \"A test file\"",
        ),
        (
            "type",
            jps(4, stereo, comment),
            "\"File:FileType\": \"JPS\"",
        ),
        (
            "mono",
            jps(4, [0, 0, 2, 0], comment),
            "\"APP3:JPSLayout\": \"Right Eye\"",
        ),
        ("media", jps(4, [9, 7, 4, 2], comment), "\"APP3:JPSFlags\""),
        (
            "longer",
            jps(8, stereo, b"abcd\0\x03xyz"),
            "\"APP3:JPSComment\": \"xyz\"",
        ),
        (
            "shorter",
            jps(0, stereo, comment),
            "\"APP3:JPSSeparation\": 16",
        ),
        (
            "past the end",
            jps(0xffff, stereo, comment),
            "\"APP3:JPSSeparation\": 16",
        ),
        (
            "two",
            [jps(4, stereo, comment), jps(4, [3, 1, 1, 1], b"\0\x01q")].concat(),
            "\"APP3:JPSComment\": \"q\"",
        ),
        (
            "no comment",
            jps(4, stereo, b""),
            "\"APP3:JPSSeparation\": 16",
        ),
    ]);
    let whole = &jps(4, stereo, comment)[0].1;
    let dir = Scratch::new();
    for len in 8..18 {
        let data = segment(0xe3, &whole[..len]);
        let file = dir.write(&format!("{len}.jpg"), &jpeg_with(&[data]));
        check_session(&[file], "-all");
    }
}

// An APP9 Media Jukebox segment: every tag, one that the table lacks, values
// that are empty or escaped, data that isn't XML, and an unknown tag again.
#[test]
fn media_jukebox_segments_read_like_perl() {
    let mjmd = |xml: &str| {
        let data = [b"Media Jukebox\0\x01\0<MJMD>", xml.as_bytes()].concat();
        vec![segment(0xe9, &data)]
    };
    let all = "<Tool_Name>Media Jukebox</Tool_Name><Tool_Version>8.0.400</Tool_Version>\
        <Album>Ab &amp; c</Album><Name>1</Name><Date>38000.5</Date><Caption/>\
        <Keywords>x; y</Keywords><People>P</People><Places>Q</Places></MJMD>";
    check(&[
        ("all", mjmd(all), "\"XML:Date\": \"2004:01:14 12:00:00\""),
        ("album", mjmd(all), "\"XML:Album\": \"Ab & c\""),
        (
            "unknown",
            mjmd("<Album>a</Album><My_Tag>5</My_Tag></MJMD>"),
            "\"XML:My_Tag\": 5",
        ),
        (
            "unknown again",
            mjmd("<My_Tag>6</My_Tag><My_Tag>7</My_Tag><x:b>8</x:b></MJMD>"),
            "\"XML:My_Tag\": ",
        ),
        ("not xml", mjmd("text"), CANON),
        ("cut", mjmd("<Album>a</Album><Name>b"), CANON),
        ("one byte", mjmd(" "), CANON),
        (
            "two",
            [mjmd("<Album>a</Album>"), mjmd("<Album>b</Album>")].concat(),
            "\"XML:Album\"",
        ),
        ("negative date", mjmd("<Date>-1.25</Date>"), "\"XML:Date\""),
        ("not a date", mjmd("<Date>x</Date>"), "\"XML:Date\""),
    ]);
    // (a year that gmtime can't give)
    let dir = Scratch::new();
    let file = jpeg_with(&mjmd("<Date>1e300</Date>"));
    unsupported_cause(&dir.write("far.jpg", &file));
}

// An APP10 PhotoStudio comment, in UTF-16: characters of every size, an odd
// length, its own byte order mark and nothing.
#[test]
fn photo_studio_comments_read_like_perl() {
    let unicode = |text: &[u8]| vec![segment(0xea, &[b"UNICODE\0", text].concat())];
    check(&[
        ("text", unicode(b"\0A\0 \0b"), "\"File:Comment\": \"A b\""),
        (
            "wide",
            unicode(b"\0\xe9\x26\x3a\xd8\x3d\xde\x00\0\0"),
            "\"File:Comment\": \"\u{e9}\u{263a}\u{1f600}",
        ),
        ("odd", unicode(b"\0A\0"), "\"File:Comment\": \"A"),
        ("mark", unicode(b"\xff\xfeA\0"), "\"File:Comment\""),
        ("half", unicode(b"\xd8\x3d\0A"), "\"File:Comment\""),
        ("empty", unicode(b""), "\"File:Comment\": \"\""),
    ]);
}

// APP11 JPEG-HDR data in one segment and in several: known tags, ones that
// the table lacks and that stay in it, and data without the mark that ends the
// tags.
#[test]
fn jpeg_hdr_segments_read_like_perl() {
    let hdr = |data: &[u8]| segment(0xeb, &[b"HDR_RI ", data].concat());
    let tags = b"ver=11, ln0=3.5e-4,ln1=2, s2n=7 alp=1.0 bet=1 cor=a=b, x=1,new_1=, =3 y_z=q\xe9";
    let one = [&tags[..], b"~\0\xff\xd8image"].concat();
    let unrecognized = "\"ExifTool:Warning\": \"Unrecognized JPEG-HDR format\"";
    check(&[
        (
            "one",
            vec![hdr(&one)],
            "\"APP11:RatioImage\": \"(Binary data 7 bytes",
        ),
        ("version", vec![hdr(&one)], "\"APP11:JPEG-HDRVersion\": 11"),
        (
            "two",
            vec![hdr(&one), hdr(b"ext=2~\0more~\0")],
            "\"APP11:RatioImage\": \"(Binary data 13 bytes",
        ),
        (
            "three",
            vec![hdr(&one), hdr(b"~\0more"), hdr(b"~\0")],
            "\"APP11:RatioImage\": \"(Binary data 11 bytes",
        ),
        (
            "apart",
            vec![hdr(&one), segment(0xeb, b"other"), hdr(b"alp=2~\0")],
            "\"APP11:RatioImage\"",
        ),
        (
            "bad extension",
            vec![hdr(&one), hdr(b"no mark")],
            "Invalid format for JPEG-HDR extended segment",
        ),
        ("no mark", vec![hdr(b"ver=11")], unrecognized),
        ("nothing", vec![hdr(b"")], unrecognized),
        ("only the mark", vec![hdr(b"~\0")], "\"APP11:RatioImage\""),
        (
            "same again",
            vec![hdr(b"x=5,new_1=6,Ver=7~\0")],
            "\"APP11:New_1\": 6",
        ),
    ]);
    // (a tag named like one of the table's own settings: Perl warns on stderr)
    let dir = Scratch::new();
    unsupported_cause(&dir.write("notes.jpg", &jpeg_with(&[hdr(b"NOTES=1~\0")])));
}

// APP15 GraphicConverter: a quality of three characters after the Q.
#[test]
fn graphic_converter_segments_read_like_perl() {
    let q = |text: &[u8]| vec![segment(0xef, text)];
    check(&[
        ("100", q(b"Q100"), "\"APP15:Quality\": 100"),
        ("space", q(b"Q 75"), "\"APP15:Quality\": 75"),
        ("newline", q(b"Q\n\t9"), "\"APP15:Quality\": 9"),
        ("zeros", q(b"Q005"), "\"APP15:Quality\": \"005\""),
        ("more", q(b"Q9xy"), "\"APP15:Quality\": 9"),
        ("none", q(b"Qabc"), CANON),
    ]);
}

// ExifTool's own samples. ExifTool.jps reads the same with both commands.
// ExifTool.jpg also has CanonVRD, MIE and Vivo trailers, which only -fast
// ignores, and a city, which PhotoStructure's command looks up.
#[test]
fn sample_files_read_like_perl() {
    let jpg = PathBuf::from(vendored("ExifTool.jpg"));
    let jps = PathBuf::from(vendored("ExifTool.jps"));
    let fast = command("-j -struct -G -fast -all FILE", &vendored("ExifTool.jpg"));
    let commands = [fast, literal(&jps), photostructure(&jps)];
    check_commands(&commands);
    check_commands(&commands.into_iter().rev().collect::<Vec<_>>());
    assert_eq!(unsupported(&literal(&jpg)), "Vivo trailer");
    let cause = unsupported(&photostructure(&jpg));
    assert!(cause.starts_with("Geolocation.dat lookup"), "{cause}");
}
