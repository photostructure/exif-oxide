//! Property list files (XML and binary PLIST, AAE and MODD) and XML property
//! lists in movies, against vendored ExifTool. The files are made here, but
//! for ExifTool's own.

use crate::apple_tests::{dict, plist, text};
use crate::icc_profile_tests::{check_session, Scratch};
use crate::item_list_tests::{items, triplet};
use crate::jpeg_tests::unsupported_cause;
use crate::rejected_file_tests::{check, Case};
use crate::replay::tests::repo;
use crate::trace_check::tests::check_file;

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const DOCTYPE: &str = "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
    \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n";

/// An XML property list of a dictionary with these elements.
fn xml(elements: &str) -> String {
    format!("{XML}{DOCTYPE}<plist version=\"1.0\">\n<dict>\n{elements}</dict>\n</plist>\n")
}

/// {"slowMotion": {"rate": "0.5"}} as a binary property list.
fn slow_motion() -> Vec<u8> {
    plist(&[
        vec![0xd1, 1, 2],
        text("slowMotion"),
        vec![0xd1, 3, 4],
        text("rate"),
        text("0.5"),
    ])
}

fn base64(data: &[u8]) -> String {
    String::from_utf8(crate::writexmp::encode_base64(data)).expect("base64")
}

// Each type of value, keys that need another tag name, nested dictionaries and
// lists, and what ExifTool does with what isn't expected.
#[test]
fn xml_property_lists_read_like_perl() {
    let types = "<key>s</key><string>text</string><key>r</key><real>1.50</real>\
        <key>yes</key><true/><key>no</key><false/>\
        <key>date</key><date>2020-01-02T03:04:05Z</date><key>day</key><date>2020-01-02</date>\
        <key>base64</key><data>\n\tAAEC\n\t</data><key>hex</key><data>00ff10</data>\
        <key>newline</key><data>abc\n</data><key>odd</key><data>abc</data>\
        <key>empty</key><string></string><key>none</key><data></data>\
        <key>entities</key><string>a &amp; &lt;b&gt; &#233;</string>";
    let names = "<key>a b/c-d_e</key><string>1</string><key>1x</key><string>2</string>\
        <key>x</key><string>3</string><key>\u{e9}</key><string>4</string>\
        <key></key><string>5</string><key>MetaDataList//foo//name</key><string>6</string>\
        <key>0</key><string>7</string><key>&amp;q</key><string>8</string>";
    let nested = "<key>a</key><dict><key>b</key><dict><key>c</key><string>1</string></dict>\
        <key>d</key><string>2</string></dict><key>e</key><string>3</string>";
    let lists = "<key>a</key><array><string>1</string><string>2</string></array>\
        <key>b</key><array><dict><key>x</key><string>1</string></dict>\
        <dict><key>x</key><string>2</string></dict></array>\
        <key>c</key><array><array><string>q</string></array></array>\
        <key>d</key><array/><key>e</key><dict/><key>dates</key>\
        <array><date>2020-01-02T03:04:05Z</date><date>2021-01-02T03:04:05Z</date></array>";
    let again = "<string>x</string><key>a</key><string>1</string><string>2</string>\
        <key>b</key><string>3</string><key>a</key><string>4</string>";
    let comments = "<!-- c --><key>a</key><!-- d --><string>x<!-- in -->y</string>\
        <key>b</key><string><![CDATA[a<b]]></string>";
    let cast = "<key>cast</key><array><dict><key>name</key><string>A</string></dict>\
        <dict><key>name</key><string>B</string></dict></array>";
    let kind = "\"File:FileType\": \"PLIST\"";
    let mut files: Vec<Case> = Vec::new();
    for (names, elements, expected) in [
        (
            ["types.plist", "types.xml"],
            types,
            "\"PLIST:Date\": \"2020:01:02 03:04:05Z\"",
        ),
        (["names.plist", "names.xml"], names, "\"PLIST:Foo\": 6"),
        (["nested.plist", "nested.xmp"], nested, "\"PLIST:ABC\": 1"),
        (["lists.plist", "lists.xml"], lists, "\"PLIST:TagC\": \"q\""),
        (["again.plist", "again.xml"], again, "\"PLIST:TagB\": 3"),
        (["comments.plist", "comments.xml"], comments, kind),
        (["cast.plist", "cast.xml"], cast, "\"PLIST:Cast\": "),
        (["empty.plist", "empty.xml"], "", kind),
        (
            ["cut.plist", "cut.xml"],
            "<key>a</key><string>x</string><key>b</key><string>",
            kind,
        ),
    ] {
        for name in names {
            files.push((name, xml(elements).into(), expected));
        }
    }
    check(&files);
    let dir = Scratch::new();
    let lists = dir.write("lists.plist", xml(lists).as_bytes());
    check_file(&lists);
    // (Perl dies when it uses the table's NOTES as tag information)
    let notes = dir.write("notes.plist", xml("<key>NOTES</key><true/>").as_bytes());
    assert_eq!(
        unsupported_cause(&notes),
        "a property list key that is a setting of the tag table"
    );
}

// How a property list file starts, and other files with its extension.
#[test]
fn property_list_types_read_like_perl() {
    let list = xml("<key>key</key><string>value</string>");
    let units = |big: bool| -> Vec<u8> {
        let units = std::iter::once(0xfeff).chain(list.encode_utf16());
        units
            .flat_map(|unit| {
                if big {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                }
            })
            .collect()
    };
    let key = "\"PLIST:Key\": \"value\"";
    let body = "<plist><dict><key>key</key><string>value</string></dict></plist>";
    let binary = dict(&[("key", &text("value"))]);
    let sidecar = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
        xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' \
        xmlns:dc='http://purl.org/dc/elements/1.1/' dc:format='f'/></rdf:RDF></x:xmpmeta>";
    check(&[
        ("no_extension", list.clone().into(), key),
        ("photo.jpg", list.clone().into(), key),
        ("no_doctype.plist", format!("{XML}{body}").into(), key),
        ("no_doctype.xml", format!("{XML}{body}").into(), key),
        ("comment.plist", format!("<!-- c -->\n{list}").into(), key),
        ("mark.plist", format!("\u{feff}{list}").into(), key),
        ("big.plist", units(true), key),
        ("little.xml", units(false), key),
        ("binary.plist", binary.clone(), key),
        ("binary.xml", binary.clone(), key),
        ("binary.aae", binary.clone(), "\"File:FileType\": \"AAE\""),
        (
            "cut.plist",
            binary[..binary.len() - 20].to_vec(),
            "\"ExifTool:Error\": \"Error reading binary PLIST file\"",
        ),
        (
            "old.plist",
            b"\xfe\xff\0<\0a".to_vec(),
            "\"ExifTool:Error\": \"Old PLIST format currently not supported\"",
        ),
        (
            "drawing.plist",
            b"<svg width='1'><title>t</title></svg>".to_vec(),
            "\"File:FileType\": \"SVG\"",
        ),
        // (the extension decides this file's type, and FoundTag finds no keys)
        (
            "sidecar.plist",
            sidecar.into(),
            "\"File:FileType\": \"PLIST\"",
        ),
    ]);
}

// Sony's MODD files, which ExifTool also knows by what they hold.
#[test]
fn modd_files_read_like_perl() {
    let list = xml(
        "<key>XMLFileType</key><string>ModdXML</string><key>MetaDataList</key><array><dict>\
         <key>DateTimeOriginal</key><real>40000.5</real><key>Duration</key><real>75.5</real>\
         <key>Other</key><string>o</string></dict></array>",
    );
    let modd = "\"File:FileType\": \"MODD\"";
    check(&[
        ("content.xml", list.clone().into(), modd),
        ("extension.modd", list.clone().into(), modd),
        ("list.plist", list.into(), "\"File:FileType\": \"PLIST\""),
    ]);
    let position = xml(
        "<key>MetaDataList</key><array><dict><key>Geolocation</key><dict>\
         <key>Latitude</key><real>35.5</real><key>Longitude</key><real>-120.25</real>\
         <key>MapDatum</key><string>WGS84</string></dict></dict></array>",
    );
    let dir = Scratch::new();
    let out = check_session(&[dir.write("gps.modd", position.as_bytes())], "-all");
    assert!(out.contains("\"PLIST:GPSLongitude\": \"120 deg"), "{out}");
    let bad = position.replace("-120.25", "-120x25");
    assert_eq!(
        unsupported_cause(&dir.write("bad.modd", bad.as_bytes())),
        "ToDMS of a negative value that isn't a number"
    );
}

// Apple's edit files. `rawinflate` gives the adjustment data back unchanged when
// it was never deflated, and then ExifTool reads it if it is a property list.
#[test]
fn aae_files_read_like_perl() {
    let edits = |data: &str| {
        xml(&format!(
            "<key>adjustmentBaseVersion</key><integer>0</integer>\
             <key>adjustmentData</key>{data}<key>z</key><string>1</string>"
        ))
        .into_bytes()
    };
    let data = |bytes: &[u8]| edits(&format!("<data>\n{}</data>", base64(bytes)));
    let slow = "\"PLIST:SlowMotionRate\": 0.5";
    let kind = "\"File:FileType\": \"AAE\"";
    let inner = xml("<key>q</key><string>1</string>");
    check(&[
        ("slow.aae", data(&slow_motion()), slow),
        ("slow.xml", data(&slow_motion()), slow),
        ("slow.plist", data(&slow_motion()), slow),
        ("empty.aae", data(b""), kind),
        ("reserved.aae", data(b"\x1f\x8b\x08\0\0\0\0\0"), kind),
        ("stored.aae", data(b"\0\x05\0\x05\0text"), kind),
        ("string.aae", edits("<string>text</string>"), kind),
        (
            "json.aae",
            edits("<string>{\"q\":1}</string>"),
            "\"JSON:TagQ\": 1",
        ),
        (
            "list.aae",
            edits(&format!("<string><![CDATA[{inner}]]></string>")),
            kind,
        ),
        // (ExifTool doesn't inflate this data in a binary property list)
        (
            "binary.aae",
            dict(&[(
                "adjustmentData",
                &[&[0x47][..], b"\xcb\x48\xcd\xc9\xc9\x07\0"].concat(),
            )]),
            kind,
        ),
    ]);
    let dir = Scratch::new();
    for data in [data(b"\xcb\x48\xcd\xc9\xc9\x07\0"), data(b"{\"q\":1}")] {
        assert_eq!(
            unsupported_cause(&dir.write("deflated.aae", &data)),
            "compressed property list data (IO::Uncompress::RawInflate)"
        );
    }
}

// The iTunMOVI property list of a movie.
#[test]
fn property_lists_in_movies_read_like_perl() {
    let movie = |list: &str| items(&[triplet(b"com.apple.iTunes", b"iTunMOVI", list.as_bytes())]);
    let people = |key: &str, name: &str| {
        format!(
            "<key>{key}</key><array><dict><key>name</key><string>{name}</string></dict></array>"
        )
    };
    let list = xml(&[people("cast", "A"), people("directors", "B")].concat());
    check(&[
        ("movie.m4a", movie(&list), "\"PLIST:Cast\": \"A\""),
        ("cut.m4a", movie("<?xml version=\"1.0\"?>"), "\"MP4\""),
    ]);
}

// ExifTool's own files.
#[test]
fn exiftool_test_files_read_like_perl() {
    let images = repo().join("third-party/exiftool/t/images");
    let mut files: Vec<_> = ["PLIST-bin.plist", "PLIST-xml.plist", "PLIST.aae"]
        .iter()
        .map(|name| images.join(name))
        .collect();
    for file in &files {
        check_file(file);
    }
    check_session(&files, "-all");
    files.reverse();
    check_session(&files, "-all");
}
