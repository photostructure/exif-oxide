//! MIE.pm ports against vendored ExifTool: MIE files that it writes, whole
//! files built here, and its own sample, read by both and compared.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::exif_tests::tiff_with;
use crate::exiftool::get_tag_table;
use crate::icc_profile_tests::{check_commands, jpeg_with, profile, typed, Scratch};
use crate::quicktime_tests::{assert_has, literal, photostructure};
use crate::reader::{hget, hkeys, package_var};
use crate::replay::tests::repo;
use crate::request_tests::{check_every_way, command, unsupported, vendored};
use crate::session_tests::{check_answered, check_depends};
use crate::sony_tests::check_files;

// A group's format, which gives the byte order in it.
const MM: u8 = 0x10;
const II: u8 = 0x18;
const ORDERS: [u8; 2] = [MM, II];

const STRING: u8 = 0x20;
const STRING_LIST: u8 = 0x30;
const FREE: u8 = 0x80;

/// The last `n` bytes of `value` in a byte order.
fn int(order: u8, n: usize, value: u64) -> Vec<u8> {
    match order {
        MM => value.to_be_bytes()[8 - n..].to_vec(),
        _ => value.to_le_bytes()[..n].to_vec(),
    }
}

/// An element's header up to its data, with a DataLength of `n` bytes (1 for
/// the one in the header) that says `len`.
fn header(order: u8, format: u8, tag: &[u8], n: usize, len: u64) -> Vec<u8> {
    let (code, extended) = match n {
        1 => (len as u8, Vec::new()),
        2 => (255, int(order, 2, len)),
        4 => (254, int(order, 4, len)),
        _ => (253, int(order, 8, len)),
    };
    [&[b'~', format, tag.len() as u8, code], tag, &extended].concat()
}

fn element_in(order: u8, format: u8, tag: &[u8], data: &[u8]) -> Vec<u8> {
    let n = if data.len() > 252 { 4 } else { 1 };
    let head = header(order, format, tag, n, data.len() as u64);
    [&head, data].concat()
}

/// An element of a big-endian group.
fn element(format: u8, tag: &str, data: &[u8]) -> Vec<u8> {
    element_in(MM, format, tag.as_bytes(), data)
}

fn string(tag: &str, text: &str) -> Vec<u8> {
    element(STRING, tag, text.as_bytes())
}

const END: &[u8] = b"~\0\0\0";

/// A group of `elements` in this byte order, with its terminator.
fn group(order: u8, tag: &str, elements: &[Vec<u8>]) -> Vec<u8> {
    [&element(order, tag, b"")[..], &elements.concat(), END].concat()
}

/// A MIE file: a main group.
fn mie(order: u8, elements: &[Vec<u8>]) -> Vec<u8> {
    group(order, "0MIE", elements)
}

/// A MIE file of one group in the Meta group.
fn meta(order: u8, tag: &str, elements: &[Vec<u8>]) -> Vec<u8> {
    mie(
        order,
        &[group(order, "Meta", &[group(order, tag, elements)])],
    )
}

/// The files, named by their number and `name`.
fn write(dir: &Scratch, files: &[(&str, Vec<u8>)]) -> Vec<PathBuf> {
    let name = |i: usize, name: &str| format!("{i} {name}.mie").replace(' ', "_");
    let files = files.iter().enumerate();
    files
        .map(|(i, (n, data))| dir.write(&name(i, n), data))
        .collect()
}

/// Read the files in one session with each request, in both orders. Returns
/// ExifTool's output for the literal one.
fn check_paths(paths: &[PathBuf]) -> String {
    let requests = |request: fn(&Path) -> Vec<String>| -> Vec<_> {
        paths.iter().map(|path| request(path)).collect()
    };
    let mut commands = requests(photostructure);
    check_commands(&commands);
    commands = requests(literal);
    let out = check_commands(&commands);
    commands.reverse();
    commands.extend(requests(photostructure));
    check_commands(&commands);
    out
}

fn check(files: &[(&str, Vec<u8>)]) -> String {
    let dir = Scratch::new();
    check_paths(&write(&dir, files))
}

/// Require that each file is Unsupported for a cause that contains the text.
fn check_unsupported(files: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    for (name, data, cause) in files {
        let why = unsupported(&literal(&dir.write("a.mie", data)));
        assert!(why.contains(cause), "{name}: {why}");
    }
}

/// Run vendored ExifTool to write a file.
fn exiftool(args: &[&str], file: &Path) {
    let mut perl = Command::new("perl");
    perl.arg(repo().join("third-party/exiftool/exiftool"));
    let out = perl.arg("-q").args(args).arg(file).output().expect("perl");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {stderr}");
}

// ExifTool's own sample, alone and in a session, with both requests and with
// requests for MIE groups and tags.
#[test]
fn sample_file_reads_like_perl() {
    let file = vendored("MIE.mie");
    let mut commands = vec![literal(Path::new(&file)), photostructure(Path::new(&file))];
    for args in [
        "-j -G1 -MIE:all",
        "-j -G0:1:2 -MIE-Doc:all --MIE-Doc:Comment*",
        "-j -G1 -MIE1-Doc:Title -MIE-Doc1:URL",
        "-j -G4 -MIE1:Title -MIE2:Title -MIE1-Doc1:Keywords",
        "-j -n -Title -Comment-fr_FR -1MIE-Image:all",
        "-j -b -ThumbnailImage -SubfileData",
        "-j -G:1:3 -x MIE-Doc:all -x MIE1-Camera:all -all",
    ] {
        commands.push(command(&format!("{args} FILE"), &file));
    }
    check_every_way(commands);
}

// Sidecars that ExifTool writes: MIE's own tags, blocks of other metadata,
// languages, units, both byte orders, and files that it changed or copied.
#[test]
fn written_sidecars_match_perl() {
    let dir = Scratch::new();
    let new = |name: &str, args: &[&str]| {
        let file = dir.write(name, b"");
        std::fs::remove_file(&file).expect("remove");
        exiftool(args, &file);
        file
    };
    let all: &[&str] = &[
        "-MIE:Title=Quiet harbor",
        "-MIE:Title-fr_CA=Port tranquille à midi",
        "-MIE:Keywords=boats",
        "-MIE:Keywords=low tide",
        "-MIE:Contributors=A. Example",
        "-MIE:CreateDate=2021:03:04 05:06:07",
        "-MIE:Comment=港の写真",
        "-MIE:ISO=200",
        "-MIE:GPSAltitude=12(ft)",
        "-MIE:Resolution=300x200(/cm)",
        "-MIE:FlashFired=Yes",
        "-XMP:Rating=4",
        "-XMP:Description=A small harbor",
        "-XMP:Subject=boats",
        "-XMP:Subject=dusk",
        "-EXIF:DateTimeOriginal=2021:03:04 05:06:07",
        "-EXIF:Artist=A. Example",
        "-IPTC:Keywords=dusk",
        "-IPTC:Caption-Abstract=Boats at dusk",
    ];
    let little = [&["-api", "ByteOrder=II"], all].concat();
    let changed = new("changed.mie", all);
    let change = [
        "-overwrite_original",
        "-MIE:Keywords=",
        "-XMP:Rating=2",
        "-MIE:Title=A longer title for the same harbor",
    ];
    exiftool(&change, &changed);
    let canon = vendored("Canon.jpg");
    let copied = new(
        "copied.mie",
        &["-tagsfromfile", &canon, "-all:all", "-MIE:all<all"],
    );
    let long = format!("-MIE:Title={}", "harbor ".repeat(60));
    let files = [
        new("title.mie", &["-MIE:Title=Quiet harbor"]),
        new("rating.mie", &["-XMP:Rating=4"]),
        new("all.mie", all),
        new("little.mie", &little),
        changed,
        copied,
        new("long.mie", &[&long, "-MIE:SubfileType=JPEG"]),
    ];
    let out = check_paths(&files);
    assert_has(
        &out,
        &[
            "\"MIE:Title\": \"Quiet harbor\"",
            "\"MIE:Title-fr_CA\": \"Port tranquille à midi\"",
            "\"MIE:Keywords\": [\"boats\",\"low tide\"]",
            "\"MIE:CreateDate\": \"2021:03:04 05:06:07\"",
            "\"MIE:Comment\": \"港の写真\"",
            "\"MIE:GPSAltitude\": \"12(ft)\"",
            "\"MIE:Resolution\": \"300x200(/cm)\"",
            "\"XMP:Rating\": 4",
            "\"XMP:Rating\": 2",
            "\"XMP:Subject\": [\"boats\",\"dusk\"]",
            "\"XMP:Description\": \"A small harbor\"",
            "\"IPTC:Caption-Abstract\": \"Boats at dusk\"",
            "\"EXIF:DateTimeOriginal\": \"2021:03:04 05:06:07\"",
            "\"File:ExifByteOrder\": \"Little-endian (Intel, II)\"",
            "\"File:MIMEType\": \"image/x-mie-jpeg\"",
        ],
    );
    // (with -z, ExifTool compresses the elements)
    let compressed = new("z.mie", &["-z", &long]);
    let cause = "compressed MIE element";
    assert_eq!(unsupported(&literal(&compressed)), cause);
}

/// MIE.pm's name of the table of the group at `path` in the main group.
fn table_name(path: &[&str]) -> String {
    let mut name = "Image::ExifTool::MIE::Main".to_owned();
    for tag in path {
        let table = get_tag_table(name.as_bytes()).unwrap().expect("a table");
        let subdir = hget(&hget(&table, tag.as_bytes()), b"SubDirectory");
        name = String::from_utf8(hget(&subdir, b"TagTable").to_bytes().into()).unwrap();
    }
    name
}

// Every tag of every table, as text and as numbers, with and without units.
#[test]
fn every_tag_matches_perl() {
    let mut files = Vec::new();
    for path in [
        &[][..],
        &["Meta"],
        &["Meta", "Audio"],
        &["Meta", "Camera"],
        &["Meta", "Camera", "Flash"],
        &["Meta", "Camera", "Lens"],
        &["Meta", "Camera", "Lens", "Extender"],
        &["Meta", "Camera", "Orientation"],
        &["Meta", "Document"],
        &["Meta", "Geo"],
        &["Meta", "Geo", "GPS"],
        &["Meta", "Geo", "UTM"],
        &["Meta", "Image"],
        &["Meta", "MakerNotes"],
        &["Meta", "MakerNotes", "Canon"],
        &["Meta", "MakerNotes", "Pentax"],
        &["Meta", "Preview"],
        &["Meta", "Thumbnail"],
        &["Meta", "Video"],
    ] {
        let table = get_tag_table(table_name(path).as_bytes()).unwrap().unwrap();
        let special = package_var("%Image::ExifTool::specialTags").unwrap();
        let tags: Vec<String> = hkeys(&table)
            .into_iter()
            .filter(|key| !hget(&special, key).is_true())
            .filter(|key| {
                let info = hget(&table, key);
                info.ref_type() != Some("HASH") || !hget(&info, b"SubDirectory").is_true()
            })
            .map(|key| String::from_utf8(key).unwrap())
            .collect();
        for (format, data, suffix) in [
            (STRING, &b"2021:03:04 05:06:07"[..], ""),
            (STRING, b"\xff\xd8\xff\xdbimage", ""),
            (0x40, b"\x01", ""),
            (0x41, b"\0\x03\0\x02", ""),
            (0x5b, b"\xff\xff\xff\xfd\0\0\0\x02", ""),
            (0x53, b"\0\0\0\x28\0\0\0\x01\0\0\0\x1e\0\0\0\x01", "(m)"),
            (0x53, b"\0\0\0\x01\0\0\0\0", ""),
        ] {
            let elements = tags
                .iter()
                .map(|tag| element(format, &format!("{tag}{suffix}"), data));
            let content = path
                .iter()
                .rev()
                .fold(elements.collect::<Vec<_>>(), |inner, tag| {
                    vec![group(MM, tag, &inner)]
                });
            files.push(("tags", mie(MM, &content)));
        }
    }
    let dir = Scratch::new();
    let paths = write(&dir, &files);
    // (PhotoStructure's request looks the positions up in Geolocation.dat)
    let commands: Vec<_> = paths.iter().map(|path| literal(path)).collect();
    let out = check_commands(&commands);
    assert_has(
        &out,
        &[
            "\"MIE:FlashFired\": \"Yes\"",
            "\"MIE:GPSMeasureMode\": \"Unknown (3 2)\"",
            "\"MIE:ImageSize\": \"3x2\"",
            "\"MIE:PreviewImage\": \"(Binary data 9 bytes",
            "\"MIE:FocusDistance\": \"40 30(m)\"",
        ],
    );
}

// Every value format, and codes of none, in both byte orders: no data, less
// than one value, one, several, and a part of another; and with units.
#[test]
fn value_formats_match_perl() {
    let mut files = Vec::new();
    let bytes: Vec<u8> = (0..24).map(|i: u8| i.wrapping_mul(0x4b) ^ 0x80).collect();
    let text = [&b"ab"[..], &[0xe9, b'c', 0, 0, b'd', b'e', 0, 0, 0, 0]].concat();
    for order in ORDERS {
        // (0x10 and 0x18 are groups, and 4 is the flag for compressed data)
        for format in (0..=255).filter(|f| f & 4 == 0 && f & 0xf7 != 0x10) {
            // (Perl's extended UTF-8: see below)
            let wide = matches!(format, 0x2a | 0x3a);
            // (a list in another tag is Unsupported)
            let list = matches!(format, 0x30 | 0x38..=0x3a);
            let mut elements = Vec::new();
            for (i, len) in [0, 1, 2, 3, 4, 7, 8, 9, 16, 24].into_iter().enumerate() {
                let data = if wide { &[0; 24][..len] } else { &bytes[..len] };
                let tag = if list { "Keywords" } else { &format!("A{i}") };
                elements.push(element_in(order, format, tag.as_bytes(), data));
                let tag = format!("A{i}u(m/s)");
                elements.push(element_in(order, format, tag.as_bytes(), data));
            }
            let tag: &[u8] = if list { b"Keywords" } else { b"Text" };
            elements.push(element_in(order, format, tag, &text));
            files.push(("format", meta(order, "Document", &elements)));
        }
    }
    let out = check(&files);
    assert_has(&out, &["(m/s)\"", "\"MIE:A0\": \"\""]);
}

// Text in each format: characters of two to four bytes, surrogates, and codes
// that aren't characters; nulls and lists; and long values of unknown tags.
#[test]
fn text_matches_perl() {
    let mut files = Vec::new();
    for order in ORDERS {
        let wide = |n: usize, codes: &[u64]| -> Vec<u8> {
            codes.iter().flat_map(|&code| int(order, n, code)).collect()
        };
        let chars = [0x41, 0xe9, 0x6e2f, 0xffff, 0xd83d, 0xde00, 0xfeff, 0x42];
        let list = [0, 0x41, 0, 0, 0x42, 0x43, 0, 0];
        let long = "0123456789".repeat(30);
        let mut elements = Vec::new();
        let mut add = |tag: &str, format: u8, data: &[u8]| {
            elements.push(element_in(order, format, tag.as_bytes(), data));
        };
        for tag in ["Keywords", "Unknown"] {
            add(tag, 0x29, &wide(2, &chars));
            add(tag, 0x29, &wide(2, &[0x41, 0, 0x42]));
            add(tag, 0x2a, &wide(4, &chars));
            add(tag, 0x2a, &wide(4, &[0x1f600, 0x10_ffff, 0x11_0000]));
            add(tag, 0x2a, &wide(4, &[0x3ff_ffff, 0x7fff_ffff]));
            add(tag, 0x28, "Zoë\0x".as_bytes());
            add(tag, STRING, b"Zo\xeb");
            add(tag, STRING, b"42");
            add(tag, STRING, b"");
            add(tag, STRING, long.as_bytes());
            add(tag, STRING, &long.as_bytes()[..60]);
            add(tag, STRING, &long.as_bytes()[..61]);
            add(tag, 0, long.as_bytes());
            add(tag, 0x40, &[200; 40]);
        }
        let long_list = [&long, "\0b"].concat();
        for tag in ["Keywords", "Keywords-en_US", "Unknown(a)", "Title(a)"] {
            add(tag, 0x39, &wide(2, &list));
            add(tag, 0x3a, &wide(4, &list));
            add(tag, 0x38, "Zoë\0x\0\0".as_bytes());
            add(tag, STRING_LIST, b"one");
            add(tag, STRING_LIST, b"\0\0one\0two\0");
            add(tag, STRING_LIST, b"\0\0");
            add(tag, STRING_LIST, b"");
            add(tag, STRING_LIST, long.replace("9", "\0").as_bytes());
            add(tag, STRING_LIST, long_list.as_bytes());
        }
        files.push(("text", meta(order, "Document", &elements)));
        let one = |e| ("one", meta(order, "Document", &[e]));
        files.extend(elements.into_iter().map(one));
    }
    let out = check(&files);
    let expected = [
        "\"MIE:Keywords\": [\"\",\"\",\"one\",\"two\"]",
        "\"MIE:Keywords\": [\"\",\"A\",\"\",\"BC\"]",
        "01234[...]\"", // (LimitLongValues is 60)
    ];
    assert_has(&out, &expected);
    // (Perl's own form of UTF-8, of up to 13 bytes)
    let code = element(0x2a, "Title", b"\x80\0\0\0");
    check_unsupported(&[("wide", mie(MM, &[code]), "Perl's extended UTF-8")]);
}

// DataLengths in one, two, four and eight bytes, in both byte orders: of
// values, of free space, of groups, of terminators and of the file's header.
#[test]
fn data_lengths_match_perl() {
    let mut files = Vec::new();
    let next = string("Zz", "next");
    for order in ORDERS {
        for n in [1, 2, 4, 8] {
            for len in [0, 1, 252, 253, 300, 70_000] {
                if (n == 1 && len > 252) || (n == 2 && len > 0xffff) {
                    continue;
                }
                let data = vec![b'x'; len];
                let sized = |format, tag: &[u8]| {
                    [header(order, format, tag, n, len as u64), data.clone()].concat()
                };
                let elements = [
                    sized(STRING, b"Aa"),
                    sized(FREE, b"Bb"),
                    sized(FREE, b"b b"),
                    next.clone(),
                ];
                files.push(("value", mie(order, &elements)));
                let end = sized(0, b"");
                let inner = [element(order, "Meta", b""), next.clone(), end.clone()].concat();
                let main = [element(order, "0MIE", b""), inner, next.clone(), end].concat();
                files.push(("terminators", [&main[..], &main].concat()));
            }
            let content = [
                next.clone(),
                group(order, "Meta", std::slice::from_ref(&next)),
            ]
            .concat();
            for content in [&content[..], &[&content[..], END].concat(), b""] {
                let head = header(order, order, b"Meta", n, content.len() as u64);
                files.push(("group", mie(order, &[head, content.to_vec(), next.clone()])));
                // (the length in the file's header is skipped, whatever it says)
                let head = header(order, order, b"0MIE", n, content.len() as u64);
                files.push(("file", [&head[..], &next, END].concat()));
            }
            // more than there is, and too much
            for len in [100, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, u64::MAX] {
                for format in [STRING, FREE, order, order ^ 8, 0] {
                    for tag in [&b"Aa(m)"[..], b"a a", b""] {
                        if format & 0xf7 == 0x10 && tag == b"a a" {
                            continue; // (Unsupported: see below)
                        }
                        let head = header(order, format, tag, n, len);
                        files.push(("too long", mie(order, &[head, next.clone()])));
                    }
                }
            }
        }
    }
    let out = check(&files);
    assert_has(
        &out,
        &[
            "Can't read Aa (DataLength > 2GB not yet supported)",
            "Can't read  (DataLength > 2GB",
            "Unexpected end of file",
        ],
    );
}

// Groups: empty, nested, repeated, in the data of an element, and without a
// terminator; in the other byte order than the group around them; unknown ones;
// and several main groups, whose numbers are in the group names.
#[test]
fn groups_match_perl() {
    let title = |text: &str| string("Title", text);
    let number = |order| element_in(order, 0x41, b"ISO", &int(order, 2, 100));
    let doc = |text| group(MM, "Document", &[title(text)]);
    let empty = |tag| group(MM, tag, &[]);
    let mixed = |outer: u8, inner: u8| {
        let camera = [number(inner), number(outer)];
        let elements = [group(inner, "Camera", &camera), number(outer)];
        mie(outer, &[group(inner, "Meta", &elements), number(outer)])
    };
    let in_data = |order: u8, content: &[u8]| {
        let content = element_in(MM, order, b"Meta", content);
        mie(MM, &[content, string("Zz", "next")])
    };
    let one = mie(MM, &[group(MM, "Meta", &[doc("a"), doc("b")]), doc("c")]);
    let plain = mie(MM, &[doc("a")]);
    let other = mie(II, &[group(II, "Meta", &[doc("d"), doc("e")])]);
    let nested = in_data(MM, &[doc("a"), number(MM), doc("b"), END.into()].concat());
    let exif = element(
        0,
        "EXIF",
        &tiff_with("II", &[(0x10e, 2, 5, b"text\0")], &[]),
    );
    let files = [
        ("empty", mie(MM, &[])),
        ("empty", mie(II, &[empty("Meta"), empty("Meta")])),
        ("orders", mixed(MM, II)),
        ("orders", mixed(II, MM)),
        ("one", one.clone()),
        ("two", [&one[..], &other].concat()),
        ("three", [&other[..], &one, &one].concat()),
        ("in data", nested.clone()),
        ("in data twice", in_data(II, &[nested, END.into()].concat())),
        ("in data without end", in_data(MM, &doc("a"))),
        (
            "data after end",
            in_data(MM, &[doc("a"), END.into(), doc("b")].concat()),
        ),
        ("not a group in data", in_data(MM, b"some data")),
        ("EXIF in data", in_data(MM, &[exif, END.into()].concat())),
        (
            "unknown",
            mie(
                MM,
                &[
                    group(MM, "Foo", &[title("a"), group(II, "Bar", &[title("b")])]),
                    group(MM, "a b", &[title("c")]),
                    group(MM, "Meta(x)", &[title("d")]),
                    group(MM, "0Type", &[title("e")]),
                    // (a group in one named "0" has no parent)
                    group(MM, "0", &[group(MM, "Foo", &[string("2MIME", "a/b")])]),
                ],
            ),
        ),
        (
            "maker notes",
            meta(
                MM,
                "MakerNotes",
                &["Casio", "Canon", "Sony"].map(|t| group(MM, t, &[title(t)])),
            ),
        ),
        ("after end", [&plain[..], b"~\x10\x04\0Meta"].concat()),
        ("after end", [&plain[..], b"~\x11\x04\x000MIE"].concat()),
        ("after end", [&plain[..], b"12345678"].concat()),
        ("after end", [&plain[..], b"~"].concat()),
        ("after end", [&plain[..], b"\n"].concat()),
    ];
    let out = check(&files);
    let expected = [
        "Non-standard file-level MIE element",
        "Invalid MIE file-level data",
        "Truncated MIE element header",
        "Unexpected end of file",
        "Invalid sync byte",
        "\"EXIF:ImageDescription\": \"text\"",
    ];
    assert_has(&out, &expected);
    let dir = Scratch::new();
    let file = dir.write("a.mie", &[&one[..], &other, &one].concat());
    let file = file.to_str().unwrap();
    let requests = [
        "-j -a -G1 -all FILE",
        "-j -a -G1:4 -MIE1:all FILE",
        "-j -a -G1:4 -MIE2:all FILE",
        "-j -a -G1:4 -MIE3-Doc:all FILE",
        "-j -a -G1:4 -MIE-Doc:all FILE",
        "-j -a -G1:4 -MIE-Doc2:all FILE",
        "-j -a -G1:4 -MIE1-Doc1:all FILE",
        "-j -a -G1:4 -MIE2-Doc2:all FILE",
        "-j -a -G1:4 -MIE3-Doc1:Title FILE",
        "-j -a -G:0:1:2:3:4 -1MIE2-Doc:all FILE",
        "-j -a -G1 -x MIE2:all -x MIE-Doc1:all -all FILE",
    ];
    check_every_way(requests.map(|text| command(text, file)).into());
}

/// `depth` groups, each inside the one before.
fn nested(depth: usize) -> Vec<u8> {
    let inner = string("Zz", "inner");
    mie(
        MM,
        &[(0..depth).fold(inner, |inner, _| group(MM, "Aa", &[inner]))],
    )
}

// At the 100th group inside another, Perl warns about the recursion.
#[test]
fn deep_groups_match_perl_or_are_unsupported() {
    let out = check(&[("deep", nested(98))]);
    assert_has(&out, &["\"MIE:Zz\": \"inner\""]);
    check_unsupported(&[
        ("deep", nested(99), "deep recursion"),
        ("deeper", nested(5000), "deep recursion"),
    ]);
}

// Tag names: in and out of order, repeated, invalid, empty, one character,
// digits, with a newline; with units and languages, or something like them.
#[test]
fn tag_names_match_perl() {
    let names = [
        "Title",
        "Title",
        "Aaa",
        "a",
        "1",
        "42",
        "1abc",
        "_",
        "-",
        "a-b",
        "A b",
        "caf\u{e9}",
        "Title\n",
        "Title(a)\n",
        "Title()",
        "Title(a)",
        "Title(a)(b)",
        "Title(a)b",
        "Title(",
        "()",
        "(a)",
        "Title(a\nb)",
        "Title-en_US",
        "Title-en_US",
        "Title-en_US\n",
        "Title-en-US",
        "Title-EN_us",
        "Title-en_USA",
        "Title-xx_YY(m)",
        "Title(m)-xx_YY",
        "Zoo-en_US",
        "Zoo",
        "Zoo-en_US",
        "Zoo-fr_FR",
        "Keywords-en_US",
        "Keywords-en_US",
        "CreateDate-en_US",
        "ISO-en_US",
        "ISO",
        "0Type-en_US",
        "Document-en_US",
        "XMP-en_US",
        "data-en_US",
        "-en_US",
        "Name",
        "PrintConv",
    ];
    let elements: Vec<_> = names.iter().map(|name| string(name, "text")).collect();
    let long = "n".repeat(255);
    let mut files = vec![
        ("root", mie(MM, &elements)),
        ("long", mie(MM, &[string(&long, "text")])),
    ];
    for tag in ["Document", "Camera", "Image", "Foo"] {
        files.push(("all", meta(MM, tag, &elements)));
    }
    for name in names {
        let free = element(FREE, name, b"free");
        let mut elements = vec![string(name, "a"), free, string(name, "b")];
        files.push(("name", mie(II, &elements)));
        if name.starts_with("Keywords") || name.ends_with("(a)") {
            elements.push(element(STRING_LIST, name, b"a\0b"));
        }
        files.push(("name", meta(MM, "Document", &elements)));
    }
    let out = check(&files);
    let expected = [
        "MIE tag 'Aaa' out of sequence",
        "Invalid MIE tag name",
        "\"MIE:Title-en_US\": \"text\"",
        "\"MIE:Title\": \"text(a)(b)\"",
        "\"MIE:Keywords-en_US\"",
    ];
    assert_has(&out, &expected);
}

// The MIME type of the file with that of the file inside it.
#[test]
fn mime_types_match_perl() {
    let mut files = Vec::new();
    for tag in ["0Type", "2MIME", "0Type(a)", "2MIME-en_US"] {
        for text in [
            "JPEG",
            "TIFF",
            "jpeg",
            "MOV",
            "image/png",
            "audio/x-wav",
            "a/b/c",
            "a/",
            "/b",
            "/",
            "x-/x-",
            "",
            "0",
            "none",
        ] {
            files.push(("type", mie(MM, &[string(tag, text)])));
        }
    }
    let both = [
        string("0Type", "PNG"),
        string("2MIME", "image/png"),
        element(0x40, "2MIME", b"a"),
    ];
    files.push(("numbers", mie(MM, &both)));
    files.push(("both", mie(MM, &both[..2])));
    files.push(("cut", mie(MM, &both[..1])[..20].to_vec()));
    let one = mie(MM, &both[..2]);
    files.push(("twice", [&one[..], &one].concat()));
    let out = check(&files);
    let expected = [
        "image/x-mie-jpeg",
        "image/x-mie-png",
        "a/x-mie-b",
        "image/x-mie-png-png",
    ];
    assert_has(&out, &expected);
}

const IPTC: &[u8] = b"\x1c\x02\0\0\x02\0\x02\x1c\x02\x05\0\x04name\x1c\x02\x19\0\x03key";
const XMP: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
    xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
    xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmlns:dc='http://purl.org/dc/elements/1.1/' \
    xmp:Rating='3'><dc:subject><rdf:Bag><rdf:li>one</rdf:li><rdf:li>two</rdf:li></rdf:Bag>\
    </dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>";

// Blocks of other metadata and embedded images, in the file, in a group in an
// element's data, and twice; damaged; and with tags before and after them.
#[test]
fn embedded_blocks_match_perl() {
    let icc = profile(&[(b"cprt", typed(b"text", b"public\0"))]);
    let thumbnail = [
        (0x201, 4, 1, &[0, 0, 0, 0x60][..]),
        (0x202, 4, 1, &[0, 0, 0, 0x10]),
        (0x8769, 4, 1, &[0, 0, 0, 8]), // (the directory that it is in)
    ];
    let make = |order| {
        tiff_with(
            order,
            &[(0x10f, 2, 5, b"Acme\0"), (0x112, 3, 1, b"\0\x01")],
            &[],
        )
    };
    let exifs = [make("II"), make("MM"), tiff_with("MM", &thumbnail, &[])];
    let mut blocks: Vec<(&str, &[u8])> = vec![
        ("IPTC", IPTC),
        ("IPTC", b"not IPTC"),
        ("XMP", XMP),
        ("XMP", b"not XMP"),
        ("XMP", b""),
        ("XMP", b"   "),
        ("ICCProfile", &icc),
        ("ICCProfile", &icc[..140]),
        ("ICCProfile", b"short"),
        ("EXIF", b"II*\0"),
        ("EXIF", b"not TIFF data"),
        ("EXIF", b""),
    ];
    for exif in &exifs {
        blocks.extend([("EXIF", &exif[..]), ("EXIF", &exif[..exif.len() / 2])]);
    }
    let mut files = Vec::new();
    for (tag, block) in &blocks {
        for order in ORDERS {
            let words = element_in(order, STRING_LIST, b"Keywords", b"a\0b");
            let words = group(order, "Document", &[words]);
            let inner = [
                words.clone(),
                element_in(order, 0, tag.as_bytes(), block),
                words,
            ];
            let end = END.to_vec();
            let in_data = element_in(order, order, b"Meta", &[inner.concat(), end].concat());
            files.push(("block", mie(order, &[group(order, "Meta", &inner)])));
            files.push(("block in data", mie(order, &[string("Aa", "x"), in_data])));
            let twice = [&inner[..], &inner].concat();
            files.push(("block twice", mie(order, &[group(order, "Meta", &twice)])));
        }
    }
    let all: Vec<_> = blocks
        .iter()
        .map(|(tag, data)| element(0x20, tag, data))
        .collect();
    files.push(("all", mie(MM, &[group(MM, "Meta", &all)])));
    for data in [
        &b"\xff\xd8\xff\xdbimage"[..],
        b"x\xd8\xff\xdbimage",
        b"not one",
        b"none",
        b"",
    ] {
        for tag in ["Image", "Preview", "Thumbnail", "Audio"] {
            let size = element(0x41, "ImageSize", b"\0\x03\0\x02");
            files.push(("image", meta(MM, tag, &[size, element(0, "data", data)])));
        }
        files.push((
            "file",
            mie(MM, &[element(0, "data", data), element(0, "rsrc", data)]),
        ));
    }
    let out = check(&files);
    let expected = [
        "\"IPTC:ObjectName\": \"name\"",
        "\"XMP:Subject\": [\"one\",\"two\"]",
        "\"ICC_Profile:ProfileCopyright\": \"public\"",
        "\"EXIF:Make\": \"Acme\"",
        "\"MIE:Keywords\": [\"a\",\"b\"]",
        "\"MIE:SubfileData\": \"(Binary data 9 bytes",
        "\"MIE:FullSizeImage\": \"(Binary data 9 bytes",
    ];
    assert_has(&out, &expected);
}

// A small file with a bit of everything, cut at every length and with every
// byte of it changed.
#[test]
fn damaged_files_match_perl_or_are_unsupported() {
    let elements = [
        string("0Type", "JPEG"),
        group(
            II,
            "Meta",
            &[
                group(
                    MM,
                    "Document",
                    &[string("Title(a)", "text"), element(FREE, "Zz", b"free")],
                ),
                element_in(II, STRING, b"Aa-en_US", &[b'x'; 253]),
            ],
        ),
        [&header(MM, 0, b"zmd5", 2, 3)[..], b"\0\x01\x02"].concat(),
    ];
    let whole = mie(MM, &elements);
    let mut files: Vec<_> = (9..whole.len())
        .map(|len| ("cut", whole[..len].to_vec()))
        .collect();
    files.retain(|(_, data)| data.len() < 130 || data.len() > whole.len() - 20);
    check(&files);
    let mut native = Vec::new();
    let dir = Scratch::new();
    for i in (8..whole.len()).filter(|i| !(130..whole.len() - 20).contains(i)) {
        for change in [0x01, 0x04, 0x20, 0x80] {
            let mut data = whole.clone();
            data[i] ^= change;
            let file = dir.write(&format!("{i}_{change}.mie"), &data);
            let argv = literal(&file);
            let read = move || {
                let argv: Vec<&[u8]> = argv.iter().map(|a| a.as_bytes()).collect();
                crate::json::exiftool_main(&argv).is_ok()
            };
            if std::thread::spawn(read).join().expect("native read") {
                native.push(file);
            }
        }
    }
    assert!(native.len() > 400, "{}", native.len());
    check_paths(&native);
}

// What the engine leaves to ExifTool: compressed elements, blocks that need a
// module that isn't ported, and data at which Perl warns or dies.
#[test]
fn unported_parts_are_unsupported() {
    let in_meta = |element: Vec<u8>| mie(MM, &[group(MM, "Meta", &[element])]);
    let vrd = element(0, "VRD", b"CANON OPTIONAL DATA\0");
    check_unsupported(&[
        (
            "value",
            mie(MM, &[element(0x24, "Aa", b"x")]),
            "compressed MIE element",
        ),
        (
            "empty",
            mie(MM, &[element(0x24, "Aa", b"")]),
            "compressed MIE element",
        ),
        (
            "group",
            mie(MM, &[element(0x14, "Meta", b"x")]),
            "compressed MIE element",
        ),
        (
            "name",
            mie(MM, &[element(0x14, "a b", b"x")]),
            "compressed MIE element",
        ),
        (
            "free",
            mie(MM, &[element(0x84, "Aa", b"x")]),
            "compressed MIE element",
        ),
        (
            "ID3",
            in_meta(element(0, "ID3", b"ID3")),
            "ID3::ProcessID3Dir",
        ),
        (
            "VRD",
            meta(MM, "MakerNotes", &[group(MM, "Canon", &[vrd])]),
            "CanonVRD",
        ),
        (
            "Meta",
            mie(MM, &[element(0, "Meta", b"x")]),
            "MIE::ProcessMIE",
        ),
        (
            "EXIF",
            in_meta(group(MM, "EXIF", &[])),
            "MIE group with the table",
        ),
        (
            "name",
            mie(MM, &[element(MM, "a b", END)]),
            "invalid name (Perl warns)",
        ),
        (
            "list",
            in_meta(group(MM, "Preview", &[element(STRING_LIST, "data", b"a")])),
            "a list in a MIE tag",
        ),
        (
            "empty list",
            mie(MM, &[element(STRING_LIST, "data", b"")]),
            "a list in a MIE tag",
        ),
        (
            "unknown list",
            mie(MM, &[element(STRING_LIST, "Warning", b"a\0b")]),
            "a list in a MIE tag",
        ),
        (
            "MIME type",
            mie(MM, &[string("0Type", "JPEG"), string("MIMEType", "image")]),
            "a MIMEType without a '/'",
        ),
        (
            "GROUPS",
            mie(MM, &[string("GROUPS", "x")]),
            "internal ExifTool variable",
        ),
        (
            "VARS",
            mie(MM, &[string("VARS-en_US", "x")]),
            "internal ExifTool variable",
        ),
    ]);
    // (compressed data that isn't read)
    check(&[
        (
            "name",
            mie(MM, &[element(0x24, "a b", b"x"), string("Zz", "x")]),
        ),
        ("cut", mie(MM, &[header(MM, 0x24, b"Aa", 1, 99)])),
    ]);
}

// Tags that an earlier file added: only the language of an unknown tag depends
// on them.
#[test]
fn tags_of_earlier_files_match_perl() {
    let doc = |elements: &[Vec<u8>]| meta(MM, "Document", elements);
    let language = doc(&[string("a-en_US", "x")]);
    let cause = "an unknown MIE tag with a language";
    check_depends("mie", &doc(&[string("a", "x")]), &language, cause);
    let known = doc(&[
        string("Title-en_US", "x"),
        string("ISO", "x"),
        string("a", "x"),
    ]);
    let added = ["Title", "Title-en_US", "ISO-en_US", "ISO", "a-en_US", "a"];
    check_answered("mie", &doc(&added.map(|tag| string(tag, "y"))), &known);
    let both = doc(&[string("a", "x"), string("a-en_US", "x")]);
    check(&[("one", both.clone()), ("other", language), ("one", both)]);
}

/// The last elements of a MIE trailer: the signature and the terminator, with
/// a length of 4 or 8 bytes that says `len`.
fn trailer_end(order: u8, n: usize, len: u64) -> Vec<u8> {
    let length = int(order, n, len);
    let head = [b"~\0\x04\0zmie~\0\0", &[n as u8 + 2][..]].concat();
    [&head, &length[..], &[order, n as u8]].concat()
}

/// A MIE trailer of one main group whose length is wrong by `wrong`.
fn trailer(order: u8, n: usize, wrong: i64, elements: &[Vec<u8>]) -> Vec<u8> {
    let mut out = [element(order, "0MIE", b""), elements.concat()].concat();
    let len = out.len() + 8 + 4 + n + 2;
    out.extend(trailer_end(order, n, (len as i64 + wrong) as u64));
    out
}

/// A Title in a Document group.
fn titled(order: u8, title: &str) -> [Vec<u8>; 1] {
    [group(order, "Document", &[string("Title", title)])]
}

/// A PhotoMechanic trailer with a ColorClass of 3.
const EDITS: &[u8] = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl";

const TITLE: &str = "\"MIE:Title\": \"tail\"";
const COLOR: &str = "\"PhotoMechanic:ColorClass\"";
/// A tag of [`jpeg_with`]'s JPEG.
const CANON: &str = "\"EXIF:Make\": \"Canon\"";

// Trailers of both lengths in both byte orders; several main groups; with other
// data around them; and with every kind of block and value in them.
#[test]
fn trailers_match_perl() {
    let jpeg = jpeg_with(&[]);
    let after = |trailers: &[&[u8]]| [&jpeg[..], &trailers.concat()].concat();
    let tail = |order, n| trailer(order, n, 0, &titled(order, "tail"));
    let one = tail(MM, 4);
    let other = trailer(II, 8, 0, &titled(II, "other"));
    let blocks = [
        string("2MIME", "image/png"),
        group(
            MM,
            "Meta",
            &[
                element(
                    0,
                    "EXIF",
                    &tiff_with("II", &[(0x10e, 2, 5, b"text\0")], &[]),
                ),
                element(0, "IPTC", IPTC),
                element(0, "XMP", XMP),
                group(MM, "Document", &[element(STRING_LIST, "Keywords", b"a\0b")]),
            ],
        ),
    ];
    let blocks = trailer(MM, 4, 0, &blocks);
    let long = [string("Aa", &"x".repeat(70_000)), string("Title", "tail")];
    let long = trailer(MM, 4, 0, &[group(MM, "Document", &long)]);
    let after_edits = after(&[EDITS, &one]);
    let newline = [&tail(MM, 8)[..], b"\n"].concat();
    let cases = [
        ("MM 4", after(&[&one]), TITLE),
        ("MM 8", after(&[&tail(MM, 8)]), TITLE),
        ("II 4", after(&[&tail(II, 4)]), TITLE),
        ("II 8", after(&[&tail(II, 8)]), TITLE),
        ("empty", after(&[&trailer(MM, 4, 0, &[])]), CANON),
        ("two", after(&[&one, &other]), "\"MIE:Title\": \"other\""),
        ("two reversed", after(&[&other, &one]), TITLE),
        ("three", after(&[&one, &other, &one]), TITLE),
        ("after junk", after(&[b"some junk", &one]), TITLE),
        ("junk between", after(&[&other, b"junk", &one]), TITLE),
        ("after another", after_edits.clone(), COLOR),
        ("before another", after(&[&one, EDITS]), TITLE),
        ("two before another", after(&[&one, &other, EDITS]), COLOR),
        ("around another", after(&[&other, EDITS, &one]), COLOR),
        ("before junk", after(&[&one, b"some junk"]), CANON),
        ("before a newline", after(&[&newline]), CANON),
        ("blocks", after(&[&blocks]), "image/jpeg-png"),
        (
            "blocks twice",
            after(&[&blocks, &blocks]),
            "image/jpeg-png-png",
        ),
        ("long", after(&[&long]), TITLE),
        // (a group that isn't a trailer, before one that is)
        (
            "file before",
            after(&[&mie(MM, &titled(MM, "a")), &one]),
            TITLE,
        ),
    ];
    check_files(&cases);
    let dir = Scratch::new();
    let files: Vec<_> = cases
        .iter()
        .map(|(name, data, _)| dir.write(&format!("{name}.jpg").replace(' ', "_"), data))
        .collect();
    check_paths(&files);
}

// Trailers whose length is wrong or whose groups are damaged, alone and before
// another one.
#[test]
fn damaged_trailers_match_perl() {
    let jpeg = jpeg_with(&[]);
    let mut cases = Vec::new();
    let mut add = |name: &'static str, end: &[u8]| {
        cases.push((name, [&jpeg[..], end].concat(), CANON));
        cases.push((name, [&jpeg[..], end, EDITS].concat(), CANON));
    };
    for order in ORDERS {
        for n in [4, 8] {
            let tail = |wrong| trailer(order, n, wrong, &titled(order, "tail"));
            for wrong in [
                -60,
                -30,
                -14,
                -8,
                -1,
                1,
                4,
                10,
                100,
                2000,
                5000,
                1 << 31,
                -100_000,
            ] {
                add("length", &tail(wrong));
                add("length after one", &[tail(0), tail(wrong)].concat());
                add("length before one", &[tail(wrong), tail(0)].concat());
            }
            // (lengths from none to a little more than the smallest)
            for len in (0..20).chain([u64::MAX, 1 << 63, 0xffff_ffff]) {
                add("end", &trailer_end(order, n, len));
            }
            let whole = tail(0);
            for at in 0..whole.len() {
                let mut changed = whole.clone();
                changed[at] ^= 0x21;
                add("changed", &changed);
                // (which leaves the length wrong by one)
                let cut = [&whole[..at], &whole[at + 1..]].concat();
                add("cut", &cut);
            }
            // (its group ends too early, or not at all)
            add(
                "ends early",
                &trailer(order, n, 0, &[END.into(), string("Aa", "x")]),
            );
            let open = element_in(order, order, b"Meta", b"");
            add("no end", &trailer(order, n, 0, &[open]));
            let long = header(order, STRING, b"Aa", 4, 1000);
            add("too long", &trailer(order, n, 0, &[long]));
            let next = string("Zz", &"next ".repeat(300));
            let long = header(order, STRING, b"Aa", 2, 60);
            add(
                "eats the end",
                &trailer(order, n, 0, &[string("Title", "x"), long, next]),
            );
        }
    }
    check_files(&cases);
}

// Trailers of files other than JPEG, and in an image inside a file.
#[test]
fn trailers_of_other_files_match_perl() {
    let dir = Scratch::new();
    let sample = |name| std::fs::read(vendored(name)).expect("a sample");
    let tiff = tiff_with("II", &[(0x10f, 2, 5, b"Acme\0")], &[]);
    let one = trailer(MM, 4, 0, &titled(MM, "tail"));
    let wrong = trailer(MM, 4, 1, &titled(MM, "tail"));
    // (this sample ends with a CanonVRD trailer)
    let mut crw = sample("CanonRaw.crw");
    let vrd = crw.windows(20).rposition(|w| w == b"CANON OPTIONAL DATA\0");
    crw.truncate(vrd.map_or(crw.len(), |at| at - 0x20));
    let mut files = Vec::new();
    for (n, tail) in [one.clone(), wrong, [&one[..], EDITS].concat()]
        .iter()
        .enumerate()
    {
        for (name, data) in [
            ("a.tif", &tiff),
            ("b.tif", &sample("GeoTiff.tif")),
            ("c.gif", &sample("GIF.gif")),
            ("d.png", &sample("PNG.png")),
        ] {
            files.push(dir.write(&format!("{n}{name}"), &[&data[..], tail].concat()));
        }
    }
    let out = check_paths(&files);
    // (GIF and PNG files have no trailers)
    assert_eq!(out.matches(TITLE).count(), 4, "{out}");
    let movie = [sample("QuickTime.mov"), one].concat();
    let file = dir.write("a.mov", &movie);
    assert_eq!(unsupported(&literal(&file)), "MIE trailer");
}

// Trailers that ExifTool writes: a sidecar made into a trailer, and changed as
// part of the image; asked for by group; and one whose elements it compressed.
#[test]
fn written_trailers_match_perl() {
    let dir = Scratch::new();
    let make = |name: &str, args: &[&str], image: &str| {
        let sidecar = dir.write(&format!("{name}.mie"), b"");
        std::fs::remove_file(&sidecar).expect("remove");
        exiftool(&[&["-MIE:TrailerSignature=1"], args].concat(), &sidecar);
        let sidecar = std::fs::read(sidecar).expect("a sidecar");
        let image = std::fs::read(vendored(image)).expect("an image");
        let extension = if image.starts_with(b"\xff") {
            "jpg"
        } else {
            "tif"
        };
        dir.write(&format!("{name}.{extension}"), &[image, sidecar].concat())
    };
    let tags: &[&str] = &[
        "-MIE:Title=Quiet harbor",
        "-MIE:Keywords=boats",
        "-MIE:Keywords=low tide",
        "-MIE:CreateDate=2021:03:04 05:06:07",
        "-MIE:Comment-fr_CA=à midi",
        "-XMP:Rating=4",
    ];
    let changed = make("changed", tags, "Canon.jpg");
    let change = [
        "-overwrite_original",
        "-MIE:Title=A longer title",
        "-MIE:Keywords=",
        "-EXIF:Artist=A. Example",
    ];
    exiftool(&change, &changed);
    let little = [&["-api", "ByteOrder=II"], tags].concat();
    let files = [
        make("new", tags, "Canon.jpg"),
        make("little", &little, "Canon.jpg"),
        changed,
        make("tiff", tags, "GeoTiff.tif"),
    ];
    let out = check_paths(&files);
    assert_has(
        &out,
        &[
            "\"MIE:Title\": \"Quiet harbor\"",
            "\"MIE:Title\": \"A longer title\"",
            "\"MIE:Comment-fr_CA\": \"à midi\"",
            "\"MIE:TrailerSignature\"",
            "\"XMP:Rating\": 4",
            "\"MIE:Keywords\": [\"boats\",\"low tide\"]",
        ],
    );
    let file = files[0].to_str().unwrap();
    let requests = [
        "-MIE:all",
        "-MIE-Doc:Title -Make",
        "-fast -all",
        "-trailer:all -all",
    ];
    let requests = requests.map(|args| command(&format!("-j -G1 {args} FILE"), file));
    check_commands(&requests);
    let compressed = make("compressed", &["-z", tags[0], tags[5]], "Canon.jpg");
    assert_eq!(unsupported(&literal(&compressed)), "compressed MIE element");
}
