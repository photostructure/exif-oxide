//! Windows icons and cursors against vendored ExifTool. The files are made
//! here.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::ppm_tests::{check, check_own};
use crate::quicktime_tests::{literal, photostructure};

/// An image's entry: its first eight bytes, its size and its offset.
fn entry(start: [u8; 8], size: u32) -> Vec<u8> {
    [&start[..], &size.to_le_bytes(), &22u32.to_le_bytes()].concat()
}

/// A file of this type (1 for icons, 2 for cursors) that says it has `count`
/// images, and has these entries.
fn ico(file_type: u8, count: u16, entries: &[Vec<u8>]) -> Vec<u8> {
    let start = [&[0, 0, file_type, 0][..], &count.to_le_bytes()].concat();
    [start, entries.concat()].concat()
}

const FORMAT_ERROR: &str = "\"File format error\"";

#[test]
fn exiftools_icon_matches_perl() {
    check_own("ICO.ico");
}

#[test]
fn icons_and_cursors_match_perl() {
    let small = entry([16, 32, 4, 0, 1, 0, 24, 0], 1000);
    let large = entry([0, 0, 0, 7, 255, 255, 0, 1], u32::MAX);
    let icon = "\"File:FileType\": \"ICO\"";
    let cursor = "\"File:FileType\": \"CUR\"";
    let truncated = "\"ExifTool:Warning\": \"Truncated file\"";
    let two = [small.clone(), large.clone()];
    let one = &two[..1];
    check(&[
        ("one.ico", ico(1, 1, one), "\"File:BitsPerPixel\": 24"),
        ("one.cur", ico(2, 1, one), "\"File:HotspotY\": 24"),
        ("two.ico", ico(1, 2, &two), "\"File:ImageWidth\": 16"),
        ("two.cur", ico(2, 2, &two), "\"File:HotspotX\": 1"),
        (
            "large.ico",
            ico(1, 1, &two[1..]),
            "\"File:ImageWidth\": 256",
        ),
        (
            "large.cur",
            ico(2, 1, &two[1..]),
            "\"File:HotspotX\": 65535",
        ),
        // an icon with a cursor's extension is a cursor, and the reverse
        ("icon.cur", ico(1, 1, one), cursor),
        ("cursor.ico", ico(2, 1, one), cursor),
        ("cursor.jpg", ico(2, 1, one), cursor),
        ("cursor", ico(2, 1, one), cursor),
        // more data than entries, or less
        ("more.ico", ico(1, 1, &two), icon),
        ("none.ico", ico(1, 1, &[]), truncated),
        ("missing.ico", ico(1, 3, &two), truncated),
        ("missing.cur", ico(2, 255, &two), truncated),
        ("empty.ico", ico(1, 0, one), "\"File:ImageCount\": 0"),
        // (`[^0]` is any byte but the digit zero)
        ("digit.cur", ico(2, 0x30, one), FORMAT_ERROR),
        ("many.cur", ico(2, 256, one), FORMAT_ERROR),
        ("type_0.ico", ico(0, 1, one), FORMAT_ERROR),
        ("type_3.ico", ico(3, 1, one), FORMAT_ERROR),
        ("newline.ico", ico(1, 10, one), truncated),
    ]);
}

// ExifTool tries RSRC.pm before ICO.pm, and an icon starts like a resource fork.
#[test]
fn icons_with_another_extension_are_unsupported() {
    let one = [entry([16, 32, 4, 0, 1, 0, 24, 0], 1000)];
    let icon = ico(1, 1, &one);
    let dir = Scratch::new();
    for (name, data) in [
        ("icon.jpg", icon.clone()),
        ("icon", icon.clone()),
        ("many.ico", ico(1, 256, &one)),
        ("short.ico", icon[..5].to_vec()),
    ] {
        let cause = unsupported_cause(&dir.write(name, &data));
        assert_eq!(cause, "file type RSRC (module RSRC)", "{name}");
    }
}

#[test]
fn every_entry_is_a_sub_document() {
    let entries: Vec<Vec<u8>> = (1..=255)
        .map(|i| entry([i, 255 - i, i, 0, 1, 0, 32, 0], i.into()))
        .collect();
    let file = ico(1, 255, &entries);
    check(&[("many.ico", file.clone(), "\"File:ImageCount\": 255")]);
    // with the sub-document's number, and with every one of the tags
    let dir = Scratch::new();
    let files = [
        dir.write("many.ico", &file),
        dir.write("two.cur", &ico(2, 2, &entries[..2])),
    ];
    let commands: Vec<Vec<String>> = files
        .iter()
        .flat_map(|file| {
            ["-j -G3 -a", "-j -G3:1", "-j -G -a -ImageWidth"].map(|options| {
                let file = file.to_str().expect("path");
                options.split(' ').chain([file]).map(String::from).collect()
            })
        })
        .collect();
    check_commands(&commands);
}

#[test]
fn icons_cut_short_match_perl() {
    let entry = entry([16, 32, 4, 0, 1, 0, 24, 0], 1000);
    let entries = [entry.clone(), entry];
    let (icon, cursor) = (ico(1, 2, &entries), ico(2, 2, &entries));
    let dir = Scratch::new();
    let icons = (6..icon.len()).map(|len| dir.write(&format!("{len}.ico"), &icon[..len]));
    let cursors = (1..cursor.len()).map(|len| dir.write(&format!("{len}.cur"), &cursor[..len]));
    let files: Vec<PathBuf> = icons.chain(cursors).collect();
    for request in [literal, photostructure] {
        check_commands(&files.iter().map(|f| request(f)).collect::<Vec<_>>());
    }
}
