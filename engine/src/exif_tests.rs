//! Code that JPEGs of many makers reach through their EXIF, against vendored
//! ExifTool: PrintIM.pm, Exif.pm's CFAPattern and UserComment subs, Decode,
//! and the `OTHER` subs of Exif.pm and GPS.pm; and the subfile types and
//! overridden file types of TIFFs. Each case is a whole JPEG or TIFF built
//! here and read by both sides (`check_session`).

use std::path::PathBuf;

use crate::exiftool::{add_tag_to_table, get_tag_table};
use crate::expr::{EvalSite, Vars};
use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::eval_string;
use crate::replay::tests::repo;
use crate::trace_check::tests::check_file;

/// An IFD entry: tag, format, count, and the value's bytes.
pub(crate) type Entry<'a> = (u16, u16, u32, &'a [u8]);

/// A TIFF whose IFD0 holds `ifd0`, then a pointer to each of `subs` (0x14a
/// for SubIFD, 0x8769 for ExifIFD, 0x8825 for GPS, 0xa005 for InteropIFD).
pub(crate) fn tiff_with(order: &str, ifd0: &[Entry], subs: &[(u16, &[Entry])]) -> Vec<u8> {
    let int16 = |n: u16| match order {
        "II" => n.to_le_bytes(),
        _ => n.to_be_bytes(),
    };
    let int32 = |n: usize| match order {
        "II" => (n as u32).to_le_bytes(),
        _ => (n as u32).to_be_bytes(),
    };
    // an IFD at `start`, with the values that don't fit after it
    let ifd = |start: usize, entries: &[Entry]| {
        let mut dir = int16(entries.len() as u16).to_vec();
        let mut values = Vec::new();
        let values_start = start + 2 + entries.len() * 12 + 4;
        for (tag, format, count, value) in entries {
            dir.extend(int16(*tag));
            dir.extend(int16(*format));
            dir.extend(int32(*count as usize));
            if value.len() <= 4 {
                let mut inline = value.to_vec();
                inline.resize(4, 0);
                dir.extend(inline);
            } else {
                dir.extend(int32(values_start + values.len()));
                values.extend_from_slice(value);
                values.resize(values.len().next_multiple_of(2), 0);
            }
        }
        [dir, vec![0; 4], values].concat()
    };
    // IFD0 with its pointers at `starts`
    let with_pointers = |starts: &[[u8; 4]]| {
        let mut entries = ifd0.to_vec();
        for ((pointer, _), start) in subs.iter().zip(starts) {
            entries.push((*pointer, 4, 1, start));
        }
        ifd(8, &entries)
    };
    let mut at = 8 + with_pointers(&vec![[0; 4]; subs.len()]).len();
    let (mut starts, mut dirs) = (Vec::new(), Vec::new());
    for (_, entries) in subs {
        starts.push(int32(at));
        let dir = ifd(at, entries);
        at += dir.len();
        dirs.extend(dir);
    }
    [
        order.as_bytes(),
        &int16(42),
        &int32(8),
        &with_pointers(&starts),
        &dirs,
    ]
    .concat()
}

/// A JPEG with one Exif segment holding [`tiff_with`]'s TIFF.
pub(crate) fn jpeg_with_exif(order: &str, ifd0: &[Entry], subs: &[(u16, &[Entry])]) -> Vec<u8> {
    let tiff = tiff_with(order, ifd0, subs);
    let len = (2 + 6 + tiff.len() as u16).to_be_bytes();
    [
        b"\xff\xd8\xff\xe1",
        &len[..],
        b"Exif\0\0",
        &tiff,
        b"\xff\xda\0\x02\xff\xd9",
    ]
    .concat()
}

/// PrintIM data: the header, the version, and `entries` (tag, value).
fn print_im(order: &str, count: u16, entries: &[(u16, u32)]) -> Vec<u8> {
    let mut out = b"PrintIM\x000300\0\0".to_vec();
    let big = order == "MM";
    out.extend(if big {
        count.to_be_bytes()
    } else {
        count.to_le_bytes()
    });
    for (tag, value) in entries {
        if big {
            out.extend(tag.to_be_bytes());
            out.extend(value.to_be_bytes());
        } else {
            out.extend(tag.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
    }
    out
}

// ProcessPrintIM on IFD0's PrintIM tag: data in the file's byte order and in
// the other one, and each kind of bad data. The tags read after a block in the
// other order show whether the byte order is restored. (The entries have no
// names, so only the Unknown option, which the engine doesn't take, shows them.)
#[test]
fn print_im_reads_like_perl() {
    let entries = [(1, 0x0016_0016), (2, 1), (0x100, 0xffff_ffff)];
    let good = print_im("II", 3, &entries);
    let toggled = print_im("MM", 3, &entries);
    let bad_header = [b"PrintIN", &good[7..]].concat();
    let dir = Scratch::new();
    for (name, data, expected) in [
        ("good", good.clone(), "\"PrintIM:PrintIMVersion\": \"0300\""),
        ("toggled", toggled, "\"PrintIM:PrintIMVersion\": \"0300\""),
        (
            "no_entries",
            print_im("II", 0, &[]),
            "\"PrintIM:PrintIMVersion\": \"0300\"",
        ),
        ("empty", Vec::new(), "Empty PrintIM data"),
        ("short", good[..15].to_vec(), "Bad PrintIM data"),
        ("header", bad_header, "Invalid PrintIM header"),
        ("cut", good[..20].to_vec(), "Bad PrintIM size"),
    ] {
        let value: Entry = (0xc4a5, 7, data.len() as u32, &data);
        let after: Entry = (0xc614, 2, 5, b"Acme\0");
        let sub: Entry = (0x8827, 3, 1, b"\x64\0");
        let file = jpeg_with_exif("II", &[value, after], &[(0x8769, &[sub])]);
        let file = dir.write(&format!("{name}.jpg"), &file);
        let out = check_session(&[file], "-all");
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// SubfileType and OldSubfileType: the full-resolution directory gives the
// ImageWidth printed, whether IFD0 or a SubIFD, and a TIFF with a page or a
// second image gets a PageCount.
#[test]
fn subfile_types_read_like_perl() {
    let dir = Scratch::new();
    let image = |tag: u16, kind: &'static [u8], width: &'static [u8]| -> Vec<Entry<'static>> {
        vec![(tag, 4, 1, kind), (0x100, 4, 1, width)]
    };
    let (new, old) = (0xfe, 0xff);
    let (small, large) = (&b"\xa0\0\0\0"[..], &b"\xb8\x0b\0\0"[..]);
    let width = |w: u32| format!("\"EXIF:ImageWidth\": {w}");
    let pages = |n: u32| format!("\"File:PageCount\": {n}");
    for (name, ifd0, sub, expected) in [
        ("full_then_reduced", (new, 0), (new, 1), vec![width(160)]),
        ("reduced_then_full", (new, 1), (new, 0), vec![width(3000)]),
        ("two_full", (new, 0), (new, 0), vec![width(160), pages(2)]),
        ("one_page", (new, 2), (new, 1), vec![pages(1)]),
        ("two_pages", (new, 2), (new, 2), vec![pages(2)]),
        ("mask", (new, 1), (new, 6), vec![]),
        ("old_full", (old, 2), (old, 1), vec![width(3000)]),
        ("old_page", (old, 3), (old, 2), vec![pages(1)]),
        (
            "old_and_new",
            (old, 1),
            (new, 0),
            vec![width(160), pages(2)],
        ),
        ("old_unknown", (old, 0), (old, 4), vec![]),
    ] {
        let kinds: Vec<&'static [u8]> = [ifd0.1, sub.1]
            .iter()
            .map(|&k: &usize| {
                &[
                    b"\0\0\0\0",
                    b"\x01\0\0\0",
                    b"\x02\0\0\0",
                    b"\x03\0\0\0",
                    b"\x04\0\0\0",
                    b"\x05\0\0\0",
                    b"\x06\0\0\0",
                ][k][..]
            })
            .collect();
        let main = image(ifd0.0, kinds[0], small);
        let sub = image(sub.0, kinds[1], large);
        let file = tiff_with("II", &main, &[(0x14a, &sub)]);
        let file = dir.write(&format!("{name}.tif"), &file);
        check_file(&file);
        let out = check_session(&[file], "-all");
        for text in &expected {
            assert!(out.contains(text), "{name}: {out}");
        }
        assert_eq!(
            out.contains("PageCount"),
            expected.iter().any(|t| t.contains("PageCount")),
            "{name}: {out}"
        );
    }
}

// OverrideFileType: a TIFF whose Compression names a raw format, one with a
// DNGVersion, and a NEF whose IFD0 thumbnail makes it an NRW.
#[test]
fn overridden_file_types_read_like_perl() {
    let dir = Scratch::new();
    let compression = |value: &'static [u8]| -> Entry<'static> { (0x103, 3, 1, value) };
    let dng: Entry = (0xc612, 1, 4, b"\x01\x04\0\0");
    let thumbnail: [Entry; 2] = [(0x201, 4, 1, b"\x08\0\0\0"), (0x202, 4, 1, b"\x04\0\0\0")];
    for (name, entries, expected) in [
        ("nikon.tif", vec![compression(b"\x99\x87\0\0")], "NEF"),
        ("pentax.tif", vec![compression(b"\xff\xff\0\0")], "PEF"),
        ("version.tif", vec![dng], "DNG"),
        ("version.dng", vec![dng], "DNG"),
        ("nikon.nef", vec![compression(b"\x99\x87\0\0")], "NEF"),
        (
            "coolpix.nef",
            [&[compression(b"\x06\0\0\0")][..], &thumbnail].concat(),
            "NRW",
        ),
    ] {
        let file = dir.write(name, &tiff_with("II", &entries, &[]));
        check_file(&file);
        let out = check_session(&[file], "-all");
        let expected = format!("\"File:FileType\": \"{expected}\"");
        assert!(out.contains(&expected), "{name}: {out}");
    }
}

// CalcScaleFactor35efl loads Canon.pm for a Canon file, even one without
// maker notes, which changes the order of the Composite tags after it.
#[test]
fn canon_scale_factor_loads_canon_like_perl() {
    let dir = Scratch::new();
    let ratio = |a: u8, b: u8| [a, 0, 0, 0, b, 0, 0, 0];
    let (time, number, length) = (ratio(1, 100), ratio(4, 1), ratio(50, 1));
    let resolution = ratio(250, 1);
    let exif: &[Entry] = &[
        (0x829a, 5, 1, &time),
        (0x829d, 5, 1, &number),
        (0x8827, 3, 1, b"\x64\0"),
        (0x920a, 5, 1, &length),
        // a 900x600 image from a 36x24 mm sensor
        (0xa002, 4, 1, b"\x84\x03\0\0"),
        (0xa003, 4, 1, b"\x58\x02\0\0"),
        (0xa20e, 5, 1, &resolution),
        (0xa20f, 5, 1, &resolution),
        (0xa210, 3, 1, b"\x03\0"),
    ];
    let make: Entry = (0x10f, 2, 6, b"Canon\0");
    let file = dir.write(
        "canon.jpg",
        &jpeg_with_exif("II", &[make], &[(0x8769, exif)]),
    );
    let out = check_session(&[file.clone(), file], "-all");
    assert!(out.contains("\"Composite:ScaleFactor35efl\""), "{out}");
}

// Flash's and the GPS tags' `OTHER` subs translate only when writing, so a
// value missing from the hash still prints as unknown.
#[test]
fn other_subs_for_writing_read_like_perl() {
    let dir = Scratch::new();
    let flash = |value: &[u8]| jpeg_with_exif("II", &[], &[(0x8769, &[(0x9209, 3, 1, value)])]);
    let gps: &[Entry] = &[
        (1, 2, 2, b"X\0"),
        (3, 2, 2, b"Q\0"),
        (5, 1, 1, b"\x09"),
        (0x15, 2, 2, b"z\0"),
    ];
    let gps = jpeg_with_exif("II", &[], &[(0x8825, gps)]);
    let files = [
        dir.write("fired.jpg", &flash(b"\x01\0")),
        dir.write("unknown.jpg", &flash(b"\x02\0")),
        dir.write("gps.jpg", &gps),
    ];
    let out = check_session(&files, "-all");
    for expected in [
        "\"EXIF:Flash\": \"Fired\"",
        "\"EXIF:Flash\": \"Unknown (0x2)\"",
        "\"EXIF:GPSLatitudeRef\": \"Unknown (X)\"",
        "\"EXIF:GPSLongitudeRef\": \"Unknown (Q)\"",
        "\"EXIF:GPSAltitudeRef\": \"Unknown (9)\"",
        "\"EXIF:GPSDestLongitudeRef\": \"Unknown (z)\"",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

// ExifOffset requested by name: a directory that isn't Writable is read, and
// isn't also extracted as a block.
#[test]
fn a_requested_directory_reads_like_perl() {
    let dir = Scratch::new();
    let exif: &[Entry] = &[(0x9209, 3, 1, b"\x01\0")];
    let file = dir.write("exif.jpg", &jpeg_with_exif("II", &[], &[(0x8769, exif)]));
    let file = file.to_str().expect("UTF-8");
    let request = "RequestTags=ExifOffset";
    let out = check_commands(&[["-j", "-struct", "-G", "-all", "-api", request, file]
        .map(String::from)
        .into()]);
    assert!(out.contains("\"EXIF:Flash\": \"Fired\""), "{out}");
    assert!(!out.contains("ExifOffset"), "{out}");
}

// Decode of UTF-16 in the byte order it finds (ConvertExifText asks for
// 'Unknown'), and of the XP tags' UCS-2 in a given one: text in and against
// the file's order, a BOM, a tie decided by where the zeros are, surrogate
// pairs, and text that ends in a null.
#[test]
fn decoded_exif_text_reads_like_perl() {
    let units = |text: &str, big: bool| -> Vec<u8> {
        text.encode_utf16()
            .flat_map(|u| {
                if big {
                    u.to_be_bytes()
                } else {
                    u.to_le_bytes()
                }
            })
            .collect()
    };
    let little = units("Zażółć 日本", false);
    let big = units("Zażółć 日本", true);
    let dir = Scratch::new();
    for order in ["II", "MM"] {
        for (name, text, expected) in [
            ("little", little.clone(), "Zażółć 日本"),
            ("big", big.clone(), "Zażółć 日本"),
            ("little_bom", [b"\xff\xfe", &little[..]].concat(), "Zażółć"),
            ("big_bom", [b"\xfe\xff", &big[..]].concat(), "Zażółć"),
            ("one_little", units("a", false), "\"a\""),
            ("one_big", units("a", true), "\"a\""),
            ("surrogates", units("photo 📷 é", false), "photo 📷 é"),
            ("nulls", units("abc\0\0def  ", false), "\"abc\""),
            ("odd", [&units("abc", false)[..], b"d"].concat(), "abc"),
            ("empty", Vec::new(), "\"EXIF:UserComment\": \"\""),
        ] {
            let comment = [b"UNICODE\0", &text[..]].concat();
            let comment: Entry = (0x9286, 7, comment.len() as u32, &comment);
            let title = [&text[..], b"\0\0"].concat();
            let title: Entry = (0x9c9b, 1, title.len() as u32, &title);
            let file = jpeg_with_exif(order, &[title], &[(0x8769, &[comment])]);
            let file = dir.write(&format!("{name}_{order}.jpg"), &file);
            let out = check_session(&[file], "-all");
            assert!(out.contains(expected), "{name} {order}: {out}");
        }
    }
}

// RebuildTIFF: the uncompressed reduced-resolution images of a TIFF. One up to
// 256 pixels wide becomes ThumbnailTIFF, and wider ones PreviewTIFF: an image
// in one strip and in two, one with the wrong strip size, a compressed one,
// one outside the file, and one without RowsPerStrip.
#[test]
fn rebuilt_tiffs_read_like_perl() {
    for order in ["II", "MM"] {
        let int16 = |v: u16| match order {
            "II" => v.to_le_bytes(),
            _ => v.to_be_bytes(),
        };
        let int32 = |v: u32| match order {
            "II" => v.to_le_bytes(),
            _ => v.to_be_bytes(),
        };
        // (name, width, compression, strip offsets, strip size)
        let cases: [(&str, u32, u16, &[u32], u32); 6] = [
            ("thumbnail", 4, 1, &[8], 24),
            ("strips", 4, 1, &[8, 20], 24),
            ("preview", 300, 1, &[8], 1800),
            ("strip size", 4, 1, &[8], 23),
            ("compressed", 4, 7, &[8], 24),
            ("outside", 4, 1, &[1 << 24], 24),
        ];
        let dir = Scratch::new();
        let mut files = Vec::new();
        for (name, width, compression, offsets, size) in cases {
            let count = offsets.len() as u32;
            let offsets: Vec<u8> = offsets.iter().flat_map(|&o| int32(o)).collect();
            let sizes = int32(size).repeat(count as usize);
            let (reduced, full) = (int32(1), int32(0));
            let (width, rows, strip_rows) = (int32(width), int32(2 * count), int32(2));
            let (compression, one, three) = (int16(compression), int16(1), int16(3));
            let bits = int16(8).repeat(3);
            let image: [Entry; 11] = [
                (0xfe, 4, 1, &reduced),
                (0x100, 4, 1, &width),
                (0x101, 4, 1, &rows),
                (0x102, 3, 3, &bits),
                (0x103, 3, 1, &compression),
                (0x106, 3, 1, &one),
                (0x111, 4, count, &offsets),
                (0x112, 3, 1, &three),
                (0x115, 3, 1, &three),
                (0x116, 4, 1, &strip_rows),
                (0x117, 4, count, &sizes),
            ];
            let no_rows: Vec<Entry> = image.iter().filter(|e| e.0 != 0x116).copied().collect();
            let comment = [b'x'; 3000];
            let main: [Entry; 2] = [(0xfe, 4, 1, &full), (0x10e, 2, 3000, &comment)];
            for (kind, tiff) in [
                ("ifd0", tiff_with(order, &image, &[(0x8769, &main[1..])])),
                ("sub", tiff_with(order, &main, &[(0x14a, &image)])),
                (
                    "no rows",
                    tiff_with(order, &no_rows, &[(0x8769, &main[1..])]),
                ),
            ] {
                let file = dir.write(&format!("{name}-{kind}.tif"), &tiff);
                check_file(&file);
                files.push(file);
            }
        }
        let out = check_session(&files, "-all");
        assert!(out.contains("ThumbnailTIFF\": \"(Binary data"), "{out}");
        assert!(out.contains("PreviewTIFF\": \"(Binary data"), "{out}");
    }
}

// Image sizes past 64 bits: a strip size that doesn't match, which RebuildTIFF
// skips, as in Perl.
#[test]
fn a_huge_image_is_not_rebuilt() {
    let dir = Scratch::new();
    let (one, max) = (b"\x01\0\0\0", b"\xff\xff\xff\xff");
    let (bits, text) = (max.repeat(8), b"9999999999\0");
    let mut files = Vec::new();
    // sizes as integers, and as text, which can be larger
    let numbers: [Entry; 2] = [(0x100, 4, 1, max), (0x102, 4, 8, &bits)];
    let texts: [Entry; 2] = [(0x100, 2, 11, text), (0x102, 2, 11, text)];
    for (name, [width, bits]) in [("numbers", numbers), ("texts", texts)] {
        let tiff = tiff_with(
            "II",
            &[
                (0xfe, 4, 1, one),
                width,
                (0x101, 4, 1, max),
                bits,
                (0x103, 3, 1, b"\x01\0"),
                (0x106, 3, 1, b"\x01\0"),
                (0x111, 4, 1, b"\x08\0\0\0"),
                (0x115, 3, 1, b"\x03\0"),
                (0x116, 4, 1, max),
                (0x117, 4, 1, b"\x10\0\0\0"),
            ],
            &[],
        );
        let file = dir.write(&format!("{name}.tif"), &tiff);
        check_file(&file);
        files.push(file);
    }
    let out = check_session(&files, "-all");
    assert!(!out.contains("TIFF\": \"(Binary"), "{out}");
}

// Composite JpgFromRaw: the image a SubIFD's JpgFromRawStart and Length give,
// one of no bytes, one past the end of the file, and a start without a length.
#[test]
fn jpg_from_raw_reads_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    // (name, start, length, tags to write)
    for (name, start, length, tags) in [
        ("inside", b"\x10\0\0\0", b"\x0a\0\0\0", 2),
        ("empty", b"\x10\0\0\0", b"\0\0\0\0", 2),
        ("outside", b"\0\0\x10\0", b"\x0a\0\0\0", 2),
        ("no length", b"\x10\0\0\0", b"\0\0\0\0", 1),
    ] {
        let image: [Entry; 2] = [(0x201, 4, 1, start), (0x202, 4, 1, length)];
        let make: [Entry; 1] = [(0x10f, 2, 5, b"Acme\0")];
        let subs = [(0x14a, &image[..tags])];
        for (kind, data) in [
            ("tif", tiff_with("II", &make, &subs)),
            ("jpg", jpeg_with_exif("II", &make, &subs)),
        ] {
            let file = dir.write(&format!("{name}.{kind}"), &data);
            check_file(&file);
            files.push(file);
        }
    }
    let out = check_session(&files, "-all");
    assert!(
        out.contains("JpgFromRaw\": \"(Binary data 10 bytes"),
        "{out}"
    );
}

// Composite OtherImage: the image one IFD's OtherImageStart and Length give,
// then the images of the other IFDs that have both, up to the first that
// lacks a length.
#[test]
fn other_images_read_like_perl() {
    let dir = Scratch::new();
    let image = |start: &'static [u8], length: &'static [u8]| -> Vec<Entry<'static>> {
        vec![(0x201, 4, 1, start), (0x202, 4, 1, length)]
    };
    let first = image(b"\x10\0\0\0", b"\x0a\0\0\0");
    let second = image(b"\x14\0\0\0", b"\x0b\0\0\0");
    let third = image(b"\x18\0\0\0", b"\x0c\0\0\0");
    let mut files = Vec::new();
    for (name, ifd0, subs) in [
        ("one", &first[..], vec![]),
        ("two", &first[..], vec![(0x8769, &second[..])]),
        (
            "three",
            &first[..],
            vec![(0x8769, &second[..]), (0xa005, &third[..])],
        ),
        (
            "no_third_length",
            &first[..],
            vec![(0x8769, &second[..]), (0xa005, &third[..1])],
        ),
    ] {
        let file = jpeg_with_exif("II", ifd0, &subs);
        let file = dir.write(&format!("{name}.jpg"), &file);
        // (without -a only one OtherImage is printed; this also compares the
        // others, as the RawConv finds them)
        check_file(&file);
        files.push(file);
    }
    let out = check_session(&files, "-all");
    // the last directory with a start and a length gives the one printed
    for (size, count) in [(10, 1), (11, 2), (12, 1)] {
        let value = format!("OtherImage\": \"(Binary data {size} bytes");
        assert_eq!(out.matches(&value).count(), count, "{size}: {out}");
    }
}

// ProcessExif on tags above 0xf000 in Exif::Main's directories: Perl adds a
// tag to the table for a value like "Name: value", which later files in the
// session have too, but not for other values, bad entries or its own tags.
#[test]
fn photoshop_raw_tags_read_like_perl() {
    fn text(tag: u16, value: &[u8]) -> Entry<'_> {
        (tag, 2, value.len() as u32, value)
    }
    let dir = Scratch::new();
    for order in ["II", "MM"] {
        // tags that Exif::Main has, and values that make no tag
        let entries = [
            (0xf123, 3, 1, &b"\x01\x01"[..]),
            text(0xf124, b"no colon and space:here\0"),
            text(0xf125, b"'s: no name\0"),
            text(0xf126, b"0: a false name\0"),
            text(0xf127, b"--: only illegal characters\0"),
            // (0 values)
            (0xf128, 2, 0, b""),
            text(0xfde8, b"Owner's Name: Someone\0"),
            text(0xfe4c, b"Raw File: a.cr2\0"),
            text(0xfe59, b"Name\n\0"),
        ];
        let jpeg = dir.write(
            &format!("none_{order}.jpg"),
            &jpeg_with_exif(order, &entries, &[(0x8769, &entries)]),
        );
        let tiff = dir.write(
            &format!("none_{order}.tif"),
            &tiff_with(order, &entries, &[]),
        );
        let out = check_session(&[jpeg, tiff], "-all");
        assert_eq!(
            out.matches("\"EXIF:RawFile\": \"a.cr2\"").count(),
            2,
            "{out}"
        );
        assert_eq!(
            out.matches("\"EXIF:OwnerName\": \"Someone\"").count(),
            2,
            "{out}"
        );

        // an entry whose value, which would make a tag, is outside the data
        let artist = text(0x13b, b"Someone\0");
        let entries = [artist, text(0xf124, b"New Tag: 1\0"), artist];
        let mut bad = jpeg_with_exif(order, &entries, &[]);
        // (the second entry's offset, after the segment's header, the TIFF
        //  header, the entry count, an entry and 8 bytes of this one)
        bad[12 + 8 + 2 + 12 + 8..][..4].fill(0x10);
        let bad = dir.write(&format!("bad_{order}.jpg"), &bad);
        let out = check_session(&[bad], "-all");
        assert!(out.contains("Bad offset for IFD0 tag 0xf124"), "{out}");

        // files whose tags 0xf124 and 0xf125 have these values, each alone and
        // as sequences in one session
        let file = |name: &str, first: &[u8], second: &[u8]| {
            let entries = [text(0xf124, first), text(0xf125, second)];
            let file = dir.write(&format!("{order}_{name}"), &tiff_with(order, &entries, &[]));
            check_session(std::slice::from_ref(&file), "-all");
            file
        };
        let new = file("new.tif", b"Bob's New-Tag: 1\0", b"A B: 2\0");
        let plain = file("plain.tif", b"plain\0", b"0: a false name\0");
        let renamed = file("renamed.tif", b"Other Name: 3\0", b"'s: no name\0");
        let twice = file("twice.tif", b"New: Tag: x: 4\0", b"a\nB C: 5\nD: 6\0");
        let dcr = file("a.dcr", b"New Tag: 7\0", b"plain\0");
        for (files, expected) in [
            // the first name stays, and the value loses its own
            (
                vec![&new, &plain, &renamed],
                &[
                    "\"EXIF:BobNewTag\": 1",
                    "\"EXIF:BobNewTag\": \"plain\"",
                    "\"EXIF:BobNewTag\": 3",
                    "\"EXIF:AB\": \"a false name\"",
                    "\"EXIF:AB\": \"no name\"",
                ][..],
            ),
            (vec![&plain, &new], &["\"EXIF:BobNewTag\": 1"]),
            (vec![&renamed, &new], &["\"EXIF:OtherName\": 1"]),
            (
                vec![&twice, &new, &twice],
                &["\"EXIF:NewTagx\": 4", "\"EXIF:NewTagx\": 1", "\"EXIF:BC\""],
            ),
            // the tag's Condition excludes DCR files, but not while adding it
            (vec![&new, &dcr, &plain], &["\"EXIF:BobNewTag\": 1"]),
            (
                vec![&dcr, &dcr, &plain],
                &["\"EXIF:NewTag\": 7", "\"EXIF:NewTag\": \"plain\""],
            ),
        ] {
            let files: Vec<_> = files.into_iter().cloned().collect();
            let out = check_session(&files, "-all");
            for expected in expected {
                assert!(out.contains(expected), "{expected}: {out}");
            }
        }
    }
}

// A tag above 0xf000 with a Condition: Perl adds the new tag after it.
// Exif::Main has none without the PSRaw flag, so a config file adds one for
// Perl, as GetTagTable does here.
#[test]
fn a_conditional_photoshop_raw_tag_reads_like_perl() {
    const CONFIG: &[u8] = b"%Image::ExifTool::UserDefined = (
        'Image::ExifTool::Exif::Main' => {
            0xf124 => { Name => 'Conditional', Condition => '$$self{Make} eq \"A\"' },
        },
    );
    1;";
    const ARGS: [&str; 4] = ["-j", "-struct", "-G", "-EXIF:all"];
    let dir = Scratch::new();
    let config = dir.write("config", CONFIG);
    let file = |name: &str, make: &[u8], value: &[u8]| {
        let entries = [
            (0x10f, 2, make.len() as u32, make),
            (0xf124, 2, value.len() as u32, value),
        ];
        dir.write(name, &tiff_with("II", &entries, &[]))
    };
    let files = [
        file("a.tif", b"A\0", b"plain\0"),
        // (added although the Condition is true, and read as the new tag)
        file("b.tif", b"A\0", b"New Tag: 1\0"),
        file("c.tif", b"A\0", b"Other Name: 2\0"),
        file("d.tif", b"B\0", b"Other Name: 3\0"),
        file("e.dcr", b"B\0", b"Other Name: 4\0"),
    ];
    let check = |files: &[PathBuf]| {
        let mut perl = std::process::Command::new("perl");
        perl.arg(repo().join("third-party/exiftool/exiftool"));
        perl.arg("-config").arg(&config);
        for file in files {
            perl.args(ARGS).arg(file).arg("-execute");
        }
        let perl = perl.output().expect("perl");
        assert_eq!(String::from_utf8_lossy(&perl.stderr), "");
        let files = files.to_vec();
        // (a new thread, whose tag tables nothing has changed yet)
        let native = std::thread::spawn(move || {
            let table = get_tag_table(b"Image::ExifTool::Exif::Main")
                .unwrap()
                .unwrap();
            let mut info = PerlHash::new();
            info.insert(b"Name".to_vec(), Scalar::from("Conditional"));
            let condition = Scalar::from(r#"$$self{Make} eq "A""#);
            info.insert(b"Condition".to_vec(), condition);
            let id = 0xf124.to_string();
            add_tag_to_table(&table, id.as_bytes(), Scalar::new_hash(info), true).unwrap();
            let mut stdout = Vec::new();
            for file in files {
                let mut command: Vec<&[u8]> = ARGS.iter().map(|a| a.as_bytes()).collect();
                command.push(file.to_str().unwrap().as_bytes());
                stdout.extend(crate::json::exiftool_main(&command).unwrap().stdout);
            }
            stdout
        });
        let native = String::from_utf8(native.join().unwrap()).unwrap();
        let perl = String::from_utf8(perl.stdout).unwrap();
        assert_eq!(native, perl);
        perl
    };
    for file in &files {
        check(std::slice::from_ref(file));
    }
    let [a, b, c, d, e] = files;
    let out = check(&[a.clone(), b.clone(), c.clone(), d.clone(), e.clone()]);
    for expected in [
        "\"EXIF:Conditional\": \"plain\"",
        "\"EXIF:NewTag\": 1",
        "\"EXIF:Conditional\": \"Other Name: 2\"",
        "\"EXIF:NewTag\": 3",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
    check(&[e, d, c, b, a]);
}

// Composite CFAPattern: a pattern of the size its other tag gives, one of
// another size, and sizes of one, three and no numbers.
#[test]
fn composite_cfa_pattern_reads_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    // (name, numbers in CFARepeatPatternDim, CFAPattern2)
    for (name, count, colors) in [
        ("square", 2, &b"\0\x01\x01\x02"[..]),
        ("short", 2, b"\0\x01\x01"),
        ("one", 1, b"\0\x01"),
        ("three", 3, b"\0\x01\x01\x02\0\x01\x01\x02"),
    ] {
        let dim = &b"\x02\0\x02\0\x02\0"[..2 * count as usize];
        let ifd0: [Entry; 2] = [
            (0x828d, 3, count, dim),
            (0x828e, 1, colors.len() as u32, colors),
        ];
        let file = dir.write(&format!("{name}.tif"), &tiff_with("II", &ifd0, &[]));
        check_file(&file);
        files.push(file);
    }
    let out = check_session(&files, "-all");
    assert!(
        out.contains("Composite:CFAPattern\": \"[Red,Green][Green,Blue]\""),
        "{out}"
    );
    assert_eq!(out.matches("Composite:CFAPattern").count(), 4, "{out}");
}

// PrintOpcode: known and unknown opcodes, data after an opcode, fewer opcodes
// than the count, more, and lists too short for a count.
#[test]
fn opcode_lists_read_like_perl() {
    let dir = Scratch::new();
    let list = |count: u32, ops: &[(u32, u32)]| {
        let mut data = count.to_be_bytes().to_vec();
        for (op, len) in ops {
            data.extend([*op, 0x0103_0000, 0, *len].map(u32::to_be_bytes).concat());
            data.resize(data.len() + (*len).min(8) as usize, 0);
        }
        data
    };
    let two = [(1, 0), (14, 8)];
    for (name, data, expected) in [
        (
            "two",
            list(2, &two),
            "\"WarpRectilinear, WarpRectilinear2\"",
        ),
        (
            "unknown",
            list(2, &[(0, 0), (99, 0)]),
            "\"[opcode 0], [opcode 99]\"",
        ),
        (
            "fewer",
            list(u32::MAX, &two),
            "\"WarpRectilinear, WarpRectilinear2, <err>\"",
        ),
        ("more", list(1, &two), "\"WarpRectilinear\""),
        (
            "too_long",
            list(2, &[(9, u32::MAX), (1, 0)]),
            "\"GainMap, <err>\"",
        ),
        ("none", list(0, &[]), "\"EXIF:OpcodeList1\": \"\""),
        (
            "no_opcode",
            [list(0, &[]), vec![0]].concat(),
            "\"EXIF:OpcodeList1\": \"\"",
        ),
        ("empty_entry", list(1, &[]).repeat(2), "\"<err>\""),
    ] {
        let len = data.len() as u32;
        let ifd0: [Entry; 3] = [
            (0xc740, 7, len, &data),
            (0xc741, 7, len, &data),
            (0xc74e, 7, len, &data),
        ];
        let file = dir.write(&format!("{name}.tif"), &tiff_with("II", &ifd0, &[]));
        let out = check_session(&[file], "-all");
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// CompositeImageExposureTimes: the seven times, the two counts and the times
// of each image, in both byte orders; zero numerators and denominators; and
// data that ends inside a value.
#[test]
fn composite_image_exposure_times_read_like_perl() {
    let dir = Scratch::new();
    for order in ["II", "MM"] {
        let int16 = |n: u16| match order {
            "II" => n.to_le_bytes(),
            _ => n.to_be_bytes(),
        };
        let int32 = |n: u32| match order {
            "II" => n.to_le_bytes(),
            _ => n.to_be_bytes(),
        };
        let times = |times: &[(u32, u32)]| -> Vec<u8> {
            let both = |(n, d): &(u32, u32)| [int32(*n), int32(*d)].concat();
            times.iter().flat_map(both).collect()
        };
        let seven = times(&[(3, 1), (1, 3), (1, 250), (0, 1), (0, 0), (5, 0), (10, 4)]);
        let counts = [int16(1), int16(2)].concat();
        let whole = [&seven[..], &counts, &times(&[(1, 100), (7, 2)])].concat();
        for (name, end, expected) in [
            (
                "whole",
                whole.len(),
                "\"3 0.3 1/250 0 undef inf 2.5 1 2 1/100 3.5\"",
            ),
            (
                "cut",
                whole.len() - 1,
                "\"3 0.3 1/250 0 undef inf 2.5 1 2 1/100\"",
            ),
            ("one_count", 58, "\"3 0.3 1/250 0 undef inf 2.5 1\""),
            ("half_a_count", 57, "\"3 0.3 1/250 0 undef inf 2.5\""),
            ("short", 7, "\"EXIF:CompositeImageExposureTimes\": \"\""),
        ] {
            let entry: Entry = (0xa462, 7, end as u32, &whole[..end]);
            let file = jpeg_with_exif(order, &[], &[(0x8769, &[entry])]);
            let file = dir.write(&format!("{name}_{order}.jpg"), &file);
            let out = check_session(&[file], "-all");
            assert!(out.contains(expected), "{name} {order}: {out}");
        }
    }
}

// DecodeCFAPattern and PrintCFAPattern: sizes in the file's byte order and in
// the other one, digits written as text, too little data for the size, a size
// of zero, colors past the last name, and less data than the sizes need.
#[test]
fn cfa_pattern_reads_like_perl() {
    let dir = Scratch::new();
    for order in ["II", "MM"] {
        for (name, data, expected) in [
            (
                "little",
                &b"\x02\0\x02\0\0\x01\x01\x02"[..],
                "\"[Red,Green][Green,Blue]\"",
            ),
            (
                "big",
                b"\0\x02\0\x02\x01\x02\0\x01",
                "\"[Green,Blue][Red,Green]\"",
            ),
            (
                "rows",
                b"\x03\0\x01\0\x03\x04\x05\x06\x07",
                "\"[Cyan][Magenta][Yellow]\"",
            ),
            ("unknown", b"\x01\0\x02\0\x06\x07", "\"[White,Unknown]\""),
            ("text", b"20200112", "Incorrectly formatted CFAPattern"),
            ("cut", b"\x02\0\x02\0\0\x01\x01", "Invalid CFAPattern"),
            ("zero", b"\0\0\x02\0\0\x01", "<zero pattern size>"),
            ("sizes_only", b"\x02\0\x02\0", "<invalid pattern size>"),
            ("three_bytes", b"\x02\0\x02", "<truncated data>"),
        ] {
            let entry: Entry = (0xa302, 7, data.len() as u32, data);
            let file = jpeg_with_exif(order, &[], &[(0x8769, &[entry])]);
            let file = dir.write(&format!("{name}_{order}.jpg"), &file);
            let out = check_session(&[file], "-all");
            assert!(out.contains(expected), "{name} {order}: {out}");
        }
    }
}

// PrintSFR in both byte orders: a table of two columns and rows, tables
// without columns or rows, and sizes that don't fit the data.
#[test]
fn spatial_frequency_response_reads_like_perl() {
    let dir = Scratch::new();
    for order in ["II", "MM"] {
        let int = |n: u32, size: usize| {
            let bytes = n.to_be_bytes()[4 - size..].to_vec();
            match order {
                "II" => bytes.into_iter().rev().collect(),
                _ => bytes,
            }
        };
        let sfr = |n: u32, m: u32, names: &[u8], values: &[[u32; 2]]| {
            let mut out: Vec<u8> = [int(n, 2), int(m, 2), names.to_vec()].concat();
            out.extend(values.iter().flatten().flat_map(|&v| int(v, 4)));
            out
        };
        let values = [[1, 10], [2, 3], [5, 0], [0, 0]];
        let mut files = Vec::new();
        for (name, data, expected) in [
            (
                "table",
                sfr(2, 2, b"a\0b\0", &values),
                "\"a=0.1,inf; b=0.6666666667,undef\"",
            ),
            ("no_rows", sfr(2, 0, b"a\0b\0c", &[]), "\"a=; b=\""),
            ("no_columns", sfr(0, 9, b"ab", &[]), "Response\": \"\""),
            ("few_names", sfr(3, 0, b"a\0b", &[]), "Response\": \""),
            (
                "few_values",
                sfr(1, 2, b"a\0", &values[..1]),
                "Response\": \"",
            ),
            ("huge", sfr(1, 0xffff, b"a\0", &values), "Response\": \""),
            ("sizes_only", sfr(2, 2, b"", &[]), "Response\": \""),
        ] {
            let entry: Entry = (0xa20c, 7, data.len() as u32, &data);
            let file = jpeg_with_exif(order, &[], &[(0x8769, &[entry])]);
            let file = dir.write(&format!("{name}_{order}.jpg"), &file);
            let out = check_session(std::slice::from_ref(&file), "-all");
            assert!(out.contains(expected), "{name} {order}: {out}");
            files.push(file);
        }
        files.reverse();
        check_session(&files, "-all");
    }
}

// Rationals over zero are the text "undef" and "inf", and FNumber can hold
// more than one value. Perl warns when a conversion uses such text as a
// number, but ExifTool has listed the tags to print by then: the Warning tag
// is neither printed nor put before the warning about the bad PrintIM data.
#[test]
fn text_used_as_a_number_matches_perl() {
    let rational = |list: &[[u32; 2]]| -> Vec<u8> {
        list.iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect()
    };
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (name, value) in [("undef", [0, 0]), ("inf", [1, 0])] {
        let one = rational(&[value]);
        let two = rational(&[[28, 10], value]);
        let first = rational(&[value, [28, 10], [28, 10]]);
        let last = rational(&[[12, 1], [34, 1], value]);
        let exif: Vec<Entry> = [
            0x829a, 0x829d, 0x9201, 0x9202, 0x9203, 0x9204, 0x9205, 0x9206, 0x920a, 0xa404, 0xa432,
        ]
        .into_iter()
        .map(|tag| {
            let format = if matches!(tag, 0x9201 | 0x9203 | 0x9204) {
                10
            } else {
                5
            };
            (tag, format, 1, &one[..])
        })
        .collect();
        let gps = |time| -> [Entry; 2] { [(6, 5, 1, &one[..]), (7, 5, 3, time)] };
        let print_im: Entry = (0xc4a5, 7, 3, b"bad");
        for (kind, ifd0, exif, time) in [
            ("one", &[][..], &exif[..], &first),
            ("warned", &[print_im][..], &exif[..], &last),
            (
                "two",
                &[],
                &[(0x829d, 5, 2, &two[..]), (0x9205, 5, 2, &two)],
                &last,
            ),
        ] {
            let jpeg = jpeg_with_exif("II", ifd0, &[(0x8769, exif), (0x8825, &gps(time))]);
            files.push(dir.write(&format!("{name}_{kind}.jpg"), &jpeg));
        }
    }
    let out = check_session(&files, "-all");
    assert!(out.contains("\"EXIF:FNumber\": \"undef\""), "{out}");
    assert!(out.contains("\"EXIF:FNumber\": \"2.8 undef\""), "{out}");
    assert!(!out.contains("isn't numeric"), "{out}");
    files.reverse();
    check_session(&files, "-all");
    let commands: Vec<_> = files
        .iter()
        .map(|file| crate::quicktime_tests::photostructure(file))
        .collect();
    check_commands(&commands);
}

// LearningOptOutIn with each use and choice, unknown ones and none; a camera
// model with characters that Printable replaces; and a preview's date.
#[test]
fn opt_outs_local_names_and_preview_dates_read_like_perl() {
    let dir = Scratch::new();
    let int16u =
        |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let long = "0123456789".repeat(10);
    let mut files = Vec::new();
    for (i, (uses, model, date)) in [
        (&[1, 0, 0][..], "Leica CL", "2020-01-02T03:04:05+01:00"),
        (
            &[4, 1, 0, 2, 1, 3, 2, 4, 2],
            "a\tb\u{e9}",
            "2020-01-02T03:04",
        ),
        (&[2, 5, 3, 6], &long, "2020-01"),
        (&[0], "", "2020:01:02 03:04:05"),
        (&[1, 0], "\0", "not a date"),
    ]
    .into_iter()
    .enumerate()
    {
        let uses = int16u(uses);
        let (model, date) = (format!("{model}\0"), format!("{date}\0"));
        let ifd0: [Entry; 2] = [
            (0xc615, 2, model.len() as u32, model.as_bytes()),
            (0xc71b, 2, date.len() as u32, date.as_bytes()),
        ];
        let exif: [Entry; 1] = [(0x9287, 7, uses.len() as u32, &uses)];
        let jpeg = jpeg_with_exif("II", &ifd0, &[(0x8769, &exif)]);
        files.push(dir.write(&format!("{i}.jpg"), &jpeg));
        check_file(&files[i]);
    }
    let out = check_session(&files, "-all");
    assert!(out.contains("; Opt-in; "), "{out}");
    assert!(out.contains("Unknown(5)"), "{out}");
    assert!(
        out.contains("\"EXIF:LocalizedCameraModel\": \"a.b"),
        "{out}"
    );
    assert!(
        out.contains("\"EXIF:PreviewDateTime\": \"2020:01:02 03:04:05+01:00\""),
        "{out}"
    );
}

// The IFD after a SubIFD, which ValidateIFD checks before ProcessExif reads
// it: one that is valid, and one that fails each check.
#[test]
fn the_ifd_after_a_sub_ifd_reads_like_perl() {
    let dir = Scratch::new();
    let ifd = |count: u16, entries: &[(u16, u16, u32)]| -> Vec<u8> {
        let mut out = count.to_be_bytes().to_vec();
        for (tag, format, count) in entries {
            out.extend(tag.to_be_bytes());
            out.extend(format.to_be_bytes());
            out.extend(count.to_be_bytes());
            out.extend(b"\0\x05\0\0");
        }
        out.extend([0; 4]);
        out
    };
    let good = [(0x100, 3, 1), (0x101, 3, 1)];
    // (the others are tags ExifTool doesn't know)
    let mut many: Vec<_> = (0..64).map(|i| (0xd000 + i, 3, 1)).collect();
    many[0] = good[0];
    let sub: [Entry; 1] = [(0xfe, 4, 1, b"\0\0\0\x01")];
    let ifd0: [Entry; 1] = [(0x103, 3, 1, b"\0\x01")];
    let version: Entry = (0xc612, 1, 4, b"\x01\x04\0\0");
    let mut files = Vec::new();
    for (name, next, valid) in [
        ("valid", ifd(2, &good), true),
        ("63 entries", ifd(63, &many[..63]), true),
        ("64 entries", ifd(64, &many), false),
        ("one entry", ifd(1, &good[..1]), false),
        ("no entries", ifd(0, &[]), false),
        ("same tag twice", ifd(2, &[good[0], good[0]]), false),
        ("format 0", ifd(2, &[good[0], (0x101, 0, 1)]), false),
        ("format 13", ifd(2, &[good[0], (0x101, 13, 1)]), true),
        ("format 14", ifd(2, &[good[0], (0x101, 14, 1)]), false),
        ("count 0", ifd(2, &[good[0], (0x101, 3, 0)]), false),
        ("cut short", ifd(3, &good), false),
        ("one byte", vec![0], false),
        ("past the end", vec![], false),
    ] {
        for (kind, ifd0) in [("tif", ifd0.to_vec()), ("dng", [ifd0, [version]].concat())] {
            // (the SubIFD is last, and its values fit in it)
            let mut tiff = tiff_with("MM", &ifd0, &[(0x14a, &sub)]);
            let end = tiff.len();
            tiff[end - 4..].copy_from_slice(&(end as u32).to_be_bytes());
            tiff.extend(&next);
            files.push(dir.write(&format!("{name}.{kind}"), &tiff));
            let out = check_session(&files[files.len() - 1..], "-all");
            let ignored = out.contains("Ignored bad IFD linked from SubIFD");
            assert_eq!(ignored, !valid && kind == "tif", "{name}: {out}");
            assert_eq!(
                out.contains("\"EXIF:ImageWidth\": 5"),
                valid,
                "{name}: {out}"
            );
        }
    }
    check_session(&files, "-all");
}

// TimeCodes: every time zone byte, for each form of date; numbers that aren't
// BCD; and too few bytes.
#[test]
fn time_codes_read_like_perl() {
    let dir = Scratch::new();
    let mut codes: Vec<Vec<u8>> = Vec::new();
    for zone in 0..=0xff {
        codes.push(vec![0x12, 0x34, 0x56, 0x92, 0x15, 0x07, 0x11, zone]);
    }
    codes.extend([
        vec![0xd2, 0xb4, 0xd6, 0x52, 0x15, 0x07, 0x11, 0x05],
        vec![0x12, 0x34, 0x56, 0x92, 0x15, 0x07, 0x75, 0x05],
        vec![0x12, 0x34, 0x56, 0x92, 0x1a, 0x0b, 0x1c, 0x05],
        vec![0x12, 0x34, 0x56, 0x9f, 0x15, 0x07, 0x05, 0x85],
        vec![0x12, 0x3b, 0x5c, 0x9f, 0x1a, 0x07, 0x05, 0xa6],
        vec![0; 7],
        vec![0x81; 15],
        vec![0x01; 24],
    ]);
    // (the Unix epoch)
    codes.push(vec![0, 0, 0, 0x80, 0x87, 0x05, 0x04, 0xb0]);
    let files: Vec<_> = codes
        .iter()
        .enumerate()
        .map(|(i, code)| {
            let entries: [Entry; 1] = [(0xc763, 1, code.len() as u32, code)];
            dir.write(&format!("{i}.tif"), &tiff_with("II", &entries, &[]))
        })
        .collect();
    let out = check_session(&files, "-all");
    assert!(out.contains("2011-07-15T12:56:34.12-05:00"), "{out}");
    assert!(out.contains("2162-01-02T17:26:34.12+04:30"), "{out}");
    assert!(out.contains("2001-0b-1aT12:56:34.12-05:00"), "{out}");
}

// More than 100000 values, more than 2000000, and the number that is typical
// for a color map, in a TransferFunction and in another tag, with and without
// -m.
#[test]
fn excessive_counts_read_like_perl() {
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for tag in [0x12d, 0xc614] {
        for count in [100_000, 100_001, 196_608, 2_000_000, 2_000_001] {
            let entries: [Entry; 1] = [(tag, 1, count, &vec![7; count as usize])];
            let name = format!("{tag:x}-{count}.tif");
            let file = dir.write(&name, &tiff_with("II", &entries, &[]));
            let file = file.to_str().expect("path");
            for options in ["-j -struct -G -all", "-j -struct -G -all -m"] {
                let args = options.split(' ').map(String::from);
                commands.push(args.chain([file.into()]).collect());
            }
        }
    }
    let out = check_commands(&commands);
    for count in [
        "[Minor] Ignoring IFD0 TransferFunction with excessive count",
        "\"Ignoring IFD0 TransferFunction with excessive count",
    ] {
        assert!(out.contains(count), "{count}");
    }
}

// The same use of a string while ExtractInfo runs could print the warning.
#[test]
fn text_used_as_a_number_during_extraction_is_unsupported() {
    let mut et = crate::exiftool::new().unwrap();
    let mut halve = |in_extract| {
        et.set_member(b"InExtract", Scalar::Int(in_extract));
        let vars = Vars::Conv {
            val: Scalar::from("2.5 undef"),
            tag: Scalar::Undef,
            val_list: Vec::new(),
            prt: Vec::new(),
            raw: Vec::new(),
        };
        eval_string(&mut et, EvalSite::ValueConv, b"$val / 2", vars)
    };
    assert_eq!(&*halve(0).unwrap().result.unwrap().to_bytes(), b"1.25");
    assert!(matches!(halve(1), Err(PerlError::Unsupported(_))));
}
