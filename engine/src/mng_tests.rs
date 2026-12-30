//! MNG and JNG files, which ProcessPNG reads with MNG.pm's tables, against
//! vendored ExifTool. ExifTool has no test image of either, so the files are
//! made here.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::png_tests::{chunk, png};
use crate::quicktime_tests::{literal, photostructure};
use crate::request_tests::check_every_way;
use crate::samsung_tests;

type Chunk<'a> = (&'a str, &'a [u8]);

const MNG: &[u8] = b"\x8aMNG\r\n\x1a\n";
const JNG: &[u8] = b"\x8bJNG\r\n\x1a\n";

/// An MHDR chunk's data: 64 by 48 pixels, 1000 ticks a second, 3 layers,
/// 2 frames, 500 ticks and a simplicity profile.
fn mhdr() -> Vec<u8> {
    [64u32, 48, 1000, 3, 2, 500, 0x249]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect()
}

/// A JHDR chunk's data: 64 by 48 pixels, then `rest` from the color type on.
fn jhdr(rest: &[u8]) -> Vec<u8> {
    [b"\0\0\0\x40\0\0\0\x30", rest].concat()
}

const JNG_COLOR: &[u8] = &[10, 8, 8, 0, 0, 0, 0, 0];

fn chunks(signature: &[u8], chunks: &[Chunk]) -> Vec<u8> {
    let chunks = chunks.iter().flat_map(|(name, data)| chunk(name, data));
    signature.iter().copied().chain(chunks).collect()
}

/// An MNG with these chunks between its header and its end.
fn mng(middle: &[Chunk]) -> Vec<u8> {
    let mhdr = mhdr();
    let all = [&[("MHDR", &mhdr[..])], middle, &[("MEND", b"")]].concat();
    chunks(MNG, &all)
}

/// A JNG with this header and these chunks before its end.
fn jng(header: &[u8], middle: &[Chunk]) -> Vec<u8> {
    let jhdr = jhdr(header);
    let all = [&[("JHDR", &jhdr[..])], middle, &[("IEND", b"")]].concat();
    chunks(JNG, &all)
}

/// Read each (name, file, expected text) alone and in one session, in both
/// orders, with both requests. ExifTool's answer must have the text.
fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let files: Vec<PathBuf> = cases
        .iter()
        .map(|(name, data, _)| dir.write(name, data))
        .collect();
    let out = check_session(&files, "-all");
    for ((name, _, expected), out) in cases.iter().zip(out.split("}]\n")) {
        assert!(out.contains(expected), "{name}: no {expected} in {out}");
    }
    check_every_way(files.iter().map(|f| literal(f)).collect());
    check_every_way(files.iter().map(|f| photostructure(f)).collect());
}

/// `len` bytes that count up from 1.
fn counting(len: u8) -> Vec<u8> {
    (1..=len).collect()
}

/// Each chunk of MNG::Main, with data for every tag of its table, and a tag
/// that shows it was read.
const EVERY_CHUNK: &[(&str, &[u8], &str)] = &[
    (
        "BACK",
        &[0, 1, 0, 2, 0, 3, 1, 0, 5, 1],
        "\"MNG:MandatoryBackground\": \"Color Mandatory, Image Advisory\"",
    ),
    (
        "BASI",
        &[
            0, 0, 0, 8, 0, 0, 0, 9, 8, 6, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4,
            1,
        ],
        "\"MNG:Interlace\": \"Adam7 Interlace\"",
    ),
    (
        "CLIP",
        &[
            0, 1, 0, 2, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 255, 255, 255, 255,
        ],
        "\"MNG:ClipBoundary\": \"1 2 3 4294967295\"",
    ),
    (
        "CLON",
        &[0, 1, 0, 2, 1, 1, 0, 1, 0, 0, 0, 5, 0, 0, 0, 6],
        "\"MNG:CloneType\": \"Parital\"",
    ),
    (
        "DBYK",
        b"Title\0Comment",
        "\"MNG:DropByKeyword\": \"(Binary data 13 bytes",
    ),
    (
        "DEFI",
        &[
            0, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0, 5, 0, 0, 0, 6,
        ],
        "\"MNG:ClippingBoundary\": \"3 4 5 6\"",
    ),
    (
        "DHDR",
        &[0, 1, 2, 7, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4],
        "\"MNG:BlockLocation\": \"3 4\"",
    ),
    (
        "DISC",
        &[0, 1, 1, 0, 255, 255],
        "\"MNG:DiscardObjects\": \"1 256 65535\"",
    ),
    (
        "DROP",
        b"tEXttIMEgAMA",
        "\"MNG:DropChunks\": \"tEXt tIME gAMA\"",
    ),
    (
        "eXPi",
        b"\0\x07snapshot",
        "\"MNG:SnapshotName\": \"snapshot\"",
    ),
    ("fPRI", &[1, 0, 200], "\"MNG:Priority\": 200"),
    (
        "FRAM",
        b"\x01name\0",
        "\"MNG:Frame\": \"(Binary data 6 bytes",
    ),
    (
        "JHDR",
        &[0, 0, 0, 7, 0, 0, 0, 6, 14, 8, 8, 8, 8, 8, 0, 0],
        "\"MNG:AlphaCompression\": \"JNG 8-bit Grayscale JDAA\"",
    ),
    (
        "LOOP",
        &[1, 0, 0, 0, 5, 6, 0, 0, 0, 1, 0, 0, 0, 9, 0, 0, 0, 3],
        "\"MNG:TerminationCondition\": \"User discretion, cacheable\"",
    ),
    (
        "MAGN",
        &[0, 1, 0, 2, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8, 5],
        "\"MNG:YMethod\": \"Color Closest Pixel and Alpha Linear Interpolation\"",
    ),
    (
        "MOVE",
        &[0, 1, 0, 2, 1, 0, 0, 0, 5, 255, 255, 255, 255],
        "\"MNG:DeltaXY\": \"5 4294967295\"",
    ),
    (
        "nEED",
        b"draft 60",
        "\"MNG:ResourcesNeeded\": \"(Binary data 8 bytes",
    ),
    (
        "ORDR",
        b"gAMA\x01",
        "\"MNG:OrderingRestrictions\": \"(Binary data 5 bytes",
    ),
    (
        "PAST",
        &[
            0, 1, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 3, 2, 4, 1, 0, 0, 0, 4, 0, 0, 0, 5, 1, 0, 0, 0, 6,
            0, 0, 0, 7, 0, 0, 0, 8, 0, 0, 0, 9,
        ],
        "\"MNG:PastClippingBoundary\": \"6 7 8 9\"",
    ),
    (
        "pHYg",
        &[0, 0, 11, 19, 0, 0, 11, 18, 1],
        "\"PNG:PixelsPerUnitX\": 2835",
    ),
    (
        "PPLT",
        &[0, 1, 2, 3, 4, 5],
        "\"MNG:PartialPalette\": \"(Binary data 6 bytes",
    ),
    ("PROM", &[2, 16, 1], "\"MNG:FillMethod\": \"Zero Fill\""),
    (
        "SAVE",
        b"\0\0\0\0\x01",
        "\"MNG:SaveObjects\": \"(Binary data 5 bytes",
    ),
    ("SEEK", b"segment\0more", "\"MNG:SeekPoint\": \"segment\""),
    ("SHOW", &[0, 1, 0, 9, 3], "\"MNG:ShowMode\": 3"),
    (
        "TERM",
        &[3, 2, 0, 0, 0, 5, 127, 255, 255, 255],
        "\"MNG:TerminationAction\": \"Repeat Sequence\"",
    ),
];

#[test]
fn every_mng_chunk_matches_perl() {
    let header = "\"MNG:SimplicityProfile\": \"0x00000249\"".to_owned();
    let mut cases = vec![("header.mng".to_owned(), mng(&[]), header)];
    for &(name, data, expected) in EVERY_CHUNK {
        let file = mng(&[(name, data)]);
        cases.push((format!("{name}.mng"), file, expected.to_owned()));
    }
    // (all of them in one file, twice, so that most tags are duplicates)
    let all: Vec<Chunk> = EVERY_CHUNK
        .iter()
        .map(|&(name, data, _)| (name, data))
        .collect();
    let twice = mng(&[&all[..], &all[..]].concat());
    cases.push(("all.mng".to_owned(), twice, "\"MNG:DropChunks\"".to_owned()));
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, file, expected)| (&name[..], file.clone(), &expected[..]))
        .collect();
    check(&cases);
    // every chunk that MNG::Main names is here
    let table = crate::exiftool::get_tag_table(b"Image::ExifTool::MNG::Main");
    let table = table.expect("MNG::Main is embedded").expect("a table");
    let mut tested: Vec<Vec<u8>> = all
        .iter()
        .map(|(name, _)| name.as_bytes().to_vec())
        .collect();
    tested.push(b"MHDR".to_vec());
    tested.sort();
    assert_eq!(tested, crate::exiftool::tag_table_keys(&table));
}

// Values that aren't in the conversions, no data, and data cut short at every
// length.
#[test]
fn odd_mng_values_match_perl() {
    let mut cases = Vec::new();
    for &(name, data, _) in EVERY_CHUNK {
        let high = vec![0xee; data.len() + 3];
        let zeros = vec![0; data.len()];
        let mut odd: Vec<Chunk> = (0..data.len()).map(|len| (name, &data[..len])).collect();
        odd.push((name, &high));
        odd.push((name, &zeros));
        // (each alone: a file keeps only one value of a tag for the first
        // request)
        for (i, chunk) in odd.into_iter().enumerate() {
            cases.push((format!("{name}{i}.mng"), mng(&[chunk])));
        }
    }
    let mhdr = mhdr();
    for len in 0..mhdr.len() {
        let file = chunks(MNG, &[("MHDR", &mhdr[..len]), ("MEND", b"")]);
        cases.push((format!("MHDR{len}.mng"), file));
    }
    let odd_text: [Chunk; 6] = [
        // (`.` doesn't match a newline)
        ("DROP", b"tE\nttIMEgAMAx"),
        ("DROP", b"\xff\xfe\xfd\xfctIME"),
        ("SEEK", b"caf\xe9"),
        ("SEEK", b"a\nb\0c"),
        ("SEEK", b"0"),
        ("eXPi", b"\0\x07caf\xe9\0more"),
    ];
    for (i, chunk) in odd_text.into_iter().enumerate() {
        cases.push((format!("text{i}.mng"), mng(&[chunk])));
    }
    let dir = Scratch::new();
    let files: Vec<PathBuf> = cases
        .iter()
        .map(|(name, data)| dir.write(name, data))
        .collect();
    for request in [literal, photostructure] {
        let commands: Vec<_> = files.iter().map(|f| request(f)).collect();
        check_commands(&commands);
    }
}

// An MNG holds whole PNG and JNG images, without their signatures.
#[test]
fn images_inside_an_mng_match_perl() {
    let ihdr = [0, 0, 0, 3, 0, 0, 0, 2, 8, 3, 0, 0, 0];
    let jhdr = jhdr(JNG_COLOR);
    let image: Vec<Chunk> = vec![
        ("IHDR", &ihdr),
        ("PLTE", &[1, 2, 3]),
        ("tRNS", &[0, 1]),
        ("IDAT", b"data"),
        ("tEXt", b"Title\0first"),
        ("IEND", b""),
        ("JHDR", &jhdr),
        ("JDAT", b"\xff\xd8\xff\xd9"),
        ("IEND", b""),
        ("IHDR", &ihdr),
        ("IDAT", b"data"),
        ("IEND", b""),
    ];
    // (BASI sets the color type that the next tRNS is read with)
    let basis = |color_type: u8| {
        let basi = [0, 0, 0, 8, 0, 0, 0, 9, 8, color_type, 0, 0, 0];
        mng(&[("BASI", &basi), ("tRNS", &[0, 1])])
    };
    check(&[
        ("images.mng", mng(&image), "Text/EXIF chunk(s) found after"),
        (
            "text.mng",
            mng(&[("tEXt", b"Title\0a"), ("iTXt", b"my key\0\0\0fr\0\0b")]),
            "\"PNG:Title\": \"a\"",
        ),
        (
            "exif.mng",
            mng(&[(
                "exif",
                b"II*\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x02\0\0\0A\0\0\0\0\0\0\0",
            )]),
            "exif chunk should be eXIf",
        ),
        ("palette.mng", basis(3), "\"PNG:Transparency\": \"0 1\""),
        ("gray.mng", basis(0), "\"PNG:Transparency\": 1"),
        // (unknown chunks, and a PNG header first)
        (
            "unknown.mng",
            mng(&[
                ("ENDL", b"\0"),
                ("IJNG", b""),
                ("IPNG", b""),
                ("abCD", b"x"),
            ]),
            "\"MNG:NominalFrameCount\"",
        ),
    ]);
}

#[test]
fn jng_files_match_perl() {
    let jpeg = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0\xff\xd9";
    let data: &[Chunk] = &[("JDAT", jpeg), ("JSEP", b""), ("JDAT", jpeg)];
    let alpha: &[Chunk] = &[("JDAT", jpeg), ("JDAA", jpeg), ("IDAT", b"data")];
    let hdr =
        |color_type, interlace, alpha_method| [color_type, 8, 8, interlace, 8, alpha_method, 0, 0];
    let short = jhdr(&[8]);
    check(&[
        (
            "color.jng",
            jng(JNG_COLOR, data),
            "\"MNG:Compression\": \"Huffman-coded baseline JPEG\"",
        ),
        (
            "alpha.jng",
            jng(&hdr(14, 8, 8), alpha),
            "\"MNG:ColorType\": \"Color Alpha\"",
        ),
        (
            "gray.jng",
            jng(&hdr(12, 0, 0), alpha),
            "\"MNG:AlphaCompression\": \"MNG Grayscale IDAT\"",
        ),
        (
            "values.jng",
            jng(&[9; 8], data),
            "\"MNG:ColorType\": \"Unknown (9)\"",
        ),
        (
            "short.jng",
            chunks(JNG, &[("JHDR", &short), ("JDAT", jpeg), ("IEND", b"")]),
            "\"MNG:ColorType\": \"Gray\"",
        ),
        (
            "text.jng",
            jng(JNG_COLOR, &[("JDAT", jpeg), ("tEXt", b"Title\0a")]),
            "Text/EXIF chunk(s) found after JNG JDAT",
        ),
        ("no_data.jng", jng(JNG_COLOR, &[]), "\"MNG:BitDepth\": 8"),
        // (MNG chunks are read in a JNG too)
        (
            "mng_chunk.jng",
            jng(JNG_COLOR, &[("SHOW", &[0, 1, 0, 2, 0])]),
            "\"MNG:LastObject\": 2",
        ),
        // (the end chunk of the other type is passed over)
        (
            "mend.jng",
            jng(JNG_COLOR, &[("MEND", b"")]),
            "\"MNG:BitDepth\": 8",
        ),
    ]);
}

// ProcessPNG's loop with another signature, header chunk and end chunk.
#[test]
fn broken_mng_and_jng_files_match_perl() {
    let whole = mng(&[("SHOW", &[0, 1])]);
    let sized = |len: u32| {
        let mut file = mng(&[]);
        file.truncate(file.len() - 12);
        [&file[..], &len.to_be_bytes(), b"SHOW\0\x01"].concat()
    };
    let after = |data: &[u8]| [&whole[..], data].concat();
    let samsung = samsung_tests::trailer(&[(0x0aa1, "MCC_Data", b"310")]);
    let jhdr = jhdr(JNG_COLOR);
    let mhdr = mhdr();
    let mut cut: Vec<(String, Vec<u8>)> = (8..whole.len())
        .map(|len| (format!("cut{len}.mng"), whole[..len].to_vec()))
        .collect();
    let jng_file = jng(JNG_COLOR, &[("JDAT", b"data")]);
    cut.extend((8..jng_file.len()).map(|len| (format!("cut{len}.jng"), jng_file[..len].to_vec())));
    let dir = Scratch::new();
    let files: Vec<PathBuf> = cut
        .iter()
        .map(|(name, data)| dir.write(name, data))
        .collect();
    for request in [literal, photostructure] {
        check_commands(&files.iter().map(|f| request(f)).collect::<Vec<_>>());
    }
    check(&[
        (
            "png_header.mng",
            chunks(MNG, &[("IHDR", &[0; 13]), ("MHDR", &mhdr), ("MEND", b"")]),
            "MNG image did not start with MHDR",
        ),
        (
            "apple.mng",
            chunks(MNG, &[("CgBI", b""), ("MHDR", &mhdr), ("MEND", b"")]),
            "MNG image did not start with MHDR",
        ),
        (
            "mng_header.jng",
            chunks(JNG, &[("MHDR", &mhdr), ("IEND", b"")]),
            "JNG image did not start with JHDR",
        ),
        (
            "empty.mng",
            chunks(MNG, &[("MEND", b"")]),
            "did not start with MHDR",
        ),
        ("long.mng", sized(1000), "Corrupted MNG image"),
        ("longest.mng", sized(0x7fff_ffff), "Corrupted MNG image"),
        ("invalid.mng", sized(0x8000_0000), "Invalid MNG chunk size"),
        ("largest.mng", sized(u32::MAX), "Invalid MNG chunk size"),
        (
            "tail.mng",
            after(b"abc"),
            "Trailer data after MNG MEND chunk",
        ),
        (
            "trailer.mng",
            after(b"abcdefghijkl"),
            "Trailer data after MNG",
        ),
        (
            "chunks.mng",
            after(&chunk("SHOW", &[0, 7])),
            "\"MNG:FirstObject\": 7",
        ),
        ("samsung.mng", after(&samsung), "\"MakerNotes:MCCData\""),
        (
            "trailer.jng",
            [&jng_file[..], b"abcdefghijkl"].concat(),
            "Trailer data after JNG IEND chunk",
        ),
        (
            "header_twice.jng",
            chunks(JNG, &[("JHDR", &jhdr), ("JHDR", &jhdr), ("IEND", b"")]),
            "\"MNG:BitDepth\": 8",
        ),
        // the extension is one of the three types, but not the file's
        ("mng.png", whole.clone(), "\"File:FileType\": \"MNG\""),
        ("jng.mng", jng_file.clone(), "\"File:FileType\": \"JNG\""),
        ("png.mng", png(2, &[]), "\"File:FileType\": \"MNG\""),
        ("mng.jpg", whole.clone(), "\"File:FileType\": \"MNG\""),
        ("mng", whole.clone(), "\"File:FileType\": \"MNG\""),
        // (an MNG chunk in a PNG isn't read)
        (
            "chunk.png",
            png(2, &[("SHOW", vec![0, 1])]),
            "\"File:FileType\": \"PNG\"",
        ),
        (
            "bad_signature.mng",
            [b"\x8aMNG\n\x1a\n\0", &whole[8..]].concat(),
            "\"File format error\"",
        ),
    ]);
}

// ImageDataHash adds up the chunks of all three data types.
#[test]
fn image_data_hash_matches_perl() {
    let big = counting(200).repeat(400);
    let images: &[Chunk] = &[
        ("IDAT", &big),
        ("JDAT", b"jpeg"),
        ("SHOW", &[0, 1]),
        ("JDAA", b"alpha"),
        ("IDAT", b""),
    ];
    let whole = mng(images);
    let dir = Scratch::new();
    let files = [
        dir.write("images.mng", &whole),
        dir.write("images.jng", &jng(JNG_COLOR, images)),
        dir.write("none.mng", &mng(&[])),
        dir.write("cut.mng", &whole[..20_000]),
        dir.write("no_crc.mng", &whole[..whole.len() - 14]),
    ];
    let commands: Vec<_> = files.iter().map(|f| photostructure(f)).collect();
    let out = check_commands(&commands);
    assert_eq!(out.matches("\"File:ImageDataHash\": ").count(), 4, "{out}");
    assert!(out.contains("Truncated data"), "{out}");
}

// The compressed chunks that stop a PNG stop these too.
#[test]
fn compressed_chunks_are_unsupported() {
    let dir = Scratch::new();
    let file = dir.write("a.mng", &mng(&[("zTXt", b"Title\0\0abc")]));
    assert_eq!(unsupported_cause(&file), "compressed PNG chunk");
    let file = dir.write("b.jng", &jng(JNG_COLOR, &[("iCCP", b"name\0\0abc")]));
    assert_eq!(unsupported_cause(&file), "compressed PNG chunk");
}
