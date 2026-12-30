//! OpenEXR files against vendored ExifTool. The files are made here.

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::ppm_tests::{check, check_own};
use crate::quicktime_tests::literal;

/// One attribute: its name, its type and its value.
fn attribute(name: &str, type_: &str, value: &[u8]) -> Vec<u8> {
    let size = (value.len() as u32).to_le_bytes();
    let names = [name.as_bytes(), type_.as_bytes()].join(&0);
    [&names[..], b"\0", &size, value].concat()
}

/// A file with these flags and attributes.
fn exr_flags(flags: u32, attributes: &[Vec<u8>]) -> Vec<u8> {
    let start = [&b"\x76\x2f\x31\x01"[..], &flags.to_le_bytes()].concat();
    [&start[..], &attributes.concat(), b"\0\x01\x02\x03"].concat()
}

fn exr(attributes: &[Vec<u8>]) -> Vec<u8> {
    exr_flags(2, attributes)
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn ints(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// [`check`] for files of one attribute.
fn check_values(cases: &[(&str, &str, Vec<u8>, &str)]) {
    let names: Vec<String> = (0..cases.len()).map(|i| format!("{i}.exr")).collect();
    let cases: Vec<_> = cases
        .iter()
        .zip(&names)
        .map(|((name, type_, value, expected), file)| {
            let data = exr(&[attribute(name, type_, value)]);
            (&file[..], data, *expected)
        })
        .collect();
    check(&cases);
}

#[test]
fn exiftools_openexr_image_matches_perl() {
    check_own("OpenEXR.exr");
}

#[test]
fn openexr_headers_match_perl() {
    let owner = || attribute("owner", "string", b"abc");
    let long = "n".repeat(32);
    let longest = "n".repeat(255);
    let type_error = "\"ExifTool:Error\": \"File format error\"";
    let format_error = "\"ExifTool:Warning\": \"EXR format error\"";
    check(&[
        (
            "flags.exr",
            exr_flags(0x1e02, &[owner()]),
            "Tiled, Long names, Deep data, Multipart",
        ),
        (
            "version.exr",
            exr_flags(0xff, &[]),
            "\"OpenEXR:EXRVersion\": 255",
        ),
        ("a.jpg", exr(&[owner()]), "\"File:FileType\": \"EXR\""),
        ("a", exr(&[owner()]), "\"OpenEXR:Owner\": \"abc\""),
        (
            "magic.exr",
            b"\x76\x2f\x31\x02\x02\0\0\0".to_vec(),
            type_error,
        ),
        ("short.exr", exr(&[])[..7].to_vec(), type_error),
        (
            "header.exr",
            exr(&[])[..8].to_vec(),
            "\"OpenEXR:EXRVersion\": 2",
        ),
        // names of up to 31 bytes, or 255 with long names
        (
            "long.exr",
            exr(&[attribute(&long, "int", &[0; 4])]),
            format_error,
        ),
        (
            "names.exr",
            exr_flags(0x402, &[attribute(&longest, "int", &[0; 4])]),
            "Nnnnnnnn",
        ),
        (
            "too_long.exr",
            exr_flags(0x402, &[attribute(&format!("n{longest}"), "int", &[0; 4])]),
            format_error,
        ),
        (
            "no_type.exr",
            exr(&[b"owner\0\0\0\0\0\0".to_vec()]),
            format_error,
        ),
        ("cut.exr", exr(&[owner()])[..16].to_vec(), format_error),
        // only the first part of a file with several
        (
            "parts.exr",
            exr_flags(
                0x1002,
                &[owner(), vec![0], attribute("name", "string", b"b")],
            ),
            "\"OpenEXR:Owner\": \"abc\"",
        ),
    ]);
}

#[test]
fn openexr_names_match_perl() {
    let one = [1, 0, 0, 0];
    check_values(&[
        (
            "my.own name_x",
            "int",
            one.into(),
            "\"OpenEXR:MyOwnName_X\"",
        ),
        ("x", "int", one.into(), "\"OpenEXR:TagX\""),
        ("...", "int", one.into(), "\"OpenEXR:Invalid\""),
        ("1abc", "int", one.into(), "\"OpenEXR:Tag1Abc\""),
        ("-a", "int", one.into(), "\"OpenEXR:Tag-A\""),
        ("caf\u{e9}s", "int", one.into(), "\"OpenEXR:CafS\""),
        // (the header's own IDs)
        ("_ver", "int", one.into(), "\"OpenEXR:EXRVersion\""),
    ]);
}

#[test]
fn openexr_types_match_perl() {
    let channel = |name: &str, pixels: u8, linear: u8| {
        let dat = [pixels, 0, 0, 0, linear, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0];
        [name.as_bytes(), b"\0", &dat].concat()
    };
    let channels = [
        channel("B", 0, 0),
        channel("G", 1, 1),
        channel("R", 2, 0),
        channel("layer.A", 3, 2),
        vec![0],
    ];
    let tiles = |mode: u8| [&ints(&[64, 32])[..], &[mode]].concat();
    check_values(&[
        ("a1", "box2f", floats(&[0.1, -1.0, 1e10, 3.5]), "3.5\""),
        ("a1", "box2i", ints(&[0, -1, 5, 6]), "\"0 -1 5 6\""),
        ("a1", "chromaticities", floats(&[0.25; 8]), "0.25 0.25"),
        ("a1", "compression", vec![4], "\"OpenEXR:A1\": 4"),
        ("a1", "double", 1.5f64.to_le_bytes().into(), "1.5"),
        ("a1", "float", floats(&[f32::INFINITY]), "Inf"),
        ("a1", "float", floats(&[f32::NAN]), "NaN"),
        (
            "a1",
            "keycode",
            ints(&[1, 2, 3, 4, 5, 6, 7]),
            "1 2 3 4 5 6 7",
        ),
        ("a1", "m33f", floats(&[1.0; 9]), "1 1 1 1 1 1 1 1 1"),
        ("a1", "m44f", floats(&[2.0; 16]), "2 2 2 2"),
        ("a1", "rational", ints(&[24000, 1001]), "23.97602398"),
        ("a1", "rational", ints(&[1, 0]), "inf"),
        ("a1", "string", b"text".into(), "\"text\""),
        ("a1", "string", b"te\0xt".into(), "\"te\""),
        ("a1", "string", b"".into(), "\"OpenEXR:A1\": \"\""),
        ("a1", "timecode", ints(&[-1, 1]), "4294967295 1"),
        ("a1", "v3f", floats(&[1.0, 2.0, 3.0]), "\"1 2 3\""),
        // a value longer or shorter than its type
        ("a1", "int", ints(&[7, 8]), "\"OpenEXR:A1\": 7"),
        ("a1", "v2i", ints(&[7]), "\"OpenEXR:A1\": 7"),
        ("a1", "int", vec![1, 2], "\"OpenEXR:A1\": \"<bad>\""),
        // the types with their own code
        (
            "channels",
            "chlist",
            channels.concat(),
            "\"G half linear 1 2\"",
        ),
        (
            "channels",
            "chlist",
            channels.concat(),
            "layer.A unknown(3) linear",
        ),
        (
            "a1",
            "stringvector",
            b"\x01\0\0\0a\x02\0\0\0bc".into(),
            "\"bc\"",
        ),
        (
            "a1",
            "stringvector",
            b"\x01\0\0\0a\x09\0\0\0bc".into(),
            "\"a\"",
        ),
        (
            "tiles",
            "tiledesc",
            tiles(0x00),
            "64x32; One Level; Round Down",
        ),
        (
            "tiles",
            "tiledesc",
            tiles(0x11),
            "64x32; MIMAP Levels; Round Up",
        ),
        ("tiles", "tiledesc", tiles(0x02), "RIPMAP Levels"),
        (
            "tiles",
            "tiledesc",
            tiles(0x23),
            "Unknown Levels (3); Unknown Rounding (2)",
        ),
        ("tiles", "tiledesc", vec![0; 8], "\"<bad>\""),
        // a type that isn't in the list
        ("preview", "preview", vec![0; 12], "Binary data 12 bytes"),
    ]);
}

#[test]
fn openexr_values_match_perl() {
    check_values(&[
        (
            "altitude",
            "float",
            floats(&[123.45]),
            "123.4 m Above Sea Level",
        ),
        (
            "altitude",
            "float",
            floats(&[-0.55]),
            "0.5 m Below Sea Level",
        ),
        (
            "aperture",
            "float",
            floats(&[2.8]),
            "\"OpenEXR:Aperture\": 2.8",
        ),
        (
            "capDate",
            "string",
            b"2020:01:02 03:04:05".into(),
            "DateTimeOriginal",
        ),
        ("compression", "compression", vec![9], "DWAB"),
        ("compression", "compression", vec![10], "Unknown (10)"),
        ("envmap", "envmap", vec![1], "Cube"),
        ("expTime", "float", floats(&[0.004]), "1/250"),
        ("focus", "float", floats(&[1.5]), "1.5 m"),
        (
            "latitude",
            "float",
            floats(&[-10.5]),
            "10 deg 30' 0.00\\\" S",
        ),
        (
            "longitude",
            "float",
            floats(&[20.25]),
            "20 deg 15' 0.00\\\" E",
        ),
        ("lineOrder", "lineOrder", vec![2], "Random Y"),
        ("utcOffset", "float", floats(&[-34200.0]), "-09:30"),
    ]);
}

#[test]
fn openexr_dimensions_match_perl() {
    let window = |name: &str, corners: &[i32]| attribute(name, "box2i", &ints(corners));
    let display = || window("displayWindow", &[0, 0, 99, 49]);
    let data = || window("dataWindow", &[-10, -5, 9, 4]);
    check(&[
        (
            "both.exr",
            exr(&[data(), display()]),
            "\"File:ImageWidth\": 20",
        ),
        (
            "data.exr",
            exr(&[display(), data()]),
            "\"File:ImageHeight\": 10",
        ),
        ("display.exr", exr(&[display()]), "\"File:ImageWidth\": 100"),
        (
            "limits.exr",
            exr(&[window("dataWindow", &[i32::MIN, 0, i32::MAX, -9])]),
            "4294967296",
        ),
        (
            "cut.exr",
            exr(&[window("dataWindow", &[0, 0, 9])]),
            "\"OpenEXR:DataWindow\": \"0 0 9\"",
        ),
    ]);
}

#[test]
fn damaged_openexr_values_match_perl() {
    let damaged = "\"Truncated or corrupted EXR file\"";
    let cut = |attributes: &[Vec<u8>], bytes: usize| {
        let data = exr(attributes);
        data[..data.len() - bytes].to_vec()
    };
    check(&[
        (
            "string.exr",
            cut(&[attribute("owner", "string", &[b'a'; 40])], 14),
            damaged,
        ),
        (
            "int.exr",
            cut(&[attribute("a1", "int", &[1; 4])], 6),
            damaged,
        ),
        (
            "size.exr",
            exr(&[[&b"owner\0string\0"[..], &[255; 4], b"abc"].concat()]),
            damaged,
        ),
    ]);
}

/// A little-endian TIFF block with a Make, whose last bytes ExifTool ignores.
fn exif() -> Vec<u8> {
    let tiff = b"II\x2a\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x04\0\0\0abc\0\0\0\0\0";
    let size = (tiff.len() as u32).to_le_bytes();
    [&size[..], tiff, b"\0\0\0\0"].concat()
}

#[test]
fn openexr_blocks_match_perl() {
    let xmp = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
        xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
        xmlns:tiff='http://ns.adobe.com/tiff/1.0/' tiff:Make='abc'/></rdf:RDF></x:xmpmeta>";
    let block = |bytes: &[u8]| exr(&[attribute("exif", "blob", bytes)]);
    let owner = attribute("owner", "string", b"abc");
    let exif = exif();
    let mut cut = exr(&[attribute("exif", "blob", &[&exif[..], &[0; 9]].concat())]);
    cut.truncate(cut.len() - 10);
    let plain = "\"OpenEXR:EXRVersion\": 2";
    check(&[
        ("exif.exr", block(&exif), "\"EXIF:Make\": \"abc\""),
        ("four.exr", block(&exif[..4]), plain),
        ("eight.exr", block(&exif[..8]), plain),
        ("empty.exr", block(b""), plain),
        // the data that is left is read, then the warning comes
        ("cut.exr", cut, "\"Truncated or corrupted EXR file\""),
        (
            "xmp.exr",
            exr(&[attribute("xmp", "string", xmp.as_bytes()), owner]),
            "\"XMP:Make\": \"abc\"",
        ),
    ]);
}

#[test]
fn unanswered_openexr_files_name_a_cause() {
    let dir = Scratch::new();
    let cause = |name: &str, data: &[u8]| unsupported_cause(&dir.write(name, data));
    let short = "OpenEXR value cut short (Perl warns or dies)";
    let exposure = attribute("a1", "v3f", &floats(&[1.0; 3]));
    let v3f = exr(&[exposure]);
    assert_eq!(cause("v3f.exr", &v3f[..v3f.len() - 8]), short);
    let tiles = exr(&[attribute("tiles", "tiledesc", &[0; 9])]);
    assert_eq!(cause("tiles.exr", &tiles[..tiles.len() - 6]), short);
    let exif = exr(&[attribute("exif", "blob", b"abc")]);
    let warns = "EXIF data that starts after its end (Perl warns)";
    assert_eq!(cause("exif.exr", &exif), warns);
    let empty = exr(&[attribute("envmap", "chlist", b"")]);
    let no_value = "a hash conversion of no value (a Perl warning)";
    assert_eq!(cause("empty.exr", &empty), no_value);
    let position = exr(&[
        attribute("latitude", "blob", b"abc"),
        attribute("longitude", "float", &floats(&[1.0])),
    ]);
    let address = "the address of a SCALAR in a text";
    assert_eq!(cause("position.exr", &position), address);
}

// With the Binary option, the values of unknown types are read.
#[test]
fn openexr_binary_values_match_perl() {
    let dir = Scratch::new();
    let preview = attribute("preview", "preview", &[1, 2, 3, 0]);
    let whole = exr(&[attribute("owner", "string", b"abc"), preview]);
    let cut = &whole[..whole.len() - 6];
    let commands = [("whole.exr", &whole[..]), ("cut.exr", cut)].map(|(name, data)| {
        let mut command = literal(&dir.write(name, data));
        command.insert(0, "-b".to_owned());
        command
    });
    check_commands(&commands);
}
