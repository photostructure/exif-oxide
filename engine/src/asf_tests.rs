//! ASF.pm ports against vendored ExifTool: ExifTool's own ASF.wmv, and files
//! made here.

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::png_tests::check_cases;
use crate::replay::tests::repo;

const HEADER: &str = "75B22630-668E-11CF-A6D9-00AA0062CE6C";
const DATA: &str = "75B22636-668E-11CF-A6D9-00AA0062CE6C";
const XMP: &str = "BE7ACFCB-97A9-42E8-9C71-999491E3AFAC";
const FILE_PROPERTIES: &str = "8CABDCA1-A947-11CF-8EE4-00C00C205365";
const STREAM_PROPERTIES: &str = "B7DC0791-A9B7-11CF-8EE6-00C00C205365";
const HEADER_EXTENSION: &str = "5FBF03B5-A92E-11CF-8EE3-00C00C205365";
const CODEC_LIST: &str = "86D15240-311D-11D0-A3A4-00A0C90348F6";
const CONTENT_DESCRIPTION: &str = "75B22633-668E-11CF-A6D9-00AA0062CE6C";
const CONTENT_BRANDING: &str = "2211B3FA-BD23-11D2-B4B7-00A0C955FC6E";
const EXTENDED_DESCRIPTION: &str = "D2D0A440-E307-11D2-97F0-00A0C95EA850";
const PADDING: &str = "1806D474-CADF-4509-A4BA-9AABCB96AAE8";
const METADATA: &str = "C5F8CBEA-5BAF-4877-8467-AA8C44FA4CCA";
const METADATA_LIBRARY: &str = "44231C94-9498-49D1-A141-1D134E457054";
const AUDIO: &str = "F8699E40-5B4D-11CF-A8FD-00805F5C442B";
const VIDEO: &str = "BC19EFC0-5B4D-11CF-A8FD-00805F5C442B";
const JFIF: &str = "B61BE100-5B4E-11CF-A8FD-00805F5C442B";
const NO_CORRECTION: &str = "20FB5700-5B55-11CF-A8FD-00805F5C442B";

/// The 16 bytes of a GUID.
fn guid(text: &str) -> Vec<u8> {
    let hex = text.replace('-', "");
    let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex");
    let mut out: Vec<u8> = (0..32).step_by(2).map(byte).collect();
    out[..4].reverse();
    out[4..6].reverse();
    out[6..8].reverse();
    out
}

/// An object with this size in its header, whatever its data.
fn sized(id: &str, size: u64, data: &[u8]) -> Vec<u8> {
    [&guid(id)[..], &size.to_le_bytes(), data].concat()
}

fn object(id: &str, data: &[u8]) -> Vec<u8> {
    sized(id, data.len() as u64 + 24, data)
}

fn header(objects: &[Vec<u8>]) -> Vec<u8> {
    let count = (objects.len() as u32).to_le_bytes();
    object(HEADER, &[&count[..], &[1, 2], &objects.concat()].concat())
}

fn extension(objects: &[Vec<u8>]) -> Vec<u8> {
    let data = [vec![7; 22], objects.concat()].concat();
    object(HEADER_EXTENSION, &data)
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn le16(n: usize) -> [u8; 2] {
    (n as u16).to_le_bytes()
}

/// A content description object: five lengths, then the texts.
fn content_description(texts: [&[u8]; 5]) -> Vec<u8> {
    let lengths = texts.map(|text| le16(text.len())).concat();
    object(CONTENT_DESCRIPTION, &[lengths, texts.concat()].concat())
}

/// A name, the type of its value, and the value.
type Entry<'a> = (&'a str, u16, &'a [u8]);

fn extended(entries: &[Entry]) -> Vec<u8> {
    let mut data = le16(entries.len()).to_vec();
    for (name, type_, value) in entries {
        let name = utf16(name);
        data.extend(le16(name.len()));
        data.extend(name);
        data.extend(type_.to_le_bytes());
        data.extend(le16(value.len()));
        data.extend(*value);
    }
    object(EXTENDED_DESCRIPTION, &data)
}

fn metadata(id: &str, entries: &[Entry]) -> Vec<u8> {
    let mut data = le16(entries.len()).to_vec();
    for (name, type_, value) in entries {
        let name = utf16(name);
        data.extend([0, 0, 1, 0]);
        data.extend(le16(name.len()));
        data.extend(type_.to_le_bytes());
        data.extend((value.len() as u32).to_le_bytes());
        data.extend(name);
        data.extend(*value);
    }
    extension(&[object(id, &data)])
}

fn picture(type_: u8, len: u32, text: &[u8], data: &[u8]) -> Vec<u8> {
    [&[type_][..], &len.to_le_bytes(), text, data].concat()
}

fn stream(type_: &str, number: u16, specific: &[u8]) -> Vec<u8> {
    let mut data = [guid(type_), guid(NO_CORRECTION)].concat();
    data.extend(15_000_000u64.to_le_bytes());
    data.extend([0; 8]);
    data.extend(number.to_le_bytes());
    data.extend([0; 4]);
    data.extend(specific);
    object(STREAM_PROPERTIES, &data)
}

fn file_properties(id: &str, numbers: [u64; 6]) -> Vec<u8> {
    let mut data = guid(id);
    data.extend(numbers.iter().flat_map(|n| n.to_le_bytes()));
    data.extend(
        [2u32, 1400, 1500, 30_600]
            .iter()
            .flat_map(|n| n.to_le_bytes()),
    );
    object(FILE_PROPERTIES, &data)
}

/// Codecs: type, name, description, information.
fn codec_list(codecs: &[(u16, &str, &str, &[u8])]) -> Vec<u8> {
    let mut data = guid(NO_CORRECTION);
    data.extend((codecs.len() as u32).to_le_bytes());
    for (type_, name, description, information) in codecs {
        data.extend(type_.to_le_bytes());
        for text in [name, description] {
            let text = utf16(text);
            data.extend(le16(text.len() / 2));
            data.extend(text);
        }
        data.extend(le16(information.len()));
        data.extend(*information);
    }
    object(CODEC_LIST, &data)
}

/// An object without its last `n` bytes, and a size that matches.
fn cut(object: &[u8], n: usize) -> Vec<u8> {
    let len = object.len() - n;
    let size = (len as u64).to_le_bytes();
    [&object[..16], &size, &object[24..len]].concat()
}

#[test]
fn exiftools_own_file_reads_like_perl() {
    let file = repo().join("third-party/exiftool/t/images/ASF.wmv");
    let files = [file.clone(), file];
    for tag in [
        "-all",
        "-ASF:all#",
        "-CreationDate",
        "-fast",
        "-AudioCodecID#",
    ] {
        check_session(&files, tag);
    }
}

#[test]
fn descriptions_match_perl() {
    let title = utf16("Title \u{e9}\u{1f600}\0rest");
    let marked = utf16("\u{feff}marked");
    let big_endian = b"\xfe\xff\0b\0i\0g";
    let lone = [0x00, 0xd8, 0x41, 0];
    let all: [&[u8]; 5] = [&title, &marked, big_endian, &lone, b"odd"];
    let whole = content_description(all);
    let branding = |parts: [&[u8]; 3], type_: u32| {
        let mut data = type_.to_le_bytes().to_vec();
        for part in parts {
            data.extend((part.len() as u32).to_le_bytes());
            data.extend(part);
        }
        object(CONTENT_BRANDING, &data)
    };
    let url = b"http://example.com/banner/image\0";
    let brand = branding([b"GIF89a", url, url], 3);
    let failed = "Error processing ContentDescription directory";
    let no_brand = "Error processing ContentBranding directory";
    let cases = [
        (
            "texts",
            header(std::slice::from_ref(&whole)),
            "\"ASF:Copyright\": \"big\"",
        ),
        (
            "no texts",
            header(&[content_description([b""; 5])]),
            "\"File:FileType\": \"WMV\"",
        ),
        ("a cut text", header(&[cut(&whole, 1)]), "ASF:Description"),
        (
            "nine bytes",
            header(&[cut(&whole, whole.len() - 33)]),
            failed,
        ),
        (
            "branding",
            header(std::slice::from_ref(&brand)),
            "\"ASF:BannerImageURL\"",
        ),
        (
            "an unknown banner",
            header(&[branding([b"", url, b"\xe9"], 9)]),
            "Unknown (9)",
        ),
        ("a cut banner", header(&[cut(&brand, 1)]), no_brand),
        ("no third part", header(&[cut(&brand, 34)]), no_brand),
        (
            "a short banner",
            header(&[cut(&brand, brand.len() - 63)]),
            no_brand,
        ),
    ];
    check_cases("wmv", &cases);
}

/// Entries with every type of value, under names of each kind.
fn entries() -> Vec<Entry<'static>> {
    vec![
        ("WM/Genre", 0, b"P\0o\0p\0\0\0"),
        ("Title", 0, b""),
        ("IsVBR", 2, b"\x01\0\0\0"),
        ("Seekable", 2, b"\0\0\0\0\x02\0\0\0"),
        ("HasAudio", 2, b"\x01\0"),
        ("Bitrate", 3, b"\x40\x0d\x03\0"),
        ("PeakBitrate", 3, b""),
        ("Duration", 4, b"\xff\xff\xff\xff\xff\xff\xff\xff"),
        ("FileSize", 4, b"\0\0\0\0\x01\0\0\0"),
        ("WM/TrackNumber", 5, b"\x03\0\x04\0\x05"),
        ("WM/Track", 9, b"raw \xe9"),
        ("ASFLeakyBucketPairs", 1, b"\x01\x02\x03"),
        ("WM/MediaClassPrimaryID", 6, b"0123456789abcdef"),
        ("WM/MediaClassSecondaryID", 6, b"0123456789abcde"),
        (
            "WM/OriginalReleaseTime",
            0,
            b"2\x000\x000\x004\0-\x001\x000\0T\x001\0Z\0",
        ),
        ("WM/MediaOriginalBroadcastDateTime", 3, b"\x04\0\0\0"),
        ("WM/EncodingTime", 4, b"\0\x40\x3a\xd5\xde\xb1\x9d\x01"),
        ("WM/WM/Mood", 0, b"x\0"),
        ("WM/SubTitle", 0, b"s\0"),
        ("12", 0, b"d\0"),
        ("WM/", 0, b"n\0"),
        ("Not\u{2122} \u{e9}\u{85}\u{4e00}", 0, b"n\0"),
        ("Title\0rest", 0, b"again\0"),
    ]
}

#[test]
fn extended_descriptions_match_perl() {
    let entries = entries();
    let whole = extended(&entries);
    let two = extended(&entries[..2]);
    let mut more = two.clone();
    more[24] = 9;
    let failed = "Error processing ExtendedContentDescr directory";
    let cases = [
        (
            "values",
            header(&[whole]),
            "\"ASF:Seekable\": \"False True\"",
        ),
        (
            "none",
            header(&[extended(&[])]),
            "\"File:FileType\": \"WMV\"",
        ),
        ("one byte", header(&[cut(&two, two.len() - 25)]), failed),
        ("a cut length", header(&[cut(&two, 5)]), failed),
        ("a cut name", header(&[cut(&two, 12)]), failed),
        (
            "a cut value",
            header(&[cut(&extended(&entries[..1]), 1)]),
            failed,
        ),
        ("too high a count", header(&[more]), failed),
    ];
    check_cases("wmv", &cases);
}

#[test]
fn metadata_objects_match_perl() {
    let entries = entries();
    let one = |cut_by| {
        let whole = metadata(METADATA, &entries[..1]);
        let inner = cut(&whole[46..], cut_by);
        header(&[extension(&[inner])])
    };
    let failed = "Error processing Metadata directory";
    let cases = [
        (
            "values",
            header(&[metadata(METADATA, &entries)]),
            "\"ASF:IsVBR\": true",
        ),
        (
            "library",
            header(&[metadata(METADATA_LIBRARY, &entries)]),
            "\"ASF:Genre\": \"Pop\"",
        ),
        ("a cut value", one(1), failed),
        ("a cut entry", one(29), failed),
        ("one byte", one(37), failed),
    ];
    check_cases("wma", &cases);
}

#[test]
fn pictures_match_perl() {
    let text = |mime: &str, description: &str| utf16(&format!("{mime}\0{description}\0"));
    let jpeg = b"\xff\xd8\xff\xdbdata";
    let tag = |data: &[u8]| header(&[extended(&[("WM/Picture", 1, data)])]);
    let image = "\"ASF:Picture\": \"(Binary data 8 bytes";
    let plain = picture(3, 8, &text("image/jpeg", ""), jpeg);
    let mut long = text("image/jpeg", &"long ".repeat(4000));
    long.truncate(long.len() - 2);
    let cases = [
        ("plain", tag(&plain), image),
        (
            "described",
            tag(&picture(4, 8, &text("image/png", "Back \u{e9}"), jpeg)),
            "\"ASF:PictureDescription\": \"Back \u{e9}\"",
        ),
        (
            "unknown type",
            tag(&picture(99, 8, &text("", ""), jpeg)),
            "Unknown (99)",
        ),
        (
            "text without an end",
            tag(&picture(3, 8, &utf16("image/jpeg\0ab"), jpeg)),
            image,
        ),
        (
            "long text without an end",
            tag(&picture(3, 8, &long, jpeg)),
            image,
        ),
        (
            "more text",
            tag(&picture(3, 8, &text("a", "b\0c\0d"), jpeg)),
            "\"ASF:PictureDescription\": \"b\"",
        ),
        (
            "odd text",
            tag(&picture(3, 7, &text("a", "b"), jpeg)),
            "Front Cover",
        ),
        (
            "little text",
            tag(&picture(3, 8, b"ab", jpeg)),
            "Front Cover",
        ),
        (
            "too long",
            tag(&picture(3, u32::MAX, &text("a", "b"), jpeg)),
            "Front Cover",
        ),
        (
            "no picture",
            tag(&picture(3, 0, &text("a", "b"), b"")),
            "(Binary data 0 bytes",
        ),
        ("nine bytes", tag(&plain[..9]), "\"File:FileType\": \"WMV\""),
        (
            "in metadata",
            header(&[metadata(METADATA_LIBRARY, &[("WM/Picture", 1, &plain)])]),
            image,
        ),
    ];
    check_cases("wmv", &cases);
}

#[test]
fn stream_and_file_objects_match_perl() {
    let audio = b"\x61\x01\x02\0\x44\xac\0\0data";
    let video = b"\x80\x02\0\0\xe0\x01\0\0";
    let correction = "BFC3CD50-618F-11CF-8BB2-00AA00B4E220";
    let props = |numbers| header(&[file_properties(VIDEO, numbers)]);
    // 2025-12-30 17:00:00.75
    let date = 134_115_876_007_500_000;
    let codecs = codec_list(&[
        (1, "Video \u{e9}", "Simple", b"info"),
        (2, "Audio", "", b""),
        (9, "", "Other", b"\0"),
    ]);
    let no_codecs = "Error processing CodecList directory";
    let one = codec_list(&[(1, "Name", "Text", b"info")]);
    let mut spread = stream(AUDIO, 1, audio);
    spread.splice(40..56, guid(correction));
    let cases = [
        (
            "audio",
            header(&[stream(AUDIO, 1, audio)]),
            "\"ASF:AudioSampleRate\": 44100",
        ),
        ("audio spread", header(&[spread]), "Audio Spread"),
        (
            "video",
            header(&[stream(VIDEO, 2, video)]),
            "\"ASF:ImageHeight\": 480",
        ),
        (
            "a still image",
            header(&[stream(JFIF, 0x8003, video)]),
            "\"3 (encrypted)\"",
        ),
        ("no known type", header(&[stream(DATA, 4, video)]), DATA),
        (
            "unknown audio",
            header(&[stream(AUDIO, 1, b"\xf0\xf0")]),
            "Unknown (0xf0f0)",
        ),
        (
            "two streams",
            header(&[stream(AUDIO, 1, audio), stream(VIDEO, 2, video)]),
            "\"Composite:ImageSize\": \"640x480\"",
        ),
        (
            "a short stream",
            header(&[cut(&stream(VIDEO, 2, b""), 30)]),
            "\"ASF:StreamType\"",
        ),
        (
            "no stream",
            header(&[object(STREAM_PROPERTIES, b"")]),
            "\"File:FileType\"",
        ),
        (
            "properties",
            props([9999, date, 3, 1_234_567_890_123, 25_000_000, 5000]),
            "\"ASF:CreationDate\": \"2025:12:30 17:00:01Z\"",
        ),
        (
            "zeros",
            props([0; 6]),
            "\"ASF:CreationDate\": \"1601:01:01 00:00:00Z\"",
        ),
        (
            "the highest numbers",
            props([u64::MAX; 6]),
            "\"ASF:CreationDate\"",
        ),
        (
            "1970",
            props([1, 116_444_736_000_000_000, 1, 1, 1, 1]),
            "\"0000:00:00 00:00:00Z\"",
        ),
        (
            "codecs",
            header(&[codecs]),
            "\"ASF:OtherCodecDescription\": \"Other\"",
        ),
        ("no codecs", header(&[codec_list(&[])]), "\"File:FileType\""),
        (
            "cut information",
            header(&[cut(&one, 4)]),
            "\"ASF:VideoCodecDescription\"",
        ),
        ("a cut description", header(&[cut(&one, 6)]), no_codecs),
        ("a cut name", header(&[cut(&one, 17)]), no_codecs),
        ("a cut codec", header(&[cut(&one, 23)]), no_codecs),
        ("a cut codec list", header(&[cut(&one, 27)]), no_codecs),
    ];
    check_cases("wmv", &cases);
}

#[test]
fn objects_match_perl() {
    let title = |text: &str| content_description([&utf16(text), b"", b"", b"", b""]);
    let xmp = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
        xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
        xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Label='a'/></rdf:RDF></x:xmpmeta>";
    let start = header(&[title("one")]);
    let with = |more: &[Vec<u8>]| [start.clone(), more.concat()].concat();
    let invalid = "\"ExifTool:Warning\": \"Invalid ASF object size\"";
    let end = "\"ExifTool:Warning\": \"Unexpected end of file\"";
    let one = "\"ASF:Title\": \"one\"";
    let after = object(XMP, xmp);
    let label = "\"XMP:Label\": \"a\"";
    let file = |size| sized(HEADER, size, &[&[0; 6][..], &title("one")].concat());
    let cases = [
        (
            "XMP",
            with(&[object(DATA, b"packets"), after.clone()]),
            label,
        ),
        ("empty XMP", with(&[object(XMP, b"")]), one),
        ("text as XMP", with(&[object(XMP, b"text")]), one),
        ("a cut object header", with(&[after[..23].to_vec()]), one),
        ("cut XMP", with(&[after[..60].to_vec()]), end),
        ("cut data", with(&[sized(DATA, 9999, b"packets")]), one),
        (
            "a size of 23",
            with(&[sized(DATA, 23, b""), after.clone()]),
            invalid,
        ),
        (
            "a size of 24",
            with(&[sized(PADDING, 24, b""), after.clone()]),
            label,
        ),
        ("no size", with(&[sized(DATA, 0, b"")]), invalid),
        ("2 GB", with(&[sized(DATA, 0x8000_0017, b"")]), one),
        (
            "more than 2 GB",
            with(&[sized(DATA, 0x8000_0018, b"")]),
            one,
        ),
        ("1 TB", with(&[sized(XMP, 1 << 40, xmp)]), one),
        // (whether the file can seek this far depends on the file system)
        ("4 EB", with(&[sized(DATA, 1 << 62, b"")]), one),
        (
            "nearly 8 EB",
            with(&[sized(DATA, (0x7fff_ffff << 32) + 24, b"")]),
            one,
        ),
        (
            "the highest size",
            with(&[sized(DATA, u64::MAX, b"")]),
            invalid,
        ),
        (
            "half of the highest size",
            with(&[sized(DATA, 1 << 63, b"")]),
            invalid,
        ),
        // (the sizes of a header and of its extension say where they end)
        (
            "header objects after a header",
            with(&[title("two"), after.clone()]),
            label,
        ),
        (
            "a long header",
            [file(9999), title("two"), after.clone()].concat(),
            "\"two\"",
        ),
        (
            "a short header",
            [file(30), title("two"), after.clone()].concat(),
            label,
        ),
        (
            "a huge header",
            [file(1 << 33), after.clone()].concat(),
            "\"WMV\"",
        ),
        (
            "an extension's end",
            header(&[
                extension(&[metadata(METADATA, &[]), object(PADDING, b"")]),
                title("two"),
                object(PADDING, b""),
                title("three"),
            ]),
            "\"ASF:Title\": \"three\"",
        ),
        (
            "an extension in an extension",
            [
                header(&[extension(&[extension(&[]), title("two")]), title("three")]),
                after.clone(),
            ]
            .concat(),
            label,
        ),
        (
            "a second header",
            with(&[header(&[title("two")]), after]),
            "\"two\"",
        ),
        (
            "only a header",
            sized(HEADER, 24, b""),
            "\"File:FileType\": \"WMV\"",
        ),
    ];
    check_cases("wmv", &cases);
}

#[test]
fn file_types_match_perl() {
    let file = header(&[content_description([b"a\0", b"", b"", b"", b""])]);
    let dir = Scratch::new();
    let names = [
        "a.asf", "a.WMA", "a.divx", "a.dvr-ms", "a.wtv", "a", "a.jpg", "a.mpg", "a.xyz",
    ];
    let files = names.map(|name| dir.write(name, &file));
    let out = check_session(&files, "-all");
    for type_ in ["ASF", "WMA", "DIVX", "DVR-MS"] {
        assert!(
            out.contains(&format!("\"File:FileType\": \"{type_}\"")),
            "{out}"
        );
    }
    // a file cut inside its first object header isn't one
    let cut = ["b.wmv", "b"].map(|name| dir.write(name, &file[..23]));
    let out = check_session(&cut, "-all");
    assert!(
        out.contains("\"ExifTool:Error\": \"File format error\""),
        "{out}"
    );
}

#[test]
fn binary_tags_match_perl() {
    let text = utf16("image/jpeg\0\0");
    let data = picture(3, 8, &text, b"\xff\xd8\xff\xdbdata");
    let entries = [
        ("WM/Picture", 1, &data[..]),
        ("ASFLeakyBucketPairs", 1, b"\0\xff"),
    ];
    let dir = Scratch::new();
    let made = dir.write("a.wmv", &header(&[extended(&entries)]));
    let own = repo().join("third-party/exiftool/t/images/ASF.wmv");
    let requests = [
        "-b -Picture",
        "-j -b -struct -G",
        "-b",
        "-b -a -G1 -Preview:all",
        "-n -g1",
        "-s -a",
        "",
    ];
    let command = |request: &str, file: &std::path::Path| -> Vec<String> {
        let args = request.split_whitespace().map(String::from);
        args.chain([file.to_str().expect("path").into()]).collect()
    };
    let mut commands = Vec::new();
    for request in requests {
        commands.extend([command(request, &made), command(request, &own)]);
    }
    check_commands(&commands);
}

/// StreamType's RawConv leaves the type of a file's last stream for the next
/// file of the same command.
#[test]
fn several_files_match_perl() {
    let dir = Scratch::new();
    let video = header(&[stream(VIDEO, 1, b"\x80\x02\0\0\xe0\x01\0\0")]);
    let audio = header(&[stream(AUDIO, 1, b"\x61\x01\x02\0\x44\xac\0\0")]);
    let names = [("v.wmv", video), ("a.wma", audio)];
    let files = names.map(|(name, data)| dir.write(name, &data));
    let path = |i: usize| files[i].to_str().expect("path").to_string();
    let options = ["-j", "-struct", "-G", "-all"].map(String::from);
    let command = |order: [usize; 2]| [&options[..], &order.map(path)].concat();
    check_commands(&[command([0, 1]), command([1, 0])]);
}
