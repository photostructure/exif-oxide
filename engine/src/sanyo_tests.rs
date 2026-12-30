//! Sanyo.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes hold the values corpus files don't, read by both and compared.

use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A Sanyo JPEG with the notes `ifd` makes from the offset of its IFD.
fn sanyo_jpeg(model: &str, ifd: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    jpeg_from("SANYO Electric Co.,Ltd.", model, &[], |start| {
        [b"SANYO\0\x01\0", &ifd(start + 8)[..]].concat()
    })
}

/// A small JPEG image.
const IMAGE: &[u8] = b"\xff\xd8\xff\xdb\0\x02\xff\xd9";

fn entries() -> Vec<Entry> {
    vec![
        (0xff, 4, u32s(&[1234])),
        (0x100, 7, IMAGE.to_vec()),
        (0x200, 4, u32s(&[0, 1, 2])),
        (0x201, 3, u16s(&[0x107])),
        (0x204, 5, u32s(&[100, 100])),
        (0x207, 2, b"V56p-75\0".to_vec()),
        (0x209, 7, b"SANYO DIGITAL CAMERA".to_vec()),
        (0x223, 5, u32s(&[7, 2])),
    ]
}

#[test]
fn main_tags_match_perl() {
    let faces = |values: &[u32]| {
        let entries = [(0x223, 4, u32s(values))];
        sanyo_jpeg("E6", |start| ifd(start, &entries))
    };
    let thumbnail = |image: &[u8]| {
        let entries = [(0x100, 7, image.to_vec())];
        sanyo_jpeg("SR6", |start| ifd(start, &entries))
    };
    check_files(&[
        (
            "tags",
            sanyo_jpeg("SR6", |start| ifd(start, &entries())),
            "\"MakerNotes:SanyoQuality\": \"Fine/Super High\"",
        ),
        (
            "focus distance",
            sanyo_jpeg("SR6", |start| ifd(start, &entries())),
            "\"MakerNotes:ManualFocusDistance\": 3.5",
        ),
        (
            "faces",
            faces(&[1, 0, 0, 0, 10, 20, 30, 40]),
            "\"MakerNotes:FacePosition\": \"10 20 30 40\"",
        ),
        (
            "thumbnail",
            thumbnail(IMAGE),
            "\"MakerNotes:SanyoThumbnail\": \"(Binary data 8 bytes,",
        ),
        (
            "not an image",
            thumbnail(b"not an image"),
            "\"MakerNotes:SanyoThumbnail\": \"(Binary data 12 bytes,",
        ),
        (
            "invalid notes",
            jpeg_from("SANYO", "SR6", &[], |_| b"SONY\0\0\0\0\0\0\0\0".to_vec()),
            "Invalid MakerNoteSanyo data",
        ),
    ]);
}

// The C4's offsets, wrong by 12.
#[test]
fn c4_offsets_match_perl() {
    let c4 = |shift: usize| sanyo_jpeg("C4", |start| ifd(start - shift, &entries()));
    let version = "\"MakerNotes:SoftwareVersion\": \"V56p-75\"";
    check_files(&[("right", c4(0), version), ("wrong", c4(12), version)]);
}

/// An IFD at `start` with these entries, as the J1 writes it: offsets that
/// mean nothing, except the thumbnail's, and each value at an even offset
/// after the one before.
fn patch_ifd(start: usize, entries: &[Entry]) -> Vec<u8> {
    let mut data = Vec::new();
    for (tag, _, value) in entries {
        if value.len() > 4 && *tag != 0x100 {
            data.extend_from_slice(value);
            data.resize(data.len().next_multiple_of(2), 0);
        }
    }
    let dir_len = 2 + 12 * entries.len() + 4;
    let thumbnail = (start + dir_len + data.len()) as u32;
    let mut dir = ifd(start, entries)[..dir_len].to_vec();
    for (i, (tag, _, value)) in entries.iter().enumerate() {
        if value.len() > 4 {
            let offset = if *tag == 0x100 {
                thumbnail
            } else {
                0x7777_0000
            };
            dir[10 + 12 * i..14 + 12 * i].copy_from_slice(&offset.to_le_bytes());
        }
    }
    [&dir[..], &data, IMAGE].concat()
}

// FixOffsets, with values of even and odd sizes.
#[test]
fn patched_offsets_match_perl() {
    let mut odd = entries();
    odd[5].2 = b"V56p-7\0".to_vec();
    let j1 = |entries: Vec<Entry>| sanyo_jpeg("J1", |start| patch_ifd(start, &entries));
    check_files(&[
        (
            "even",
            j1(entries()),
            "\"MakerNotes:CameraID\": \"SANYO DIGITAL CAMERA\"",
        ),
        (
            "thumbnail",
            j1(entries()),
            "\"MakerNotes:SanyoThumbnail\": \"(Binary data 8 bytes,",
        ),
        (
            "odd",
            j1(odd.clone()),
            "\"MakerNotes:CameraID\": \"SANYO DIGITAL CAMERA\"",
        ),
        (
            "odd version",
            j1(odd),
            "\"MakerNotes:SoftwareVersion\": \"V56p-7\"",
        ),
        (
            "past the end",
            sanyo_jpeg("J1", |start| {
                let mut note = patch_ifd(start, &[(0x209, 7, vec![b'1'; 20])]);
                note.truncate(note.len() - IMAGE.len() - 2);
                note
            }),
            "Bad offset for MakerNotes CameraID",
        ),
    ]);
}
