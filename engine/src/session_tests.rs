//! Sessions in which ExifTool, not the engine, answered an earlier command:
//! what that command added to the tables stays in ExifTool's session, and the
//! engine doesn't know it (see [`crate::reader::needs_known_tables`]).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::canonraw_tests::crw;
use crate::dng_tests;
use crate::exif_tests::{jpeg_with_exif, tiff_with, Entry};
use crate::flashpix_tests::extensions;
use crate::icc_profile_tests::{chunk as icc_chunk, jpeg_with, mluc, profile, typed, Scratch};
use crate::item_list_tests::{data, items, keys_movie, triplet, UTF8};
use crate::jpeg2000_tests::{cbor_png, json_png};
use crate::matroska_tests::{language, simple, tagged};
use crate::perl::PerlError;
use crate::png_tests::{chunk as png_chunk, itxt, png, text as png_text};
use crate::quicktime_tests::{atom, be16, literal, mvhd, sequence, trak, UPRIGHT};
use crate::replay::tests::{repo, settle_access_time};
use crate::sony_tests::u32s;
use crate::writexmp::encode_base64;
use crate::xmp_tests::{extended_xmp, jpeg_with_xmp};

/// ExifTool's output for each command of one session.
fn exiftool_session(commands: &[Vec<String>]) -> Vec<String> {
    let mut perl = Command::new("perl");
    perl.arg(repo().join("third-party/exiftool/exiftool"));
    for (i, command) in commands.iter().enumerate() {
        if i > 0 {
            perl.arg("-execute");
        }
        perl.args(command);
    }
    let out = perl.output().expect("perl");
    // (after several files, ExifTool counts them on indented lines)
    let stderr = String::from_utf8_lossy(&out.stderr);
    let expected = |l: &str| l.starts_with("    ") || l.starts_with("Error: File not found");
    assert!(stderr.lines().all(expected), "{stderr}");
    let out = String::from_utf8(out.stdout).expect("UTF-8");
    out.split_inclusive("}]\n").map(str::to_owned).collect()
}

/// The engine's answer to each command of one session, or why it has none.
fn engine_session(commands: &[Vec<String>]) -> Vec<Result<String, String>> {
    let commands = commands.to_vec();
    let session = move || {
        let answer = |command: &Vec<String>| {
            let argv: Vec<&[u8]> = command.iter().map(|a| a.as_bytes()).collect();
            match crate::json::exiftool_main(&argv) {
                Ok(output) => Ok(String::from_utf8(output.stdout).expect("UTF-8")),
                Err(PerlError::Unsupported(why)) => Err(why),
                Err(error) => panic!("{command:?}: {error}"),
            }
        };
        commands.iter().map(answer).collect()
    };
    std::thread::spawn(session).join().expect("native session")
}

/// [`literal`]'s request with ExifTool's default character set as an option,
/// which the engine doesn't take.
fn unanswered(file: &Path) -> Vec<String> {
    let mut command = literal(file);
    command.splice(0..0, ["-charset", "UTF8"].map(str::to_owned));
    command
}

/// `earlier` and `later` in files whose access times later reads leave alone.
fn write_pair(dir: &Scratch, extension: &str, earlier: &[u8], later: &[u8]) -> [PathBuf; 2] {
    [("earlier", earlier), ("later", later)].map(|(name, data)| {
        let file = dir.write(&format!("{name}.{extension}"), data);
        settle_access_time(&file);
        file
    })
}

/// Require that ExifTool reads `later` differently after `earlier`, and that
/// the engine reads it like ExifTool in a new session but, after a command it
/// didn't answer for `earlier`, gives this cause.
fn check_depends(extension: &str, earlier: &[u8], later: &[u8], cause: &str) {
    let request = ["-j", "-struct", "-G", "-all"];
    check_request_depends(&request, extension, earlier, later, cause);
}

/// [`check_depends`] with this request for `later`.
fn check_request_depends(
    request: &[&str],
    extension: &str,
    earlier: &[u8],
    later: &[u8],
    cause: &str,
) {
    let dir = Scratch::new();
    let [earlier, later] = write_pair(&dir, extension, earlier, later);
    let mut request: Vec<String> = request.iter().map(|&arg| arg.to_owned()).collect();
    request.push(later.to_str().expect("path").to_owned());
    let session = [unanswered(&earlier), request];
    let alone = exiftool_session(&session[1..]).remove(0);
    let after = exiftool_session(&session).remove(1);
    assert_ne!(after, alone, "{cause}");
    assert_eq!(engine_session(&session[1..]), [Ok(alone)], "{cause}");
    let answers = engine_session(&session);
    assert!(answers[0].is_err(), "{:?}", answers[0]);
    let expected = format!("{cause}, after a command that the engine didn't answer");
    assert_eq!(answers[1], Err(expected));
}

/// Require that the engine answers `later` like ExifTool after a command it
/// didn't answer for `earlier`.
fn check_answered(extension: &str, earlier: &[u8], later: &[u8]) {
    let dir = Scratch::new();
    let [earlier, later] = write_pair(&dir, extension, earlier, later);
    let session = [unanswered(&earlier), literal(&later)];
    let expected = exiftool_session(&session).remove(1);
    let answers = engine_session(&session);
    assert!(answers[0].is_err(), "{:?}", answers[0]);
    assert_eq!(answers[1], Ok(expected));
}

// The Geolocation lookup comes after the whole file is read, so the engine has
// added what ExifTool has, and knows how the next file reads.
#[test]
fn a_file_read_before_its_command_stops_leaves_the_tables_known() {
    let position = "<exif:GPSLatitude>54,59.38N</exif:GPSLatitude>\
        <exif:GPSLongitude>1,54.85W</exif:GPSLongitude>";
    let exif = "xmlns:exif='http://ns.adobe.com/exif/1.0/' xmlns:foo='http://example.com/foo/'";
    let earlier = [position, "<foo:bar>text</foo:bar>"].concat();
    let languages = "<foo:bar><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
        <rdf:li xml:lang='fr'>b</rdf:li></rdf:Alt></foo:bar>";
    let dir = Scratch::new();
    let [earlier, later] = write_pair(
        &dir,
        "jpg",
        &jpeg_with_xmp(exif, &earlier, &[], &[]),
        &foo(languages),
    );
    let mut located = literal(&earlier);
    located.splice(0..0, ["-api", "geolocation"].map(str::to_owned));
    let session = [located, literal(&later)];
    let truth = exiftool_session(&session).remove(1);
    assert_ne!(truth, exiftool_session(&session[1..]).remove(0));
    let answers = engine_session(&session);
    let cause = "Geolocation.dat lookup (the file has a GPS position or a city)";
    assert_eq!(answers, [Err(cause.to_owned()), Ok(truth)]);
}

/// Require that the engine doesn't answer `earlier`, that ExifTool then reads
/// `later` differently than alone, and that the engine's answer for `later` is
/// ExifTool's, or is missing for `cause`.
fn check_read_on(
    extensions: [&str; 2],
    earlier: &[u8],
    later: &[u8],
    cause: Option<&str>,
) -> String {
    let dir = Scratch::new();
    let [earlier, later] = [("earlier", earlier), ("later", later)].map(|(name, data)| {
        let extension = extensions[usize::from(name == "later")];
        let file = dir.write(&format!("{name}.{extension}"), data);
        settle_access_time(&file);
        file
    });
    let session = [literal(&earlier), literal(&later)];
    let truth = exiftool_session(&session).remove(1);
    assert_ne!(truth, exiftool_session(&session[1..]).remove(0));
    let answers = engine_session(&session);
    let expected = match cause {
        Some(cause) => Err(format!(
            "{cause}, after a command that the engine didn't answer"
        )),
        None => Ok(truth),
    };
    assert_eq!(answers[1], expected);
    answers[0]
        .clone()
        .expect_err("an earlier file without an answer")
}

/// HDR+ data of a version: `text`, compressed and encrypted the way Google.pm's
/// ProcessHDRP undoes it.
fn hdr_plus(version: u8, text: &[u8]) -> Vec<u8> {
    let mut crc = u32::MAX;
    for &byte in text {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    let len = text.len() as u16;
    let mut data = [
        // a gzip header, and one block that isn't compressed
        b"\x1f\x8b\x08\0\0\0\0\0\0\x03\x01",
        &len.to_le_bytes()[..],
        &(!len).to_le_bytes(),
        text,
        &(!crc).to_le_bytes(),
        &(text.len() as u32).to_le_bytes(),
    ]
    .concat();
    let mut key: u64 = 0x2515_606b_4a77_91cd;
    for word in data.chunks_mut(8) {
        key ^= key >> 12;
        key ^= key << 25;
        key ^= key >> 27;
        key = key.wrapping_mul(0x2545_f491_4f6c_dd1d);
        for (byte, pad) in word.iter_mut().zip(key.to_le_bytes()) {
            *byte ^= pad;
        }
    }
    [b"HDRP", &[version][..], &data].concat()
}

const GCAMERA: &str = "xmlns:GCamera='http://ns.google.com/photos/1.0/camera/' \
                       xmlns:foo='http://example.com/foo/'";

/// A JPEG whose XMP has this HDR+ property, then `elements`.
fn hdr_plus_xmp(property: &str, data: &[u8], elements: &str) -> Vec<u8> {
    let data = String::from_utf8(encode_base64(data)).expect("base 64");
    let elements = format!("<GCamera:{property}>{data}</GCamera:{property}>{elements}");
    jpeg_with_xmp(GCAMERA, &elements, &[], &[])
}

const FOO_TEXT: &str = "<foo:bar>text</foo:bar>";

fn foo_languages() -> Vec<u8> {
    foo("<foo:bar><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
         <rdf:li xml:lang='fr'>b</rdf:li></rdf:Alt></foo:bar>")
}

// The engine doesn't unpack HDR+ data, but reads the rest of the file, so it
// knows the tag that ExifTool adds there.
#[test]
fn a_file_is_read_on_after_hdr_plus_data() {
    let dir = Scratch::new();
    // (field 12-1 is the maker, and field 1-3 isn't in the table)
    let protobuf = hdr_plus(3, b"\x62\x03\x0a\x01M\x0a\x04\x1a\x02xy");
    let text = hdr_plus(2, b"InitParams: 5\nMy tag: 6\nSome notes. Here\n");
    let file = dir.write("text.jpg", &hdr_plus_xmp("hdrp_makernote", &text, ""));
    let answer = exiftool_session(&[literal(&file)]).remove(0);
    assert!(answer.contains("\"MakerNotes:MyTag\": 6"), "{answer}");
    let file = dir.write(
        "fields.jpg",
        &hdr_plus_xmp("HdrPlusMakernote", &protobuf, ""),
    );
    let answer = exiftool_session(&[literal(&file)]).remove(0);
    assert!(
        answer.contains("\"MakerNotes:DeviceMake\": \"M\""),
        "{answer}"
    );

    let damaged = &protobuf[..20];
    for (property, data) in [
        ("HdrPlusMakernote", &protobuf[..]),
        ("hdrp_makernote", &text),
        ("shot_log_data", &protobuf),
        ("PortraitRequest", &text),
        ("HdrPlusMakernote", damaged),
        ("HdrPlusMakernote", b"no HDR+ data"),
    ] {
        let earlier = hdr_plus_xmp(property, data, FOO_TEXT);
        let cause = check_read_on(["jpg", "jpg"], &earlier, &foo_languages(), None);
        assert!(
            cause.starts_with("HDR+ data (Image::ExifTool::Google::"),
            "{cause}"
        );
    }
    // maker notes, before the XMP
    for data in [&protobuf, &text] {
        let notes: Entry = (0x927c, 7, data.len() as u32, data);
        let exif = jpeg_with_exif("II", &[], &[(0x8769, &[notes])]);
        let xmp = foo(FOO_TEXT);
        let xmp = &xmp[2..xmp.len() - jpeg_with_exif("II", &[], &[(0x8769, &[])]).len() + 2];
        let earlier = [&exif[..exif.len() - 6], xmp, &exif[exif.len() - 6..]].concat();
        let cause = check_read_on(["jpg", "jpg"], &earlier, &foo_languages(), None);
        assert_eq!(
            cause,
            "HDR+ data (Image::ExifTool::Google::HDRPlusMakerNote)"
        );
    }
}

// Data that ExifTool reads and the engine then stops at, after HDR+ data,
// leaves the tables unknown.
#[test]
fn a_file_that_stops_again_after_hdr_plus_data() {
    let data = hdr_plus(3, b"\x62\x03\x0a\x01M");
    let mut earlier = hdr_plus_xmp("HdrPlusMakernote", &data, "");
    // (an unread APP10 segment, then XMP with the tag)
    let xmp = foo(FOO_TEXT);
    let end = earlier.split_off(earlier.len() - 6);
    earlier.extend(b"\xff\xea\0\x0cUNICODE\0\0a");
    earlier.extend(&xmp[2..xmp.len() - 6]);
    earlier.extend(end);
    let cause = "an XMP property that isn't in the tables";
    let first = check_read_on(["jpg", "jpg"], &earlier, &foo_languages(), Some(cause));
    assert!(first.starts_with("HDR+ data"), "{first}");
}

// HDR+ text can hold a tag named HasExtendedXMP. It decides which extended XMP
// is read, unless the property itself comes later.
#[test]
fn hdr_plus_text_can_choose_the_extended_xmp() {
    let guid = "0123456789ABCDEF0123456789ABCDEF";
    let text = hdr_plus(2, format!("HasExtendedXMP: {guid}\n").as_bytes());
    let extension = format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
         <rdf:Description rdf:about='' {FOO}>{FOO_TEXT}</rdf:Description></rdf:RDF>"
    );
    let extension = extended_xmp(guid, extension.len() as u32, 0, extension.as_bytes());
    let notes: Entry = (0x927c, 7, text.len() as u32, &text);
    let exif = jpeg_with_exif("II", &[], &[(0x8769, &[notes])]);
    let (exif, end) = exif.split_at(exif.len() - 6);
    let cause = "an XMP property that isn't in the tables";
    let earlier = [exif, &extension, end].concat();
    check_read_on(["jpg", "jpg"], &earlier, &foo_languages(), Some(cause));

    let main_xmp = |named: &str| {
        let xmp = jpeg_with_xmp(named, "", &[], &[]);
        let end = xmp.len() - jpeg_with_exif("II", &[], &[(0x8769, &[])]).len() + 2;
        xmp[2..end].to_vec()
    };
    let xmp = &main_xmp(&format!("xmpNote:HasExtendedXMP='{guid}'"));
    let earlier = [exif, xmp, &extension, end].concat();
    check_read_on(["jpg", "jpg"], &earlier, &foo_languages(), None);
    // (an unknown property has a lower priority than the text's tag)
    let other = main_xmp(&format!("{FOO} foo:HasExtendedXMP='{}'", "F".repeat(32)));
    let earlier = [exif, &other, &extension, end].concat();
    check_read_on(["jpg", "jpg"], &earlier, &foo_languages(), Some(cause));
    let earlier = [&exif[..2], xmp, &exif[2..], &extension, end].concat();
    check_read_on(["jpg", "jpg"], &earlier, &foo_languages(), Some(cause));
}

// Which of two values a structure's field gets depends on Perl's hash order, but
// not what RestoreStruct adds to the tables, for this structure and others.
#[test]
fn a_file_is_read_on_after_two_values_of_a_field() {
    // (the title gets one value twice, so that ExifTool's answer is always the
    // same)
    let earlier = foo("<foo:one rdf:parseType='Resource'><foo:title>x</foo:title>\
         <foo:title>x</foo:title></foo:one>\
         <foo:two rdf:parseType='Resource'><foo:part>y</foo:part></foo:two>");
    // (a simple property with the ID that was a structure's)
    for name in ["one", "two"] {
        let later = foo(&format!(
            "<foo:{name}><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
             <rdf:li xml:lang='fr'>b</rdf:li></rdf:Alt></foo:{name}>"
        ));
        let cause = check_read_on(["jpg", "jpg"], &earlier, &later, None);
        assert!(cause.contains("hash order"), "{cause}");
    }
}

// The tag of such a structure can have a name that the rest of the reading looks
// up: the GUID of the extended XMP, or the lists that locate a Google trailer.
#[test]
fn a_structure_can_take_a_name_that_decides_the_reading() {
    let twice = "<foo:title>x</foo:title><foo:title>x</foo:title>";
    let guid = "0123456789ABCDEF0123456789ABCDEF";
    let extension = format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
         <rdf:Description rdf:about='' {FOO}>{FOO_TEXT}</rdf:Description></rdf:RDF>"
    );
    let extension = extended_xmp(guid, extension.len() as u32, 0, extension.as_bytes());
    let chosen = jpeg_with_xmp(
        &format!("{FOO} xmpNote:HasExtendedXMP='{guid}'"),
        &format!("<foo:HasExtendedXMP rdf:parseType='Resource'>{twice}</foo:HasExtendedXMP>"),
        &[],
        &[],
    );
    let end = chosen.len() - 6;
    let chosen = [&chosen[..end], &extension, &chosen[end..]].concat();
    let list = |name: &str| {
        format!(
            "<foo:{name}><rdf:Seq><rdf:li rdf:parseType='Resource'>{twice}</rdf:li></rdf:Seq>\
             </foo:{name}>"
        )
    };
    let container = "xmlns:Container='http://ns.google.com/photos/1.0/container/' \
                     xmlns:Item='http://ns.google.com/photos/1.0/container/item/'";
    let item = "<Container:Directory><rdf:Seq><rdf:li rdf:parseType='Resource'>\
                <Container:Item Item:Mime='image/jpeg'/></rdf:li></rdf:Seq></Container:Directory>";
    let lists = [list("DirectoryItemSemantic"), list("DirectoryItemMime")].concat();
    let trailer = jpeg_with_xmp(
        &format!("{FOO} {container}"),
        &[item, &lists].concat(),
        &[],
        &[],
    );
    let dir = Scratch::new();
    for earlier in [chosen, trailer] {
        let [earlier, later] = write_pair(&dir, "jpg", &earlier, &foo_languages());
        let answers = engine_session(&[literal(&earlier), literal(&later)]);
        assert!(answers.iter().all(Result::is_err), "{answers:?}");
        let cause = answers[0].clone().expect_err("no answer");
        assert!(cause.contains("hash order"), "{cause}");
    }
}

// A compressed ICC profile can only change the profile tags.
#[test]
fn a_png_is_read_on_after_its_profile() {
    let icc = |value| profile(&[(b"desc", value)]);
    let unreadable = icc(typed(b"zzzz", b"0123456789"));
    let xmp = format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
         <rdf:Description rdf:about='' {FOO}>{FOO_TEXT}</rdf:Description></rdf:RDF>"
    );
    let compressed = |name: &str, data: &[u8]| {
        let (len, mut sums) = (data.len() as u16, [1u32, 0]);
        for &byte in data {
            sums[0] = (sums[0] + u32::from(byte)) % 65_521;
            sums[1] = (sums[1] + sums[0]) % 65_521;
        }
        [
            // the name, the method, a zlib header, and one block that isn't
            // compressed
            name.as_bytes(),
            b"\0\0\x78\x01\x01",
            &len.to_le_bytes(),
            &(!len).to_le_bytes(),
            data,
            &(sums[1] << 16 | sums[0]).to_be_bytes(),
        ]
        .concat()
    };
    let text = [b"XML:com.adobe.xmp\0\0\0\0\0", xmp.as_bytes()].concat();
    let earlier = png(
        2,
        &[("iCCP", compressed("name", &unreadable)), ("iTXt", text)],
    );
    let first = check_read_on(["png", "jpg"], &earlier, &foo_languages(), None);
    assert_eq!(first, "compressed PNG chunk");
    let later = jpeg_with(&[icc_chunk(1, 1, &icc(typed(b"text", b"A\0")))]);
    let cause = "a formatted ICC_Profile value";
    check_read_on(["png", "jpg"], &earlier, &later, Some(cause));

    // after a profile in a text, ExifTool also reads an IFD that has the offset
    // of an earlier one
    let raw = compressed("Raw profile type icc", b"\nicc\n       4\n00000000\n");
    let first = tiff_with("MM", &[(0x112, 3, 1, b"\0\x01")], &[]);
    let notes: Entry = (0x2bc, 1, xmp.len() as u32, xmp.as_bytes());
    let second = tiff_with("MM", &[notes], &[]);
    let earlier = png(2, &[("eXIf", first), ("zTXt", raw), ("eXIf", second)]);
    let cause = "an XMP property that isn't in the tables";
    check_read_on(["png", "jpg"], &earlier, &foo_languages(), Some(cause));
}

// ExifTool reads the files after the one the engine stopped at, so a command
// has read what ExifTool reads only when it stops after its last file.
#[test]
fn a_command_that_stops_before_its_last_file_is_read() {
    let gps = "<exif:GPSLatitude>54,59.38N</exif:GPSLatitude>\
        <exif:GPSLongitude>1,54.85W</exif:GPSLongitude>";
    let exif = "xmlns:exif='http://ns.adobe.com/exif/1.0/'";
    let dir = Scratch::new();
    let write = |name: &str, data: &[u8]| {
        let file = dir.write(name, data);
        settle_access_time(&file);
        file
    };
    let udta = atom(b"udta", &text(b"\xa9qzz"));
    let whole = write("whole.mp4", &movie(std::slice::from_ref(&udta)));
    // stops at the Geolocation lookup, after the file is read
    let late = write("late.jpg", &jpeg_with_xmp(exif, gps, &[], &[]));
    // stops at `udat`, before the user data
    let udat = [
        atom(b"ftyp", b"mp42\0\0\0\0mp42"),
        atom(b"udat", b"$GPRMC\0\0"),
        movie(&[udta]),
    ];
    let early = write("early.mp4", &udat.concat());
    let folder = whole.with_file_name("folder");
    std::fs::create_dir(&folder).expect("folder");
    std::fs::copy(&whole, folder.join("inside.mp4")).expect("copy");
    let plain = write("plain.mp4", &movie(&[]));
    let missing = whole.with_file_name("missing.jpg");

    let later = literal(&write("later.mp4", &track_user_data(b"\xa9qzz")));
    let session = |files: &[&Path]| {
        let mut command = ["-api", "geolocation", "-j", "-struct", "-G", "-all"]
            .map(str::to_owned)
            .to_vec();
        let names = files.iter().map(|f| f.to_str().expect("path").to_owned());
        command.extend(names);
        [command, later.clone()]
    };
    let alone = exiftool_session(std::slice::from_ref(&later)).remove(0);
    let depends = Err(
        "unknown user data in a track, after a command that the engine \
        didn't answer"
            .to_owned(),
    );
    for files in [
        [&late, &early],
        [&early, &late],
        [&late, &whole],
        // (stops between two files)
        [&plain, &folder],
    ] {
        let session = session(&files.map(PathBuf::as_path));
        let truth = exiftool_session(&session).remove(1);
        assert_ne!(truth, alone, "{files:?}");
        let answers = engine_session(&session);
        assert!(answers[0].is_err(), "{files:?}");
        assert_eq!(answers[1], depends, "{files:?}");
    }
    // the last file is read, whatever came before it
    for files in [&[&whole, &late][..], &[&whole, &missing, &late]] {
        let files: Vec<&Path> = files.iter().map(|f| f.as_path()).collect();
        let session = session(&files);
        let truth = exiftool_session(&session).remove(1);
        assert_ne!(truth, alone, "{files:?}");
        let answers = engine_session(&session);
        assert!(answers[0].is_err(), "{files:?}");
        assert_eq!(answers[1], Ok(truth), "{files:?}");
    }
}

/// An atom of international text.
fn text(tag: &[u8; 4]) -> Vec<u8> {
    atom(tag, &[&be16(&[4, 0])[..], b"text"].concat())
}

fn movie(boxes: &[Vec<u8>]) -> Vec<u8> {
    let header = mvhd(3_800_000_000, 0);
    sequence(b"mp42", &[&[header], boxes].concat())
}

/// A movie whose track has this user data.
fn track_user_data(tag: &[u8; 4]) -> Vec<u8> {
    let track = trak(b"vide", &UPRIGHT, 0, &[]);
    let udta = atom(b"udta", &text(tag));
    movie(&[atom(b"trak", &[&track[8..], &udta].concat())])
}

// ProcessMOV adds an unknown atom that starts with (c) to the UserData table,
// and then finds it for a track. Here a `udat` atom stops the engine first.
#[test]
fn user_data_added_by_an_unanswered_file() {
    let udta = atom(b"udta", &text(b"\xa9qzz"));
    let stopped = [
        atom(b"ftyp", b"mp42\0\0\0\0mp42"),
        atom(b"udat", b"$GPRMC\0\0"),
    ]
    .concat();
    let stopped = [stopped, movie(std::slice::from_ref(&udta))].concat();
    let dir = Scratch::new();
    let [earlier, later] = write_pair(&dir, "mp4", &stopped, &track_user_data(b"\xa9qzz"));
    let session = [literal(&earlier), literal(&later)];
    let truth = exiftool_session(&session);
    assert!(truth[1].contains("UserData_qzz"), "{}", truth[1]);
    let answers = engine_session(&session);
    assert!(answers[0].is_err(), "{:?}", answers[0]);
    assert!(answers[1].is_err(), "{:?}", answers[1]);

    let earlier = movie(&[udta]);
    let cause = "unknown user data in a track";
    check_depends("mp4", &earlier, &track_user_data(b"\xa9qzz"), cause);
    // tags the table has, and tags that no file adds
    check_answered("mp4", &earlier, &track_user_data(b"\xa9nam"));
    check_answered("mp4", &earlier, &track_user_data(b"qqqq"));
    check_answered("mp4", &earlier, &movie(&[atom(b"udta", &text(b"\xa9qzz"))]));
}

// ProcessKeys looks its keys up in ItemList and UserData too, and ProcessMOV
// looks an item's number up among the keys of the session's last file with
// that many `keys` atoms.
#[test]
fn keys_after_an_unanswered_file() {
    let value = [data(UTF8, b"value")];
    let titled = keys_movie(&[(b"title", &value), (b"author", &value)]);
    let added = movie(&[atom(b"udta", &text(b"\xa9qzz"))]);
    check_depends(
        "mov",
        &added,
        &keys_movie(&[(b"\xa9qzz", &value)]),
        "a key named like a tag added while reading",
    );
    // (ProcessMOV names a track's own copy of `name` Track1Name)
    check_depends(
        "mov",
        &track_user_data(b"name"),
        &keys_movie(&[(b"Track1name", &value)]),
        "a key named like a tag added while reading",
    );
    let numberless = {
        let ilst = atom(b"ilst", &atom(b"\0\0\0\x02", &value[0]));
        let mut one = keys_movie(&[(b"title", &[])]);
        // (the last box of the file's `meta` is its empty `ilst`)
        let end = one.len();
        one.truncate(end - atom(b"ilst", &atom(b"\0\0\0\x01", b"")).len());
        grow(one, &ilst)
    };
    check_depends(
        "mov",
        &titled,
        &numberless,
        "an item whose key isn't in the file",
    );
    // (the tenth key of a file's first list)
    let ten: Vec<(&[u8], &[Vec<u8>])> = vec![(b"title", &value); 10];
    check_depends(
        "mov",
        &keys_movie(&ten),
        &items(&[atom(b"1.10", &value[0])]),
        "an item whose key isn't in the file",
    );
    check_answered("mov", &titled, &keys_movie(&[(b"description", &value)]));
    check_answered("mov", &titled, &keys_movie(&[(b"com.example.own", &value)]));
}

/// A movie from [`sequence`] with `data` after its last atom's data, inside
/// the `moov` and `meta` atoms that end there.
fn grow(mut file: Vec<u8>, data: &[u8]) -> Vec<u8> {
    for tag in [b"moov", b"meta"] {
        let at = file.windows(4).position(|w| w == tag).expect("atom") - 4;
        let size = (file.len() - at + data.len()) as u32;
        file[at..at + 4].copy_from_slice(&size.to_be_bytes());
    }
    file.extend(data);
    file
}

// The ID of an iTunesInfo tag is its mean and name with a slash between them,
// but only the name for com.apple.iTunes.
#[test]
fn itunes_triplets_after_an_unanswered_file() {
    let file = |mean: &[u8], name: &[u8]| items(&[triplet(mean, name, b"v")]);
    let split = file(b"com.apple.iTunes", b"org.example/tag");
    check_depends(
        "m4a",
        &split,
        &file(b"org.example", b"tag"),
        "an iTunesInfo tag with a slash in its ID",
    );
    check_answered("m4a", &split, &file(b"com.apple.iTunes", b"other"));
    // an atom of the triplet itself
    let named = file(b"com.apple.iTunes", b"abcd");
    let atoms = items(&[atom(b"----", &atom(b"abcd", b"text"))]);
    let cause = "an iTunesInfo atom outside a triplet";
    check_depends("m4a", &named, &atoms, cause);
    // (a triplet lets a tag of the table have several values)
    let tool = file(b"com.apple.iTunes", b"tool");
    let twice = [b"\0\0\0\x02", b"\0\0\0\x03"].map(|n| atom(b"tool", n));
    let atoms = items(&[atom(b"----", &twice.concat())]);
    check_depends("m4a", &tool, &atoms, cause);
}

const FOO: &str = "xmlns:foo='http://example.com/foo/'";

fn foo(elements: &str) -> Vec<u8> {
    jpeg_with_xmp(FOO, elements, &[], &[])
}

// The first property with an ID that the tables lack decides its tag's list,
// language, structure and date handling.
#[test]
fn unknown_xmp_properties_after_an_unanswered_file() {
    let cause = "an XMP property that isn't in the tables";
    let simple = foo("<foo:bar>text</foo:bar>");
    let date = foo("<foo:bar>2020-01-02T03:04:05</foo:bar>");
    let structure =
        foo("<foo:bar rdf:parseType='Resource'><foo:x>1</foo:x><foo:y>2</foo:y></foo:bar>");
    let bag = foo("<foo:bar><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li></rdf:Bag></foo:bar>");
    let languages = foo("<foo:bar><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
         <rdf:li xml:lang='fr'>b</rdf:li></rdf:Alt></foo:bar>");
    check_depends("jpg", &simple, &languages, cause);
    check_depends("jpg", &languages, &bag, cause);
    check_depends("jpg", &structure, &date, cause);
    check_depends("jpg", &simple, &structure, cause);

    // ExifTool's own XML, whose namespace is the group
    let exiftool = jpeg_with_xmp(
        "xmlns:foo='http://ns.exiftool.org/EXIF/IFD0/1.0/'",
        "<foo:bar>text</foo:bar>",
        &[],
        &[],
    );
    check_depends("jpg", &exiftool, &simple, cause);
}

// An unknown property longer than 65,536 bytes is binary data from then on.
// (An XMP segment of a JPEG is shorter than that, so this is a TIFF.)
#[test]
fn a_long_unknown_xmp_property_of_an_unanswered_file() {
    let file = |value: &str| {
        let xmp = format!(
            "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
             xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
             rdf:about='' {FOO}><foo:bar>{value}</foo:bar></rdf:Description></rdf:RDF></x:xmpmeta>"
        );
        let entry: Entry = (700, 1, xmp.len() as u32, xmp.as_bytes());
        tiff_with("II", &[entry], &[])
    };
    let (long, short) = (file(&"x".repeat(65_537)), file("text"));
    let cause = "an XMP property that isn't in the tables";
    check_depends("tif", &long, &short, cause);

    // (the same tag, which the engine added for a file it answered)
    let dir = Scratch::new();
    let [long, short] = write_pair(&dir, "tif", &long, &short);
    let session = [literal(&short), unanswered(&long), literal(&short)];
    let truth = exiftool_session(&session);
    assert_ne!(truth[2], truth[0]);
    let answers = engine_session(&session);
    assert_eq!(answers[0].as_ref(), Ok(&truth[0]));
    assert!(answers[2].is_err(), "{:?}", answers[2]);
}

// A property named like a flattened structure field takes the field's place in
// the table, without its format and conversions.
#[test]
fn xmp_structure_fields_after_an_unanswered_file() {
    let cause = "a field of an XMP structure";
    let mm = "xmlns:xmpMM='http://ns.adobe.com/xap/1.0/mm/' \
              xmlns:stEvt='http://ns.adobe.com/xap/1.0/sType/ResourceEvent#'";
    let literal_when = "<xmpMM:HistoryWhen>text</xmpMM:HistoryWhen>";
    let when = "<xmpMM:History><rdf:Seq><rdf:li rdf:parseType='Resource'>\
                <stEvt:when>1/2</stEvt:when></rdf:li></rdf:Seq></xmpMM:History>";
    let file = |names, elements| jpeg_with_xmp(names, elements, &[], &[]);
    check_depends("jpg", &file(mm, literal_when), &file(mm, when), cause);

    let exif = "xmlns:exif='http://ns.adobe.com/exif/1.0/'";
    let literal_return = "<exif:FlashReturn>text</exif:FlashReturn>";
    let flash = "<exif:Flash rdf:parseType='Resource'><exif:Return>0</exif:Return></exif:Flash>";
    check_depends(
        "jpg",
        &file(exif, literal_return),
        &file(exif, flash),
        cause,
    );

    // the fields that the session set up before that file stay as they were
    let dir = Scratch::new();
    let [text, field] = write_pair(&dir, "jpg", &file(mm, literal_when), &file(mm, when));
    let session = [literal(&field), unanswered(&text), literal(&field)];
    let truth = exiftool_session(&session);
    assert_ne!(truth[2], exiftool_session(&session[1..])[1]);
    let answers = engine_session(&session);
    assert!(answers[1].is_err(), "{:?}", answers[1]);
    assert_eq!(answers[2], Ok(truth[2].clone()));
    // but not those that it sets up afterwards
    let session = [unanswered(&text), literal(&field), literal(&field)];
    assert!(engine_session(&session).iter().all(Result::is_err));

    // a structure whose field gives the ID of a tag in the table
    let photoshop = "xmlns:photoshop='http://ns.adobe.com/photoshop/1.0/'";
    let simple = "<photoshop:Authors>text</photoshop:Authors>";
    let position = "<photoshop:Authors rdf:parseType='Resource'>\
                    <photoshop:Position>text</photoshop:Position></photoshop:Authors>";
    let cause = "an XMP structure that isn't in the tables";
    let (simple, position) = (file(photoshop, simple), file(photoshop, position));
    check_depends("jpg", &simple, &position, cause);
    // a tag that no other property changes
    let headline = "<photoshop:Headline>text</photoshop:Headline>";
    check_answered("jpg", &simple, &file(photoshop, headline));
}

// `dc:title-fr` is also the ID of a title in French.
#[test]
fn xmp_languages_after_an_unanswered_file() {
    let dc = "xmlns:dc='http://purl.org/dc/elements/1.1/'";
    let named = jpeg_with_xmp(dc, "<dc:title-fr>text</dc:title-fr>", &[], &[]);
    let titles = |others: &str| {
        let elements = format!(
            "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>{others}</rdf:Alt></dc:title>"
        );
        jpeg_with_xmp(dc, &elements, &[], &[])
    };
    let french = titles("<rdf:li xml:lang='fr'>2020-01-02</rdf:li>");
    let cause = "a language that isn't in the XMP tables";
    check_depends("jpg", &named, &french, cause);
    check_answered("jpg", &named, &titles(""));
}

// The tags of XMP and SVG files stay in the same tables.
#[test]
fn xmp_files_after_an_unanswered_file() {
    let cause = "an XMP property that isn't in the tables";
    let xmp = |elements: &str| {
        let xmp = format!(
            "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
             <rdf:Description rdf:about='' {FOO}>{elements}</rdf:Description></rdf:RDF>"
        );
        xmp.into_bytes()
    };
    let simple = xmp("<foo:bar>text</foo:bar>");
    let languages = xmp("<foo:bar><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
         <rdf:li xml:lang='fr'>b</rdf:li></rdf:Alt></foo:bar>");
    check_depends("xmp", &simple, &languages, cause);
    check_answered("xmp", &simple, &xmp(""));

    let svg = |value: &str| {
        format!("<svg width='1' {FOO}><desc><foo:bar>{value}</foo:bar></desc></svg>").into_bytes()
    };
    check_depends("svg", &svg(&"x".repeat(65_537)), &svg("text"), cause);
    check_answered("svg", &svg("text"), b"<svg width='1' height='2'></svg>");
}

// A value of a type that ProcessICC_Profile can't format makes its tag's later
// values binary data.
#[test]
fn icc_profile_values_after_an_unanswered_file() {
    let file = |value| jpeg_with(&[icc_chunk(1, 1, &profile(&[(b"desc", value)]))]);
    let unreadable = file(typed(b"zzzz", b"0123456789"));
    let cause = "a formatted ICC_Profile value";
    check_depends("jpg", &unreadable, &file(typed(b"text", b"A\0")), cause);
    let languages = file(mluc(&[(b"enUS", b"\0A")]));
    check_depends("jpg", &unreadable, &languages, cause);
}

// ProcessExif adds a tag above 0xf000 whose value is "Name: value", under the
// first name it has.
#[test]
fn photoshop_raw_tags_after_an_unanswered_file() {
    let file = |value: &[u8]| {
        let entry: Entry = (0xf124, 2, value.len() as u32, value);
        tiff_with("II", &[entry], &[])
    };
    let first = file(b"First Name: 1\0");
    let cause = "a Photoshop raw tag that isn't in the table";
    check_depends("tif", &first, &file(b"Second Name: 2\0"), cause);
    // a value that has no name itself, and one that can't be read, whose
    // warning has the tag's name
    let plain = file(b"plain\0");
    check_depends("tif", &first, &plain, cause);
    check_depends("tif", &first, &plain[..plain.len() - 3], cause);
}

// A thumbnail too large to read without a request loses its ValidateImage for
// the rest of the session, which makes a smaller one text.
#[test]
fn crw_previews_after_an_unanswered_file() {
    let thumbnail = |size: usize| crw(&[(0x2008, vec![b'y'; size])]);
    let cause = "a Canon raw tag with its own RawConv";
    check_depends("crw", &thumbnail(600), &thumbnail(20), cause);
    check_answered("crw", &thumbnail(600), &thumbnail(700));
    let owner = crw(&[(0x0810, b"owner\0".to_vec())]);
    check_answered("crw", &thumbnail(600), &owner);
    // (a requested value is read whatever its size)
    let image = crw(&[(0x2008, [&b"\xff\xd8\xff"[..], &[b'y'; 700]].concat())]);
    let request = ["-j", "-ThumbnailImage"];
    check_request_depends(&request, "crw", &thumbnail(600), &image, cause);
}

// The CRW data that Adobe's converter keeps in a DNG has the same tags.
#[test]
fn adobe_crw_data_after_an_unanswered_crw_file() {
    let dir = Scratch::new();
    let write = |name: &str, data: &[u8]| {
        let file = dir.write(name, data);
        settle_access_time(&file);
        file
    };
    let earlier = write("earlier.crw", &crw(&[(0x2008, vec![b'y'; 600])]));
    let dng = |name, tag| {
        let data = dng_tests::crw(1, &[(tag, b"yyyy")]);
        let records = [dng_tests::record(b"CRW ", &data)];
        literal(&write(name, &dng_tests::adobe("Canon", "EOS", &records)))
    };
    let session = [
        unanswered(&earlier),
        dng("thumbnail.dng", 0x2008),
        dng("owner.dng", 0x0810),
    ];
    let truth = exiftool_session(&session);
    let alone = exiftool_session(&session[1..2]).remove(0);
    assert_ne!(truth[1], alone);
    assert_eq!(engine_session(&session[1..2]), [Ok(alone)]);
    let answers = engine_session(&session);
    assert!(answers[0].is_err(), "{:?}", answers[0]);
    let cause = "a Canon raw tag with its own RawConv, after a command that the engine \
        didn't answer";
    assert_eq!(answers[1], Err(cause.to_owned()));
    assert_eq!(answers[2].as_ref(), Ok(&truth[2]));
}

// Without -struct, without print conversions, and for one tag.
#[test]
fn other_requests_after_an_unanswered_file() {
    let simple = foo("<foo:bar>text</foo:bar>");
    let languages = foo("<foo:bar><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
         <rdf:li xml:lang='fr'>b</rdf:li></rdf:Alt></foo:bar>");
    let cause = "an XMP property that isn't in the tables";
    for request in [&["-j"][..], &["-j", "-n"], &["-j", "-Bar-fr#"]] {
        check_request_depends(request, "jpg", &simple, &languages, cause);
    }
}

// The first value of a CBOR tag decides whether the tag is a list or a
// structure. JSON.pm forgets its tags when the next JSON box starts.
#[test]
fn c2pa_data_after_an_unanswered_file() {
    let cause = "a CBOR tag that isn't in the table";
    let structure = cbor_png(b"\xa1\x61k\xa1\x61x\x01");
    let list = cbor_png(b"\xa1\x61k\x82\x01\x02");
    check_depends("png", &structure, &list, cause);
    let title = cbor_png(b"\xa1\x68dc:title\x61t");
    check_answered("png", &structure, &title);
    let json = json_png(r#"{"k":[1,2]}"#);
    check_answered("png", &json_png(r#"{"k":{"x":1}}"#), &json);
}

// Reading a JPEG 2000 codestream adds its markers' names to %jpegMarker, which
// the warning about data between JPEG segments takes a name from.
#[test]
fn jpeg_markers_after_a_jpeg_2000_file() {
    let codestream = b"\xff\x4f\xff\x51\0\x08\0\0\0\0\0\0\xff\xd9";
    let jpeg = |marker: u8| {
        let segment = [0xff, marker, 0, 4, 1, 2];
        [
            &b"\xff\xd8"[..],
            &segment,
            b"junk",
            b"\xff\xda\0\x02\xff\xd9",
        ]
        .concat()
    };
    let cause = "a JPEG marker without a name";
    check_depends("jpg", codestream, &jpeg(0x52), cause);
    check_answered("jpg", codestream, &jpeg(0xe0));
}

// APP12 text: an unknown tag's family 2 group is Camera when it is first seen
// in the camera section.
#[test]
fn app12_text_after_an_unanswered_file() {
    let file = |text: &[u8]| jpeg_with(&[(0xec, text.to_vec())]);
    let camera = file(b"[picture info]\r\nResolution=1\r\n[Camera Info]\r\nqqq=1\r\n");
    let picture = file(b"[picture info]\r\nResolution=1\r\nqqq=2\r\n");
    let dir = Scratch::new();
    let [camera, picture] = write_pair(&dir, "jpg", &camera, &picture);
    let request = |file: &Path| -> Vec<String> {
        let file = file.to_str().expect("path");
        ["-j", "-struct", "-G", "-Camera:all", file]
            .map(String::from)
            .into()
    };
    let session = [unanswered(&camera), request(&picture)];
    let alone = exiftool_session(&session[1..]).remove(0);
    assert_ne!(exiftool_session(&session)[1], alone);
    assert_eq!(engine_session(&session[1..]), [Ok(alone)]);
    let cause = "an unknown tag in APP12 text, after a command that the engine didn't answer";
    assert_eq!(engine_session(&session)[1], Err(cause.to_owned()));
}

// PNG text: a title in French has the ID of the keyword `Title-fr`, and an
// unknown keyword is a tag for the rest of the session.
#[test]
fn png_text_after_an_unanswered_file() {
    let french = |keyword| itxt(keyword, [0, 0], "fr", "Mon, 1 Jan 2018 12:10:22 EST");
    let cause = "unknown PNG text with a language";
    check_depends("png", &png_text("qqq", b"1"), &french("qqq"), cause);
    let keyword = png_text("Creation Time-fr", b"Mon, 1 Jan 2018 12:10:22 EST");
    check_depends("png", &french("Creation Time"), &keyword, cause);
    check_answered("png", &png_text("qqq", b"1"), &png_text("qqq", b"2"));
    // only the capitalized keyword makes a binary tag, which both then find
    check_depends(
        "png",
        &png_text("Raw profile type qqq", b"1"),
        &png_text("raw profile type qqq", b"2"),
        "an unknown raw profile in PNG text",
    );
}

// Transparency is read with the color type of the last PNG header, which can
// be an earlier file's.
#[test]
fn png_transparency_after_an_unanswered_file() {
    let palette = png(3, &[]);
    let headless = [
        &palette[..8],
        &png_chunk("tRNS", b"\0\x01"),
        &png_chunk("IDAT", b"data"),
        &png_chunk("IEND", b""),
    ]
    .concat();
    let cause = "transparency without a PNG header";
    check_depends("png", &palette, &headless, cause);
}

// A Radiance variable that isn't in the table gets a tag from its name alone.
#[test]
fn radiance_variables_after_an_unanswered_file() {
    let file = |lines: &str| format!("#?RGBE\n{lines}\n\n-Y 4 +X 6\n\x02").into_bytes();
    let earlier = file("QQQ=1\n12=2\nMy Tag=3");
    check_answered("hdr", &earlier, &file("qqq=a\n12=b\nmy tag=c\nMYTAG=d"));
}

// So does an OpenEXR attribute.
#[test]
fn openexr_attributes_after_an_unanswered_file() {
    let file = |names: &[&str], value: &str| {
        let mut out = b"\x76\x2f\x31\x01\x02\0\0\0".to_vec();
        for name in names {
            let size = (value.len() as u32).to_le_bytes();
            out.extend([name.as_bytes(), b"\0string\0", &size, value.as_bytes()].concat());
        }
        [&out[..], b"\0"].concat()
    };
    let names = ["my.own", "x", "--", "...", "Warning"];
    check_answered("exr", &file(&names, "a"), &file(&names, "b"));
}

// Two namespaces are unknown until a file uses their tables: afterwards their
// URIs give any prefix the standard one, and their prefixes are taken.
#[test]
fn namespaces_registered_by_an_unanswered_file() {
    const DEVICE: &str = "http://ns.google.com/photos/dd/1.0/device/";
    const PHOTO_MECHANIC: &str = "http://ns.camerabits.com/photomechanic/1.0/";
    let file = |prefix: &str, uri: &str| {
        let names = format!("xmlns:{prefix}='{uri}'");
        let element = format!("<{prefix}:Thing>1</{prefix}:Thing>");
        jpeg_with_xmp(&names, &element, &[], &[])
    };
    let cause = "a namespace that ExifTool registers late";
    let depends = |earlier: &[u8], group: &str, prefix, uri| {
        let dir = Scratch::new();
        let [earlier, later] = write_pair(&dir, "jpg", earlier, &file(prefix, uri));
        // (only the choice of tags shows the group 1 name)
        let group1 = |file: &Path| -> Vec<String> {
            let file = file.to_str().expect("path");
            let group = format!("-XMP-{group}:all");
            ["-j", "-struct", "-G", "-File:FileType", &group, file]
                .map(String::from)
                .into()
        };
        let session = [unanswered(&earlier), group1(&later)];
        let alone = exiftool_session(&session[1..]).remove(0);
        assert_ne!(exiftool_session(&session)[1], alone, "{prefix} {uri}");
        assert_eq!(engine_session(&session[1..]), [Ok(alone)]);
        let expected = format!("{cause}, after a command that the engine didn't answer");
        assert_eq!(engine_session(&session)[1], Err(expected), "{prefix} {uri}");
    };
    let device = file("Device", DEVICE);
    depends(&device, "Device", "zz", DEVICE);
    depends(
        &device,
        "Device",
        "zz",
        "http://ns.google.com/photos/dd/1.1/device/",
    );
    // (ExifTool warns about this one)
    let slash = file("Device", DEVICE.trim_end_matches('/'));
    check_depends("jpg", &device, &slash, cause);
    depends(&device, "Device", "Device", "http://example.com/device/");
    let photo_mechanic = file("photomechanic", PHOTO_MECHANIC);
    depends(&photo_mechanic, "photomech", "zz", PHOTO_MECHANIC);
    depends(
        &photo_mechanic,
        "photomech",
        "photomechanic",
        "http://example.com/pm/",
    );
}

// The first property list with a tag decides its name and whether it is a
// date.
#[test]
fn property_lists_after_an_unanswered_file() {
    let list = |value: &str| {
        format!(
            "<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \
             '-//Apple//DTD PLIST 1.0//EN' 'http://www.apple.com/DTDs/PropertyList-1.0.dtd'>\n\
             <plist version='1.0'><dict><key>MetaDataList//x</key>{value}</dict></plist>"
        )
        .into_bytes()
    };
    // {"MetaDataList//x": "text"}
    let binary = b"bplist00\xd1\x01\x02\x5f\x10\x0fMetaDataList//xTtext\x08\x0b\x1d\
        \0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x22";
    let cause = "an unknown property list tag";
    let file = |list: &[u8]| items(&[triplet(b"com.apple.iTunes", b"iTunMOVI", list)]);
    let xml = file(&list("<string>text</string>"));
    check_depends("m4a", &xml, &file(binary), cause);
    // (a tag that was text in an earlier file isn't in the Time group)
    let date = list("<date>2020-01-02T03:04:05Z</date>");
    check_request_depends(
        &["-j", "-struct", "-G", "-Time:all"],
        "plist",
        &list("<string>text</string>"),
        &date,
        cause,
    );
}

// A dictionary of property names adds a tag for each, and a name can be the
// number of another file's property.
#[test]
fn flashpix_properties_after_an_unanswered_file() {
    let name = b"99\0\0";
    // (the dictionary's entry count is where a property has its type)
    let dictionary = [&u32s(&[2, name.len() as u32])[..], name].concat();
    let earlier = extensions(&[(0, 1, dictionary)]);
    let later = extensions(&[(99, 3, u32s(&[5]))]);
    let cause = "a FlashPix property that isn't in the table";
    check_depends("jpg", &earlier, &later, cause);
}

// A nested tag and a tag with a language get IDs that can also be another
// tag's name, and a nested tag has its own name only when it is added.
#[test]
fn matroska_tags_after_an_unanswered_file() {
    let english = || [language(b"eng")];
    let mood = simple(b"MOOD", b"text", &english());
    let mood = simple(b"SAMPLE", b"text", &[simple(b"x", b"text", &[mood])]);
    let mood = tagged(&[mood]);
    check_depends(
        "mkv",
        &mood,
        &mood,
        "a nested Matroska tag that isn't in the table",
    );
    check_depends(
        "mkv",
        &mood,
        &tagged(&[simple(b"SAMPLE/MOOD", b"text", &[])]),
        "an unknown Matroska tag with a slash or hyphen in its name",
    );
    check_depends(
        "mkv",
        &tagged(&[simple(b"LYRICS-eng", b"text", &[])]),
        &tagged(&[simple(b"LYRICS", b"text", &english())]),
        "a Matroska tag's language that isn't in the table",
    );
    // (without either, a tag's information depends only on its name)
    let plain = tagged(&[simple(b"MY_TAG", b"text", &[]), simple(b"URL", b"u", &[])]);
    check_answered("mkv", &plain, &plain);
}
