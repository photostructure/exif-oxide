//! DNG.pm ports against vendored ExifTool: ExifTool's own DNG.dng, and DNG
//! files made here with each record of Adobe's DNGPrivateData.

use crate::exif_tests::{tiff_with, Entry};
use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::replay::tests::repo;
use crate::sony_tests::{ifd, mrw, u16s, u32s};

/// Read each (name, file, expected text) in one session with the image data
/// hash, and require the text in ExifTool's output for that file; then read
/// them all again in the reverse order without the hash.
fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let command = |options: &str, (name, data, _): &(&str, Vec<u8>, &str)| -> Vec<String> {
        let file = dir.write(&format!("{}.dng", name.replace(' ', "_")), data);
        let args = options.split(' ').map(String::from);
        args.chain([file.to_str().expect("path").into()]).collect()
    };
    let hash = "-j -struct -G -all -api requesttags=imagedatahash";
    let mut commands: Vec<_> = cases.iter().map(|case| command(hash, case)).collect();
    let rest = cases.iter().rev();
    commands.extend(rest.map(|case| command("-j -struct -G -all", case)));
    let out = check_commands(&commands);
    for ((name, _, expected), out) in cases.iter().zip(out.split("}]\n")) {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

/// A DNG of this camera whose IFD0 holds one more value, of undefined type.
fn dng_with(make: &str, model: &str, tag: u16, value: &[u8]) -> Vec<u8> {
    let [make, model] = [make, model].map(|text| [text.as_bytes(), b"\0"].concat());
    let entries: [Entry; 4] = [
        (0x10f, 2, make.len() as u32, &make),
        (0x110, 2, model.len() as u32, &model),
        (0xc612, 1, 4, &[1, 4, 0, 0]),
        (tag, 7, value.len() as u32, value),
    ];
    tiff_with("II", &entries, &[])
}

/// A record of Adobe's data: its ID, size and data, padded to an even size.
pub(crate) fn record(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let size = (data.len() as u32).to_be_bytes();
    let mut out = [&id[..], &size, data].concat();
    out.resize(out.len().next_multiple_of(2), 0);
    out
}

/// A DNG of this camera with these records.
pub(crate) fn adobe(make: &str, model: &str, records: &[Vec<u8>]) -> Vec<u8> {
    let data = [&b"Adobe\0"[..], &records.concat()].concat();
    dng_with(make, model, 0xc634, &data)
}

/// Canon's maker notes, from offset 1000 of the original file, after `header`.
fn canon_note(header: &[u8]) -> Vec<u8> {
    let note = ifd(
        1000,
        &[
            (6, 2, b"Canon EOS 350D\0\0".to_vec()),
            (7, 2, b"Firmware 1.0.3\0\0".to_vec()),
            (0x10, 4, u32s(&[0x8000_0189])),
        ],
    );
    [&b"II"[..], &1000u32.to_be_bytes(), header, &note].concat()
}

#[test]
fn exiftools_own_file_reads_like_perl() {
    let file = repo().join("third-party/exiftool/t/images/DNG.dng");
    let file = file.to_str().expect("path");
    let argv = |tag: &str| {
        ["-j", "-struct", "-G", tag, file]
            .map(String::from)
            .to_vec()
    };
    let out = check_commands(&[argv("-all"), argv("-MakerNotes:all"), argv("-OwnerName")]);
    assert!(out.contains("\"MakerNotes:OwnerName\""), "{out}");
}

// Maker notes of a maker whose offsets are from the start of the file, with
// Camera Raw's 12 extra bytes too, and of one whose notes have a TIFF header.
#[test]
fn adobe_maker_notes_read_like_perl() {
    let canon = |note: &[u8]| adobe("Canon", "Canon EOS 350D", &[record(b"MakN", note)]);
    let firmware = "\"MakerNotes:CanonFirmwareVersion\": \"Firmware 1.0.3\"";
    let nikon = [
        &b"II\0\0\x10\0Nikon\0\x02\x10\0\0II*\0\x08\0\0\0"[..],
        &ifd(8, &[(4, 2, b"FINE    \0\0".to_vec())]),
    ]
    .concat();
    let extra = canon_note(b"\0\0\0\x01\x92\x7c\0\x07\0\0\x12\x34");
    // (offsets from the IFD, or from the header before it: FixLeicaBase, which
    // runs twice, and so moves the second one's base twice)
    let leica = |header: usize| {
        let entries = [(0x310, 4, u32s(&[6 << 2])), (0x312, 5, u32s(&[29, 4]))];
        let note = [&b"II\0\0\x10\0LEICA\0\0\0"[..], &ifd(header, &entries)].concat();
        let model = "M8 Digital Camera";
        adobe("Leica Camera AG", model, &[record(b"MakN", &note)])
    };
    // (a byte order of its own)
    let mut other_order = canon_note(b"");
    other_order[..2].copy_from_slice(b"MM");
    let entries = [(1, 2, b"some text\0".to_vec()), (2, 3, u16s(&[5]))];
    let unknown = [&b"II\0\0\0\0"[..], &ifd(0, &entries)].concat();
    check(&[
        ("canon", canon(&canon_note(b"")), firmware),
        ("extra", canon(&extra), firmware),
        ("order", canon(&other_order), "MakerNotes:"),
        (
            "nikon",
            adobe("NIKON CORPORATION", "NIKON D70", &[record(b"MakN", &nikon)]),
            "\"MakerNotes:Quality\": \"Fine\"",
        ),
        ("leica", leica(0), "\"MakerNotes:MeasuredLV\": 7.25"),
        (
            "leica header",
            leica(8),
            "Suspicious MakerNotes offset for MeasuredLV",
        ),
        (
            "unknown",
            adobe("Acme", "One", &[record(b"MakN", &unknown)]),
            "\"EXIF:Model\": \"One\"",
        ),
        (
            "nothing",
            canon(&[&b"II\0\0\0\0"[..], &[0; 40]].concat()),
            "Maker notes could not be parsed",
        ),
        ("no order", canon(b"XX\0\0\0\0\x01\0"), "\"EXIF:Model\""),
        ("header only", canon(b"II\0\0\0\0"), "\"EXIF:Model\""),
        ("short", canon(b"II\0\0"), "\"EXIF:Model\""),
        ("empty", canon(b""), "\"EXIF:Model\""),
    ]);
}

/// The records of Adobe's rearranged CRW information: `count`, then each
/// tag's ID and value.
pub(crate) fn crw(count: u16, tags: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = [&b"II"[..], &count.to_be_bytes()].concat();
    for (tag, value) in tags {
        out.extend(tag.to_be_bytes());
        out.extend((value.len() as u32).to_be_bytes());
        out.extend(*value);
    }
    out
}

#[test]
fn adobe_crw_data_reads_like_perl() {
    let dng = |data: Vec<u8>| adobe("Canon", "Canon EOS 10D", &[record(b"CRW ", &data)]);
    let name: (u16, &[u8]) = (0x080a, b"Canon\0Canon EOS 10D\0");
    let settings: Vec<u8> = u16s(
        &(0..46)
            .map(|i| if i == 0 { 92 } else { i })
            .collect::<Vec<_>>(),
    );
    let all: [(u16, &[u8]); 9] = [
        name,
        (0x0805, b"a description\0\0\0"),
        (0x0805, b"a comment\0\0\0"),
        // (values that were in the directory entry)
        (0x5817, &1_234_567u32.to_le_bytes()),
        (0x580b, &0x0123_4567u32.to_le_bytes()),
        (0x5834, &5u32.to_le_bytes()),
        // (a tag with a table of its own, one without a format, and one
        // ExifTool doesn't know)
        (0x102d, &settings),
        (0x2008, b"\xff\xd8\xff\xd9"),
        (0x1fff, b"1234"),
    ];
    check(&[
        (
            "all",
            dng(crw(9, &all)),
            "\"MakerNotes:FileNumber\": \"123-4567\"",
        ),
        ("none", dng(crw(0, &[])), "\"EXIF:Model\""),
        (
            "empty value",
            dng(crw(1, &[(0x080b, b"")])),
            "\"EXIF:Model\"",
        ),
        ("truncated", dng(crw(3, &[name])), "Truncated CRW notes"),
        (
            "extra",
            dng([crw(1, &[name]), vec![1, 2]].concat()),
            "2 extra bytes at end of CRW notes",
        ),
        (
            "long",
            dng([crw(1, &[]), b"\x08\x0a\xff\xff\xff\xff".to_vec()].concat()),
            "Truncated CRW notes",
        ),
        ("no order", dng(b"XX\0\x01".to_vec()), "\"EXIF:Model\""),
        ("short", dng(b"II\0".to_vec()), "\"EXIF:Model\""),
    ]);
}

#[test]
fn adobe_mrw_data_reads_like_perl() {
    let dng = |data: Vec<u8>| adobe("Minolta Co., Ltd.", "DiMAGE 7i", &[record(b"MRW ", &data)]);
    let sizes: Vec<u8> = [2456u16, 3272, 2448, 3264]
        .iter()
        .flat_map(|n| n.to_be_bytes())
        .collect();
    let prd = [b"27200001", &sizes[..], &[12, 12, 89, 0, 0, 0, 0, 1]].concat();
    let wbg = vec![2, 2, 2, 2, 1, 144, 1, 0, 1, 0, 1, 144];
    let segments = [(b"\0PRD", prd), (b"\0WBG", wbg), (b"\0ABC", vec![1, 2, 3])];
    // (the header of the MRW file is replaced by a byte order and a count)
    let data = [&b"MM\0\x03"[..], &mrw(b"M", None, &segments)[8..]].concat();
    let cut = data[..data.len() - 2].to_vec();
    check(&[
        ("all", dng(data), "\"MakerNotes:SensorHeight\": 2456"),
        ("cut", dng(cut), "MRW format error"),
        ("none", dng(b"MM\0\0".to_vec()), "\"EXIF:Model\""),
    ]);
}

#[test]
fn adobe_raf_data_reads_like_perl() {
    let dng = |data: Vec<u8>| adobe("FUJIFILM", "FinePix S2Pro", &[record(b"RAF ", &data)]);
    let entry = |tag: u16, value: &[u8]| {
        [
            &tag.to_be_bytes(),
            &(value.len() as u16).to_be_bytes(),
            value,
        ]
        .concat()
    };
    let directory = |height: u8, count: u32| {
        [
            count.to_be_bytes().to_vec(),
            entry(0x100, &[0, height, 0, 99]),
            entry(0x110, &[0, 1, 0, 2]),
            entry(0xfff, b"unknown"),
        ]
        .concat()
    };
    let part = |data: &[u8]| [&(data.len() as u32).to_be_bytes(), data].concat();
    let start = [&b"MM"[..], &part(b"RAF table")].concat();
    let two = [
        start.clone(),
        part(&directory(50, 3)),
        part(&directory(60, 3)),
        part(b""),
    ]
    .concat();
    let damaged = [start.clone(), part(&directory(50, 999))].concat();
    check(&[
        ("two", dng(two), "\"RAF:RawImageFullSize\": \"99x50\""),
        ("damaged", dng(damaged), "Possibly corrupt RAF information"),
        ("table only", dng(start), "\"EXIF:Model\""),
        (
            "long",
            dng(b"MM\0\0\0\x02xy\xff\xff\xff\xf0".to_vec()),
            "Possibly corrupt RAF information",
        ),
        ("no order", dng(b"XX\0\0".to_vec()), "Invalid DNG RAF data"),
        ("empty", dng(b"".to_vec()), "Invalid DNG RAF data"),
    ]);
}

// Sony's SR2 directory, whose offsets are from the start of the original file.
#[test]
fn adobe_sr2_data_reads_like_perl() {
    let dng = |data: Vec<u8>| adobe("SONY", "DSLR-A200", &[record(b"SR2 ", &data)]);
    let segments = [(b"\0WBG", vec![2, 2, 2, 2, 1, 144, 1, 0, 1, 0, 1, 144])];
    let private = ifd(2000, &[(0x7250, 1, mrw(b"I", None, &segments))]);
    let sr2 = |order: &[u8; 2]| [&order[..], &2000u32.to_be_bytes(), &private].concat();
    check(&[
        ("block", dng(sr2(b"II")), "\"MakerNotes:WBScale\""),
        ("no order", dng(sr2(b"XX")), "\"EXIF:Model\""),
        ("short", dng(b"II\0\0".to_vec()), "\"EXIF:Model\""),
    ]);
}

/// An IFD as Adobe rearranges it: `count`, then each tag's ID, format, number
/// of values and little-endian value.
fn rearranged_ifd(count: u16, entries: &[(u16, u16, u32, &[u8])]) -> Vec<u8> {
    let mut out = [&b"II"[..], &count.to_be_bytes()].concat();
    for (tag, format, number, value) in entries {
        out.extend(tag.to_be_bytes());
        out.extend(format.to_be_bytes());
        out.extend(number.to_be_bytes());
        out.extend(*value);
    }
    out
}

#[test]
fn adobe_ifds_read_like_perl() {
    let panasonic = |data: Vec<u8>| adobe("Panasonic", "DMC-LX1", &[record(b"Pano", &data)]);
    let kodak = |data: Vec<u8>| adobe("Kodak", "DCS760C", &[record(b"Koda", &data)]);
    let iso: (u16, u16, u32, &[u8]) = (0x17, 3, 1, b"\x64\0");
    let sizes = u16s(&[2000, 3000]);
    let width: (u16, u16, u32, &[u8]) = (2, 3, 2, &sizes);
    check(&[
        (
            "panasonic",
            panasonic(rearranged_ifd(3, &[iso, width, (0xfffe, 7, 3, b"abc")])),
            "\"EXIF:ISO\": 100",
        ),
        (
            "kodak",
            kodak(rearranged_ifd(
                2,
                &[(0, 1, 4, &[1, 2, 3, 4]), (0x3e9, 2, 9, b"file.dcr\0")],
            )),
            "\"MakerNotes:OriginalFileName\": \"file.dcr\"",
        ),
        (
            "truncated",
            panasonic(rearranged_ifd(2, &[iso])),
            "\"EXIF:Model\"",
        ),
        (
            "format",
            panasonic(rearranged_ifd(2, &[iso, (3, 99, 1, b"")])),
            "Unknown format (99) for AdobePano tag 0x3",
        ),
        (
            "padded",
            panasonic([rearranged_ifd(2, &[iso]), vec![0; 12]].concat()),
            "\"EXIF:Model\"",
        ),
        (
            "long",
            panasonic(
                [
                    rearranged_ifd(2, &[iso, (2, 4, 0xffff_ffff, b"")]),
                    vec![0; 8],
                ]
                .concat(),
            ),
            "Truncated AdobePano directory",
        ),
        (
            "no order",
            panasonic(b"XX\0\x01".to_vec()),
            "\"EXIF:Model\"",
        ),
        ("short", panasonic(b"II".to_vec()), "\"EXIF:Model\""),
    ]);
}

// Several records, one that ExifTool doesn't know, and data that ends early.
#[test]
fn adobe_records_read_like_perl() {
    let name = crw(1, &[(0x080a, b"Canon\0Canon EOS 10D\0")]);
    let canon = |records: &[Vec<u8>]| adobe("Canon", "Canon EOS 10D", records);
    let records = [
        record(b"Abcd", b"odd"),
        record(b"CRW ", &name),
        record(b"MakN", &canon_note(b"")),
    ];
    let huge = b"MakN\xff\xff\xff\xf8II".to_vec();
    check(&[
        ("several", canon(&records), "CanonFirmwareVersion"),
        ("none", canon(&[]), "\"EXIF:Model\""),
        (
            "cut",
            canon(&[records[1].clone(), b"MakN".to_vec()]),
            "private data is corrupt",
        ),
        ("huge", canon(&[huge]), "private data is corrupt"),
    ]);
}

#[test]
fn unported_adobe_data_is_unsupported() {
    let dir = Scratch::new();
    let leaf = adobe("Leaf", "Aptus", &[record(b"Leaf", b"MM\0\0")]);
    let cause = unsupported_cause(&dir.write("leaf.dng", &leaf));
    assert!(cause.contains("Leaf"), "{cause}");
    // (`$count` is undef in ProcessAdobeIFD, which prints a warning)
    let entry = record(b"Pano", b"MM\0\x01\0\x17\0\x03");
    let cut = adobe("Panasonic", "DMC-LX1", &[entry]);
    let cause = unsupported_cause(&dir.write("cut.dng", &cut));
    assert!(cause.contains("Adobe IFD entry cut short"), "{cause}");
    // (maker notes as a block)
    let canon = adobe("Canon", "EOS", &[record(b"MakN", &canon_note(b""))]);
    let file = dir.write("block.dng", &canon);
    let file = file.to_str().expect("path").as_bytes();
    let answer = crate::json::exiftool_main(&[b"-j", b"-G", b"-struct", b"-MakerNoteCanon", file]);
    assert!(
        matches!(&answer, Err(crate::perl::PerlError::Unsupported(m)) if m.contains("block")),
        "{answer:?}"
    );
}

/// A compressed block: the size it unpacks to, then the offset of each of its
/// parts and of its end, and `data`.
fn compressed(size: u32, data: &[u8]) -> Vec<u8> {
    let parts = size.div_ceil(65536);
    let header = 4 * (parts + 2);
    let mut out = size.to_be_bytes().to_vec();
    out.extend((0..parts).flat_map(|_| header.to_be_bytes()));
    out.extend((header + data.len() as u32).to_be_bytes());
    out.extend(data);
    out
}

#[test]
fn original_raw_data_reads_like_perl() {
    let dng = |parts: &[&[u8]]| dng_with("Canon", "Canon EOS 10D", 0xc68c, &parts.concat());
    let zero: &[u8] = &[0; 4];
    let image = compressed(100, b"twenty bytes of data");
    let large = compressed(70_000, b"two parts");
    let all: [&[u8]; 8] = [&image, zero, b"CRW ", b"CNON", &large, zero, zero, b"CTG "];
    check(&[
        (
            "all",
            dng(&all),
            "\"DNG:OriginalRawImage\": \"(Binary data 32 bytes",
        ),
        ("zeros", dng(&[&[0; 32]]), "\"EXIF:Model\""),
        ("short", dng(&[zero, zero, b"CR"]), "\"EXIF:Model\""),
        ("cut", dng(&[&image[..20]]), "Bad OriginalRawFileData"),
        (
            "huge",
            dng(&[b"\xff\xff\xff\xff\0\0\0\0"]),
            "Bad OriginalRawFileData",
        ),
    ]);
}

#[test]
fn dng_1_7_tags_read_like_perl() {
    let sequence = [&b"id\0HDR\0frame 1\0"[..], &[0, 0, 0, 2, 0, 0, 0, 3, 1]].concat();
    let range = [&[0, 1, 0, 1][..], &4.5f32.to_be_bytes()].concat();
    let dng = |tag: u16, value: &[u8]| dng_with("Canon", "Canon EOS 10D", tag, value);
    check(&[
        (
            "sequence",
            dng(0xcd44, &sequence),
            "\"DNG:SeqFinal\": \"Yes\"",
        ),
        ("cut", dng(0xcd44, &sequence[..12]), "\"DNG:SeqID\": \"id\""),
        (
            "range",
            dng(0xcd47, &range),
            "\"DNG:DynamicRange\": \"High\"",
        ),
    ]);
}
