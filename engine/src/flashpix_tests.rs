//! FlashPix.pm ports against vendored ExifTool: whole JPEG files whose FPXR
//! segments hold what corpus files don't, read by both and compared.

use crate::icc_profile_tests::{check_session, Scratch};
use crate::perl::PerlError;
use crate::replay::tests::repo;
use crate::sony_tests::{check_files, u16s, u32s};

/// A JPEG of these APP2 segments' data and no image.
fn jpeg(segments: &[Vec<u8>]) -> Vec<u8> {
    jpeg_in(0xe2, segments)
}

/// A JPEG of segments with this marker and no image.
pub(crate) fn jpeg_in(marker: u8, segments: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"\xff\xd8".to_vec();
    for data in segments {
        out.extend([0xff, marker]);
        out.extend((data.len() as u16 + 2).to_be_bytes());
        out.extend(data);
    }
    out.extend(b"\xff\xda\0\x02\xff\xd9");
    out
}

/// An FPXR segment of a type, with `data` after its type.
fn fpxr(type_: u8, data: &[u8]) -> Vec<u8> {
    [b"FPXR\0\0", &[type_][..], data].concat()
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// A contents list of streams: names and sizes. A size of 0xffffffff is a
/// storage, with a class ID.
fn contents(streams: &[(&str, u32)]) -> Vec<u8> {
    let mut data = (streams.len() as u16).to_be_bytes().to_vec();
    for (name, size) in streams {
        data.extend(size.to_be_bytes());
        data.push(0);
        data.extend(utf16(&format!("/{name}\0")));
        if *size == 0xffff_ffff {
            data.extend([7; 16]);
        }
    }
    fpxr(1, &data)
}

/// Stream data at an offset.
fn stream(index: u16, offset: u32, data: &[u8]) -> Vec<u8> {
    let header = [&index.to_be_bytes()[..], &offset.to_be_bytes()].concat();
    fpxr(2, &[&header[..], data].concat())
}

/// A property set with one section of `properties` (ID, type and value).
fn properties(properties: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    let mut list = Vec::new();
    let mut values = Vec::new();
    let start = 8 + 8 * properties.len();
    for (id, type_, value) in properties {
        list.extend(u32s(&[*id, (start + values.len()) as u32]));
        values.extend(type_.to_le_bytes());
        values.extend(value);
        values.resize(values.len().next_multiple_of(4), 0);
    }
    let size = (start + values.len()) as u32;
    [
        &b"\xfe\xff"[..],
        &[0; 42],
        &u32s(&[48, size, properties.len() as u32]),
        &list,
        &values,
    ]
    .concat()
}

/// A JPEG whose extension list holds `properties`.
pub(crate) fn extensions(list: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    let data = properties(list);
    jpeg(&[
        contents(&[("\u{5}Extension List", data.len() as u32)]),
        stream(0, 0, &data),
    ])
}

/// A counted wide string, null included.
fn wide(text: &str) -> Vec<u8> {
    let text = utf16(&format!("{text}\0"));
    [u32s(&[text.len() as u32 / 2]), text].concat()
}

// Every value type FPXR segments hold, alone and in vectors, and values that
// end past the property set.
#[test]
fn property_values_match_perl() {
    let ticks = |secs: u64| (secs * 10_000_000).to_le_bytes().to_vec();
    // seconds from 1601 to 2003-03-29 17:47:50
    let secs = 134_774 * 86_400 + 1_048_960_070;
    let swapped = {
        let t = secs * 10_000_000;
        [
            ((t & 0xffff_ffff) as u32).to_be_bytes(),
            ((t >> 32) as u32).to_be_bytes(),
        ]
        .concat()
    };
    check_files(&[
        (
            "integers",
            extensions(&[
                (1, 2, u16s(&[1200])),
                (0x1000_0000, 0x1012, [u32s(&[3]), u16s(&[1, 2, 3])].concat()),
                (0x10003, 18, u16s(&[1])),
                (0x8000_0000, 19, u32s(&[1033])),
            ]),
            "\"FlashPix:UsedExtensionNumbers\": [1,2,3]",
        ),
        (
            "negative code page",
            extensions(&[(1, 2, u16s(&[65001]))]),
            "\"FlashPix:CodePage\": \"Unicode (UTF-8)\"",
        ),
        (
            "no numbers",
            extensions(&[(0x1000_0000, 0x1012, u32s(&[0]))]),
            "\"FlashPix:UsedExtensionNumbers\": \"\"",
        ),
        (
            "strings",
            extensions(&[
                (0x10001, 31, wide("Screen nail")),
                (
                    0x11000,
                    0x101f,
                    [u32s(&[2]), wide("/ab"), vec![0; 0], wide("/c")].concat(),
                ),
                (0x10002, 72, (0..16).collect()),
            ]),
            "\"FlashPix:ExtensionClassID\": \"03020100-0504-0706-0809-0A0B0C0D0E0F\"",
        ),
        (
            "padded strings",
            extensions(&[(
                0x11000,
                0x101f,
                [u32s(&[2]), wide("ab"), vec![0; 2], wide("c")].concat(),
            )]),
            "\"FlashPix:Storage-StreamPathname\": [\"ab\",\"c\"]",
        ),
        (
            "times",
            extensions(&[(0x10004, 64, ticks(secs)), (0x10005, 64, swapped)]),
            "\"FlashPix:ExtensionModifyDate\": \"2003:03:29 17:47:50\"",
        ),
        (
            "short and early times",
            extensions(&[
                (0x10004, 64, ticks(10_307)),
                (0x10005, 64, ticks(400 * 86_400)),
            ]),
            "\"FlashPix:ExtensionCreateDate\": 10307",
        ),
        (
            "masked and unknown IDs",
            extensions(&[
                (0x2_3001, 19, u32s(&[5])),
                (0x2_3112, 19, u32s(&[6])),
                (0x2_4000, 19, u32s(&[7])),
                (0x99, 19, u32s(&[8])),
            ]),
            "\"FlashPix:PropertyVectorElements\": 6",
        ),
        (
            "unknown type",
            extensions(&[(0x10007, 80, vec![0; 4])]),
            "Error reading property value",
        ),
        (
            "empty type",
            extensions(&[(0x10007, 0, vec![0; 4])]),
            "\"FlashPix:ExtensionDescription\": \"\"",
        ),
        (
            "long string",
            extensions(&[(0x10007, 31, u32s(&[0xffff_ffff]))]),
            "Truncated VT_LPWSTR value",
        ),
        (
            "long vector",
            extensions(&[(0x1000_0000, 0x1012, u32s(&[0xffff_ffff]))]),
            "Incorrect FPX int16u size",
        ),
        (
            "long vector of strings",
            extensions(&[(0x11000, 0x101f, [u32s(&[9]), wide("a")].concat())]),
            "Truncated FPX VT_LPWSTR value",
        ),
    ]);
}

// Property sets with a bad header, and in the other byte order.
#[test]
fn property_headers_match_perl() {
    // the property set `edit` makes from a good one
    let edited = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut data = properties(&[(0x10003, 18, u16s(&[1])), (0x10003, 18, u16s(&[2]))]);
        edit(&mut data);
        let list = contents(&[("\u{5}Extension List", data.len() as u32)]);
        jpeg(&[list, stream(0, 0, &data)])
    };
    check_files(&[
        (
            "short",
            edited(&|d| d.truncate(47)),
            "Truncated FPX properties",
        ),
        (
            "bad mark",
            edited(&|d| d[0] = 0),
            "Bad FPX property byte order mark",
        ),
        (
            "bad section",
            edited(&|d| d[44] = 47),
            "Bad FPX property section offset",
        ),
        (
            "no section",
            edited(&|d| d.truncate(50)),
            "\"File:FileType\": \"JPEG\"",
        ),
        (
            "long list",
            edited(&|d| d[52] = 200),
            "Truncated property list",
        ),
        (
            "value past the end",
            edited(&|d| d[60 + 8..60 + 12].copy_from_slice(&u32s(&[0xffff_fff0]))),
            "Truncated property data",
        ),
    ]);
}

// ProcessFPXR: split, overlapping, long, short and unlisted streams, bad
// contents lists, and the storages and class IDs in names.
#[test]
fn segments_match_perl() {
    let header = [0; 47];
    let jpg = b"\xff\xd8\xff\xdb0123456789".to_vec();
    let preview = [&header[..], &jpg].concat();
    let (first, second) = preview.split_at(50);
    let size = preview.len() as u32;
    let list = contents(&[("Preview", size)]);
    let nail = [&[0; 0x1c][..], b"ab", &jpg].concat();
    let nail_name = "\u{5}Screen Nail_bd0100609719a180";
    let fuji = [vec![0; 47], jpg.clone()].concat();
    check_files(&[
        (
            "two parts",
            jpeg(&[list.clone(), stream(0, 9, first), stream(0, 50, second)]),
            "\"FlashPix:PreviewImage\"",
        ),
        (
            "overlap",
            jpeg(&[
                list.clone(),
                stream(0, 0, first),
                stream(0, 45, &preview[45..]),
            ]),
            "\"FlashPix:PreviewImage\"",
        ),
        (
            "bad offsets",
            jpeg(&[
                list.clone(),
                stream(0, 0, first),
                stream(0, 60, b"abcd"),
                stream(0, 0, b"abc"),
            ]),
            "Bad FPXR stream 0 offset",
        ),
        (
            "extra data",
            jpeg(&[
                list.clone(),
                stream(0, 0, &[&preview[..], b"more"].concat()),
            ]),
            "Extra data in FPXR segment (truncated)",
        ),
        (
            "missing data",
            jpeg(&[contents(&[("Preview", 500)]), stream(0, 0, &preview)]),
            "\"FlashPix:PreviewImage\"",
        ),
        (
            "unlisted streams",
            jpeg(&[list.clone(), stream(3, 0, b"abc"), stream(255, 0, b"abc")]),
            "Unlisted FPXR segment (index 3)",
        ),
        (
            "screen nail",
            jpeg(&[
                contents(&[("Storage", 0xffff_ffff), (nail_name, nail.len() as u32)]),
                stream(1, 0, &nail),
            ]),
            // (the Composite tag, in the ScreenNail's group)
            "\"FlashPix:PreviewImage\"",
        ),
        (
            "screen nail in APP4",
            jpeg_in(
                0xe4,
                &[
                    contents(&[(nail_name, nail.len() as u32)]),
                    stream(0, 0, &nail),
                ],
            ),
            "\"FlashPix:ScreenNail\"",
        ),
        (
            "audio",
            jpeg(&[
                contents(&[("Audio Stream 000000", 40)]),
                stream(0, 0, &[1; 40]),
            ]),
            "\"FlashPix:AudioStream\"",
        ),
        (
            "FujiFilm preview without a list",
            jpeg(&[stream(512, 0, &fuji), stream(512, 0, &fuji)]),
            "\"File:PreviewImage\"",
        ),
        (
            "two lists",
            jpeg(&[list.clone(), list.clone()]),
            "Multiple FPXR contents lists",
        ),
        (
            "other types",
            jpeg(&[fpxr(3, &[0; 9]), fpxr(4, &[0; 9]), {
                let mut list = list.clone();
                list[5] = 1;
                list
            }]),
            "Unknown FPXR segment (type 4)",
        ),
        ("short", jpeg(&[fpxr(1, b"")]), "FPXR segment too small"),
        (
            "short list",
            jpeg(&[fpxr(1, &[&5u16.to_be_bytes()[..], &list[9..]].concat())]),
            "Truncated FPXR contents",
        ),
        (
            "bad name",
            jpeg(&[fpxr(1, b"\0\x01\0\0\0\x09\0Preview")]),
            "Invalid FPXR stream name",
        ),
        (
            "short storage",
            jpeg(&[{
                let list = contents(&[("Storage", 0xffff_ffff)]);
                list[..list.len() - 1].to_vec()
            }]),
            "Truncated FPXR storage class ID",
        ),
    ]);
}

// $$et{FPXR} outlives a file whose last FPXR segment is bad, and a later file
// of the same command would use it. Each command has its own ExifTool object,
// so the next command doesn't. (Commands of several files are Unsupported.)
#[test]
fn a_contents_list_ends_with_its_command() {
    let dir = Scratch::new();
    let preview = [&[0; 47][..], b"\xff\xd8\xff\xdb0123456789"].concat();
    let list = contents(&[("Preview", preview.len() as u32)]);
    let files = [
        dir.write("bad-end.jpg", &jpeg(&[list, fpxr(1, b"")])),
        dir.write("no-list.jpg", &jpeg(&[stream(0, 0, &preview)])),
    ];
    let out = check_session(&files, "-all");
    assert!(out.contains("Unlisted FPXR segment (index 0)"), "{out}");
}

// Reading an FPXR segment loads FlashPix.pm, ASF.pm, RIFF.pm and Microsoft.pm,
// which add Composite tags for the session's later files.
#[test]
fn later_files_match_perl() {
    let dir = Scratch::new();
    let images = repo().join("third-party/exiftool/t/images");
    let [canon, nikon] = ["Canon.jpg", "Nikon.jpg"].map(|name| images.join(name));
    let flash_pix = dir.write("fpxr.jpg", &jpeg(&[fpxr(3, &[0; 9])]));
    check_session(&[flash_pix.clone(), canon.clone(), nikon.clone()], "-all");
    check_session(&[canon, flash_pix, nikon], "-all");
}

// What no corpus file holds: a dictionary, whose names would be added to the
// tag table, and the other value types.
#[test]
fn other_properties_are_unsupported() {
    let dir = Scratch::new();
    for (name, property) in [
        ("dictionary", (0, 1, vec![0; 8])),
        ("string", (0x10007, 30, u32s(&[0]))),
        ("date", (0x10007, 7, vec![0; 8])),
        ("array", (0x10007, 0x2012, vec![0; 8])),
    ] {
        let file = dir.write(&format!("{name}.jpg"), &extensions(&[property]));
        let file = file.to_str().unwrap().as_bytes();
        let answer = crate::json::exiftool_main(&[b"-j", b"-struct", b"-G", b"-all", file]);
        assert!(
            matches!(&answer, Err(PerlError::Unsupported(why)) if why.contains("FlashPix")),
            "{name}"
        );
    }
}
