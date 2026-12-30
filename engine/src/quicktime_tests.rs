//! QuickTime.pm ports against vendored ExifTool: whole reads of synthetic
//! files through the `exiftool` script, several files in one session, with
//! `-j -struct -G -all` and with PhotoStructure's request.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::perl::PerlError;
use crate::sony_tests::ifd;

/// An atom: its size, its tag and `data`.
pub(crate) fn atom(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [&(data.len() as u32 + 8).to_be_bytes()[..], tag, data].concat()
}

/// An atom whose data starts with a version and three bytes of flags.
pub(crate) fn full(tag: &[u8; 4], version_flags: u32, data: &[u8]) -> Vec<u8> {
    atom(tag, &[&version_flags.to_be_bytes()[..], data].concat())
}

pub(crate) fn be16(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

pub(crate) fn be32(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// The file type atom: 24 bytes.
pub(crate) fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
    atom(b"ftyp", &[&brand[..], b"\0\0\0\0mif1", brand].concat())
}

/// Where the data of an `mdat` right after [`ftyp`] starts.
pub(crate) const MDAT: u32 = 32;

/// An item information entry, version 2.
fn infe(id: u16, type_: &[u8; 4], rest: &[u8]) -> Vec<u8> {
    infe_protected(id, 0, type_, rest)
}

fn infe_protected(id: u16, protection: u16, type_: &[u8; 4], rest: &[u8]) -> Vec<u8> {
    let data = [&be16(&[id, protection])[..], type_, rest].concat();
    full(b"infe", 0x0200_0000, &data)
}

/// Where an item is: ID, construction method, data reference, base offset,
/// and the offset and length of each extent.
type Location<'a> = (u16, u16, u16, u32, &'a [(u32, u32)]);

/// An item location box, version 1, with 4-byte offsets, lengths and bases.
fn iloc(items: &[Location]) -> Vec<u8> {
    let mut data = be16(&[0x4440, items.len() as u16]);
    for (id, method, reference, base, extents) in items {
        data.extend(be16(&[*id, *method, *reference]));
        data.extend(be32(&[*base]));
        data.extend(be16(&[extents.len() as u16]));
        for (offset, length) in *extents {
            data.extend(be32(&[*offset, *length]));
        }
    }
    full(b"iloc", 0x0100_0000, &data)
}

fn iinf(entries: &[Vec<u8>]) -> Vec<u8> {
    let count = be16(&[entries.len() as u16]);
    full(b"iinf", 0, &[&count[..], &entries.concat()].concat())
}

fn pitm(id: u16) -> Vec<u8> {
    full(b"pitm", 0, &be16(&[id]))
}

/// An item reference of an `iref` box: from one item to others.
fn reference(tag: &[u8; 4], from: u16, to: &[u16]) -> Vec<u8> {
    atom(tag, &be16(&[&[from, to.len() as u16][..], to].concat()))
}

fn iref(references: &[Vec<u8>]) -> Vec<u8> {
    full(b"iref", 0, &references.concat())
}

/// The properties and which items have them: each item's property indices.
fn iprp(properties: &[Vec<u8>], items: &[(u16, &[u8])]) -> Vec<u8> {
    let mut data = be32(&[items.len() as u32]);
    for (id, indices) in items {
        data.extend(be16(&[*id]));
        data.push(indices.len() as u8);
        data.extend_from_slice(indices);
    }
    let ipma = full(b"ipma", 0, &data);
    let ipco = atom(b"ipco", &properties.concat());
    atom(b"iprp", &[ipco, ipma].concat())
}

pub(crate) fn hdlr(type_: &[u8; 4], description: &[u8]) -> Vec<u8> {
    let data = [b"\0\0\0\0", &type_[..], &[0; 12], description].concat();
    full(b"hdlr", 0, &data)
}

fn meta(boxes: &[Vec<u8>]) -> Vec<u8> {
    full(b"meta", 0, &[hdlr(b"pict", b"\0"), boxes.concat()].concat())
}

/// A HEIC file whose `mdat` comes before its `meta`.
fn heic(mdat: &[u8], boxes: &[Vec<u8>]) -> Vec<u8> {
    [ftyp(b"heic"), atom(b"mdat", mdat), meta(boxes)].concat()
}

/// The data of an Exif item: the size of the header, `header`, and a TIFF
/// with this Software tag.
fn exif(header: &[u8], software: &[u8]) -> Vec<u8> {
    let size = (header.len() as u32).to_be_bytes();
    [&size[..], header, &tiff(software)].concat()
}

fn tiff(software: &[u8]) -> Vec<u8> {
    [
        &b"II\x2a\0\x08\0\0\0"[..],
        &ifd(8, &[(0x131, 2, software.to_vec())]),
    ]
    .concat()
}

fn xmp(title: &str) -> Vec<u8> {
    format!(
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
         xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
         rdf:about='' xmlns:photoshop='http://ns.adobe.com/photoshop/1.0/' \
         photoshop:Headline='{title}'/></rdf:RDF></x:xmpmeta>"
    )
    .into_bytes()
}

/// `-j -struct -G -all FILE`
pub(crate) fn literal(file: &Path) -> Vec<String> {
    ["-j", "-struct", "-G", "-all", file.to_str().expect("path")]
        .map(String::from)
        .into()
}

/// PhotoStructure's request, which reads videos without `-fast`.
pub(crate) fn photostructure(file: &Path) -> Vec<String> {
    let requests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/milestone1/requests.json");
    let requests = std::fs::read(requests).expect("requests.json");
    let requests: Value = serde_json::from_slice(&requests).expect("JSON");
    let video = file.extension().is_some_and(|e| e == "mov" || e == "mp4");
    let file = file.to_str().expect("path");
    let argv = requests["photostructure_argv"].as_array().expect("argv");
    argv.iter()
        .map(|a| a.as_str().expect("text"))
        .filter(|&a| !(video && a == "-fast"))
        .map(|a| if a == "{file}" { file } else { a }.to_owned())
        .collect()
}

fn write_all(scratch: &Scratch, files: &[(&str, Vec<u8>)]) -> Vec<PathBuf> {
    files
        .iter()
        .map(|(name, data)| scratch.write(name, data))
        .collect()
}

/// Read each file in one session, in order, with each request. Returns
/// ExifTool's output for the literal one and for PhotoStructure's.
pub(crate) fn check(files: &[(&str, Vec<u8>)]) -> (String, String) {
    let scratch = Scratch::new();
    let paths = write_all(&scratch, files);
    let run = |request: fn(&Path) -> Vec<String>| {
        check_commands(&paths.iter().map(|p| request(p)).collect::<Vec<_>>())
    };
    (run(literal), run(photostructure))
}

/// [`check`] with the literal request only, for files with a position, which
/// PhotoStructure's request looks up in Geolocation.dat.
pub(crate) fn check_literal(files: &[(&str, Vec<u8>)]) -> String {
    let scratch = Scratch::new();
    let paths = write_all(&scratch, files);
    check_commands(&paths.iter().map(|p| literal(p)).collect::<Vec<_>>())
}

pub(crate) fn assert_has(output: &str, expected: &[&str]) {
    for text in expected {
        assert!(output.contains(text), "no {text} in {output}");
    }
}

/// Why the engine doesn't answer `command`.
fn unsupported(command: &[String]) -> String {
    let argv: Vec<&[u8]> = command.iter().map(|a| a.as_bytes()).collect();
    match crate::json::exiftool_main(&argv) {
        Err(PerlError::Unsupported(why)) => why,
        other => panic!("{command:?}: {other:?}"),
    }
}

pub(crate) fn check_unsupported(files: &[(&str, Vec<u8>, &str)]) {
    let scratch = Scratch::new();
    for (name, data, why) in files {
        let path = scratch.write(name, data);
        assert_eq!(unsupported(&literal(&path)), *why, "{name}");
    }
}

/// A JPEG preview's header: SOF0 at offset 556 with this height and width.
fn preview(height: u16, width: u16) -> Vec<u8> {
    let mut jpeg = vec![0; 556];
    jpeg[..4].copy_from_slice(b"\xff\xd8\xff\xdb");
    jpeg.extend(b"\xff\xc0\0\x11\x08");
    jpeg.extend(be16(&[height, width]));
    jpeg
}

/// An item: type and what follows it in the item information, construction
/// method, and data.
type Item<'a> = (&'a [u8; 4], &'a [u8], u16, Vec<u8>);

/// A HEIC file with these items. Data of construction method 1 goes in
/// `idat`, and the rest in `mdat`.
fn heic_items(items: &[Item]) -> Vec<u8> {
    let (mut mdat, mut idat) = (Vec::new(), b"\0\x01\0\x02\0\x40\0\x20".to_vec());
    let (mut entries, mut extents) = (Vec::new(), Vec::new());
    for (i, (type_, rest, method, data)) in items.iter().enumerate() {
        entries.push(infe(i as u16 + 1, type_, rest));
        let (out, start) = if *method == 1 {
            (&mut idat, 0)
        } else {
            (&mut mdat, MDAT)
        };
        extents.push([(start + out.len() as u32, data.len() as u32)]);
        out.extend(data);
    }
    let locations: Vec<Location> = items
        .iter()
        .zip(&extents)
        .enumerate()
        .map(|(i, (item, extent))| (i as u16 + 1, item.2, 0, 0, &extent[..]))
        .collect();
    let boxes = [
        pitm(1),
        iinf(&entries),
        atom(b"idat", &idat),
        iloc(&locations),
    ];
    heic(&mdat, &boxes)
}

const MIME_XMP: &[u8] = b"name\0application/rdf+xml\0";

#[test]
fn exiftools_heic_image_matches_perl() {
    let image = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../third-party/exiftool/t/images/QuickTime.heic");
    check_commands(&[literal(&image), photostructure(&image)]);
}

// Items in mdat (construction method 0) and in idat (1), with each header an
// Exif item can have.
#[test]
fn items_match_perl() {
    let plist = b"bplist00\xd1\x01\x02SkeyUvalue\x08\x0b\x0f\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x15";
    let (literal, _) = check(&[
        (
            "methods.heic",
            heic_items(&[
                (b"Exif", b"\0", 0, exif(b"Exif\0\0", b"in mdat\0")),
                (b"mime", MIME_XMP, 1, xmp("in idat")),
            ]),
        ),
        (
            "swapped.heic",
            heic_items(&[
                (b"Exif", b"\0", 1, exif(b"", b"in idat\0")),
                (b"mime", MIME_XMP, 0, xmp("in mdat")),
            ]),
        ),
        (
            "bare.heic",
            heic_items(&[(b"Exif", b"\0", 0, tiff(b"no header\0"))]),
        ),
        (
            "no_size.heic",
            heic_items(&[(
                b"Exif",
                b"\0",
                0,
                [&b"Exif\0\0"[..], &tiff(b"no size\0")].concat(),
            )]),
        ),
        (
            "long.heic",
            heic_items(&[(b"Exif", b"\0", 0, be32(&[100, 0]))]),
        ),
        (
            "exact.heic",
            heic_items(&[(b"Exif", b"\0", 0, be32(&[4, 0]))]),
        ),
        (
            "short.heic",
            heic_items(&[(b"Exif", b"\0", 0, b"MM\0".to_vec())]),
        ),
        ("empty.heic", heic_items(&[(b"Exif", b"\0", 0, Vec::new())])),
        (
            "plist.heic",
            heic_items(&[
                (b"uri ", b"\0", 0, plist.to_vec()),
                (b"uri ", b"\0", 0, b"text".to_vec()),
            ]),
        ),
        (
            "previews.heic",
            heic_items(&[
                (b"jpeg", b"\0", 0, preview(120, 160)),
                (b"jpeg", b"\0", 1, preview(1920, 1280)),
                (b"jpeg", b"\0", 0, preview(480, 640)),
                (b"jpeg", b"\0", 0, preview(120, 160)[..564].to_vec()),
            ]),
        ),
    ]);
    assert_has(
        &literal,
        &[
            "\"EXIF:Software\": \"in mdat\"",
            "\"XMP:Headline\": \"in idat\"",
            "\"EXIF:Software\": \"in idat\"",
            "\"EXIF:Software\": \"no header\"",
            "\"EXIF:Software\": \"no size\"",
            "\"ExifTool:Warning\": \"Invalid EXIF header\"",
            "\"PLIST:Key\": \"value\"",
            "\"QuickTime:MetaImageSize\": \"64x32",
            "ThumbnailImage\": \"(Binary data 565 bytes",
            "OtherImage\": \"(Binary data 565 bytes",
            "PreviewImage\": \"(Binary data 564 bytes",
        ],
    );
}

// Items the engine can't find or read: construction method 2, method 1
// without an idat, another file, protected, gzipped, without extents, without
// a location, and with a location but no type.
#[test]
fn unreadable_items_match_perl() {
    let data = exif(b"", b"text\0");
    let n = data.len() as u32;
    let gzip = b"\0application/rdf+xml\0gzip\0";
    let one = |entries: &[Vec<u8>], locations: &[Location]| {
        heic(&data, &[pitm(1), iinf(entries), iloc(locations)])
    };
    let exif_item = &[infe(1, b"Exif", b"\0")];
    let at: &[(u32, u32)] = &[(MDAT, n)];
    let (literal, _) = check(&[
        ("method2.heic", one(exif_item, &[(1, 2, 0, 0, at)])),
        ("no_idat.heic", one(exif_item, &[(1, 1, 0, 0, at)])),
        ("other_file.heic", one(exif_item, &[(1, 0, 1, 0, at)])),
        (
            "protected.heic",
            one(&[infe_protected(1, 1, b"Exif", b"\0")], &[(1, 0, 0, 0, at)]),
        ),
        (
            "gzip.heic",
            one(&[infe(1, b"mime", gzip)], &[(1, 0, 0, 0, at)]),
        ),
        (
            "gzip_other_file.heic",
            one(&[infe(1, b"mime", gzip)], &[(1, 2, 1, 0, at)]),
        ),
        ("no_extents.heic", one(exif_item, &[(1, 0, 0, 0, &[])])),
        ("no_location.heic", one(exif_item, &[])),
        (
            "undefined.heic",
            one(
                exif_item,
                &[(1, 0, 0, 0, at), (7, 0, 0, 0, at), (9, 2, 0, 0, at)],
            ),
        ),
        (
            "unknown_type.heic",
            one(&[infe(1, b"abcd", b"\0")], &[(1, 2, 0, 0, at)]),
        ),
        ("base.heic", one(exif_item, &[(1, 0, 0, MDAT, &[(0, n)])])),
    ]);
    assert_has(
        &literal,
        &[
            "Can't currently extract Exif with construction method 2",
            "No 'idat' for Exif object with construction method 1",
            "Can't currently decode protected Exif metadata",
            "Can't currently decode gzip encoded application/rdf+xml metadata",
            "No Extents for Exif item",
        ],
    );
    assert_eq!(literal.matches("\"EXIF:Software\": \"text\"").count(), 2);
}

/// The ImageDataHash in each file's output, in order.
fn hashes(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter_map(|l| l.trim().strip_prefix("\"File:ImageDataHash\": "))
        .collect()
}

// The image data hash of av01, hvc1 and other items, over several extents,
// overlapping ones, more than one 64 KB block, ends past the end of the file,
// and data in idat. Exif items aren't image data.
#[test]
fn image_data_hash_matches_perl() {
    let mdat: Vec<u8> = (0..150_000u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let end = MDAT + mdat.len() as u32;
    let file = |type_: &[u8; 4], extents: &[(u32, u32)]| {
        let boxes = [
            pitm(1),
            iinf(&[infe(1, type_, b"\0")]),
            iloc(&[(1, 0, 0, 0, extents)]),
        ];
        heic(&mdat, &boxes)
    };
    let two = heic(
        &mdat,
        &[
            iinf(&[infe(1, b"hvc1", b"\0"), infe(2, b"hvc1", b"\0")]),
            iloc(&[(2, 0, 0, MDAT, &[(0, 10)]), (1, 0, 0, MDAT, &[(10, 10)])]),
        ],
    );
    let (_, requested) = check(&[
        ("one.heic", file(b"hvc1", &[(MDAT, 100)])),
        ("blocks.heic", file(b"hvc1", &[(MDAT, 140_000)])),
        ("block.heic", file(b"hvc1", &[(MDAT, 65536)])),
        (
            "several.heic",
            file(b"av01", &[(MDAT + 90, 70_000), (MDAT, 5), (MDAT + 9, 0)]),
        ),
        (
            "overlapping.heic",
            file(b"av01", &[(MDAT, 100), (MDAT + 50, 100), (MDAT, 100)]),
        ),
        ("past_end.heic", file(b"hvc1", &[(MDAT, 100_000_000)])),
        (
            "past_end_then_more.heic",
            file(b"hvc1", &[(end - 5, 70_000), (MDAT, 5)]),
        ),
        (
            "after_end.heic",
            file(b"hvc1", &[(100_000_000, 5), (MDAT, 5)]),
        ),
        (
            "in_idat.heic",
            heic_items(&[(b"hvc1", b"\0", 1, vec![7; 100])]),
        ),
        ("two_items.heic", two),
        (
            "not_image_data.heic",
            heic_items(&[(b"Exif", b"\0", 0, exif(b"", b"x\0"))]),
        ),
    ]);
    // (without image data there is no hash)
    assert_eq!(hashes(&requested).len(), 10, "{requested}");
    assert_has(&requested, &["Error reading hvc1 image data"]);
}

// Item location versions and field sizes, and a box that ends early.
#[test]
fn item_locations_match_perl() {
    let data = exif(b"", b"text\0");
    let n = data.len() as u32;
    let file = |iloc: Vec<u8>| {
        heic(
            &data,
            &[
                pitm(1),
                iinf(&[infe(1, b"Exif", b"\0"), infe(2, b"hvc1", b"\0")]),
                iloc,
            ],
        )
    };
    let v0 = |sizes: u16, item: &[u8]| {
        let head = be16(&[sizes, 1, 1, 0]);
        full(b"iloc", 0, &[&head[..], item].concat())
    };
    let version0 = v0(0x4400, &[be16(&[1]), be32(&[MDAT, n])].concat());
    let wide = v0(
        0x8880,
        &[be32(&[0, MDAT]), be16(&[1]), be32(&[0, 0]), be32(&[0, n])].concat(),
    );
    // (no size for the lengths, and then for the offsets)
    let no_length = v0(0x4000, &[be16(&[1]), be32(&[MDAT])].concat());
    let no_offset = v0(0x0440, &[be32(&[MDAT]), be16(&[1]), be32(&[n])].concat());
    let odd_length = v0(
        0x4200,
        &[be16(&[1]), be32(&[MDAT]), be16(&[n as u16])].concat(),
    );
    let odd_base = v0(0x4420, &[be16(&[7]), be16(&[1]), be32(&[MDAT, n])].concat());
    let version2 = full(
        b"iloc",
        0x0200_0000,
        &[
            be16(&[0x4444]),
            be32(&[1, 1]),
            be16(&[0, 0]),
            be32(&[0]),
            be16(&[1]),
            be32(&[1, MDAT, n]),
        ]
        .concat(),
    );
    let version3 = full(
        b"iloc",
        0x0300_0000,
        &[
            be16(&[0x4400]),
            be32(&[1, 1]),
            be16(&[0, 1]),
            be32(&[MDAT, n]),
        ]
        .concat(),
    );
    let mut files = vec![
        ("version0.heic", file(version0.clone())),
        ("wide.heic", file(wide)),
        ("no_length.heic", file(no_length)),
        ("no_offset.heic", file(no_offset)),
        ("odd_length.heic", file(odd_length)),
        ("odd_base.heic", file(odd_base)),
        ("version2.heic", file(version2.clone())),
        ("version3.heic", file(version3)),
    ];
    let names: Vec<String> = (0..60).map(|i| format!("cut{i}.heic")).collect();
    let mut cuts = [&version0, &version2]
        .iter()
        .flat_map(|b| (12..b.len()).map(|end| atom(b"iloc", &b[8..end])))
        .collect::<Vec<_>>();
    assert!(cuts.len() <= names.len());
    files.extend(
        names
            .iter()
            .zip(cuts.drain(..))
            .map(|(n, b)| (&n[..], file(b))),
    );
    let (literal, _) = check(&files);
    assert_eq!(literal.matches("\"EXIF:Software\": \"text\"").count(), 6);
    // an offset of 2 bytes leaves the extent without one, and Perl warns
    let odd_offset = v0(0x2400, &[be16(&[1, MDAT as u16]), be32(&[n])].concat());
    check_unsupported(&[(
        "odd_offset.heic",
        file(odd_offset),
        "item extent without an offset (a warning on stderr)",
    )]);
}

// Item information entries of each version, out of order, and cut short.
#[test]
fn item_information_matches_perl() {
    let data = [exif(b"", b"text\0"), xmp("title")].concat();
    let exif_len = exif(b"", b"text\0").len() as u32;
    let file = |iinf: Vec<u8>| {
        let extents: &[(u32, u32)] = &[(MDAT, exif_len)];
        let rest: &[(u32, u32)] = &[(MDAT + exif_len, data.len() as u32 - exif_len)];
        heic(
            &data,
            &[iinf, iloc(&[(1, 0, 0, 0, extents), (2, 0, 0, 0, rest)])],
        )
    };
    let v0 = |id: u16, text: &[u8]| full(b"infe", 0, &[&be16(&[id, 0])[..], text].concat());
    let v3 = full(
        b"infe",
        0x0300_0000,
        &[&be32(&[1])[..], &be16(&[0]), b"Exif\0"].concat(),
    );
    let long_count = full(
        b"iinf",
        0x0100_0000,
        &[&be32(&[1])[..], &infe(1, b"Exif", b"\0")].concat(),
    );
    let mut files = vec![
        ("version0.heic", file(iinf(&[v0(2, MIME_XMP)]))),
        ("no_text.heic", file(iinf(&[v0(2, b"")]))),
        (
            "unended.heic",
            file(iinf(&[v0(2, b"name\0application/rdf+xml")])),
        ),
        ("version3.heic", file(iinf(&[v3]))),
        ("long_count.heic", file(long_count)),
        (
            "out_of_order.heic",
            file(iinf(&[infe(2, b"mime", MIME_XMP), infe(1, b"Exif", b"\0")])),
        ),
        (
            "repeated.heic",
            file(iinf(&[infe(1, b"abcd", b"\0"), infe(1, b"Exif", b"\0")])),
        ),
        (
            "uri.heic",
            file(iinf(&[infe(1, b"uri ", b"name\0urn:x\0")])),
        ),
    ];
    let whole = infe(1, b"Exif", b"\0");
    let names: Vec<String> = (8..whole.len()).map(|i| format!("cut{i}.heic")).collect();
    for (name, end) in names.iter().zip(8..) {
        files.push((name, file(iinf(&[atom(b"infe", &whole[8..end])]))));
    }
    let (literal, _) = check(&files);
    assert_has(
        &literal,
        &[
            "\"XMP:Headline\": \"title\"",
            "\"EXIF:Software\": \"text\"",
            "Item info entries are out of order",
        ],
    );
    let v4 = full(b"infe", 0x0400_0000, &[0; 12]);
    check_unsupported(&[(
        "version4.heic",
        file(iinf(&[v4])),
        "item information entry version 4 (a warning on stderr)",
    )]);
}

fn ispe(width: u32, height: u32) -> Vec<u8> {
    full(b"ispe", 0, &be32(&[width, height]))
}

// Item properties: which document a property belongs to depends on the items
// that have it, and on what the items refer to.
#[test]
fn item_properties_match_perl() {
    let properties = [
        ispe(64, 32),
        ispe(8, 4),
        full(b"pixi", 0, b"\x03\x08\x08\x08"),
        atom(b"irot", b"\x01"),
        atom(b"imir", b"\x01"),
        full(b"auxC", 0, b"urn:mpeg:hevc:2015:auxid:1\0\x01"),
        atom(b"colr", b"nclx\0\x01\0\x0d\0\x06\x80"),
        atom(b"pasp", &be32(&[1, 2])),
        full(b"rloc", 0, &be32(&[5, 6])),
        atom(b"clap", &be32(&[4, 1, 6, 2, 0, 1, 1, 3])),
        atom(b"clli", &be16(&[1000, 400])),
        full(b"ispe", 1, &be32(&[1, 2])),
        full(b"ispe", 0, &be32(&[1])),
        atom(b"abcd", b"unknown"),
    ];
    let all: Vec<u8> = (1..=properties.len() as u8).collect();
    let entries = |n: u16| iinf(&(1..=n).map(|i| infe(i, b"hvc1", b"\0")).collect::<Vec<_>>());
    let file = |references: &[Vec<u8>], items: &[(u16, &[u8])]| {
        let boxes = [
            pitm(1),
            entries(4),
            iref(references),
            iprp(&properties, items),
        ];
        heic(b"", &boxes)
    };
    let (some, rest) = all.split_at(2);
    let essential: Vec<u8> = all.iter().map(|i| i | 0x80).collect();
    let (literal, _) = check(&[
        ("primary.heic", file(&[], &[(1, &all)])),
        ("essential.heic", file(&[], &[(1, &essential)])),
        ("other.heic", file(&[], &[(2, &all)])),
        ("nobody.heic", file(&[], &[])),
        ("shared.heic", file(&[], &[(1, &all), (3, &all)])),
        ("split.heic", file(&[], &[(2, some), (3, rest)])),
        ("same.heic", file(&[], &[(2, &all), (3, &all), (4, some)])),
        (
            "refers_to_primary.heic",
            file(&[reference(b"dimg", 2, &[1])], &[(1, some), (2, rest)]),
        ),
        (
            "primary_refers.heic",
            file(&[reference(b"dimg", 1, &[2, 3])], &[(2, some), (3, rest)]),
        ),
        (
            "extra_references.heic",
            file(
                &[atom(b"cdsc", &be16(&[3, 1, 1, 2]))],
                &[(1, some), (3, rest)],
            ),
        ),
        (
            "missing_references.heic",
            file(
                &[
                    atom(b"cdsc", &be16(&[3, 5, 1])),
                    atom(b"cdsc", &be16(&[3, 5])),
                    reference(b"thmb", 2, &[1]),
                    reference(b"auxl", 2, &[1]),
                    reference(b"abcd", 2, &[1]),
                ],
                &[(3, &all)],
            ),
        ),
        ("out_of_order.heic", file(&[], &[(3, some), (1, rest)])),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:ImageSpatialExtent\": \"8x4\"",
            "\"File:ImageWidth\": 8",
            "\"QuickTime:Rotation\": \"Rotate 270 CW\"",
            "\"QuickTime:AuxiliaryImageType\": \"urn:mpeg:hevc:2015:auxid:1\"",
            "Item property association entries are out of order",
            "Missing values in ContentDescribes box",
            "Ignored extra values in ContentDescribes box",
        ],
    );
    let short = heic(b"", &[iprp(&[full(b"auxC", 0, b"")], &[(1, &[1])])]);
    let shorter = heic(b"", &[iprp(&[atom(b"auxC", b"abc")], &[(1, &[1])])]);
    check(&[("short.heic", short)]);
    check_unsupported(&[(
        "shorter.heic",
        shorter,
        "AuxiliaryImageType of fewer than 4 bytes (Perl warns)",
    )]);
}

// The other forms of the association and reference boxes: 32-bit item IDs,
// 15-bit property indices, and boxes that end early.
#[test]
fn wide_associations_and_references_match_perl() {
    let ipco = atom(b"ipco", &[ispe(64, 32), ispe(8, 4)].concat());
    let file = |version_flags: u32, ipma: &[u8], iref: Vec<u8>| {
        let ipma = full(b"ipma", version_flags, ipma);
        let boxes = [
            full(b"pitm", 0x0100_0000, &be32(&[1])),
            iinf(&[infe(1, b"hvc1", b"\0"), infe(2, b"hvc1", b"\0")]),
            iref,
            atom(b"iprp", &[&ipco[..], &ipma].concat()),
        ];
        heic(b"", &boxes)
    };
    let long_ref = |data: &[u8]| full(b"iref", 0x0100_0000, &atom(b"dimg", data));
    let refers = [&be32(&[2])[..], &be16(&[1]), &be32(&[1])].concat();
    let wide = [
        &be32(&[2, 1])[..],
        b"\x01\x80\x02",
        &be32(&[2]),
        b"\x01\0\x01",
    ]
    .concat();
    let narrow = [&be32(&[1])[..], b"\0\x02\x02\x81\x02"].concat();
    let mut files = vec![
        ("wide.heic", file(0x0100_0001, &wide, long_ref(&refers))),
        ("narrow.heic", file(0, &narrow, long_ref(&refers[..9]))),
        ("narrow_flags.heic", file(1, &narrow, iref(&[]))),
    ];
    let names: Vec<String> = (0..wide.len()).map(|i| format!("cut{i}.heic")).collect();
    for (i, name) in names.iter().enumerate() {
        files.push((name, file(0x0100_0001, &wide[..i], iref(&[]))));
    }
    check(&files);
}

/// An atom with a 64-bit size.
pub(crate) fn atom64(tag: &[u8; 4], size: u64, data: &[u8]) -> Vec<u8> {
    [&be32(&[1])[..], tag, &size.to_be_bytes(), data].concat()
}

// Atom sizes at the top level and inside others: 0 (to the end of the file,
// or a terminator), 1 (a 64-bit size follows), and sizes too small, or past
// the end of the file or of the atom.
#[test]
fn atom_sizes_match_perl() {
    let head = |rest: &[u8]| [&ftyp(b"heic")[..], &meta(&[pitm(1)]), rest].concat();
    let sized =
        |tag: &[u8; 4], size: u32, data: &[u8]| [&size.to_be_bytes()[..], tag, data].concat();
    let inside = |rest: &[u8]| {
        let meta = meta(&[pitm(1), rest.to_vec()]);
        [&ftyp(b"heic")[..], &meta, &atom(b"mdat", b"data")].concat()
    };
    let data = b"some data";
    let tails: Vec<(&str, Vec<u8>)> = vec![
        ("mdat_to_end", sized(b"mdat", 0, data)),
        ("free_to_end", sized(b"free", 0, data)),
        ("unknown_to_end", sized(b"abcd", 0, data)),
        ("long", atom64(b"mdat", 16 + 9, data)),
        ("long_known", atom64(b"free", 16 + 9, data)),
        ("long_empty", atom64(b"mdat", 16, b"")),
        ("long_small", atom64(b"mdat", 15, data)),
        ("long_zero", atom64(b"mdat", 0, data)),
        ("long_2g", atom64(b"mdat", 0x8000_0000, data)),
        ("long_4g", atom64(b"abcd", 0x1_0000_0001, data)),
        ("long_known_4g", atom64(b"moov", 0x1_0000_0001, data)),
        ("long_large", atom64(b"mdat", 0x7fff_ffff_0000_0000, data)),
        (
            "long_negative",
            atom64(b"mdat", 0x8000_0000_0000_0000, data),
        ),
        ("long_cut", sized(b"mdat", 1, b"\0\0")),
        ("small", sized(b"mdat", 7, data)),
        ("two", sized(b"abcd", 2, data)),
        ("empty", sized(b"abcd", 8, b"")),
        ("past_end", sized(b"mdat", 100, data)),
        ("unknown_past_end", sized(b"abcd", 100, data)),
        ("known_past_end", sized(b"pict", 100, data)),
        ("one_past_end", sized(b"abcd", 18, data)),
        ("html", sized(b"abcd", 0x3c62_723e + 8, data)),
        ("html_bold", sized(b"abcd", 0x3c62_3e00 + 8, data)),
        ("escaped_tag", sized(b"a-_\n", 100, data)),
        ("over_128m", sized(b"pict", 0x0900_0000, data)),
        ("over_32m", sized(b"pict", 0x0300_0000, data)),
        ("tail", b"abc".to_vec()),
        (
            "after_mdat",
            [atom(b"mdat", b"x"), sized(b"abcd", 100, data)].concat(),
        ),
        (
            "known_after_mdat",
            [atom(b"mdat", b"x"), sized(b"pict", 100, data)].concat(),
        ),
        (
            "free_after_mdat",
            [
                atom(b"mdat", b"x"),
                atom(b"free", b"x"),
                sized(b"wide", 3, b""),
            ]
            .concat(),
        ),
    ];
    let mut names = Vec::new();
    for (name, tail) in &tails {
        names.push((format!("top_{name}.heic"), head(tail)));
        names.push((format!("inside_{name}.heic"), inside(tail)));
    }
    let files: Vec<(&str, Vec<u8>)> = names.iter().map(|(n, d)| (&n[..], d.clone())).collect();
    let (literal, _) = check(&files);
    assert_has(
        &literal,
        &[
            "\"QuickTime:MediaDataSize\": 9",
            "Invalid atom size",
            "Invalid extended size",
            "Truncated atom header",
            "Extraneous HTML text appended to file at offset",
            "Skipping 'pict' atom > 128 MiB",
            "Skipping 'pict' atom > 32 MiB",
            "Truncated 'a-_\\\\x0a' data at offset",
            "Unknown trailer with truncated 'abcd' data at offset",
            "Unknown trailer with invalid atom size",
        ],
    );
    let largest = atom64(b"mdat", 0x7fff_ffff_ffff_ffff, data);
    let why = "atom that ends past 2**63";
    check_unsupported(&[("largest.heic", head(&largest), why)]);
}

// An atom inside another is read from memory. With -fast its reader can't
// seek backwards, so ExifTool takes an unknown atom without data for a
// truncated one and ignores what follows it.
#[test]
fn empty_unknown_atom_ends_a_directory_with_fast() {
    let rest = [
        pitm(1),
        atom(b"abcd", b""),
        atom(b"idat", &be16(&[0, 1, 64, 32])),
    ];
    let filled = [
        pitm(1),
        atom(b"abcd", b"1"),
        atom(b"idat", &be16(&[0, 1, 64, 32])),
    ];
    let (literal, requested) = check(&[
        ("empty.heic", heic(b"", &rest)),
        ("filled.heic", heic(b"", &filled)),
    ]);
    let size = "\"QuickTime:MetaImageSize\": \"64x32\"";
    assert_eq!(literal.matches(size).count(), 2, "{literal}");
    assert_eq!(requested.matches(size).count(), 1, "{requested}");
    assert_has(&requested, &["Truncated 'abcd' data at offset"]);
}

/// A movie or track header of version 0 with these creation and
/// modification times.
pub(crate) fn mvhd(created: u32, modified: u32) -> Vec<u8> {
    let mut data = be32(&[created, modified, 600, 3000, 0x10000]);
    data.extend(be16(&[0x100]));
    data.extend([0; 10]);
    data.extend(be32(&[0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000]));
    data.extend(be32(&[0, 0, 0, 0, 0, 0, 3]));
    full(b"mvhd", 0, &data)
}

fn tkhd(created: u32, matrix: &[u32; 9], width: u32, height: u32) -> Vec<u8> {
    let mut data = be32(&[created, created, 1, 0, 3000, 0, 0]);
    data.extend(be16(&[0, 0, 0x100, 0]));
    data.extend(be32(matrix));
    data.extend(be32(&[width, height]));
    full(b"tkhd", 7, &data)
}

pub(crate) const UPRIGHT: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];
const ROTATED: [u32; 9] = [0, 0x10000, 0, 0xffff_0000, 0, 0, 0, 0, 0x4000_0000];

/// A track of this handler type and language, with sample table boxes.
pub(crate) fn trak(
    handler: &[u8; 4],
    matrix: &[u32; 9],
    language: u16,
    stbl: &[Vec<u8>],
) -> Vec<u8> {
    let mdhd = [
        &be32(&[3_800_000_000, 0, 600, 3000])[..],
        &be16(&[language, 0]),
    ]
    .concat();
    let minf = [full(b"dref", 0, &be32(&[0])), atom(b"stbl", &stbl.concat())];
    let mdia = [
        full(b"mdhd", 0, &mdhd),
        hdlr(handler, b"\x05Track"),
        atom(b"minf", &minf.concat()),
    ];
    let boxes = [
        tkhd(3_800_000_000, matrix, 64 << 16, 32 << 16),
        atom(b"mdia", &mdia.concat()),
    ];
    atom(b"trak", &boxes.concat())
}

pub(crate) fn sequence(brand: &[u8; 4], moov: &[Vec<u8>]) -> Vec<u8> {
    let mdat = atom(b"mdat", b"data");
    [ftyp(brand), mdat, atom(b"moov", &moov.concat())].concat()
}

// Dates count seconds from 1904: 0, one before 1970, on both sides of the
// change to summer time, and the largest. QuickTimeUTC makes them local time.
#[test]
fn dates_match_perl() {
    let epoch = 2_082_844_800;
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("zero.heic", sequence(b"hevc", &[mvhd(0, 0)])),
        ("one.heic", sequence(b"hevc", &[mvhd(1, epoch - 1)])),
        ("epoch.heic", sequence(b"hevc", &[mvhd(epoch, epoch + 1)])),
        // 2021-03-14 09:59:59 and 10:00:00 UTC; 2021-11-07 08:59:59 and 09:00:00
        (
            "spring.heic",
            sequence(
                b"hevc",
                &[mvhd(epoch + 1_615_715_999, epoch + 1_615_716_000)],
            ),
        ),
        (
            "autumn.heic",
            sequence(
                b"hevc",
                &[mvhd(epoch + 1_636_275_599, epoch + 1_636_275_600)],
            ),
        ),
        (
            "huge.heic",
            sequence(b"hevc", &[mvhd(u32::MAX, u32::MAX - 1)]),
        ),
    ];
    check(&files);
    let scratch = Scratch::new();
    let mut commands = Vec::new();
    for path in write_all(&scratch, &files) {
        for api in ["QuickTimeUTC", "QuickTimeUTC=0"] {
            let mut command = literal(&path);
            command.splice(0..0, ["-api".to_owned(), api.to_owned()]);
            commands.push(command);
        }
    }
    check_commands(&commands);
}

// Image sequences and tracks: rotation from the first video track's matrix,
// media languages, sample descriptions with child atoms, and one cut short.
#[test]
fn tracks_match_perl() {
    let entry = |format: &[u8; 4], rest: &[u8]| {
        let data = [&[0; 6][..], &be16(&[1]), rest].concat();
        atom(format, &data)
    };
    let stsd = |entries: &[Vec<u8>]| {
        let count = be32(&[entries.len() as u32]);
        full(b"stsd", 0, &[&count[..], &entries.concat()].concat())
    };
    let name = full(b"name", 0, b"\0\0text");
    let timecode = entry(b"tmcd", &[&[0; 18][..], &name].concat());
    let cut = |stsd: Vec<u8>| atom(b"stsd", &stsd[8..stsd.len() - 4]);
    let file = |tracks: &[Vec<u8>]| {
        sequence(
            b"hevc",
            &[vec![mvhd(3_800_000_000, 0)], tracks.to_vec()].concat(),
        )
    };
    let pict = |language, stbl: &[Vec<u8>]| trak(b"pict", &ROTATED, language, stbl);
    let (literal, _) = check(&[
        ("languages.heic", file(&[pict(0x55c4, &[]), pict(0, &[])])),
        ("macintosh.heic", file(&[pict(0x7fff, &[]), pict(1, &[])])),
        ("macintosh_unknown.heic", file(&[pict(0x3ff, &[])])),
        (
            "timecode.heic",
            file(&[pict(0, &[stsd(&[timecode.clone(), timecode.clone()])])]),
        ),
        ("cut.heic", file(&[pict(0, &[cut(stsd(&[timecode]))])])),
        (
            "no_entry.heic",
            file(&[pict(0, &[full(b"stsd", 0, &be32(&[3]))])]),
        ),
        ("short.heic", file(&[pict(0, &[atom(b"stsd", &[0; 7])])])),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:MediaLanguageCode\": \"und\"",
            "\"QuickTime:MediaLanguageCode\": \"fr\"",
            "\"QuickTime:MediaLanguageCode\": \"Unknown (1023)\"",
            "\"QuickTime:OtherFormat\": \"tmcd\"",
            "Truncated pict sample table for Track1",
        ],
    );
}

// The rotation of a video track, and MP4 files with only sound, which are
// M4A.
#[test]
fn rotation_and_audio_files_match_perl() {
    let file = |brand: &[u8; 4], tracks: &[Vec<u8>]| {
        sequence(
            brand,
            &[vec![mvhd(3_800_000_000, 0)], tracks.to_vec()].concat(),
        )
    };
    let video = |matrix| trak(b"vide", matrix, 0, &[]);
    let sound = &[trak(b"soun", &UPRIGHT, 0, &[])];
    let mut turned = UPRIGHT;
    turned[0] = 0xffff_0000;
    let mut nothing = UPRIGHT;
    nothing[0] = 0;
    let (literal, _) = check(&[
        ("rotated.mp4", file(b"isom", &[video(&ROTATED)])),
        ("turned.mp4", file(b"isom", &[video(&turned)])),
        (
            "upright.mp4",
            file(b"mp42", &[sound[0].clone(), video(&UPRIGHT)]),
        ),
        ("no_angle.mov", file(b"qt  ", &[video(&nothing)])),
        ("sound.mp4", file(b"isom", sound)),
        ("sound.m4a", file(b"M4A ", sound)),
        ("sound_mp41.mp4", file(b"mp41", sound)),
        ("no_ftyp.mov", atom(b"moov", &mvhd(3_800_000_000, 0))),
    ]);
    assert_has(
        &literal,
        &[
            "\"Composite:Rotation\": 90",
            "\"Composite:Rotation\": 180",
            "\"Composite:Rotation\": 0",
            "\"File:FileType\": \"M4A\"",
        ],
    );
}

// The file type comes from the major brand, a compatible brand, or the
// extension.
#[test]
fn file_types_match_perl() {
    let brands = |major: &[u8; 4], others: &[u8]| {
        [
            atom(b"ftyp", &[major, b"\0\0\x01\x02", others].concat()),
            meta(&[]),
        ]
        .concat()
    };
    check(&[
        ("a.heic", brands(b"heic", b"mif1heic")),
        ("a.heif", brands(b"mif1", b"heic")),
        ("a.hif", brands(b"heic", b"")),
        ("a.avif", brands(b"avif", b"mif1")),
        ("b.heic", brands(b"hevc", b"mif1")),
        ("a.mp4", brands(b"abcd", b"abcdmp41")),
        ("b.mp4", brands(b"abcd", b"abcdf4v ")),
        ("a.mov", brands(b"abcd", b"qt  ")),
        ("b.mov", brands(b"abcd", b"abcdqt  \0\0\0\0")),
        ("c.mp4", brands(b"abcd", b"")),
        ("c.mov", atom(b"ftyp", b"")),
        ("d.mov", [&be32(&[100])[..], b"ftypheic"].concat()),
        ("e.heic", b"\0\0\0\x18ftyp".to_vec()),
        ("f.mov", atom(b"free", b"text")),
    ]);
}

// Text whose encoding isn't given is read as UTF-8 if it is valid UTF-8, and
// as Mac Roman otherwise.
#[test]
fn unspecified_text_matches_perl() {
    let data_ref = |tag: &[u8; 4], flags: u32, text: &[u8]| {
        let data = [&be32(&[1])[..], &full(tag, flags, text)].concat();
        heic(b"", &[atom(b"dinf", &full(b"dref", 0, &data))])
    };
    check(&[
        ("url.heic", data_ref(b"url ", 0, b"caf\xc3\xa9\0rest")),
        ("self.heic", data_ref(b"url ", 1, b"text")),
        ("nul.heic", data_ref(b"url\0", 0, b"caf\x8e")),
        ("urn.heic", data_ref(b"urn ", 0, b"name\0\0place\0rest")),
        (
            "handler.heic",
            [
                &ftyp(b"heic")[..],
                &full(b"meta", 0, &hdlr(b"mdta", b"caf\xc3\xa9\0")),
            ]
            .concat(),
        ),
        (
            "mac_handler.heic",
            [
                &ftyp(b"heic")[..],
                &full(b"meta", 0, &hdlr(b"\0\0\0\0", b"\x04caf\x8e, more")),
            ]
            .concat(),
        ),
    ]);
}

// What this port leaves to ExifTool, each under its own name. None of these
// adds a tag to a table first: a later file in the session reads the same
// either way.
#[test]
fn unported_parts_are_unsupported() {
    let deflated = heic_items(&[(
        b"mime",
        b"\0application/rdf+xml\0deflate\0",
        0,
        b"data".to_vec(),
    )]);
    let trailer = [
        &heic(b"", &[])[..],
        &[0; 8],
        b"8db42d694ccc418790edff439fe026bf",
    ]
    .concat();
    let ligo = [&heic(b"", &[])[..], &[1; 32], b"&&&&\0\0\0\x28"].concat();
    check_unsupported(&[
        (
            "insta360.heic",
            trailer,
            "Insta360 trailer with a length of 0",
        ),
        ("ligo.heic", ligo, "LigoGPS trailer"),
        ("deflated.heic", deflated, "deflated item (Compress::Zlib)"),
    ]);
}

// A file that goes to ExifTool leaves the tables as they were: the next file
// in the session reads like one in a session of its own.
#[test]
fn a_file_after_an_unsupported_one_matches_perl() {
    let scratch = Scratch::new();
    let first = heic_items(&[(
        b"mime",
        b"\0application/rdf+xml\0deflate\0",
        0,
        b"data".to_vec(),
    )]);
    let first = literal(&scratch.write("first.heic", &first));
    let next = heic_items(&[(b"Exif", b"\0", 0, exif(b"", b"text\0"))]);
    let next = scratch.write("next.heic", &next);
    crate::replay::tests::settle_access_time(&next);
    let next = literal(&next);
    std::thread::spawn(move || {
        let run = |command: &[String]| {
            let argv: Vec<&[u8]> = command.iter().map(|a| a.as_bytes()).collect();
            crate::json::exiftool_main(&argv).map(|output| output.stdout)
        };
        assert!(matches!(run(&first), Err(PerlError::Unsupported(_))));
        let native = run(&next).expect("native");
        // (the whole session, in ExifTool)
        let perl = std::process::Command::new("perl")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../third-party/exiftool/exiftool"))
            .args(&first)
            .arg("-execute")
            .args(&next)
            .output()
            .expect("perl");
        let perl = String::from_utf8_lossy(&perl.stdout).into_owned();
        assert!(perl.ends_with(&*String::from_utf8_lossy(&native)), "{perl}");
    })
    .join()
    .expect("session");
}

// Media data is passed over, not read: a file with 3 GB of it (a hole on
// disk) reads like any other, and so does one whose hash covers a few bytes
// past it.
#[test]
fn large_media_data_is_skipped() {
    let scratch = Scratch::new();
    let size = 3_000_000_000u64;
    let end = 24 + 16 + size;
    let boxes = [
        pitm(1),
        iinf(&[infe(1, b"hvc1", b"\0")]),
        iloc(&[(1, 0, 0, 0, &[(end as u32 - 8, 8)])]),
    ];
    let path = scratch.write(
        "large.heic",
        &[ftyp(b"heic"), atom64(b"mdat", size + 16, b"")].concat(),
    );
    let file = OpenOptions::new().write(true).open(&path).expect("open");
    std::os::unix::fs::FileExt::write_all_at(&file, &meta(&boxes), end).expect("write");
    // (check_commands would read the whole file first)
    for request in [literal(&path), photostructure(&path)] {
        let argv: Vec<&[u8]> = request.iter().map(|a| a.as_bytes()).collect();
        let native = crate::json::exiftool_main(&argv).expect("native").stdout;
        let native = String::from_utf8_lossy(&native).into_owned();
        assert_has(&native, &["\"QuickTime:MediaDataSize\": 3000000000"]);
    }
}
