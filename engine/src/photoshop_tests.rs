//! Photoshop.pm ports against vendored ExifTool: PSD and PSB files built
//! here, and ExifTool's own, read by both and compared.

use std::path::{Path, PathBuf};

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::quicktime_tests::{assert_has, check_unsupported, literal, photostructure};
use crate::request_tests::{check_every_way, command, unsupported, vendored};

/// Read files with both requests: each file alone, and all in one session, in
/// both orders. Returns ExifTool's output for the literal request.
fn check_paths(paths: &[PathBuf]) -> String {
    let commands = |request: fn(&Path) -> Vec<String>| paths.iter().map(|p| request(p)).collect();
    let both: Vec<Vec<Vec<String>>> = vec![commands(literal), commands(photostructure)];
    // (and the values that the PrintConvs are given)
    let numbers = paths
        .iter()
        .map(|p| command("-j -n -G FILE", p.to_str().expect("path")));
    check_every_way(both.concat().into_iter().chain(numbers).collect());
    check_commands(&both[0])
}

/// [`check_paths`] on files made here, each of which has `expected` in its
/// output.
fn check(files: &[(&str, Vec<u8>, &[&str])]) {
    let scratch = Scratch::new();
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|(name, data, _)| scratch.write(name, data))
        .collect();
    let out = check_paths(&paths);
    let outputs: Vec<&str> = out.split("}]\n").collect();
    for ((name, _, expected), out) in files.iter().zip(outputs) {
        assert!(out.contains(name), "{name}: {out}");
        assert_has(out, expected);
    }
}

/// How a layer section is written: the size of its long lengths, and its byte
/// order, which also reverses the four-character codes.
#[derive(Clone, Copy)]
struct Form {
    psb: bool,
    little: bool,
}

const PSD: Form = Form {
    psb: false,
    little: false,
};
const PSB: Form = Form {
    psb: true,
    little: false,
};

impl Form {
    fn order(self, mut bytes: Vec<u8>) -> Vec<u8> {
        if self.little {
            bytes.reverse();
        }
        bytes
    }

    fn u16(self, n: u16) -> Vec<u8> {
        self.order(n.to_be_bytes().into())
    }

    fn u32(self, n: u32) -> Vec<u8> {
        self.order(n.to_be_bytes().into())
    }

    fn code(self, code: &[u8; 4]) -> Vec<u8> {
        self.order(code.to_vec())
    }

    /// A length that takes 8 bytes in a PSB file.
    fn long(self, n: u64) -> Vec<u8> {
        if self.psb {
            self.order(n.to_be_bytes().into())
        } else {
            self.u32(n as u32)
        }
    }

    /// A block of additional layer information, whose size is `size`, padded to
    /// a multiple of 4 bytes.
    fn sized(self, signature: &[u8; 4], tag: &[u8; 4], size: u64, data: &[u8]) -> Vec<u8> {
        let long = matches!(tag, b"Lr16" | b"Layr" | b"LMsk" | b"Mt16" | b"FMsk");
        let size = if long {
            self.long(size)
        } else {
            self.u32(size as u32)
        };
        let pad = vec![0; data.len().next_multiple_of(4) - data.len()];
        [self.code(signature), self.code(tag), size, data.into(), pad].concat()
    }

    fn block(self, tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        self.sized(b"8BIM", tag, data.len() as u64, data)
    }

    /// A Unicode string: its length in characters, and UTF-16 text.
    fn unicode(self, text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut out = self.u32(units.len() as u32);
        out.extend(units.into_iter().flat_map(|u| self.u16(u)));
        out
    }

    /// `layerTime` metadata.
    fn time(self, seconds: f64) -> Vec<u8> {
        let code: &[u8] = if self.little { b"buod" } else { b"doub" };
        let time = self.order(seconds.to_be_bytes().into());
        [b"xxlayerTime", code, &time, b"yy"].concat()
    }

    fn layer(self, layer: &Layer) -> Vec<u8> {
        let name = [&[layer.name.len() as u8], layer.name].concat();
        let pad = vec![0; name.len().next_multiple_of(4) - name.len()];
        let extra = [
            self.u32(layer.mask.len() as u32),
            layer.mask.to_vec(),
            self.u32(layer.ranges.len() as u32),
            layer.ranges.to_vec(),
            name,
            pad,
            layer.info.concat(),
        ]
        .concat();
        let channel = [self.u16(0), self.long(2)].concat();
        [
            [1, 2, 3, 4].map(|n| self.u32(n)).concat(),
            self.u16(layer.channels),
            channel.repeat(layer.channels.into()),
            self.code(b"8BIM"),
            self.code(layer.blend),
            vec![layer.opacity, 0, layer.flags, 0],
            self.u32((extra.len() as i64 + layer.extra) as u32),
            extra,
        ]
        .concat()
    }

    /// The layers, after their count.
    fn layers(self, count: i16, layers: &[Layer]) -> Vec<u8> {
        let mut out = self.u16(count as u16);
        out.extend(layers.iter().flat_map(|l| self.layer(l)));
        out
    }

    /// The layer and mask information section of a file: the layers, whose
    /// length is right, and `rest`.
    fn section(self, layers: &[u8], rest: &[u8]) -> Vec<u8> {
        let len = layers.len() as u64;
        let info = [&self.long(len), layers, rest].concat();
        [self.long(info.len() as u64), info].concat()
    }

    fn header(self, color_data: &[u8]) -> Vec<u8> {
        let version = if self.psb { 2 } else { 1 };
        [
            &[b'8', b'B', b'P', b'S', 0, version, 0, 0, 0, 0, 0, 0][..],
            b"\0\x03\0\0\0\x20\0\0\0\x30\0\x08\0\x03",
            &(color_data.len() as u32).to_be_bytes(),
            color_data,
        ]
        .concat()
    }

    /// A file with these resources, layer section, and RLE image data.
    fn file(self, resources: &[Vec<u8>], section: &[u8]) -> Vec<u8> {
        let resources = resources.concat();
        [
            &self.header(b"")[..],
            &(resources.len() as u32).to_be_bytes(),
            &resources,
            section,
            b"\0\x01image data",
        ]
        .concat()
    }

    fn with_layers(self, layers: &[Layer]) -> Vec<u8> {
        let layers = self.layers(layers.len() as i16, layers);
        self.file(&[], &self.section(&layers, b"\0\0\0\0"))
    }
}

struct Layer<'a> {
    channels: u16,
    blend: &'a [u8; 4],
    opacity: u8,
    flags: u8,
    mask: &'a [u8],
    ranges: &'a [u8],
    name: &'a [u8],
    info: Vec<Vec<u8>>,
    /// How much too large the length of the extra data is.
    extra: i64,
}

fn layer(name: &[u8], info: Vec<Vec<u8>>) -> Layer<'_> {
    Layer {
        channels: 3,
        blend: b"norm",
        opacity: 255,
        flags: 0,
        mask: b"",
        ranges: b"",
        name,
        info,
        extra: 0,
    }
}

/// Layers with every tag, and with some missing, in between and at the end.
fn varied(form: Form) -> Vec<Layer<'static>> {
    vec![
        Layer {
            flags: 2,
            ..layer(b"", vec![form.block(b"lsct", &form.u32(3))])
        },
        Layer {
            channels: 0,
            blend: b"mul ",
            opacity: 128,
            mask: &[7; 20],
            ranges: &[8; 40],
            ..layer(
                b"caf\xe9",
                vec![
                    form.block(b"luni", &form.unicode("caf\u{e9} \u{65e5}\u{1f600}")),
                    form.block(b"lyid", &form.u32(2)),
                    form.block(b"abcd", b"12345"),
                    form.block(b"lclr", &[form.u16(5), form.u16(0), form.u32(0)].concat()),
                    form.block(b"shmd", &form.time(1234567890.75)),
                ],
            )
        },
        Layer {
            blend: b"qqqq",
            opacity: 1,
            flags: 0xff,
            ..layer(b"three", vec![form.sized(b"8B64", b"FMsk", 3, b"abc")])
        },
        Layer {
            blend: b"pass",
            opacity: 0,
            ..layer(
                b"group",
                vec![
                    form.block(b"shmd", b"no time"),
                    form.block(b"lsct", &[form.u32(1), form.code(b"8BIM")].concat()),
                    form.block(b"luni", &form.unicode("group")),
                    form.block(b"lclr", &form.u16(9)),
                ],
            )
        },
        layer(b"last one", vec![]),
    ]
}

/// What ExifTool prints for [`varied`].
const VARIED: &[&str] = &[
    "\"Photoshop:LayerCount\": 5,",
    "\"Photoshop:LayerBlendModes\": [\"Normal\",\"Multiply\",\"Unknown (qqqq)\",\"Pass Through\",\"Normal\"]",
    "\"Photoshop:LayerOpacities\": [\"100%\",\"50%\",\"0%\",\"0%\",\"100%\"]",
    "\"Photoshop:LayerVisible\": [\"No\",\"Yes\",\"No\",\"Yes\",\"Yes\"]",
    "\"Photoshop:LayerNames\": [\"\",\"caf\u{e9}\",\"three\",\"group\",\"last one\"]",
    "\"Photoshop:LayerUnicodeNames\": [\"\",\"caf\u{e9} \u{65e5}\u{1f600}\",\"\",\"group\",\"\"]",
    "\"Photoshop:LayerSections\": [\"Divider\",\"Layer\",\"Layer\",\"Folder (open)\",\"Layer\"]",
    "\"Photoshop:LayerColors\": [\"Unknown ()\",\"Blue\",",
    "\"Photoshop:LayerModifyDates\": [\"\",\"2009:02:13 ",
];

// ExifTool's own file, whose PhotoMechanic trailer starts right after the image
// data, and copies that end in other places.
#[test]
fn a_vendored_file_reads_like_perl() {
    let path = vendored("Photoshop.psd");
    let expected = [
        "\"Photoshop:LayerCount\": 0,",
        "\"Photoshop:Compression\": \"RLE\"",
        "\"PhotoMechanic:Rotation\": 180",
    ];
    assert_has(&check_paths(&[path.clone().into()]), &expected);
    let data = std::fs::read(path).expect("Photoshop.psd");
    let cut = |len: usize| data[..len].to_vec();
    check(&[
        ("no_trailer.psd", cut(17250), &[expected[1]]),
        ("no_image.psd", cut(17204), &["PrintPosition"]),
        ("no_layers.psd", cut(17184), &["PrintPosition"]),
        ("no_resources.psd", cut(17183), &["\"File format error\""]),
        // (the extension makes these another type)
        ("type.psb", data.clone(), &["\"File:FileType\": \"PSB\""]),
        ("type.psdt", data.clone(), &["\"File:FileType\": \"PSDT\""]),
        ("type.tif", data.clone(), &["\"File:FileType\": \"PSD\""]),
    ]);
}

#[test]
fn layers_match_perl() {
    let [psd, psb] = [PSD, PSB].map(|form| form.with_layers(&varied(form)));
    // the first layer's opacity is the only one
    let one = |form: Form| form.with_layers(&[layer(b"only", vec![])]);
    check(&[
        ("many.psd", psd.clone(), VARIED),
        ("many.psb", psb.clone(), VARIED),
        ("one.psd", one(PSD), &["\"Photoshop:LayerNames\": \"only\""]),
        ("one.psb", one(PSB), &["\"Photoshop:LayerNames\": \"only\""]),
        // read with lengths of the other size
        ("psb_as.psd", psb, &["\"File:FileType\": \"PSB\""]),
        ("psd_as.psb", psd, &["\"File:FileType\": \"PSB\""]),
    ]);
}

#[test]
fn layer_counts_match_perl() {
    for (form, extension) in [(PSD, "psd"), (PSB, "psb")] {
        let count =
            |n: i16, layers: &[Layer]| form.file(&[], &form.section(&form.layers(n, layers), b""));
        let name = |name: &str| format!("{name}.{extension}");
        let (zero, negative) = (name("zero"), name("negative"));
        let (few, many, lowest) = (name("few"), name("many"), name("lowest"));
        let (none, empty) = (name("none"), name("empty"));
        check(&[
            (&zero, count(0, &[]), &["\"Photoshop:LayerCount\": 0,"]),
            (
                &negative,
                count(-5, &varied(form)),
                &["\"Photoshop:LayerCount\": 5,", "\"last one\"]"],
            ),
            (
                &few,
                count(2, &varied(form)),
                &["\"Photoshop:LayerNames\": [\"\",\"caf\u{e9}\"]"],
            ),
            // (the lists of additional information get an entry for each)
            (
                &many,
                count(7, &varied(form)),
                &["\"group\",\"\",\"\",\"\"]"],
            ),
            (
                &lowest,
                count(-0x8000, &[]),
                &["\"Photoshop:LayerCount\": 32768,"],
            ),
            // (the section's header takes 2 lengths and a count, even without one)
            (
                &none,
                form.file(&[], &form.long(0)),
                &["\"Photoshop:Compression\": \"Unknown ("],
            ),
            (
                &empty,
                form.file(&[], &form.section(b"", b"\0\0\0\0")),
                &["\"Photoshop:LayerCount\": 0,"],
            ),
        ]);
    }
}

// The additional layer information: values cut short, repeated and empty ones,
// other signatures, and lengths that go too far.
#[test]
fn layer_information_matches_perl() {
    for (form, extension) in [(PSD, "psd"), (PSB, "psb")] {
        let one = |info: &[Vec<u8>]| {
            form.with_layers(&[
                layer(b"a", info.to_vec()),
                layer(b"b", vec![form.block(b"lclr", &form.u16(1))]),
            ])
        };
        let names = form.block(b"luni", &form.unicode("ab"));
        let cases = [
            ("short_name", one(&[form.block(b"luni", b"\0\0\0")])),
            ("cut_name", one(&[form.block(b"luni", b"\0\0\0\x05\0a\0b")])),
            ("odd_name", one(&[form.block(b"luni", b"\0\0\0\x02\0a\0")])),
            ("huge_name", one(&[form.block(b"luni", &[0xff; 9])])),
            ("no_section", one(&[form.block(b"lsct", b"")])),
            ("short_section", one(&[form.block(b"lsct", b"\0\x01")])),
            ("section_9", one(&[form.block(b"lsct", &form.u32(9))])),
            ("no_color", one(&[form.block(b"lclr", b"")])),
            (
                "empty",
                one(&[form.block(b"shmd", b""), form.block(b"luni", b"")]),
            ),
            ("time_0", one(&[form.block(b"shmd", &form.time(0.0))])),
            ("before_1970", one(&[form.block(b"shmd", &form.time(-1.5))])),
            (
                "cut_time",
                one(&[form.block(b"shmd", b"layerTimedoub1234567")]),
            ),
            ("repeated", one(&[names.clone(), names.clone()])),
            (
                "unknown",
                one(&[form.block(b"VARS", b"abc"), names.clone()]),
            ),
            (
                "bad_signature",
                one(&[form.sized(b"8BPS", b"luni", 0, b""), names.clone()]),
            ),
            (
                "too_long",
                one(&[form.sized(b"8BIM", b"luni", 100, b""), names.clone()]),
            ),
            (
                "too_long_mask",
                one(&[form.sized(b"8BIM", b"LMsk", 1 << 31, b""), names.clone()]),
            ),
            (
                "cut_length",
                one(&[form.sized(b"8BIM", b"LMsk", 0, b"")[..12].to_vec()]),
            ),
        ]
        .map(|(name, data)| (format!("{name}.{extension}"), data));
        let files: Vec<(&str, Vec<u8>, &[&str])> = cases
            .iter()
            .map(|(name, data)| {
                (
                    &name[..],
                    data.clone(),
                    &["\"Photoshop:LayerCount\": 2,"][..],
                )
            })
            .collect();
        check(&files);
    }
}

// Lengths of a layer's parts that don't fit: the next layer starts where the
// extra data says, but the file is read from where the last read ended.
#[test]
fn wrong_layer_lengths_match_perl() {
    for (form, extension) in [(PSD, "psd"), (PSB, "psb")] {
        let with = |change: &dyn Fn(&mut Layer)| {
            let mut layers = varied(form);
            change(&mut layers[1]);
            form.with_layers(&layers)
        };
        let cases = [
            ("extra_long", with(&|l| l.extra = 8)),
            ("extra_short", with(&|l| l.extra = -30)),
            ("extra_none", with(&|l| l.extra = -150)),
            ("long_name", with(&|l| l.name = &[b'n'; 255])),
            ("one_byte_name", with(&|l| l.name = b"n")),
            ("null_name", with(&|l| l.name = b"n\0m")),
            ("blend_nulls", with(&|l| l.blend = b"\0\0\xff\n")),
        ]
        .map(|(name, data)| (format!("{name}.{extension}"), data));
        let files: Vec<(&str, Vec<u8>, &[&str])> = cases
            .iter()
            .map(|(name, data)| {
                (
                    &name[..],
                    data.clone(),
                    &["\"Photoshop:LayerCount\": 5,"][..],
                )
            })
            .collect();
        check(&files);
    }
}

/// Files that end at each byte from the resources on, and files whose layers
/// have each length that is too short, which all of them stop at.
fn check_every_length(form: Form, extension: &str) {
    let scratch = Scratch::new();
    let layers = form.layers(2, &varied(form)[..2]);
    let whole = form.file(&[], &form.section(&layers, b""));
    let mut commands = Vec::new();
    for len in 34..whole.len() {
        let path = scratch.write(&format!("cut{len}.{extension}"), &whole[..len]);
        commands.push(literal(&path));
    }
    for len in 0..layers.len() {
        let info = [&form.long(len as u64), &layers[..]].concat();
        let section = [form.long(info.len() as u64), info].concat();
        let data = form.file(&[], &section);
        let path = scratch.write(&format!("short{len}.{extension}"), &data);
        commands.push(literal(&path));
    }
    check_commands(&commands);
}

#[test]
fn every_length_of_psd_layers_matches_perl() {
    check_every_length(PSD, "psd");
}

#[test]
fn every_length_of_psb_layers_matches_perl() {
    check_every_length(PSB, "psb");
}

// A length of 0 for the layers, whose 16-bit form comes in a block after them.
#[test]
fn layers_of_deep_images_match_perl() {
    for (form, extension) in [(PSD, "psd"), (PSB, "psb")] {
        let layers = form.layers(5, &varied(form));
        let lr16 = form.block(b"Lr16", &layers);
        let mt16 = form.block(b"Mt16", b"");
        let file = |rest: &[&[u8]]| {
            // no layers (2 bytes that aren't in a length), and no mask
            let rest = [b"\0\0\0\0", &rest.concat()[..]].concat();
            form.file(&[], &form.section(b"", &rest))
        };
        let cases = [
            ("lr16", file(&[&lr16]), VARIED),
            ("mt16_lr16", file(&[&mt16, &lr16]), VARIED),
            (
                "mt16",
                file(&[&mt16, b"8BIMAbcd\0\0\0\0\0\0\0\0"]),
                &["LayerCount\": 0"],
            ),
            ("mt16_end", file(&[&mt16]), &["BitDepth"]),
            ("other", file(&[b"8BIMPatt\0\0\0\0"]), &["LayerCount\": 0"]),
            (
                "lr32",
                file(&[&form.block(b"Lr32", &layers)]),
                &["LayerCount\": 0"],
            ),
            ("cut_lr16", file(&[&lr16[..12]]), &["BitDepth"]),
            ("cut_header", file(&[b"8BI"]), &["BitDepth"]),
        ]
        .map(|(name, data, expected): (_, _, &[&str])| {
            (format!("{name}.{extension}"), data, expected)
        });
        let files: Vec<(&str, Vec<u8>, &[&str])> = cases
            .iter()
            .map(|(name, data, expected)| (&name[..], data.clone(), *expected))
            .collect();
        check(&files);
    }
}

/// An image resource, with a Pascal string for a name.
fn resource(id: u16, name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = [b"8BIM", &id.to_be_bytes()[..], &[name.len() as u8], name].concat();
    out.resize(out.len().next_multiple_of(2), 0);
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(data);
    out.resize(out.len().next_multiple_of(2), 0);
    out
}

const DIGEST: u16 = 0x0425;
const IPTC: &[u8] = b"\x1c\x02\0\0\x02\0\x04\x1c\x02\x19\0\x03key\x1c\x02\x19\0\x01k";

#[test]
fn image_resources_match_perl() {
    let file = |resources: &[Vec<u8>]| PSD.file(resources, &PSD.section(b"\0\0", b""));
    let one = |id, data: &[u8]| file(&[resource(id, b"", data)]);
    let iptc = resource(0x0404, b"", IPTC);
    let options = |n: u8| [b"\0\0\0\x01", &[n; 13][..], &[2; 13]].concat();
    let urls = [
        b"\0\0\0\x02",
        &[0; 8][..],
        &PSD.unicode("a"),
        &[0; 8],
        &PSD.unicode("bc"),
    ];
    check(&[
        (
            "names.psd",
            one(0x03ee, b"\x03one\x03tw\xf6\0\x01x"),
            &["\"one, tw\u{f6}, , x\""],
        ),
        (
            "cut_names.psd",
            one(0x03ee, b"\x03one\x09two"),
            &["\"one\""],
        ),
        (
            "no_names.psd",
            one(0x03ee, b""),
            &["AlphaChannelsNames\": \"\""],
        ),
        (
            "path.psd",
            one(0x0bb7, b"\x04path\0\0\0\0\0\0"),
            &["\"path\""],
        ),
        ("exact_path.psd", one(0x0bb7, b"\x04path"), &["\"path\""]),
        (
            "cut_path.psd",
            one(0x0bb7, b"\x09path"),
            &["ClippingPathName\": \"\""],
        ),
        (
            "no_path.psd",
            one(0x0bb7, b""),
            &["ClippingPathName\": \"\""],
        ),
        (
            "url.psd",
            one(0x041b, &PSD.unicode("a:b\u{e9}")),
            &["\"a:b\u{e9}\""],
        ),
        ("cut_url.psd", one(0x041b, b"\0\0\0\x09\0a"), &["<err>"]),
        (
            "huge_url.psd",
            one(0x041b, b"\xff\xff\xff\xff\0a"),
            &["<err>"],
        ),
        ("short_url.psd", one(0x041b, b"\0\0"), &["<err>"]),
        ("urls.psd", one(0x041e, &urls.concat()), &["[\"a\",\"bc\"]"]),
        (
            "channels.psd",
            one(0x0435, &options(1)),
            &[
                "\"Photoshop:ChannelColorSpace\": \"Unknown (514)\"",
                "\"2%\"",
            ],
        ),
        (
            "cut_channels.psd",
            one(0x0435, &options(0)[..29]),
            &["\"RGB\""],
        ),
        ("no_channels.psd", one(0x0435, b"\0\0"), &["LayerCount"]),
        ("no_exif.psd", one(0x0422, b""), &["LayerCount"]),
        ("cut_exif.psd", one(0x0422, b"MM\0"), &["LayerCount"]),
        (
            "bad_exif.psd",
            one(0x0422, b"MM\0\x2a\0\0\0\x01"),
            &["LayerCount"],
        ),
        (
            "cut_ifd.psd",
            one(0x0422, b"MM\0\x2a\0\0\0\x08\0\x05"),
            &["ExifByteOrder"],
        ),
        (
            "quality.psd",
            one(0x0406, b"\0\x08\x01\x01\0\x02"),
            &["\"4 Scans\""],
        ),
        (
            "pixel.psd",
            one(0x0428, b"\0\0\0\x01\x3f\xf0\0\0\0\0\0\0"),
            &["PixelAspectRatio\": 1"],
        ),
        (
            "iptc.psd",
            file(std::slice::from_ref(&iptc)),
            &["CurrentIPTCDigest", "[\"key\",\"k\"]"],
        ),
        (
            "old_digest.psd",
            file(&[iptc.clone(), resource(DIGEST, b"", &[1; 16])]),
            &["\"IPTCDigest is not current. XMP may be out of sync\""],
        ),
        (
            "digest_first.psd",
            file(&[resource(DIGEST, b"", &[1; 16]), iptc.clone()]),
            &["\"IPTCDigest is not current. XMP may be out of sync\""],
        ),
        (
            "named.psd",
            file(&[
                resource(0x040a, b"odd", b"\x01"),
                resource(0x040a, b"even", b"\0"),
            ]),
            &["CopyrightFlag"],
        ),
        (
            "image_ready.psd",
            file(&[
                [b"MeSa", &resource(0x040a, b"", b"\x01")[4..]].concat(),
                iptc.clone(),
            ]),
            &["[\"key\",\"k\"]"],
        ),
        (
            "bad_type.psd",
            file(&[iptc.clone(), b"8B\0-\x01\x04\0\0\0\0\0\0".to_vec()]),
            &["Bad Photoshop IRB resource"],
        ),
        (
            "bad_size.psd",
            file(&[iptc.clone(), b"8BIM\x04\x0a\0\0\xff\xff\xff\xff".to_vec()]),
            &["Bad Photoshop resource data size 4294967295"],
        ),
        (
            "bad_name.psd",
            file(&[iptc, b"8BIM\x04\x0a\x09a\0\0\0\0".to_vec()]),
            &["Bad Photoshop resource block"],
        ),
    ]);
}

// The parts of a file before its layers, with lengths that are wrong.
#[test]
fn damaged_headers_match_perl() {
    let rest = [&[0, 0, 0, 0][..], &PSD.section(b"\0\0", b""), b"\0\0"].concat();
    let color = [PSD.header(&[5; 768]), rest.clone()].concat();
    let header = PSD.header(b"");
    let long = |len: [u8; 4]| [&header[..26], &len, &rest].concat();
    let resources = |len: [u8; 4]| [&header, &len[..], &rest].concat();
    let error = &["\"File format error\""][..];
    check(&[
        ("color.psd", color, &["\"Uncompressed\""]),
        ("long_resources.psd", resources([0, 0, 1, 0]), error),
        ("huge_resources.psd", resources([0xff; 4]), error),
    ]);
    // (Perl warns that a length is undefined)
    let cut = "Photoshop file that ends in its header (a Perl warning)";
    check_unsupported(&[
        ("long_color.psd", long([0, 0, 1, 0]), cut),
        ("huge_color.psd", long([0xff; 4]), cut),
        ("header.psd", header.clone(), cut),
        ("cut_length.psd", [&header[..], b"\0\0\0"].concat(), cut),
    ]);
}

/// Sizes past 2**53, which Perl can't hold exactly.
#[test]
fn huge_sizes_are_unsupported() {
    let scratch = Scratch::new();
    let huge = PSB.file(&[], &[&[0xff; 8][..], &[0; 10]].concat());
    let path = scratch.write("huge.psb", &huge);
    let why = unsupported(&literal(&path));
    assert!(why.starts_with("offset "), "{why}");
}

// Copies of ExifTool's file that ExifTool wrote metadata into, with and without
// the trailer.
#[test]
fn written_files_read_like_perl() {
    let scratch = Scratch::new();
    let write = |name: &str, args: &[&str]| {
        let path = scratch.write(name, b"");
        std::fs::remove_file(&path).expect("remove");
        let out = std::process::Command::new("perl")
            .arg(vendored("../../exiftool"))
            .args(args)
            .arg("-o")
            .arg(&path)
            .arg(vendored("Photoshop.psd"))
            .output()
            .expect("perl");
        assert!(out.status.success(), "{name}: {out:?}");
        path
    };
    let canon = vendored("Canon.jpg");
    let paths = [
        write("bare.psd", &["-all="]),
        write(
            "values.psd",
            &[
                "-IPTC:Keywords=one",
                "-IPTC:Keywords=two",
                "-XMP-dc:Subject=three",
                "-XMP-dc:Title-fr=quatre",
                "-EXIF:Artist=five",
                "-EXIF:UserComment=six",
                "-Photoshop:CopyrightFlag=True",
                "-Photoshop:URL=eight",
                "-Photoshop:XResolution=300",
            ],
        ),
        write(
            "digest.psd",
            &["-IPTC:Headline=x", "-Photoshop:IPTCDigest=old"],
        ),
        write(
            "camera.psd",
            &["-TagsFromFile", &canon, "-all:all", "-unsafe"],
        ),
        write(
            "no_trailer.psd",
            &["-Trailer:all=", "-XMP:all=", "-IPTC:all="],
        ),
    ];
    let out = check_paths(&paths);
    let expected = [
        "[\"one\",\"two\"]",
        "\"Photoshop:URL\": \"eight\"",
        "\"IPTCDigest is not current. XMP may be out of sync\"",
        "\"MakerNotes:",
    ];
    assert_has(&out, &expected);
}
