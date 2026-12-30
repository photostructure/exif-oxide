//! The `exiftool` script's `-b` and `--b` against vendored ExifTool: whole
//! commands, one process each and in one session, on ExifTool's own test
//! images and on synthetic files.

use crate::icc_profile_tests::{jpeg_with, Scratch};
use crate::request_tests::{check_every_way, command, unsupported, vendored};
use crate::sony_tests::{ifd, jpeg_from};

// Images, colour profiles, blocks and plain text, for one tag or several, as
// they are and as JSON strings, and the tags that --b leaves out. -b prints
// ValueConv values and no groups, names or descriptions, whatever else asks for
// them.
#[test]
fn binary_data_reads_like_perl() {
    let mut commands = Vec::new();
    for name in [
        "Canon.jpg",
        "CanonRaw.cr2",
        "FujiFilm.raf",
        "GPS.jpg",
        "IPTC.jpg",
        "MWG.jpg",
        "Minolta.jpg",
        "Nikon.nef",
        "PNG.png",
        "Panasonic.rw2",
        "QuickTime.mov",
        "Sony.jpg",
        "XMP.jpg",
    ] {
        let file = vendored(name);
        for args in [
            "-b",
            "-b -a",
            "-binary -ThumbnailImage",
            "-B -PreviewImage -ThumbnailImage -JpgFromRaw",
            "-b -ICC_Profile",
            "-b -XMP",
            "-b -EXIF",
            "-b -Make -Orientation -Keywords -Subject",
            "-s3 -b -G1 -g -Make -DateTimeOriginal",
            "-b -struct -XMP:all",
            "-b -Nope",
            "-b -Warning",
            "-j -b",
            "-j -b -G1 -a -struct",
            "-j -g -b -EXIF -XMP -ICC_Profile -ThumbnailImage",
            "-j -b -ThumbnailImage# -Orientation#",
            "--b",
            "--b -a -G1 -struct",
            "-j --binary -ThumbnailImage -Make",
            "-b --b -ThumbnailImage -Orientation",
            "--b -ThumbnailImage -Orientation -b",
        ] {
            commands.push(command(&format!("{args} FILE"), &file));
        }
    }
    check_every_way(commands);
}

// Several files: no line before each and no counts at the end, warnings and
// errors on stderr although there is other output, and the exit status.
#[test]
fn several_files_and_errors_read_like_perl() {
    let scratch = Scratch::new();
    let rejected = scratch.write("rejected.jpg", &[0x11, 0x92, 0x05, 0xe3].repeat(500));
    // (ExifTool warns about the 3 bytes after the first segment)
    let mut jpeg = jpeg_with(&[(0xfe, b"x".to_vec())]);
    jpeg.splice(7..7, *b"abc");
    let garbage = scratch.write("garbage.jpg", &jpeg);
    let missing = scratch
        .write("empty.jpg", b"")
        .with_file_name("missing.jpg");
    let empty = missing.with_file_name("empty.jpg");
    let [rejected, garbage, missing, empty] =
        [&rejected, &garbage, &missing, &empty].map(|f| f.to_str().expect("path"));
    let canon = vendored("Canon.jpg");
    let mut commands = Vec::new();
    for files in [
        &[&canon[..], garbage][..],
        &[garbage, missing, &canon],
        &[missing],
        &[missing, missing],
        &[rejected],
        &[&canon, rejected],
        &[empty, garbage],
    ] {
        for args in [
            "-b",
            "-b -ThumbnailImage",
            "-b -Make",
            "-b -Nope",
            "-b -Error",
            "-b -m -Make",
            "-j -b -ThumbnailImage",
            "-j -b -Nope",
            "--b -Make -ThumbnailImage",
        ] {
            commands.push(command(&format!("{args} {}", files.join(" ")), ""));
        }
    }
    let statuses = check_every_way(commands);
    assert!(statuses.contains(&0) && statuses.contains(&1));
}

// Text that isn't valid UTF-8 is in base64 with -j -b, in a list or a file
// name too, and binary data is unless it is text.
#[test]
fn json_strings_are_encoded_like_perl() {
    let scratch = Scratch::new();
    let mut commands = Vec::new();
    for (i, comment) in [
        &b"plain"[..],
        b"caf\xe9",
        "caf\u{e9}\u{1f600}".as_bytes(),
        b"a\0b\x01",
        b"12",
        b"\xff",
        b"",
    ]
    .iter()
    .enumerate()
    {
        // (JFIF::Extension ThumbnailTIFF: raw data 2 by 1 pixels)
        let segments = [
            (0xfe, comment.to_vec()),
            (0xe0, b"JFXX\0\x13\x02\x01abcdef".to_vec()),
        ];
        let file = scratch.write(&format!("{i}.jpg"), &jpeg_with(&segments));
        let file = file.to_str().expect("path");
        for args in ["-b -Comment", "-j -b -Comment -ThumbnailTIFF", "-j -b -a"] {
            commands.push(command(&format!("{args} FILE"), file));
        }
    }
    check_every_way(commands);
}

/// A JPEG with a JFIF segment, whose `thumbnail` is `width` by `height`.
fn jfif(width: u8, height: u8, thumbnail: &[u8]) -> (u8, Vec<u8>) {
    let header = [&b"JFIF\0\x01\x02\x01\0\x48\0\x48"[..], &[width, height]];
    (0xe0, [&header.concat(), thumbnail].concat())
}

// ThumbnailTIFF, which ExifTool makes from the raw RGB or palette data of the
// JFIF and JFXX segments, only with -b.
#[test]
fn jfif_thumbnails_read_like_perl() {
    let scratch = Scratch::new();
    let jfxx = |kind: u8, data: &[u8]| (0xe0, [&b"JFXX\0"[..], &[kind], data].concat());
    let palette: Vec<u8> = (0..768_u32).map(|i| (i * 5) as u8).collect();
    let pixels: Vec<u8> = (0..18).collect();
    let mut commands = Vec::new();
    for (name, segment) in [
        ("rgb", jfif(3, 2, &pixels)),
        ("short", jfif(3, 2, &pixels[..5])),
        ("none", jfif(0, 0, b"")),
        ("jfxx-rgb", jfxx(0x13, &[&[3, 2], &pixels[..]].concat())),
        (
            "jfxx-palette",
            jfxx(0x11, &[&[3, 6], &palette[..], &pixels].concat()),
        ),
        (
            "jfxx-no-pixels",
            jfxx(0x11, &[&[3, 6], &palette[..]].concat()),
        ),
        ("jfxx-jpeg", jfxx(0x10, b"\xff\xd8\xff\xdbabc")),
        ("jfxx-other", jfxx(0x10, b"not a JPEG")),
    ] {
        let file = scratch.write(&format!("{name}.jpg"), &jpeg_with(&[segment]));
        let file = file.to_str().expect("path");
        for args in [
            "-b -ThumbnailTIFF",
            "-b -JFIF:all",
            "-ThumbnailTIFF",
            "-b -JFXX:ThumbnailImage",
        ] {
            commands.push(command(&format!("{args} FILE"), file));
        }
    }
    check_every_way(commands);
}

/// A JPEG of `make` whose maker notes have a PreviewImageStart, `start` bytes
/// after the end of the image, and a PreviewImageLength, with `trailer` after
/// that end. They are Minolta's, or Pentax's, which ExifTool knows by their
/// header.
fn trailer_jpeg(make: &str, start: i32, length: u32, trailer: &[u8]) -> Vec<u8> {
    let image = |preview: u32| {
        // (the offset is from the start of the EXIF data, at 12)
        let preview = preview.wrapping_sub(12).to_le_bytes().to_vec();
        let length = length.to_le_bytes().to_vec();
        let note = if make.starts_with("MINOLTA") {
            ifd(0, &[(0x88, 4, preview), (0x89, 4, length)])
        } else {
            let entries = [(0x03, 4, length), (0x04, 4, preview)];
            [&b"PENTAX \0II"[..], &ifd(10, &entries)].concat()
        };
        let mut jpeg = jpeg_from(make, "Model", &[], |_| note.clone());
        jpeg.truncate(jpeg.len() - 2); // (EOI)
        jpeg.extend(b"data\xff\0more\xff\xd9");
        jpeg
    };
    let end = image(0).len() as i32;
    [image((end + start) as u32), trailer.to_vec()].concat()
}

// A preview in the trailer of a JPEG: where the EXIF says, elsewhere in the
// trailer, and in no place at all. ExifTool looks for it only when it is
// wanted, and corrects its position.
#[test]
fn previews_in_a_jpeg_trailer_read_like_perl() {
    let preview = b"\xff\xd8\xff\xdbpreview\xff\xd9";
    let length = preview.len() as u32;
    let moved = [&[0; 508][..], preview].concat();
    let far = [&[0; 5000][..], preview].concat();
    let first_byte = [&b"\0\0\0"[..], b"\x42", &preview[1..]].concat();
    let newline = b"\xff\xd8\xff\npreview";
    let movie = b"\0\0\0\x18ftypmp42 and the rest of a movie";
    let scratch = Scratch::new();
    let mut commands = Vec::new();
    let mut corrected = 0;
    for (name, make, start, length, trailer) in [
        ("here", "PENTAX", 0, length, &preview[..]),
        ("moved", "PENTAX", 0, length, &moved),
        ("moved-past-the-end", "PENTAX", 100_000, length, &moved),
        ("too-far", "PENTAX", 0, length, &far),
        ("sony-too-far", "SONY", 0, length, &far),
        ("first-byte", "SONY", 0, length, &first_byte),
        (
            "first-byte-of-another-make",
            "PENTAX",
            0,
            length,
            &first_byte,
        ),
        (
            "first-byte-minolta",
            "MINOLTA CO.,LTD",
            90_000,
            length,
            &first_byte,
        ),
        ("newline", "PENTAX", 0, length, newline),
        ("too-long", "PENTAX", 70_000, length + 100, &moved),
        ("movie", "PENTAX", 0, length, movie),
        ("nothing", "PENTAX", 0, length, b""),
        ("inside", "PENTAX", -12, length, preview),
    ] {
        let jpeg = trailer_jpeg(make, start, length, trailer);
        let file = scratch.write(&format!("{name}.jpg"), &jpeg);
        let file = file.to_str().expect("path");
        for args in [
            "-b -PreviewImage",
            "-b",
            "-j -b -PreviewImage -PreviewImageStart -Warning",
            "-j -a -G1 -PreviewImage -PreviewImageStart -EmbeddedVideo",
            "-PreviewImage",
            "-b -EmbeddedVideo",
            "-b --PreviewImage",
            "-b -fast -PreviewImage",
            "-j -a",
        ] {
            commands.push(command(&format!("{args} FILE"), file));
        }
        // (the test's own check that these files reach the search)
        let start = |args: &str| {
            let argv = command(&format!("-s3 -PreviewImageStart {args}"), file);
            let argv: Vec<&[u8]> = argv.iter().map(|a| a.as_bytes()).collect();
            let output = crate::json::exiftool_main(&argv).expect("native");
            assert!(!output.stdout.is_empty(), "{name}");
            output.stdout
        };
        if !start("-PreviewImage FILE").starts_with(&start("FILE")) {
            corrected += 1;
        }
    }
    assert!(corrected >= 4, "{corrected} positions corrected");
    check_every_way(commands);
}

// Blocks that ExifTool rebuilds before it prints them.
#[test]
fn maker_notes_as_a_block_are_unsupported() {
    let command = command("-b -MakerNotes FILE", &vendored("Canon.jpg"));
    let why = unsupported(&command);
    assert_eq!(why, "extracting a SubDirectory as a block");
}
