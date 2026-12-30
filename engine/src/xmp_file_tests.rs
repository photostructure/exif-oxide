//! Files that XMP.pm reads whole (XMP sidecars, SVG, INX and other XML), against
//! vendored ExifTool. The files are made here, but for ExifTool's own.

use crate::icc_profile_tests::{
    check_commands, check_session, jpeg_with, Scratch, MAIN_THREAD_STACK,
};
use crate::jpeg_tests::unsupported_cause;
use crate::rejected_file_tests::check;
use crate::replay::tests::repo;
use crate::trace_check::tests::check_file;
use crate::xmp_tests::jpeg_with_xmp;

const NAMESPACES: &str = "xmlns:dc='http://purl.org/dc/elements/1.1/' \
    xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmlns:foo='http://example.com/foo/'";

/// An rdf:RDF element with these elements.
fn rdf(elements: &str) -> String {
    format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' {NAMESPACES}>\
         {elements}</rdf:RDF>"
    )
}

/// One rdf:Description with a title in one language, a rating and a list.
fn description(title: &str) -> String {
    format!(
        "<rdf:Description rdf:about='' xmp:Rating='3'><dc:title><rdf:Alt>\
         <rdf:li xml:lang='x-default'>{title}</rdf:li></rdf:Alt></dc:title>\
         <dc:subject><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li></rdf:Bag></dc:subject>\
         </rdf:Description>"
    )
}

fn xmpmeta(rdf: &str) -> String {
    format!("<x:xmpmeta xmlns:x='adobe:ns:meta/' x:xmptk='tk'>{rdf}</x:xmpmeta>")
}

fn packet(xmpmeta: &str) -> String {
    format!(
        "<?xpacket begin='\u{feff}' id='W5M0MpCehiHzreSzNTczkc9d'?>{xmpmeta}<?xpacket end='w'?>"
    )
}

const XML: &str = "<?xml version='1.0'?>\n";

/// `code_points` in units of this many bytes (1: UTF-8), after a byte order
/// mark if `bom`.
fn encode(code_points: impl Iterator<Item = u32>, unit: usize, big: bool, bom: bool) -> Vec<u8> {
    let mark = bom.then_some(0xfeff);
    mark.into_iter()
        .chain(code_points)
        .flat_map(|cp| {
            let be = cp.to_be_bytes();
            match unit {
                1 => char::from_u32(cp).expect("char").to_string().into_bytes(),
                _ if big => be[4 - unit..].to_vec(),
                _ => be[4 - unit..].iter().rev().copied().collect(),
            }
        })
        .collect()
}

// How each kind of start is found in each encoding, with and without a byte
// order mark, and packets whose UTF-8 was encoded again. The titles are ASCII,
// Latin and wider text, which decide whether text counts as encoded twice.
#[test]
fn encodings_read_like_perl() {
    let mut files = Vec::new();
    for (text, title) in [
        ("ascii", "plain"),
        ("latin", "caf\u{e9}"),
        ("wide", "\u{2603}"),
    ] {
        let rdf = rdf(&description(title));
        let meta = xmpmeta(&rdf);
        for (kind, document) in [
            ("packet", packet(&meta)),
            ("meta", meta.clone()),
            ("mpmeta", meta.replace("x:xmpmeta", "xmp:xmpmeta")),
            ("rdf", rdf.clone()),
            ("xmlmeta", [XML, &meta].concat()),
            ("xmlrdf", [XML, &rdf].concat()),
        ] {
            for (unit, big) in [(1, true), (2, true), (2, false), (4, true), (4, false)] {
                let chars = || document.chars().map(u32::from);
                let twice = document.bytes().map(u32::from);
                for (variant, data) in [
                    ("plain", encode(chars(), unit, big, false)),
                    ("bom", encode(chars(), unit, big, true)),
                    ("twice", encode(twice, unit, big, true)),
                ] {
                    // (ExifTool finds no XMP in the rest, and tries other types)
                    let found = match (kind, unit) {
                        ("meta" | "mpmeta", 2 | 4) => variant == "plain",
                        ("packet", 4) => variant == "plain" || variant == "twice" && !big,
                        _ => true,
                    };
                    let name = format!("{kind}_{text}_{unit}_{big}_{variant}.xmp");
                    files.push((name, data, found));
                }
            }
        }
    }
    let cases: Vec<_> = files
        .iter()
        .filter(|(_, _, found)| *found)
        .map(|(name, data, _)| (&name[..], data.clone(), "\"File:FileType\": \"XMP\""))
        .collect();
    check(&cases);
    let dir = Scratch::new();
    for (name, data, _) in files.iter().filter(|(_, _, found)| !found) {
        let cause = unsupported_cause(&dir.write(name, data));
        assert_eq!(cause, "text file", "{name}");
    }
}

// A byte order mark before the packet in a JPEG's XMP segment, whose text was
// encoded once (ExifTool warns about the mark) or twice.
#[test]
fn embedded_byte_order_marks_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (text, title) in [("ascii", "t"), ("latin", "\u{e9}"), ("wide", "\u{2603}")] {
        let packet = packet(&xmpmeta(&rdf(&description(title))));
        for (unit, big) in [(1, true), (2, true), (2, false), (4, true), (4, false)] {
            let once = encode(packet.chars().map(u32::from), unit, big, true);
            let twice = encode(packet.bytes().map(u32::from), unit, big, true);
            for (times, data) in [(1, once), (2, twice)] {
                let segment = [&b"http://ns.adobe.com/xap/1.0/\0"[..], &data].concat();
                let name = format!("{text}_{unit}_{big}_{times}.jpg");
                files.push(dir.write(&name, &jpeg_with(&[(0xe1, segment)])));
            }
        }
    }
    let out = check_session(&files, "-all");
    for warning in [
        "Superfluous BOM at start of XMP",
        "XMP is double UTF-encoded",
    ] {
        assert!(out.contains(warning), "{warning}: {out}");
    }
}

// ExifTool looks for the start after comments, and gives up in a long one.
#[test]
fn comments_before_xmp_read_like_perl() {
    let meta = xmpmeta(&rdf(&description("t")));
    let comment = |len: usize| format!("<!--{}-->", "c".repeat(len));
    let (short, long) = (comment(9), comment(9000));
    let xmp = "\"File:FileType\": \"XMP\"";
    check(&[
        ("short.xmp", format!("{short}\n{meta}").into(), xmp),
        (
            "two.xmp",
            format!("{}\n{}\n{meta}", comment(200), comment(300)).into(),
            xmp,
        ),
        ("long.xmp", format!(" {long}\n{meta}").into(), xmp),
    ]);
    // (what XMP.pm and PLIST.pm reject, ExifTool reads as text)
    let dir = Scratch::new();
    for (name, data) in [
        ("too_long.xmp", format!("{}\n{meta}", comment(12000))),
        ("no_space.xmp", format!("{short}{meta}")),
        ("only.xmp", short.clone()),
        ("unfinished.xmp", "<!-- comment".into()),
    ] {
        let cause = unsupported_cause(&dir.write(name, data.as_bytes()));
        assert_eq!(cause, "text file", "{name}");
    }
}

// The file types of XML documents, by content and by extension.
#[test]
fn xml_types_read_like_perl() {
    let data = "<data version='1.0'><when>2020-01-02T03:04:05Z</when><x a='1'/></data>";
    let doctype = |name: &str| format!("{XML}<!DOCTYPE {name} PUBLIC 'a' 'b'>\n{data}");
    let xml = [XML, data].concat();
    let nikon = rdf("<rdf:Description rdf:about='' \
        xmlns:nik='http://ns.nikon.com/BASIC_PARAM/1.0/'><nik:x>1</nik:x></rdf:Description>");
    let kind = |name: &str| format!("\"File:FileType\": \"{name}\"");
    check(&[
        ("data.xml", xml.clone().into(), &kind("XML")),
        ("data.xmp", xml.clone().into(), &kind("XML")),
        ("track.gpx", xml.clone().into(), &kind("XML")),
        ("track.kml", xml.clone().into(), &kind("XML")),
        ("no_extension", xml.clone().into(), &kind("XML")),
        ("final.fcpxml", doctype("fcpxml").into(), &kind("XML")),
        ("red.rmd", doctype("REDXIF").into(), &kind("RMD")),
        ("nikon.xmp", xmpmeta(&nikon).into(), &kind("NXD")),
        ("nikon.nxd", xmpmeta(&nikon).into(), &kind("NXD")),
        (
            "sidecar.nksc",
            xmpmeta(&rdf(&description("t"))).into(),
            &kind("NKSC"),
        ),
        (
            "long_value.xml",
            format!("{XML}<a><b>{}</b></a>", "v".repeat(70000)).into(),
            &kind("XML"),
        ),
    ]);
    let dir = Scratch::new();
    for (name, data, cause) in [
        // (XMP.pm rejects these, the last two after setting the file type)
        ("page.xml", doctype("html"), "module HTML"),
        ("nothing.xml", XML.into(), "module HTML"),
        (
            "cut.xmp",
            xmpmeta(&rdf(&description("t")))[..300].into(),
            "text file",
        ),
    ] {
        let file = dir.write(name, data.as_bytes());
        let found = unsupported_cause(&file);
        assert!(found.contains(cause), "{name}: {found}");
    }
}

// Perl warns on stderr about 100 running calls of a sub:
//   perl -e 'print "<?xml ?>\n", "<a>" x 99, "x", "</a>" x 99' > a.xml
//   perl third-party/exiftool/exiftool -j a.xml
// prints "Deep recursion on subroutine", and 98 elements don't.
#[test]
fn deeply_nested_elements_read_like_perl() {
    let nested = |n: usize| format!("{XML}{}x{}", "<a>".repeat(n), "</a>".repeat(n));
    let dir = Scratch::new();
    let file = dir.write("nested.xml", nested(98).as_bytes());
    check_session(&[file], "-all");
    let files = [99, 100_000].map(|n| dir.write(&format!("{n}.xml"), nested(n).as_bytes()));
    let causes = std::thread::Builder::new()
        .stack_size(MAIN_THREAD_STACK)
        .spawn(move || files.map(|file| unsupported_cause(&file)));
    for cause in causes.expect("a thread").join().expect("two causes") {
        assert_eq!(cause, "deep recursion in XMP (a Perl warning)");
    }
}

// The search for the first packet in an INX file, 65536 bytes at a time: a
// packet's start and its end on either side of that boundary. (A start less
// than 22 bytes before it makes ExifTool miss the end.)
#[test]
fn inx_packets_read_like_perl() {
    let head = [XML, "<?aid x?><a>"].concat();
    let open = "<![CDATA[";
    let packet = packet(&xmpmeta(&rdf(&description("t"))));
    let close = "<?xpacket end=\"w\"?>]]></a>";
    let body = packet.replace("<?xpacket end='w'?>", "");
    let mut files = Vec::new();
    for start in [
        100, 65000, 65497, 65505, 65506, 65510, 65511, 65512, 65513, 65535, 131_000,
    ] {
        let space = " ".repeat(start - head.len());
        let data = format!("{head}{space}{open}{body}{close}");
        files.push((format!("start_{start}.inx"), data));
    }
    let start = format!("{head}{open}{body}");
    for end in [65513, 65514, 65515, 65535, 65536] {
        let space = " ".repeat(end - start.len());
        files.push((format!("end_{end}.inx"), format!("{start}{space}{close}")));
    }
    files.push(("no_end.inx".into(), start));
    files.push(("quotes.inx".into(), format!("{head}{open}{packet}]]>")));
    files.push(("no_packet.inx".into(), format!("{head}</a>")));
    let cases: Vec<_> = files
        .iter()
        .map(|(name, data)| {
            let data = data.clone().into_bytes();
            (&name[..], data, "\"File:FileType\": \"INX\"")
        })
        .collect();
    check(&cases);
}

// SVG: the tags at the top, the ones in its metadata and other namespaces, and
// what ExifTool leaves out (all but desc, title and metadata).
#[test]
fn svg_files_read_like_perl() {
    let svg = |attributes: &str, elements: &str| {
        format!("<svg xmlns='http://www.w3.org/2000/svg' {attributes}>{elements}</svg>")
    };
    let metadata = format!("<metadata id='m'>{}</metadata>", rdf(&description("t")));
    let kind = "\"File:FileType\": \"SVG\"";
    check(&[
        (
            "size.svg",
            svg("width='10px' height='2in' version='1.1' id='i' viewBox='0 0 1 1'", "").into(),
            "\"SVG:ImageWidth\": 10",
        ),
        (
            "metadata.svg",
            svg(
                "width='1'",
                &format!("<g id='g'><path d='M0'/></g>{metadata}"),
            )
            .into(),
            "\"SVG:MetadataID\": \"m\"",
        ),
        (
            "text.svg",
            svg(
                "",
                "<title>t</title><desc xmlns:foo='http://example.com/foo/'>\
                 <foo:a foo:b='1'><foo:c>c</foo:c></foo:a></desc><style>s</style>",
            )
            .into(),
            "\"SVG:Title\": \"t\"",
        ),
        (
            "doctype.svg",
            format!("{XML}<!DOCTYPE svg PUBLIC 'a' 'b'>\n{}", svg("width='3'", &metadata)).into(),
            kind,
        ),
        (
            "late.svg",
            format!("{XML}<!-- c -->{}", svg("width='3'", "")).into(),
            kind,
        ),
        (
            "prefix.svg",
            format!(
                "{XML}<!DOCTYPE svg:svg>\n<svg:svg xmlns:svg='http://www.w3.org/2000/svg' \
                 svg:width='3' foo:x='1'><svg:title>t</svg:title></svg:svg>"
            )
            .into(),
            kind,
        ),
        ("sidecar.xmp", svg("width='3'", "").into(), kind),
        (
            "nodes.svg",
            svg("", "<metadata><rdf:Description a='1'><rdf:Description b='2'/></rdf:Description>\
                 </metadata><rdf:Description><rdf:Description c='3'/></rdf:Description><title>u</title>")
            .into(),
            kind,
        ),
    ]);
}

// A request for the JUMBF data of an SVG file gets it once, as XMP.pm saves it:
//   perl third-party/exiftool/exiftool -j -struct -G -JUMBF -x SVG-c2pa:JUMBF XMP.svg
// prints no tags.
#[test]
fn svg_jumbf_is_saved_once() {
    let file = repo().join("third-party/exiftool/t/images/XMP.svg");
    let file = file.to_str().expect("path");
    let command = |tags: &[&str]| -> Vec<String> {
        let command = [&["-j", "-struct", "-G"], tags, &[file]].concat();
        command.into_iter().map(String::from).collect()
    };
    let out = check_commands(&[command(&["-JUMBF", "-x", "SVG-c2pa:JUMBF"])]);
    assert!(!out.contains("JUMBF"), "{out}");
    let out = check_commands(&[command(&["-JUMBF"])]);
    assert!(out.contains("JUMBF\""), "{out}");
}

// Elements that refer to each other by rdf:nodeID.
#[test]
fn blank_nodes_read_like_perl() {
    let subject = "<rdf:Description rdf:about=''><foo:by rdf:nodeID='n1'/>\
        <foo:from rdf:nodeID='n1'/><dc:format>f</dc:format></rdf:Description>";
    let object = "<rdf:Description rdf:nodeID='n1' foo:name='N'><foo:town>T</foo:town>\
        <foo:empty/></rdf:Description>";
    let bag = "<rdf:Bag rdf:nodeID='n2'><rdf:li>x</rdf:li><rdf:li>y</rdf:li></rdf:Bag>";
    let list = "<rdf:Description rdf:about=''><dc:subject rdf:nodeID='n2'/></rdf:Description>";
    let two = "<rdf:Description rdf:about=''>\
        <foo:a rdf:parseType='Resource' rdf:nodeID='n3'><foo:c>1</foo:c></foo:a></rdf:Description>\
        <rdf:Description rdf:nodeID='n4'><foo:e>w</foo:e></rdf:Description>";
    let xmp = "\"File:FileType\": \"XMP\"";
    let file = |elements: &[&str]| xmpmeta(&rdf(&elements.concat())).into_bytes();
    check(&[
        (
            "object_last.xmp",
            file(&[subject, object]),
            "\"Town\": \"T\"",
        ),
        (
            "object_first.xmp",
            file(&[object, subject]),
            "\"Town\": \"T\"",
        ),
        (
            "bag.xmp",
            file(&[bag, list]),
            "\"XMP:Subject\": [\"x\",\"y\"]",
        ),
        ("unused.xmp", file(&[object, bag]), "\"XMP:Town\": \"T\""),
        ("no_object.xmp", file(&[subject]), xmp),
        ("two.xmp", file(&[two]), "\"XMP:TagE\": \"w\""),
        (
            "empty_id.xmp",
            file(&[&subject.replace("n1", ""), &object.replace("n1", "")]),
            xmp,
        ),
    ]);

    let dir = Scratch::new();
    let jpeg = dir.write("nodes.jpg", &jpeg_with_xmp(NAMESPACES, "", &[], &[]));
    let sidecar = dir.write("nodes.xmp", &file(&[subject, object, bag, list]));
    check_file(&sidecar);
    check_session(&[jpeg, sidecar], "-all");
    let pattern = dir.write("pattern.xmp", &file(&[&object.replace("n1", "n(1)")]));
    let cause = unsupported_cause(&pattern);
    assert_eq!(cause, "an rdf:nodeID with regular expression characters");
}

// ExifTool's own files.
#[test]
fn exiftool_test_files_read_like_perl() {
    // (Perl's hash order decides what it prints for Geotag.gpx, .kml and .xml)
    let names = "PLUS.xmp XMP.inx XMP.svg XMP.xml XMP.xmp XMP2.xmp XMP3.xmp XMP4.xmp \
        XMP5.xmp XMP6.xmp XMP7.xmp XMP8.xmp XMP9.xmp";
    let mut files: Vec<_> = names
        .split_whitespace()
        .map(|name| repo().join("third-party/exiftool/t/images").join(name))
        .collect();
    for file in files.iter().filter(|file| !file.ends_with("XMP.xml")) {
        // (that one makes Perl create a member that the engine leaves out)
        check_file(file);
    }
    check_session(&files, "-all");
    files.reverse();
    check_session(&files, "-all");
}
