//! Samsung.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes hold the values corpus files don't, read by both and compared.

use crate::icc_profile_tests::{check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A MakerNoteSamsung2 JPEG with these Samsung::Type2 entries after the
/// version; the offsets are from the start of the TIFF data.
fn type2(entries: &[Entry]) -> Vec<u8> {
    jpeg_from("SAMSUNG", "NX10", &[], |start| {
        ifd(start, &with_version(entries))
    })
}

fn with_version(entries: &[Entry]) -> Vec<Entry> {
    let mut all = vec![(1, 7, b"0100".to_vec())];
    all.extend_from_slice(entries);
    all
}

const KEY: [u32; 11] = [305, 72, 737, 456, 282, 307, 519, 724, 13, 505, 193];

// Samsung::Type2 tags whose conversions are hand ports or have variants, and
// its binary data tables.
#[test]
fn type2_tags_match_perl() {
    let angles = |yaw: i32, pitch: i32, roll: i32| {
        [yaw, 100, pitch, 100, roll, 100]
            .map(i32::to_le_bytes)
            .concat()
    };
    check_files(&[
        (
            "names",
            type2(&[
                (2, 4, u32s(&[0x2000])),
                (3, 4, u32s(&[0x0100_130c])),
                (0x30, 7, b"Seocho 2-dong\0 Seocho-gu\0\0 x\0\0".to_vec()),
                (0x31, 2, b"Seoul\0".to_vec()),
                (0x43, 10, u32s(&[2, 10])),
            ]),
            "\"MakerNotes:LocalLocationName\": \"Seocho 2-dong\\nSeocho-gu\"",
        ),
        (
            "no album color",
            type2(&[(0x20, 3, u16s(&[0, 0]))]),
            "\"MakerNotes:SmartAlbumColor\": \"n/a\"",
        ),
        (
            "album color",
            type2(&[(0x20, 3, u16s(&[3, 0]))]),
            "\"MakerNotes:SmartAlbumColor\": \"Blue; 0\"",
        ),
        (
            "picture wizard",
            type2(&[(0x21, 3, u16s(&[4, 65535, 4, 3, 8]))]),
            "\"MakerNotes:PictureWizardSharpness\": -1",
        ),
        (
            "orientation",
            type2(&[(0x11, 7, angles(0, -1250, 9000))]),
            "\"MakerNotes:PitchAngle\": -12.5",
        ),
        (
            "two exposures",
            type2(&[
                (0xa002, 2, b"A1\0\0\0\0\0\0".to_vec()),
                (0xa003, 3, u16s(&[2, 0])),
                (0xa018, 5, u32s(&[1, 125, 1, 100])),
                (0xa019, 5, u32s(&[56, 10, 40, 10])),
                (0xa01a, 4, u32s(&[450])),
            ]),
            "\"MakerNotes:ExposureTime\": \"1/125\"",
        ),
        (
            "preview pointer",
            type2(&[(0x35, 4, u32s(&[1000]))]),
            "\"EXIF:Model\": \"NX10\"",
        ),
    ]);
}

// The enciphered tags: the key applies to the tags after it, and to none
// without it.
#[test]
fn enciphered_tags_match_perl() {
    let levels: &[Entry] = &[
        (0xa021, 4, u32s(&[8305, 4168, 4833, 6456])),
        (0xa022, 4, u32s(&[8000, 4096, 4097, 6000])),
        (0xa028, 9, u32s(&[305, 72, 737, 456])),
        (0xa030, 9, u32s(&[100, 0xffff_ff00, 50, 1, 2, 3, 4, 5, 6])),
        (0xa040, 4, u32s(&[3, 1, 2, 3, 400, 500, 900])),
    ];
    let keyed = |key: &[u32]| {
        let mut entries = vec![(0xa020, 4, u32s(key))];
        entries.extend_from_slice(levels);
        type2(&entries)
    };
    check_files(&[
        (
            "a key",
            keyed(&KEY),
            "\"Composite:WB_RGGBLevels\": \"8000 4096 4096 6000\"",
        ),
        (
            "a short key",
            keyed(&KEY[..2]),
            "\"MakerNotes:ToneCurveSRGBDefault\": \"3 306 74 308 95 428 595\"",
        ),
        ("no key", type2(levels), "\"EXIF:Model\": \"NX10\""),
        (
            "the key again",
            keyed(&KEY),
            "WB_RGGBLevelsBlack\": \"0 0 0 0\"",
        ),
    ]);
}

// Notes whose offsets are from the IFD, big-endian notes, the NX200's wrong
// entry count, and the GT-I9000's notes, which aren't an IFD.
#[test]
fn type2_directories_match_perl() {
    let name: &[Entry] = &[(0x31, 2, b"Seoul, Korea\0".to_vec())];
    let expected = "\"MakerNotes:LocationName\": \"Seoul, Korea\"";
    let relative = jpeg_from("samsung", "SM-G920F", &[], |_| ifd(0, &with_version(name)));
    let big_endian = jpeg_from("SAMSUNG", "WB2000", &[], |_| {
        [&b"\0\x01\0\x01\0\x07\0\0\0\x040100"[..], &b"\0\0\0\0"[..]].concat()
    });
    let nx200 = jpeg_from("SAMSUNG", "NX200", &[], |start| {
        let mut entries = with_version(name);
        while entries.len() < 21 {
            entries.push((0x200, 4, u32s(&[0])));
        }
        entries.push((0, 7, Vec::new()));
        entries.push((0, 7, Vec::new()));
        let mut dir = ifd(start, &entries);
        // (entry 22 of 23 has format 0 and a count)
        let at = 2 + 12 * 21;
        dir[at..at + 12].copy_from_slice(&u32s(&[0, 1, 0]));
        dir
    });
    let gt_i9000 = jpeg_from("SAMSUNG", "GT-I9000", &[], |_| {
        b"\x01\0\x01\0\x07\0\x04\0\0\x0001000000".to_vec()
    });
    check_files(&[
        ("absolute", type2(name), expected),
        ("relative", relative, expected),
        (
            "big-endian",
            big_endian,
            "\"MakerNotes:MakerNoteVersion\": \"0100\"",
        ),
        ("NX200", nx200, "Fixed incorrect Makernote entry count"),
        (
            "GT-I9000",
            gt_i9000,
            "\"MakerNotes:MakerNoteVersion\": \"0100\"",
        ),
    ]);
}

/// An SRW file from `model` whose PreviewIFD tag is `shift` more than the
/// offset of an IFD: one in the maker note, or one after it.
fn srw(model: &str, shift: u32, in_note: bool) -> Vec<u8> {
    let preview = ifd(0, &[(0x201, 4, u32s(&[2000])), (0x202, 4, u32s(&[40]))]);
    let tiff = |offset: usize| {
        let jpeg = jpeg_from("SAMSUNG", model, &[], |start| {
            let at = if in_note { start + 30 } else { offset };
            let at = u32::try_from(at).unwrap() + shift;
            let dir = ifd(start, &with_version(&[(0x35, 4, u32s(&[at]))]));
            assert_eq!(dir.len(), 30);
            if in_note {
                [&dir[..], &preview].concat()
            } else {
                dir
            }
        });
        // (without the JPEG header, "Exif\0\0" included)
        jpeg[12..].to_vec()
    };
    [tiff(tiff(0).len()), preview.clone()].concat()
}

// The PreviewIFD of raw files, whose offset the EK-GN120 writes 36 too large.
#[test]
fn srw_files_match_perl() {
    let dir = Scratch::new();
    let files = [
        dir.write("in_note.srw", &srw("NX300", 0, true)),
        dir.write("after_note.srw", &srw("NX300", 0, false)),
        dir.write("ek_in_note.srw", &srw("EK-GN120", 36, true)),
        dir.write("ek_after_note.srw", &srw("EK-GN120", 36, false)),
    ];
    let out = check_session(&files, "-all");
    let previews = out.matches("\"MakerNotes:PreviewImageLength\": 40");
    assert_eq!(previews.count(), files.len(), "{out}");
}

/// A "STMN" note: the version, the preview's offset and size, seven
/// int32u, and `rest` at SamsungIFD's place.
pub(crate) fn stmn(preview: [u32; 2], rest: &[u8]) -> Vec<u8> {
    let note = [b"STMN100\0", &u32s(&preview)[..], &[0; 28], rest].concat();
    jpeg_from("SAMSUNG TECHWIN", "ES15", &[], |_| note.clone())
}

// MakerNoteSamsung1a and 1b, and SamsungIFD: text in many models, else an IFD
// of unknown tags whose offsets are from its end.
#[test]
fn stmn_notes_match_perl() {
    let samsung_ifd = |offset: u32| {
        [
            &b"\x02\0\0\0"[..],
            &[1, 0, 7, 0, 8, 0, 0, 0],
            &u32s(&[offset]),
            &[4, 0, 7, 0, 4, 0, 0, 0],
            b"IPCD",
            &[0; 4],
            b"MN_PRV\0\0",
        ]
        .concat()
    };
    check_files(&[
        (
            "no preview",
            stmn([0, 0], b"Park Byeongchan\0"),
            "\"EXIF:Model\": \"ES15\"",
        ),
        (
            "text",
            stmn([12, 40], b"Park Byeongchan\0"),
            "\"MakerNotes:PreviewImageLength\": 40",
        ),
        (
            "an IFD",
            stmn([12, 40], &samsung_ifd(0)),
            "\"MakerNotes:PreviewImageStart\": 12",
        ),
        (
            "a bad offset",
            stmn([12, 40], &samsung_ifd(5000)),
            "\"ExifTool:Warning\": \"[minor] Bad offset for MakerNotes tag 0x0001\"",
        ),
        (
            "an empty IFD",
            stmn([12, 40], &[0; 8]),
            "\"MakerNotes:PreviewImageStart\": 12",
        ),
        (
            "nothing there",
            stmn([12, 40], b""),
            "\"MakerNotes:PreviewImageStart\": 12",
        ),
    ]);
}

/// A Samsung trailer of these (type, name, data) blocks: the blocks, then a
/// directory with each one's distance before it and size.
pub(crate) fn trailer(blocks: &[(u16, &str, &[u8])]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut places = Vec::new();
    for (type_, name, value) in blocks {
        let start = data.len();
        data.extend([0, 0]);
        data.extend(type_.to_le_bytes());
        data.extend(u32s(&[name.len() as u32]));
        data.extend(name.as_bytes());
        data.extend(*value);
        places.push((*type_, start, data.len() - start));
    }
    let mut dir = [&b"SEFH"[..], &u32s(&[101, blocks.len() as u32])].concat();
    for (type_, start, size) in places {
        dir.extend([0, 0]);
        dir.extend(type_.to_le_bytes());
        dir.extend(u32s(&[(data.len() - start) as u32, size as u32]));
    }
    let len = u32s(&[dir.len() as u32]);
    [&data[..], &dir, &len, b"SEFT"].concat()
}

/// A JPEG followed by `trailers`.
fn with_trailers(trailers: &[&[u8]]) -> Vec<u8> {
    [type2(&[]), trailers.concat()].concat()
}

pub(crate) const TIME: (u16, &str, &[u8]) = (0x0a01, "Image_UTC_Data", b"1580000000123");
pub(crate) const MCC: (u16, &str, &[u8]) = (0x0aa1, "MCC_Data", b"310");
const NX10: &str = "\"EXIF:Model\": \"NX10\"";

// The trailer's tags: with variants, names that are tags, tags that hold
// binary data, and types without a tag.
#[test]
fn trailer_tags_match_perl() {
    let one = |type_, name, data: &[u8]| with_trailers(&[&trailer(&[(type_, name, data)])]);
    check_files(&[
        (
            "phone",
            with_trailers(&[&trailer(&[
                TIME,
                (0x0cc1, "Color_Display_P3", b"1"),
                MCC,
                (0x0c61, "Camera_Capture_Mode_Info", b"1"),
            ])]),
            "\"MakerNotes:MCCData\": \"United States / Guam (310)\"",
        ),
        (
            "dual shot",
            with_trailers(&[&trailer(&[
                (1, "DualShot_1", b"\xff\xd8\xff\xd9"),
                (1, "DualShot_2", b"\xff\xd8\xff\xd9 "),
            ])]),
            "\"MakerNotes:EmbeddedImage2\": \"(Binary data 5 bytes",
        ),
        (
            "sound",
            one(0x0100, "SoundShot_000", b"\0\0\0\x18ftyp"),
            "\"MakerNotes:EmbeddedAudioFileName\": \"SoundShot_000\"",
        ),
        (
            "video place",
            one(0x0a30, "MotionPhoto_Data", b"mpv2\0\0\x01\0\0\0\x02\0"),
            "\"MakerNotes:EmbeddedVideoOffsetSize\": \"256 512\"",
        ),
        (
            "video",
            one(0x0a30, "MotionPhoto_Data", b"\0\0\0\x18ftypmp42 "),
            "\"MakerNotes:EmbeddedVideoFile\": \"(Binary data 13 bytes",
        ),
        (
            "path hash",
            one(0x0ba1, "Original_Path_Hash_Key", b"0123/abc"),
            "\"MakerNotes:OriginalPathHashKey\": \"0123/abc\"",
        ),
        ("bitmap", one(0x0ba1, "deco_text_bitmap", b"0123"), NX10),
        ("nothing", with_trailers(&[&trailer(&[])]), NX10),
        ("no name or data", one(0x0bf0, "", b""), NX10),
    ]);
}

/// A DualShotExtra block of `len` bytes, with the depth map's size after a
/// marker at `at`.
fn dual_shot_extra(at: usize, len: usize, size: [u32; 2]) -> Vec<u8> {
    let mut data = vec![0x55; len];
    data[at..at + 4].copy_from_slice(&[7, 0, 0xff, 0xff]);
    data[at + 4..at + 12].copy_from_slice(&u32s(&size));
    data
}

// Depth maps: DualShotExtra's Hook finds their size, and a Composite tag
// makes a TIFF file of the first one.
#[test]
fn depth_maps_match_perl() {
    let map = |name, extra: &[u8]| {
        with_trailers(&[&trailer(&[
            (0x0ab1, name, &[9; 12]),
            (0x0ab3, "DualShot_Extra_Info", extra),
        ])])
    };
    let first = "DualShot_DepthMap_1";
    let data = "\"MakerNotes:DepthMapData\": \"(Binary data 12 bytes";
    let tiff = "\"Composite:DepthMapTiff\": \"(Binary data 216 bytes";
    check_files(&[
        ("at 32", map(first, &dual_shot_extra(32, 100, [4, 3])), tiff),
        ("at 60", map(first, &dual_shot_extra(60, 100, [4, 3])), tiff),
        ("at 68", map(first, &dual_shot_extra(68, 100, [4, 3])), tiff),
        (
            "another size",
            map(first, &dual_shot_extra(60, 100, [5, 3])),
            "\"MakerNotes:DepthMapWidth\": 5",
        ),
        (
            "not aligned",
            map(first, &dual_shot_extra(61, 100, [4, 3])),
            data,
        ),
        ("short", map(first, &dual_shot_extra(60, 92, [4, 3])), data),
        (
            "another map",
            map("DualShot_DepthMap_5", &dual_shot_extra(60, 100, [4, 3])),
            "\"MakerNotes:DepthMapData2\": \"(Binary data 12 bytes",
        ),
    ]);
}

// Trailers whose blocks aren't as they should be, a QDIO block after the
// directory, more than one trailer, and a TIFF file's trailer.
#[test]
fn trailer_blocks_match_perl() {
    let good = trailer(&[TIME, MCC]);
    let time = "\"MakerNotes:TimeStamp\": \"";
    let error = "\"ExifTool:Warning\": \"[minor] Error processing Samsung trailer\"";
    // (the directory: 12 bytes, 12 for each block, then its length and "SEFT")
    let dir = good.len() - 8 - 36;
    let edit = |at: usize, value: u32| {
        let mut bad = good.clone();
        bad[at..at + 4].copy_from_slice(&u32s(&[value]));
        with_trailers(&[&bad])
    };
    let qdio = [&b"QDIO"[..], &u32s(&[101, 1, 500, 600, 20]), b"QDIOBS"].concat();
    let mut long_qdio = vec![0; 0x1_0000];
    long_qdio.extend(u32s(&[0x1_0000]));
    long_qdio.extend([&b"QDIO"[..], &qdio].concat());
    // (its length covers the "\0\0SEFT" before it, or no such text)
    let junk = [&b"12345"[..], &u32s(&[13]), b"SEFT"].concat();
    let no_end = [&b"12345678"[..], &u32s(&[8]), b"SEFT"].concat();
    let photo_mechanic = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl";
    check_files(&[
        ("QDIO", with_trailers(&[&good, &qdio]), time),
        ("QDIO alone", with_trailers(&[&qdio]), error),
        (
            "junk",
            with_trailers(&[&good, &junk]),
            "\"ExifTool:Warning\": \"Trailer likely corrupted by Samsung Gallery\"",
        ),
        ("junk alone", with_trailers(&[&no_end]), error),
        ("two", with_trailers(&[&trailer(&[TIME]), &good]), time),
        ("bytes before", with_trailers(&[b"anything", &good]), time),
        (
            "PhotoMechanic before",
            with_trailers(&[photo_mechanic, &good]),
            "\"PhotoMechanic:ColorClass\": \"3 (Superior)\"",
        ),
        (
            "PhotoMechanic after",
            with_trailers(&[&good, photo_mechanic]),
            time,
        ),
        ("too many blocks", edit(dir + 8, 3), error),
        ("far too many", edit(dir + 8, u32::MAX), error),
        ("too far", edit(dir + 16, 0x7fff_ffff), error),
        ("too long", edit(dir + 20, 0x7fff_ffff), error),
        ("too short", edit(dir + 20, 7), error),
        ("second too long", edit(dir + 32, 0x7fff_ffff), time),
        ("long name", edit(4, 1000), NX10),
        // (IdentifyTrailer finds no trailer whose last block is this long)
        ("long directory", edit(good.len() - 8, 0x1_0000), NX10),
        ("long QDIO", with_trailers(&[&good, &long_qdio]), error),
        ("short directory", edit(good.len() - 8, 3), error),
        ("before the file", edit(good.len() - 8, 0xffff), error),
    ]);
    let scratch = Scratch::new();
    let jpeg = with_trailers(&[&good]);
    let tiff = scratch.write("trailer.tif", &jpeg[12..]);
    assert!(check_session(&[tiff], "-all").contains(time));
}

// The photo editor's settings: JSON, with more JSON in some of its strings.
#[test]
fn json_trailer_entries_match_perl() {
    let edits =
        |json: &[u8]| with_trailers(&[&trailer(&[(0x0ba1, "PhotoEditor_Re_Edit_Data", json)])]);
    check_files(&[
        (
            "settings",
            edits(
                br#"{"sepVersion":"1","new one":[1,2],"rotation":90,
                    "clipInfoValue":"{\"mWidth\":0.5,\"a\":{\"b\":1}}","toneValue":"{\"tint\":3}"}"#,
            ),
            "\"JSON:ClipWidth\": 0.5",
        ),
        ("not JSON", edits(b"text"), NX10),
        ("cut", edits(br#"{"rotation":90,"effectValue":"{"#), NX10),
        (
            "PEg",
            with_trailers(&[&trailer(&[(
                0x0d91,
                "PEg_Info",
                br#"{"connectorType":"x"}"#,
            )])]),
            "\"JSON:ConnectorType\": \"x\"",
        ),
    ]);
}

// The entries that hold SingleShot data need a sub that isn't ported, and
// Perl warns on stderr where a table's JSON is an object instead of a string.
#[test]
fn unported_trailer_entries_are_unsupported() {
    let scratch = Scratch::new();
    for (name, entry, cause) in [
        (
            "meta.jpg",
            (0x0b40, "SingleShot_Meta_Info", &b"data"[..]),
            "ProcessSamsungMeta",
        ),
        (
            "json.jpg",
            (
                0x0ba1,
                "PhotoEditor_Re_Edit_Data",
                br#"{"toneValue":{"tint":3}}"#,
            ),
            "a structure as the data",
        ),
    ] {
        let file = with_trailers(&[&trailer(&[entry])]);
        let found = unsupported_cause(&scratch.write(name, &file));
        assert!(found.contains(cause), "{name}: {found}");
    }
}

// The APP5 "ssuniqueid" segment.
#[test]
fn unique_id_matches_perl() {
    let id = |id: &[u8]| jpeg_with(&[(0xe5, [b"ssuniqueid\0", id].concat())]);
    check_files(&[
        (
            "an ID",
            id(b"\x01\xab\0\x10"),
            "\"MakerNotes:UniqueID\": \"01ab0010\"",
        ),
        ("no ID", id(b""), "\"MakerNotes:UniqueID\": \"\""),
    ]);
}
