//! RIFF.pm ports against vendored ExifTool: whole WebP, AVI and WAV files
//! built here, and ExifTool's own, read by both and compared.

use std::path::PathBuf;

use crate::exif_tests::tiff_with;
use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::png_tests::check_cases;
use crate::replay::tests::repo;
use crate::sony_tests::u32s;

/// A chunk, padded to an even size.
fn chunk(tag: &str, data: &[u8]) -> Vec<u8> {
    let size = (data.len() as u32).to_le_bytes();
    let pad: &[u8] = if data.len() % 2 == 1 { &[0] } else { &[] };
    [tag.as_bytes(), &size, data, pad].concat()
}

/// A LIST chunk holding `chunks`.
fn list(type_: &str, chunks: &[Vec<u8>]) -> Vec<u8> {
    chunk("LIST", &[type_.as_bytes(), &chunks.concat()].concat())
}

fn riff(type_: &str, chunks: &[Vec<u8>]) -> Vec<u8> {
    chunk("RIFF", &[type_.as_bytes(), &chunks.concat()].concat())
}

/// A VP8 chunk's data for a 3 by 2 image.
const VP8: &[u8] = b"\x14\x01\0\x9d\x01\x2a\x03\0\x02\0data";
const VP8L: &[u8] = b"\x2f\x02\x40\0\x10data";

fn webp(chunks: &[Vec<u8>]) -> Vec<u8> {
    riff("WEBP", chunks)
}

/// A VP8X chunk with `flags`.
fn vp8x(flags: u8) -> Vec<u8> {
    chunk("VP8X", &[flags, 0, 0, 0, 2, 0, 0, 1, 0, 0])
}

fn tiff() -> Vec<u8> {
    tiff_with("MM", &[(0x10e, 2, 5, b"text\0")], &[])
}

const XMP: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
    xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
    xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Label='a'/></rdf:RDF></x:xmpmeta>";

#[test]
fn webp_chunks_match_perl() {
    let one = |tag, data: &[u8]| webp(&[vp8x(0), chunk(tag, data), chunk("VP8 ", VP8)]);
    let frame = |ms: u32| chunk("ANMF", &[&[0; 12][..], &ms.to_le_bytes(), b"data"].concat());
    let headed = [b"Exif\0\0", &tiff()[..]].concat();
    let exif = "\"EXIF:ImageDescription\": \"text\"";
    check_cases(
        "webp",
        &[
            (
                "lossy",
                webp(&[chunk("VP8 ", VP8)]),
                "\"RIFF:VP8Version\": \"2 (bilinear reconstruction, no loop)\"",
            ),
            (
                "not vp8",
                webp(&[chunk("VP8 ", b"abcdefghijkl")]),
                "\"File:FileType\": \"WEBP\"",
            ),
            (
                "lossless",
                webp(&[chunk("VP8L", VP8L)]),
                "\"File:FileType\": \"WEBP (lossless)\"",
            ),
            (
                "short lossless",
                webp(&[chunk("VP8L", b"\x2f\x02")]),
                "\"File:FileType\": \"WEBP\"",
            ),
            (
                "extended lossless",
                webp(&[vp8x(0x10), chunk("VP8L", VP8L)]),
                "\"File:FileType\": \"Extended WEBP (lossless)\"",
            ),
            (
                "flags",
                webp(&[vp8x(0x3e)]),
                "\"RIFF:WebP_Flags\": \"Animation, XMP, EXIF, Alpha, ICC Profile\"",
            ),
            (
                "animation",
                webp(&[
                    vp8x(2),
                    chunk("ANIM", &[1, 2, 3, 4, 0, 0]),
                    frame(700),
                    frame(0x1000 + 800),
                ]),
                "\"RIFF:Duration\": \"1.50 s\"",
            ),
            (
                "one loop",
                webp(&[vp8x(2), chunk("ANIM", &[1, 2, 3, 4, 1, 0])]),
                "\"RIFF:AnimationLoopCount\": 1",
            ),
            (
                "alpha",
                one("ALPH", &[0x05, 1, 2]),
                "\"RIFF:AlphaFiltering\": \"Horizontal\"",
            ),
            ("exif", one("EXIF", &tiff()), exif),
            ("exif header", one("EXIF", &headed), "Improper EXIF header"),
            (
                "unknown exif",
                one("EXIF", b"abc"),
                "\"RIFF:UnknownEXIF\": \"(Binary data 4 bytes",
            ),
            ("xmp", one("XMP ", XMP), "\"XMP:Label\": \"a\""),
            ("xmp with a null", one("XMP\0", XMP), "Incorrect XMP tag ID"),
            ("icc", one("ICCP", &[0; 40]), "\"RIFF:WebP_Flags\""),
            (
                "unknown chunk",
                one("abcd", b"efg"),
                "\"File:FileType\": \"Extended WEBP\"",
            ),
        ],
    );
}

// The size in a chunk's header: zero, odd, more than the file holds, and
// near 2**32, in chunks ExifTool reads and chunks it skips.
#[test]
fn chunk_sizes_match_perl() {
    let sized = |tag: &str, len: u32, data: &[u8]| {
        let bad = [tag.as_bytes(), &len.to_le_bytes(), data].concat();
        webp(&[vp8x(0), bad])
    };
    let error = "Error reading RIFF file (corrupted?)";
    let mut cases = Vec::new();
    for tag in ["XMP ", "EXIF", "abcd", "LIST", "data", "RIFF", "\0\0\0\0"] {
        for len in [
            0,
            1,
            2,
            3,
            4,
            5,
            100,
            i32::MAX as u32,
            1 << 31,
            u32::MAX - 1,
            u32::MAX,
        ] {
            let name = format!("{} {len}", tag.replace('\0', "0"));
            cases.push((name, sized(tag, len, b"abcd"), ""));
        }
    }
    let whole = webp(&[vp8x(0), chunk("XMP ", XMP)]);
    let odd = webp(&[vp8x(0), chunk("ALPH", &[5])]);
    for (name, file, expected) in [
        (
            "null chunk",
            sized("\0\0\0\0", 0, b""),
            "Encountered empty null chunk. Processing aborted",
        ),
        (
            "empty list",
            sized("LIST", 3, b"INFO"),
            "Invalid chunk length",
        ),
        ("long", sized("XMP ", 100, b"abcd"), error),
        (
            "no padding",
            odd[..odd.len() - 1].to_vec(),
            "No padding on odd-sized ALPH chunk",
        ),
        ("cut in a header", whole[..34].to_vec(), error),
        (
            "only a header",
            whole[..12].to_vec(),
            "\"File:FileType\": \"WEBP\"",
        ),
        (
            "unknown type",
            riff("abcd", &[]),
            "\"File:MIMEType\": \"application/unknown\"",
        ),
    ] {
        cases.push((name.into(), file, expected));
    }
    let cases: Vec<(&str, Vec<u8>, &str)> = cases
        .iter()
        .map(|(name, file, expected)| (&name[..], file.clone(), *expected))
        .collect();
    check_cases("webp", &cases);
}

// ProcessRIFF's other kinds of file, and an extended chunk in one of a type
// it doesn't know, where Perl warns.
#[test]
fn audio_containers_match_perl() {
    let format = [&[1, 0, 2, 0][..], &u32s(&[44100, 176400]), &[4, 0, 16, 0]].concat();
    let wave = [
        b"WAVE".as_slice(),
        &chunk("fmt ", &format),
        &chunk("data", &[0; 8]),
    ]
    .concat();
    let with_size = [b"WAVE\x14\0\0\0", &chunk("fmt ", &format)[..]].concat();
    let audio = |start: &[u8]| [start, &[7; 20], &wave].concat();
    let rate = "\"RIFF:SampleRate\": 44100";
    check_cases(
        "la",
        &[
            ("la", audio(b"LA04"), rate),
            ("ofr", audio(b"OFR "), rate),
            ("pac", audio(b"LPAC"), rate),
            ("wv", audio(b"wvpk"), rate),
            ("size", [&b"wvpk"[..], &[7; 20], &with_size].concat(), rate),
        ],
    );
    let dir = Scratch::new();
    let vp8x = "VP8X chunk in an unknown type of RIFF file (Perl warns)";
    // (ExifTool goes on to the other types, and takes these for text)
    let not_riff = "text file";
    for (name, data, cause) in [
        ("unknown.webp", riff("abcd", &[self::vp8x(0)]), vp8x),
        ("no format.wv", [&b"wvpk"[..], &[7; 40]].concat(), not_riff),
        ("short.la", b"LA0412345678".to_vec(), not_riff),
        ("cut.webp", b"RIFF1234WEB".to_vec(), not_riff),
    ] {
        assert_eq!(unsupported_cause(&dir.write(name, &data)), cause, "{name}");
    }
}

/// A string padded with nulls to `len` bytes.
fn text(value: &str, len: usize) -> Vec<u8> {
    let mut out = value.as_bytes().to_vec();
    out.resize(len, 0);
    out
}

fn wav(chunks: &[Vec<u8>]) -> Vec<u8> {
    let format = [&[1, 0, 2, 0][..], &u32s(&[44100, 176400]), &[4, 0, 16, 0]].concat();
    riff("WAVE", &[&[chunk("fmt ", &format)], chunks].concat())
}

#[test]
fn wav_chunks_match_perl() {
    let bext = |date: &str, umid: &[u8]| {
        let mut data = [
            text("description", 256),
            text("originator", 32),
            text("reference", 32),
            text(date, 18),
            u32s(&[1000, 2]),
            vec![1, 0],
        ]
        .concat();
        data.extend_from_slice(umid);
        data.resize(602, 0);
        data.extend_from_slice(b"history\r\n");
        wav(&[chunk("bext", &data)])
    };
    let sampler = u32s(&[1, 2, 3, 60, 4, 25, 0x0102_0304, 1, 2]);
    let one = |tag, data: &[u8]| wav(&[chunk(tag, data)]);
    let adtl = |tag, data: &[u8]| wav(&[list("adtl", &[chunk(tag, data)])]);
    check_cases(
        "wav",
        &[
            (
                "duration",
                one("data", &[0; 1764]),
                "\"Composite:Duration\": \"0.01 s\"",
            ),
            ("no data", wav(&[]), "\"Composite:Duration\": "),
            (
                "two data chunks",
                wav(&[chunk("data", &[0; 176_400]), chunk("data", &[0; 176_400])]),
                "\"Composite:Duration\": \"2.00 s\"",
            ),
            (
                "bext",
                bext("2005-10-0411:12:13", &[0xab; 64]),
                "\"RIFF:DateTimeOriginal\": \"2005:10:04 11:12:13\"",
            ),
            (
                "bext without a date",
                bext("unknown", &[0xab; 32]),
                "\"RIFF:BWF_UMID\": \"ABAB",
            ),
            ("short bext", one("bext", b"abc"), "\"RIFF:Description\""),
            (
                "sampler",
                one("smpl", &[&sampler[..], &[0; 9]].concat()),
                "\"RIFF:SMPTEOffset\": \"01:02:03:04\"",
            ),
            (
                "instrument",
                one("inst", &[60, 0xff, 1, 2, 3, 4, 5]),
                "\"RIFF:FineTune\": -1",
            ),
            (
                "samples",
                one("fact", &u32s(&[123])),
                "\"RIFF:NumberOfSamples\": 123",
            ),
            ("short samples", one("fact", &[1, 0]), "\"RIFF:SampleRate\""),
            (
                "cue points",
                one("cue ", &u32s(&[1, 2])),
                "\"RIFF:CuePoints\": \"(Binary data 8 bytes",
            ),
            (
                "label",
                adtl("labl", b"\x02\0\0\0name\0"),
                "\"RIFF:CuePointLabel\": \"2 name\"",
            ),
            (
                "note",
                adtl("note", b"\x02\0\0\0"),
                "\"RIFF:CuePointNote\": \"2 \"",
            ),
            (
                "labeled text",
                adtl(
                    "ltxt",
                    b"\x02\0\0\0\x03\0\0\0rgn \x01\0\x02\0\x03\0\x04\0text\0",
                ),
                "\"RIFF:LabeledText\": \"2 3 'rgn ' 1 2 3 4 \\u0004text\"",
            ),
            (
                "acidizer",
                one(
                    "acid",
                    &[
                        &u32s(&[3])[..],
                        &[0x3c, 0, 0, 0x80, 0, 0, 0, 0],
                        &u32s(&[8]),
                        &[4, 0, 3, 0],
                        &120f32.to_le_bytes(),
                    ]
                    .concat(),
                ),
                "\"RIFF:Meter\": \"3/4\"",
            ),
            (
                "exif",
                wav(&[list(
                    "exif",
                    &[
                        chunk("ever", b"0220"),
                        chunk("eucm", b"ASCII\0\0\0comment"),
                        chunk("emnt", b"abc"),
                    ],
                )]),
                "\"RIFF:UserComment\": \"comment\"",
            ),
            ("xmp", one("_PMX", XMP), "\"XMP:Label\": \"a\""),
            (
                "other audio format",
                riff("WAVE", &[chunk("fmt ", &[0x34, 0x12, 1, 0])]),
                "\"RIFF:Encoding\": \"Unknown (0x1234)\"",
            ),
        ],
    );
}

/// An RF64 file, whose data chunk's size is in its ds64 chunk.
fn rf64(data_size: u64, data: &[u8]) -> Vec<u8> {
    let sizes: Vec<u8> = [1000, data_size, 5]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect();
    let format = [&[1, 0, 2, 0][..], &u32s(&[44100, 176400]), &[4, 0, 16, 0]].concat();
    [
        b"RF64\xff\xff\xff\xffWAVE",
        &chunk("ds64", &sizes)[..],
        &chunk("fmt ", &format),
        b"data\xff\xff\xff\xff",
        data,
        &chunk("abcd", b""),
    ]
    .concat()
}

#[test]
fn rf64_matches_perl() {
    check_cases(
        "wav",
        &[
            (
                "rf64",
                rf64(8, &[0; 8]),
                "\"File:FileType\": \"WAV (RF64)\"",
            ),
            ("no size", rf64(0, &[0; 8]), "\"RIFF:NumberOfSamples64\": 5"),
            (
                "5 GB",
                rf64(5 << 30, &[0; 8]),
                "\"RIFF:DataSize64\": \"5.4 GB\"",
            ),
            ("huge", rf64(1 << 50, &[0; 8]), "\"RIFF:DataSize64\""),
        ],
    );
    let dir = Scratch::new();
    let file = dir.write("size.wav", &rf64(1 << 60, &[0; 8]));
    assert!(unsupported_cause(&file).contains("not an integer within 2**53"));
}

/// An AVI header: microseconds per frame, data rate, frames and streams.
fn avih(period: u32, rate: u32, frames: u32, streams: u32) -> Vec<u8> {
    chunk(
        "avih",
        &u32s(&[
            period, rate, 0, 0, frames, 0, streams, 0, 320, 240, 0, 0, 0, 0,
        ]),
    )
}

/// A stream header: type, codec, scale, rate, length, quality, sample size.
fn strh(type_: &str, codec: &str, numbers: [u32; 5]) -> Vec<u8> {
    let [scale, rate, length, quality, sample] = numbers;
    let rest = u32s(&[0, 0, 0, scale, rate, 0, length, 0, quality, sample, 0, 0]);
    chunk(
        "strh",
        &[type_.as_bytes(), codec.as_bytes(), &rest].concat(),
    )
}

/// A bitmap header, as a video stream has it.
fn bitmap(size: u32, codec: &[u8; 4]) -> Vec<u8> {
    let codec = u32::from_le_bytes(*codec);
    let mut out = u32s(&[size, 320, 240, 0x0018_0001, codec, 230_400, 0, 0, 0, 0]);
    out.resize(size as usize, 1);
    chunk("strf", &out)
}

fn avi(header: &[Vec<u8>], rest: &[Vec<u8>]) -> Vec<u8> {
    riff("AVI ", &[&[list("hdrl", header)], rest].concat())
}

fn video(numbers: [u32; 5]) -> Vec<u8> {
    list(
        "strl",
        &[strh("vids", "MJPG", numbers), bitmap(40, b"MJPG")],
    )
}

#[test]
fn avi_headers_match_perl() {
    let format = [&[1, 0, 2, 0][..], &u32s(&[44100, 176400]), &[4, 0, 16, 0]].concat();
    let audio = list(
        "strl",
        &[
            strh("auds", "\0\0\0\0", [1, 44100, 1000, u32::MAX, 4]),
            chunk("strf", &format),
        ],
    );
    let text_stream = list(
        "strl",
        &[
            strh("txts", "USER", [1, 1, 0, 5, 1]),
            chunk("strf", b"abcd"),
            chunk("strn", b"name\0"),
        ],
    );
    let headed = |rate, stream| avi(&[avih(66_666, rate, 30, 1), stream], &[]);
    let one = |stream| headed(1_000_000, stream);
    let frames = [1, 15, 30, 100, 0];
    let data = |data: &[u8]| {
        let header = strh("vids", "MJPG", frames);
        one(list("strl", &[header, chunk("strd", data)]))
    };
    // an ImageDescription whose offset counts from the start of the IFD
    let ifd = b"\x01\0\x0e\x01\x02\0\x05\0\0\0\x12\0\0\0\0\0\0\0text\0\0";
    let avif = [&b"AVIF\0\0\0\0"[..], ifd].concat();
    check_cases(
        "avi",
        &[
            ("video", one(video(frames)), "\"RIFF:VideoCodec\": \"MJPG\""),
            (
                "fast video",
                headed(20_000_000, video(frames)),
                "\"RIFF:MaxDataRate\": \"20 MB/s\"",
            ),
            (
                "just not fast",
                headed(9_999_000, video(frames)),
                "\"RIFF:MaxDataRate\": \"9999 kB/s\"",
            ),
            (
                "audio",
                one(audio.clone()),
                "\"RIFF:AudioSampleRate\": 44100",
            ),
            (
                "text",
                one(text_stream.clone()),
                "[minor] Use ExtractEmbedded option to extract timed text",
            ),
            (
                "three streams",
                avi(
                    &[avih(33_333, 0, 30, 3), text_stream, video(frames), audio],
                    &[],
                ),
                "\"RIFF:StreamCount\": 3",
            ),
            (
                "casio bitmap",
                one(list(
                    "strl",
                    &[strh("vids", "\0\0\0\0", frames), bitmap(68, b"\x01\0\xffa")],
                )),
                "\"File:BMPVersion\": \"AVI BMP structure?\"",
            ),
            (
                "more frames than the video",
                one(video([1, 15, 12, 0, 0])),
                "\"Composite:Duration\": \"0.80 s\"",
            ),
            (
                "far more frames than the video",
                one(video([1, 15, 5, 0, 0])),
                "\"Composite:Duration\": \"2.00 s\"",
            ),
            ("avif", data(&avif), "\"EXIF:ImageDescription\": \"text\""),
            ("vendor", data(b"Zora1234"), "\"RIFF:VendorName\""),
            (
                "unknown text",
                data(b"some text"),
                "\"RIFF:UnknownData\": \"some text\"",
            ),
            ("unknown data", data(b"some\x01text"), "\"RIFF:VideoCodec\""),
            ("short data", data(b"abc"), "\"RIFF:VideoCodec\""),
            (
                "bad chunk",
                avi(&[avih(1, 1, 1, 1), b"IDIT\xff\0\0\0abcdef".to_vec()], &[]),
                "\"ExifTool:Warning\": \"Bad IDIT chunk\"",
            ),
            (
                "open dml",
                avi(&[list("odml", &[chunk("dmlh", &u32s(&[123]))])], &[]),
                "\"RIFF:TotalFrameCount\": 123",
            ),
        ],
    );
}

// ConvertRIFFDate: the standard form, the other cameras' forms, and text that
// only looks like a date.
#[test]
fn riff_dates_match_perl() {
    let dates = [
        ("Mon Mar 10 15:04:43 2003\n\0", "2003:03:10 15:04:43"),
        ("MON MAR 1 5:04:43 2003", "2003:03:01 5:04:43"),
        ("Mon mAR 10 15:04:43 2003 more", "2003:03:10 15:04:43"),
        ("Mon Mai 10 15:04:43 2003", "Mon Mai 10 15:04:43 2003"),
        ("Mon Mar 10 15:04:43", "Mon Mar 10 15:04:43"),
        ("2001/ 1/27  1:42PM\0", "2001:01:27 13:42:00"),
        ("2001/ 1/27 12:42PM", "2001:01:27 24:42:00"),
        ("2001/ 1/27  1:42AM", "2001:01:27 01:42:00"),
        ("2005/11/28/ 09:19\0", "2005:11:28 09:19:00"),
        ("2005/11/28 09:19:20", "2005:11:28 09:19:00"),
        ("2002-12-16  15:35:01\0\0", "2002:12:16 15:35:01"),
        ("2002-12-16T15:35:01", "2002-12-16T15:35:01"),
        ("2002-12-16 15:35:01+08:00", "2002:12:16 15:35:01"),
        ("2002:12:16 15:35:01", "2002:12:16 15:35:01"),
        ("", ""),
    ];
    let cases: Vec<(String, Vec<u8>, String)> = dates
        .into_iter()
        .enumerate()
        .flat_map(|(i, (date, expected))| {
            let idit = chunk("IDIT", date.as_bytes());
            let expected = format!("\"RIFF:DateTimeOriginal\": \"{expected}");
            [
                (
                    format!("{i} in the header"),
                    avi(&[avih(1, 1, 1, 1), idit.clone()], &[]),
                    if date.is_empty() {
                        String::new()
                    } else {
                        expected.clone()
                    },
                ),
                (
                    format!("{i} in the file"),
                    avi(&[], &[idit]),
                    if date.contains('\0') || date.is_empty() {
                        String::new()
                    } else {
                        expected
                    },
                ),
            ]
        })
        .collect();
    let cases: Vec<(&str, Vec<u8>, &str)> = cases
        .iter()
        .map(|(name, file, expected)| (&name[..], file.clone(), &expected[..]))
        .collect();
    check_cases("avi", &cases);
}

#[test]
fn info_lists_match_perl() {
    let one = |tag: &str, value: &[u8]| avi(&[], &[list("INFO", &[chunk(tag, value)])]);
    let code_page = |page: u16, value: &[u8]| {
        let set = [&page.to_le_bytes()[..], &[1, 0, 9, 0, 1, 0]].concat();
        avi(
            &[],
            &[chunk("CSET", &set), list("INFO", &[chunk("INAM", value)])],
        )
    };
    check_cases(
        "avi",
        &[
            (
                "date",
                one("ICRD", b"2005-10-04\0"),
                "\"RIFF:DateCreated\": \"2005:10:04\"",
            ),
            (
                "software",
                one("ISFT", b"name \0\0version\0other\0 \0"),
                "\"RIFF:Software\": \"name, versionother \"",
            ),
            (
                "latin",
                one("INAM", b"caf\xe9 \x80\0"),
                "\"RIFF:Title\": \"caf\u{e9} \u{20ac}\"",
            ),
            (
                "code page",
                code_page(1252, b"name"),
                "\"RIFF:CodePage\": 1252",
            ),
            (
                "code page 0",
                code_page(0, b"caf\xe9"),
                "\"RIFF:Title\": \"caf\u{e9}\"",
            ),
            ("empty", one("INAM", b""), "\"File:FileType\": \"AVI\""),
            (
                "start",
                one("TCOD", b"36610100000"),
                "\"RIFF:StartTimecode\": \"1:01:01.01\"",
            ),
            (
                "rounded",
                one("TCDO", b"35999990000"),
                "\"RIFF:EndTimecode\": \"1:00:00.00\"",
            ),
            (
                "statistics",
                one("STAT", b"7318 0 3.430307 1"),
                "\"RIFF:Statistics\": \"7318 frames captured; 0 dropped; ",
            ),
            ("length", one("TLEN", b"1500"), "\"RIFF:Length\": \"1.5 s\""),
            (
                "time",
                one("DTIM", b"29800000 3000000000"),
                "\"RIFF:DateTimeOriginal\": ",
            ),
            (
                "time zero",
                one("DTIM", b"0 0"),
                "\"RIFF:DateTimeOriginal\": \"0000:00:00 00:00:00\"",
            ),
            (
                "time as text",
                one("DTIM", b"2010:02:03 04:05:06"),
                "\"RIFF:DateTimeOriginal\": \"2010:02:03 04:05:06\"",
            ),
            ("time in one number", one("DTIM", b"1"), "\"File:FileType\""),
            (
                "junk text",
                avi(&[], &[chunk("JUNK", b"some text\0\0")]),
                "\"RIFF:TextJunk\": \"some text\"",
            ),
            (
                "junk",
                avi(&[], &[chunk("JUNK", b"some\x01text")]),
                "\"File:FileType\"",
            ),
        ],
    );
}

// A second RIFF chunk is a sub-document, and the durations add up.
#[test]
fn concatenated_avi_files_match_perl() {
    let part = |frames: u32| {
        avi(
            &[avih(100_000, 1000, frames, 1), video([1, 10, frames, 0, 0])],
            &[],
        )
    };
    let without_frames = avi(&[], &[chunk("abcd", b"data")]);
    check_cases(
        "avi",
        &[
            (
                "two",
                [part(20), part(30)].concat(),
                "\"Composite:Duration\": \"5.00 s\"",
            ),
            (
                "three",
                [part(20), part(30), part(50)].concat(),
                "\"Composite:Duration\": \"10.00 s\"",
            ),
            (
                "second without frames",
                [part(20), without_frames.clone(), part(30)].concat(),
                "\"Composite:Duration\": \"2.00 s\"",
            ),
            (
                "first without frames",
                [without_frames, part(20)].concat(),
                "\"File:FileType\": \"AVI\"",
            ),
            (
                "cut",
                [part(20), part(30)[..11].to_vec()].concat(),
                "Error reading RIFF file",
            ),
        ],
    );
}

#[test]
fn exiftool_test_images_match_perl() {
    let images = repo().join("third-party/exiftool/t/images");
    let mut files: Vec<PathBuf> = ["RIFF.avi", "RIFF.wav", "RIFF.webp", "Pentax.avi"]
        .iter()
        .map(|name| images.join(name))
        .collect();
    check_session(&files, "-all");
    files.reverse();
    check_session(&files, "-all");
}

// ImageDataHash adds up the image chunks of a WebP file and the media data of
// the others, padding included; -fast stops before the media data.
#[test]
fn image_data_hash_matches_perl() {
    let dir = Scratch::new();
    let frame = chunk("ANMF", &[7; 21]);
    let movie = list("movi", &[chunk("00dc", &[1; 70_001])]);
    let cut_movie = avi(&[avih(1, 1, 1, 1)], std::slice::from_ref(&movie));
    let files = [
        dir.write("lossy.webp", &webp(&[chunk("VP8 ", VP8)])),
        dir.write("lossless.webp", &webp(&[vp8x(0), chunk("VP8L", VP8L)])),
        dir.write(
            "animation.webp",
            &webp(&[vp8x(2), chunk("ANIM", &[1; 6]), frame, chunk("ALPH", &[5])]),
        ),
        dir.write(
            "movie.avi",
            &avi(
                &[avih(1, 1, 1, 1)],
                &[movie, chunk("idx1", &[0; 16]), chunk("_PMX", XMP)],
            ),
        ),
        dir.write("cut.avi", &cut_movie[..cut_movie.len() - 1000]),
        dir.write("no_data.avi", &cut_movie[..cut_movie.len() - 70_010]),
        dir.write("sound.wav", &wav(&[chunk("data", &[3; 101])])),
        dir.write("sound_rf64.wav", &rf64(8, &[4; 8])),
        dir.write("empty.wav", &wav(&[])),
    ];
    let commands: Vec<Vec<String>> = files
        .iter()
        .flat_map(|file| {
            [
                "",
                "-fast ",
                "-api requesttags=imagedatahash ",
                "-fast -api requesttags=imagedatahash ",
            ]
            .map(|options| {
                let args = format!("-j -struct -G -all {options}{}", file.display());
                args.split(' ').map(String::from).collect()
            })
        })
        .collect();
    let out = check_commands(&commands);
    assert!(out.contains("\"File:ImageDataHash\": "), "{out}");
    assert!(
        out.contains("Error reading 'LIST_movi' chunk data"),
        "{out}"
    );
}
