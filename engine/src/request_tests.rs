//! The `exiftool` script's options against vendored ExifTool: each test
//! runs whole commands through the script and through `exiftool_main`, in one
//! session (`check_commands`) or one process each (`check_alone`), and
//! compares what they print.

use std::path::Path;

use serde_json::{json, Value};

use crate::exiftool;
use crate::icc_profile_tests::{
    assert_same_bytes, check_commands, jpeg_with, settle_files, Scratch,
};
use crate::perl::{PerlError, Scalar};
use crate::perl_oracle::{from_json, harness, same_value};
use crate::ported::UTF8_FILTER;
use crate::reader::hget;

/// A file of ExifTool's own test images.
pub(crate) fn vendored(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../third-party/exiftool/t/images")
        .join(name);
    path.to_str().expect("path").to_owned()
}

/// The arguments in `text`, separated by single spaces (two spaces hold an
/// empty argument), with `file` in place of `FILE`.
pub(crate) fn command(text: &str, file: &str) -> Vec<String> {
    text.split(' ')
        .map(|a| if a == "FILE" { file } else { a }.to_owned())
        .collect()
}

/// `-j -struct -G ARGS FILE`
fn read(args: &str, file: &str) -> Vec<String> {
    command(&format!("-j -struct -G {args} FILE"), file)
}

/// Why `exiftool_main` can't answer `command` in a new session (a thread of its
/// own): after an unanswered command, an earlier cause can stop it.
pub(crate) fn unsupported(command: &[String]) -> String {
    let argv: Vec<&[u8]> = command.iter().map(|a| a.as_bytes()).collect();
    let read = || crate::json::exiftool_main(&argv);
    let answer = std::thread::scope(|s| s.spawn(read).join().expect("native read"));
    match answer {
        Err(PerlError::Unsupported(why)) => why,
        other => panic!("{command:?}: {other:?}"),
    }
}

/// Run each command in its own vendored ExifTool process and natively on its
/// own thread, and compare stdout, stderr and the exit status. Returns the
/// exit statuses.
fn check_alone(commands: &[Vec<String>]) -> Vec<i32> {
    let exiftool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../third-party/exiftool/exiftool");
    let mut statuses = Vec::new();
    for command in commands {
        let perl = std::process::Command::new("perl")
            .arg(&exiftool)
            .args(command)
            .output()
            .expect("perl");
        let args = command.clone();
        let native = std::thread::spawn(move || {
            let args: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
            crate::json::exiftool_main(&args)
        });
        let native = native.join().expect("native read");
        let native = native.unwrap_or_else(|e| panic!("{command:?}: {e}"));
        let what = format!("{command:?}");
        assert_same_bytes(&native.stdout, &perl.stdout, &what);
        assert_same_bytes(&native.stderr, &perl.stderr, &what);
        assert_eq!(Some(native.exit_status), perl.status.code(), "{command:?}");
        statuses.push(native.exit_status);
    }
    statuses
}

/// Check `commands` one process each, then in one session in both orders.
/// Returns the exit statuses.
pub(crate) fn check_every_way(mut commands: Vec<Vec<String>>) -> Vec<i32> {
    settle_files(&commands);
    let statuses = check_alone(&commands);
    check_commands(&commands);
    commands.reverse();
    check_commands(&commands);
    statuses
}

// -j with and without -G and -struct, with and without PrintConv, for all
// tags and for tags asked for by plain name, by value (`#`), by shortcut and
// as exclusions, on files with maker notes, lists, structures and tags of
// one name in several groups.
#[test]
fn json_forms_read_like_perl() {
    let mut commands = Vec::new();
    for name in [
        "Canon.jpg",
        "CanonRaw.cr2",
        "GPS.jpg",
        "IPTC.jpg",
        "MWG.jpg",
        "Nikon.jpg",
        "XMP.jpg",
        "PNG.png",
    ] {
        let file = vendored(name);
        for args in [
            "",
            "-all",
            "-G",
            "-G -all",
            "-struct",
            "-struct -all",
            "-n",
            "-G -n -all",
            "-struct --printConv",
            "-n --n -Orientation",
            "-n -PRINTCONV -ISO#",
            "-FNumber# -ExposureTime#",
            "-FNumber -Orientation -FNumber#",
            "-G -make -MODEL# -model",
            "-DateTimeOriginal -*Date*",
            "-Keywords -Subject -Keywords#",
            "-AllDates",
            "-AllDates# -G",
            "-EXIF:AllDates",
            "-EXIF:AllDates# -G",
            "-Common",
            "-CommonIFD0# -struct",
            "-EXIF:CommonIFD0",
            "-ColorSpaceTags",
            "-x AllDates -EXIF:*",
            "--AllDates -EXIF:*",
            "--EXIF:all",
            "--Make# --make -EXIF:Ma*",
            "--Composite:all --File:* -G",
            "-PreviewImage -ThumbnailImage",
            "-Filename -MIMEType -FileType",
        ] {
            commands.push(command(
                &format!("-j {args} FILE").replace("  ", " "),
                &file,
            ));
        }
    }
    check_every_way(commands);
}

// Commands that ask only for tags a file lacks: ExifTool prints the file's
// name alone, and its warnings and errors on stderr.
#[test]
fn files_without_the_requested_tags_read_like_perl() {
    let scratch = Scratch::new();
    let mut garbage = jpeg_with(&[(0xfe, b"x".to_vec())]);
    garbage.splice(7..7, *b"abc");
    let garbage = scratch.write("garbage.jpg", &garbage);
    let mut commands = Vec::new();
    for file in [
        vendored("Canon.jpg"),
        vendored("IPTC.jpg"),
        garbage.to_str().expect("path").to_owned(),
    ] {
        for args in [
            "-Nope",
            "-G -Nope -EXIF:Nope#",
            "-Nope -m",
            "-Main:*",
            "-x Main:*",
            "-Nope*",
            "--Main:*",
        ] {
            commands.push(command(&format!("-j {args} FILE"), &file));
        }
    }
    let count = commands.len();
    assert_eq!(check_every_way(commands), vec![0; count]);
}

// The script takes U+2212 for a dash.
#[test]
fn dashes_read_like_perl() {
    let canon = vendored("Canon.jpg");
    check_every_way(vec![
        command("\u{2212}j \u{2212}Make FILE", &canon),
        command("-j -EXIF:* -\u{2212}Make FILE", &canon),
        command("\u{2212}j -EXIF:* \u{2212}\u{2212}Make FILE", &canon),
    ]);
}

// The script tests each argument against its options before it takes it for a
// tag: every option in several spellings, and the name of every tag ExifTool
// knows. The first matching test in the script's source and in `OPTIONS` are
// both options or neither is.
#[test]
fn option_names_match_the_script() {
    let exiftool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../third-party/exiftool/exiftool");
    let mut names: Vec<String> =
        "- common ver VER list listx LISTg2 listgeo listw geo tagsfromfile \
        allTagsFromFile addtagsfromfile @ @@ a A -a duplicates --duplicates -Duplicates api args \
        ARGFORMAT arg b -b B binary c C coordFormat coord charset config csv CSV json j J js \
        csvdelim d D dateformat decimal diff delete_original delete_original! list_dir e E -e \
        composite -composite escapehtml eh ec escapec ex escapexml echo echo2 echo22 ee EE2 \
        extractembedded3 efile efile2! ext -ext ext+ extension -extension+ f F F-10 F10 fixbase \
        fixbase+2 forceprint fast FAST2 fastx file1 file fileorder fileorder2 globaltimeshift g G \
        g1 G1:2 groupnames groupHeadings2 group geotag geosync geotime h H hex htmlformat \
        htmldump htmldump2 i ignore if if2 iff k pause l L long latin lang listitem m M \
        ignoreminorerrors n N -n printconv -printconv nop o O out overwrite_original \
        overwrite_original_in_place plot p P p- printformat printformat- preserve password \
        progress progress2 progress:x progressive purge purge2 q Q quiet r R r. recurse recurse. \
        require restore_original s S s2 short short3 veryshort scanforxmp sep separator sort \
        -sort srcfile stay_open struct -struct structure t T tab TAB table u U unknown unknown2 \
        unknown3 use userparam v v3 verbose verbose5 w W w! w+ textout tagout w!+ wext -wext \
        tagoutext wm writemode x X exclude -x -exclude xmlformat php z Z zip -zip -j -- all -all \
        execute execute3"
            .split_whitespace()
            .map(str::to_owned)
            .collect();
    let list = std::process::Command::new("perl")
        .arg(&exiftool)
        .arg("-list")
        .output()
        .expect("perl");
    let list = String::from_utf8(list.stdout).expect("tag names");
    names.extend(list.split_whitespace().map(str::to_owned));
    assert!(names.len() > 10_000, "{} names", names.len());

    // the tests at the top level of the loop, up to the first one for a tag
    let script = r#"
        open my $source, '<', shift or die;
        my @tests;
        while (<$source>) {
            next unless /^    my \$a = lc \$_;/ .. /^    \$_ eq '' and/;
            push @tests, $1 if /^    if \((.*?)\) \{/ or /^    (\(?(?:\/|\$a eq ).*?)\s+and /;
        }
        print scalar(@tests), "\n";
        # (two that the script tests elsewhere)
        my $tests = join ' or ', '/^execute(\d+)?$/i', q($_ eq '-'), map "($_)", @tests;
        my $is_option = eval "sub { local \$_ = shift; my \$a = lc \$_; $tests }" or die $@;
        chomp, print $is_option->($_) ? "1\n" : "0\n" while <STDIN>;
    "#;
    let mut perl = std::process::Command::new("perl")
        .args(["-e", script])
        .arg(&exiftool)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("perl");
    let mut stdin = perl.stdin.take().expect("stdin");
    let input = names.join("\n");
    let writer = std::thread::spawn(move || {
        std::io::Write::write_all(&mut stdin, input.as_bytes()).expect("write")
    });
    let out = perl.wait_with_output().expect("perl");
    writer.join().expect("writer");
    let out = String::from_utf8(out.stdout).expect("answers");
    let mut answers = out.lines();
    let tests: usize = answers.next().expect("count").parse().expect("a number");
    assert!(tests > 80, "{tests} tests found in the script");
    let answers: Vec<bool> = answers.map(|answer| answer == "1").collect();
    assert_eq!(answers.len(), names.len());
    let different: Vec<&String> = std::iter::zip(&names, answers)
        .filter(|(name, is_option)| {
            let option = crate::json::find_option(name.as_bytes()).expect("patterns");
            option.is_some() != *is_option
        })
        .map(|(name, _)| name)
        .collect();
    assert_eq!(different, Vec::<&String>::new());
}

// Options are read in order, in any case the script accepts, before or after
// the file name, and a later one overrides an earlier one. The file has three
// bytes of garbage after its first segment, which ExifTool reports in a
// minor warning ("[minor] Skipped unknown 3 bytes after JPEG COM segment")
// that -m drops.
#[test]
fn options_apply_in_any_order_like_perl() {
    let scratch = Scratch::new();
    let mut jpeg = jpeg_with(&[(0xfe, b"x".to_vec())]);
    jpeg.splice(7..7, *b"abc");
    // (File:Directory ends in "Z" too, as a random scratch name can)
    let file = scratch.write("garbage.jpg", &jpeg);
    let dir = file.with_file_name("Z");
    std::fs::create_dir(&dir).expect("mkdir");
    std::fs::rename(&file, dir.join("garbage.jpg")).expect("rename");
    let file = dir.join("garbage.jpg");
    let file = file.to_str().expect("path");
    let commands = [
        "-j -struct -G -all FILE",
        "-json -G -api struct=1 -all FILE -m",
        "-JSON -G FILE -IgnoreMinorErrors -Fast -STRUCT",
        "--struct -J -G -API Struct -fast1 -all FILE",
        "-j -struct -G -api keepUTCTime -all FILE",
        "-j -struct -G -all FILE -api KEEPUTCTIME^=",
        "-j -struct -G -api KeepUTCTime=1 -api KeepUTCTime= -all FILE",
    ]
    .map(|text| command(text, file));
    let stdout = check_commands(&commands);
    let count = |text: &str| stdout.matches(text).count();
    assert_eq!(count("[minor] Skipped unknown 3 bytes"), 5, "{stdout}");
    // KeepUTCTime prints the three file dates in UTC
    let utc_dates = stdout
        .lines()
        .filter(|line| line.contains(r#"Date": ""#) && line.ends_with(r#"Z","#));
    assert_eq!(utc_dates.count(), 3, "{stdout}");
}

// With -fast, ProcessJPEG stops at the start of the image data and never
// looks for a trailer: here an AFCP trailer, at the end of a whole JPEG
// appended to another.
#[test]
fn fast_ignores_a_trailer_like_perl() {
    let mut jpeg = jpeg_with(&[]);
    jpeg.extend(std::fs::read(vendored("AFCP.jpg")).expect("AFCP.jpg"));
    let scratch = Scratch::new();
    let file = scratch.write("trailer.jpg", &jpeg);
    let file = file.to_str().expect("path");
    let out = check_commands(&[read("-all", file), read("-fast -all", file)]);
    assert_eq!(out.matches("Adjusted AFCP offsets").count(), 1, "{out}");
}

// Tags excluded with -x: by group in several families, by wildcard, by
// shortcut and by copy number; names nothing has; the option repeated; and
// requested tags, by value too, which stay in the order asked for.
#[test]
fn excluded_tags_read_like_perl() {
    let canon = vendored("Canon.jpg");
    let mut commands: Vec<Vec<String>> = [
        "EXIF:Make",
        "make#",
        ":Make",
        "0:Make",
        "all:Model",
        "EXIF:Nope",
        "-Make",
        "",
        "MWG:Description",
        "MakerNotes:all",
        "MakerNotes:Canon:Lens*",
        "1ExifIFD:ISO",
        "Copy1:*",
        "*Date*",
        "Composite:Lens?D",
        "AllDates",
    ]
    .iter()
    .map(|tag| read(&format!("-x {tag} -all"), &canon))
    .collect();
    commands.push(read("-exclude EXIF:all", &canon));
    commands.push(read(
        "-EXIF:Make# -EXIF:Nope -x ExifTool:* -EXIF:Orientation# -EXIF:Model -all \
         -x EXIF:Make -x EXIF:Nope",
        &canon,
    ));
    let xmp = vendored("XMP.jpg");
    for tag in ["XMP:Title", "XMP-dc:Title", "XMP-xmpBJ:all"] {
        commands.push(read(&format!("-x {tag} -all"), &xmp));
    }
    check_commands(&commands);
}

/// The selectors of PhotoStructure's request.
const PHOTOSTRUCTURE_SELECTORS: &str = "-*Duration*# -GPSAltitude# -GPSLatitude# \
    -GPSLongitude# -GPSPosition# -GeolocationPosition# -Orientation# -all";

// Selectors with wildcards, and by value (`#`) without a group, before and
// after -all: tags print in the order asked for, each group's tag once, in
// the form its first selector asked for.
#[test]
fn wildcard_and_numeric_selectors_read_like_perl() {
    let mut commands = Vec::new();
    for name in ["Canon.jpg", "GPS.jpg", "XMP.jpg", "MWG.jpg", "CanonRaw.cr2"] {
        let file = vendored(name);
        for args in [
            PHOTOSTRUCTURE_SELECTORS,
            "-*Lat*# -all",
            "-all -*Lat*#",
            "-*Lat* -*lat*# -GPS?atitude# -File:*Name",
            "-*:*Ma?e* -all:Model# -EXIF:*",
            "-EXIF:*Lat* -Nope*# -Nope# -MakerNotes:*Mode# -File:*Name",
            "-*# -*",
            "-XMP:*# -all",
            "-*Date*# -x EXIF:*Date* -Orientation# -all",
        ] {
            commands.push(read(args, &file));
        }
    }
    check_commands(&commands);
}

/// `-api Filter=...` as PhotoStructure's request has it, before `read(args)`.
fn filtered_read(args: &str, file: &str) -> Vec<String> {
    let mut command = vec!["-api".to_owned(), format!("Filter={UTF8_FILTER}")];
    command.extend(read(args, file));
    command
}

#[test]
fn the_ported_filter_is_the_one_photostructure_sends() {
    let requests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/milestone1/requests.json");
    let requests = std::fs::read(requests).expect("requests.json");
    let requests: Value = serde_json::from_slice(&requests).expect("JSON");
    let argv = requests["photostructure_argv"].as_array().expect("argv");
    let filter = json!(format!("Filter={UTF8_FILTER}"));
    assert!(argv.contains(&filter), "{argv:#?}");
}

// Filter on one value at a time, in Perl through the function harness: valid
// and invalid text (cut short, overlong, a surrogate, U+FFFF, above U+10FFFF,
// with NULs), numbers, undef, binary data, and lists and hashes of them.
// The harness loads XMP.pm, as -json does, because the filter calls its subs.
#[test]
fn filter_matches_perl() {
    let bytes = |hex: &str| json!({ "bytes": hex });
    let binary = |value: Value| json!({ "scalar_ref": value });
    let cases = [
        json!("text"),
        json!(""),
        json!({"iv": "5"}),
        json!({"nv": "0.5"}),
        Value::Null,
        bytes("c3a9"),
        bytes("f09f9880"),
        bytes("636166e9"),
        bytes("61000062e90a"),
        bytes("e282"),
        bytes("c080"),
        bytes("eda080"),
        bytes("efbfbf"),
        bytes("f4908080"),
        bytes("ff"),
        binary(bytes("ff00")),
        binary(json!("text")),
        json!({"array": ["a", bytes("e9"), binary(bytes("e9")), {"array": [bytes("e9e9")]}]}),
        json!({"hash": [["k", bytes("e9e9e9e9")], ["n", {"iv": "1"}]]}),
    ];
    for case in cases {
        let perl = harness(&json!({
            "id": 1,
            "require": ["Image::ExifTool::XMP"],
            "sub": "Image::ExifTool::Filter",
            "args": [{"object": "Image::ExifTool"}, UTF8_FILTER, binary(case.clone())],
        }));
        assert_eq!(perl["warnings"], json!([]), "{case}");
        // the harness reports the argument only when the call changed it
        let after = perl["args_after"][0]["after"]
            .get("scalar_ref")
            .unwrap_or(&case);
        let mut value = from_json(&case);
        exiftool::filter(&Scalar::from(UTF8_FILTER), &mut value, false).expect("ported filter");
        assert!(
            same_value(&value, &from_json(after)),
            "{case}: {value:?}, Perl {after}"
        );
    }
}

// Whole reads with the filter: invalid UTF-8 in a JPEG comment, an XMP value,
// a list item and a structure field, printed and by value (which ExifTool
// doesn't filter), and files whose tags hold binary data.
#[test]
fn filtered_reads_match_perl() {
    let xmp = [
        &b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta xmlns:x='adobe:ns:meta/'>\
            <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
            <rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'\
            \x20xmlns:photoshop='http://ns.adobe.com/photoshop/1.0/'\
            \x20xmlns:xmpBJ='http://ns.adobe.com/xap/1.0/bj/'\
            \x20xmlns:stJob='http://ns.adobe.com/xap/1.0/sType/Job#'>"[..],
        b"<photoshop:City>caf\xe9</photoshop:City>",
        b"<dc:subject><rdf:Bag><rdf:li>ok</rdf:li><rdf:li>caf\xe9</rdf:li></rdf:Bag></dc:subject>",
        b"<xmpBJ:JobRef><rdf:Bag><rdf:li rdf:parseType='Resource'>\
            <stJob:name>job \xff</stJob:name></rdf:li></rdf:Bag></xmpBJ:JobRef>",
        b"</rdf:Description></rdf:RDF></x:xmpmeta>",
    ]
    .concat();
    let jpeg = jpeg_with(&[(0xfe, b"a\0b caf\xe9".to_vec()), (0xe1, xmp)]);
    let scratch = Scratch::new();
    let invalid = scratch.write("invalid.jpg", &jpeg);
    let invalid = invalid.to_str().expect("path");
    let mut commands = vec![
        filtered_read("-all", invalid),
        filtered_read(
            "-File:Comment# -XMP:City# -XMP:Subject# -XMP:JobRef# -XMP:*",
            invalid,
        ),
    ];
    for name in ["Canon1DmkIII.jpg", "CanonRaw.cr2", "GPS.jpg"] {
        commands.push(filtered_read("-all", &vendored(name)));
    }
    let stdout = check_commands(&commands);
    assert_eq!(stdout.matches("__etvInvalidUtf8V1").count(), 4, "{stdout}");
}

// Any other filter, on the first value it would run on.
#[test]
fn other_filters_are_unsupported() {
    let mut command = read("-all", &vendored("Canon.jpg"));
    command.extend(["-api".to_owned(), "Filter=s/Canon/Nikon/".to_owned()]);
    assert_eq!(
        unsupported(&command),
        "Filter option other than exiftool-vendored's UTF-8 filter"
    );
}

// Exclusions whose name Perl reads as a pattern (-x 'Ma.e' excludes
// EXIF:Make), or whose group makes SetFoundTags call Warn ("Invalid group
// name 'Ma*'").
#[test]
fn unusual_exclusions_are_unsupported() {
    let canon = vendored("Canon.jpg");
    assert_eq!(
        unsupported(&read("-x Ma.e -all", &canon)),
        "excluded tag name with characters no tag name has"
    );
    assert_eq!(
        unsupported(&read("-x Ma*:Model -all", &canon)),
        "invalid group name (a warning)"
    );
}

/// Whether ExifTool looks up a place for each command, which takes loading
/// Geolocation.pm and opening Geolocation.dat: with -v1 it prints
/// "Geolocation arguments: ..." just before the lookup.
fn looks_up_a_place(commands: &[Vec<String>]) -> Vec<bool> {
    let exiftool = Path::new(env!("CARGO_MANIFEST_DIR")).join("../third-party/exiftool/exiftool");
    let mut perl = std::process::Command::new("perl");
    perl.arg(exiftool);
    for command in commands {
        perl.arg("-v1").args(command);
        perl.args(["-echo3", "END OF COMMAND", "-execute"]);
    }
    let out = perl.output().expect("perl");
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut outputs: Vec<_> = out.split("END OF COMMAND\n").collect();
    outputs.truncate(commands.len());
    assert_eq!(outputs.len(), commands.len());
    outputs
        .iter()
        .map(|out| out.contains("Geolocation arguments: "))
        .collect()
}

/// A JPEG with an XMP packet of these properties, after `segments`.
fn xmp_jpeg(properties: &str, mut segments: Vec<(u8, Vec<u8>)>) -> Vec<u8> {
    let xmp = format!(
        "http://ns.adobe.com/xap/1.0/\0<x:xmpmeta xmlns:x='adobe:ns:meta/'>\
         <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
         <rdf:Description rdf:about='' xmlns:exif='http://ns.adobe.com/exif/1.0/'\
         \x20xmlns:photoshop='http://ns.adobe.com/photoshop/1.0/'\
         \x20xmlns:Iptc4xmpCore='http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/'\
         \x20xmlns:Iptc4xmpExt='http://iptc.org/std/Iptc4xmpExt/2008-02-29/'>\
         {properties}</rdf:Description></rdf:RDF></x:xmpmeta>"
    );
    segments.push((0xe1, xmp.into_bytes()));
    jpeg_with(&segments)
}

/// An APP13 segment with IPTC application records (record 2).
fn iptc(records: &[(u8, &str)]) -> (u8, Vec<u8>) {
    let mut data = Vec::new();
    for (tag, value) in records {
        data.extend([0x1c, 2, *tag, 0, u8::try_from(value.len()).unwrap()]);
        data.extend(value.bytes());
    }
    let mut segment = b"Photoshop 3.0\x008BIM\x04\x04\0\0".to_vec();
    segment.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
    segment.extend(&data);
    segment.resize(segment.len() + data.len() % 2, 0);
    (0xed, segment)
}

// -api geolocation: the engine reads a file without a position or a city
// natively, as ExifTool does without opening Geolocation.dat, and returns
// Unsupported exactly when ExifTool makes a lookup. The choice depends on
// GetInfo's rules for one value per tag: groups, priorities, excluded tags
// and duplicates.
#[test]
fn geolocation_is_unsupported_only_when_exiftool_looks_up_a_place() {
    let scratch = Scratch::new();
    let lat = "<exif:GPSLatitude>54,59.38N</exif:GPSLatitude>";
    let long = "<exif:GPSLongitude>1,54.85W</exif:GPSLongitude>";
    let city = |name: &str| format!("<photoshop:City>{name}</photoshop:City>");
    let state = "<photoshop:State>Ont</photoshop:State>";
    let country = "<photoshop:Country>Canada</photoshop:Country>\
        <Iptc4xmpCore:CountryCode>CAN</Iptc4xmpCore:CountryCode>";
    let shown = |fields: &str| {
        format!(
            "<Iptc4xmpExt:LocationShown><rdf:Bag>{}</rdf:Bag></Iptc4xmpExt:LocationShown>",
            fields
                .split('|')
                .map(|f| format!("<rdf:li rdf:parseType='Resource'>{f}</rdf:li>"))
                .collect::<String>()
        )
    };
    let shown_city = |name: &str| format!("<Iptc4xmpExt:City>{name}</Iptc4xmpExt:City>");
    let xmp = |properties: &[&str]| xmp_jpeg(&properties.concat(), Vec::new());
    let files = [
        ("nothing.jpg", xmp(&[])),
        ("position.jpg", xmp(&[lat, long])),
        ("latitude.jpg", xmp(&[lat])),
        ("longitude.jpg", xmp(&[long, state])),
        ("city.jpg", xmp(&[&city("Kingston")])),
        ("city_state.jpg", xmp(&[&city("Kingston"), state, country])),
        ("state.jpg", xmp(&[state, country])),
        ("blank_city.jpg", xmp(&[&city("")])),
        ("blank_city_state.jpg", xmp(&[&city(""), state])),
        ("zero_city.jpg", xmp(&[&city("0")])),
        (
            "iptc_city.jpg",
            xmp_jpeg("", vec![iptc(&[(90, "Kingston")])]),
        ),
        ("iptc_state.jpg", xmp_jpeg("", vec![iptc(&[(95, "Ont")])])),
        (
            "both_cities.jpg",
            xmp_jpeg(&city("Toronto"), vec![iptc(&[(90, "Kingston")])]),
        ),
        (
            "blank_xmp_city.jpg",
            xmp_jpeg(&city(""), vec![iptc(&[(90, "Kingston")])]),
        ),
        (
            "blank_cities.jpg",
            xmp_jpeg(&city("0"), vec![iptc(&[(90, "0"), (90, "0")])]),
        ),
        ("shown.jpg", xmp(&[&shown(&shown_city("Kingston"))])),
        (
            "shown_twice.jpg",
            xmp(&[&shown(&format!("{}|{}", shown_city(""), shown_city("0")))]),
        ),
        (
            "shown_state.jpg",
            xmp(&[&shown(
                "<Iptc4xmpExt:ProvinceState>Ont</Iptc4xmpExt:ProvinceState>",
            )]),
        ),
        (
            "shown_position.jpg",
            xmp(&[
                lat,
                &shown("<exif:GPSLongitude>1,54.85W</exif:GPSLongitude>"),
            ]),
        ),
    ];
    let mut paths: Vec<String> = files
        .iter()
        .map(|(name, bytes)| {
            let path = scratch.write(name, bytes);
            path.to_str().expect("path").to_owned()
        })
        .collect();
    // EXIF GPS (GPS.jpg), a CR2 without one, and cities in every group
    for name in [
        "Canon.jpg",
        "GPS.jpg",
        "MWG.jpg",
        "IPTC.jpg",
        "XMP.jpg",
        "CanonRaw.cr2",
        "Writer.jpg",
    ] {
        paths.push(vendored(name));
    }
    let mut commands = Vec::new();
    for path in &paths {
        for args in [
            "-all -api geolocation",
            "-all -api Geolocation=1 -x MakerNotes:City",
            "-all -api geolocation -x XMP:City",
            "-all -api geolocation -x City",
            "-all -api geolocation -x XMP:all -*City*#",
            "-all -api geolocation -x GPSLatitude -m",
            "-api geolocation -GPS*# -File:*",
            "-api geolocation -api requesttags=city",
            "-all -api geolocation=1 -api geolocation=",
            "-all -api geolocation=0",
        ] {
            commands.push(read(args, path));
        }
    }
    let looked_up = looks_up_a_place(&commands);
    let (looked_up, native): (Vec<_>, Vec<_>) =
        std::iter::zip(looked_up, commands).partition(|(looked_up, _)| *looked_up);
    assert!(
        looked_up.len() > 50 && native.len() > 100,
        "{}",
        looked_up.len()
    );
    for (_, command) in &looked_up {
        assert_eq!(
            unsupported(command),
            "Geolocation.dat lookup (the file has a GPS position or a city)",
            "{command:?}"
        );
    }
    let native: Vec<_> = native.into_iter().map(|(_, command)| command).collect();
    check_commands(&native);
}

// The other forms of the option: a place or position to look up, `both`, and
// the names of the tags to read.
#[test]
fn other_geolocation_values_are_unsupported() {
    for value in ["both", "Kingston,Ont", "$GPSLatitude,$GPSLongitude", "2"] {
        assert_eq!(
            unsupported(&read(
                &format!("-all -api geolocation={value}"),
                &vendored("Canon.jpg")
            )),
            "Geolocation option other than 1"
        );
    }
}

/// The image-hash options PhotoStructure sends.
const HASH: &str = "-api requesttags=imagedatahash -api imagehashtype=MD5 -api imagehashprogress=1";

/// Read every file with and without the image hash and `-fast`, and return
/// how many hashes ExifTool printed.
fn check_hashes(files: &[(&str, Vec<u8>)]) -> usize {
    let scratch = Scratch::new();
    let mut commands = Vec::new();
    for (name, bytes) in files {
        let file = scratch.write(name, bytes);
        let file = file.to_str().expect("path");
        commands.push(read("-all", file));
        commands.push(read("-all -fast", file));
        commands.push(read(&format!("-all {HASH}"), file));
        commands.push(read(&format!("-all -fast {HASH}"), file));
    }
    let stdout = check_commands(&commands);
    stdout.matches("\"File:ImageDataHash\"").count()
}

// ProcessJPEG scans past SOS when it hashes: restart markers, segments
// between the scans of a progressive JPEG, 0xff padding, garbage, markers
// that don't belong in a scan, and scans that end early.
#[test]
fn jpeg_image_data_hashes_like_perl() {
    let canon = std::fs::read(vendored("Canon.jpg")).expect("Canon.jpg");
    // Canon.jpg ends in SOS, 15 bytes, and EOI
    let head = &canon[..canon.len() - 19];
    assert_eq!(canon[head.len()..][..2], *b"\xff\xda");
    let sos = b"\xff\xda\0\x08\x01\x01\0\0\x3f\0";
    let dht = b"\xff\xc4\0\x05abc";
    let file = |parts: &[&[u8]]| [head, &parts.concat()[..]].concat();
    let hashed = check_hashes(&[
        ("canon.jpg", canon.clone()),
        (
            "restart.jpg",
            file(&[sos, b"ab\xff\0cd\xff\xd0ef\xff\xd7\xff\0\xff\0g\xff\xd9"]),
        ),
        (
            "progressive.jpg",
            file(&[
                sos,
                b"ab\xff\0cd",
                dht,
                sos,
                b"ef\xff\xd3gh",
                dht,
                dht,
                sos,
                b"ij\xff\xd9",
            ]),
        ),
        (
            "padded.jpg",
            file(&[
                sos,
                b"ab\xff\xff\0cd\xff\xff\xff\0\xff\xff\xff\xff\xd0ef\xff\xff\xff\xd9",
            ]),
        ),
        (
            "padded_segment.jpg",
            file(&[sos, b"ab\xff\0cd\xff\xff", dht, b"gh", sos, b"\xff\xff\xd9"]),
        ),
        (
            "comment.jpg",
            file(&[sos, b"ab\xff\xfe\0\x07hello12\xff\0cd\xff\xd9"]),
        ),
        (
            "sof.jpg",
            file(&[
                b"\xff\xc2\0\x08\x08\0\x10\0\x20\x01",
                sos,
                b"a\xff\xc0\0\x08\x08\0\x11\0\x21\x01\xff\xd9",
            ]),
        ),
        (
            "stand_alone.jpg",
            file(&[
                sos,
                b"ab\xff\x01cd\xff\0ef\xff\x30gh\xff\xd8ij\xff\xd1kl\xff\xd9",
            ]),
        ),
        (
            "long_length.jpg",
            file(&[sos, b"ab\xff\x74\0\0\0\x06xycd\xff\0ef\xff\xd9"]),
        ),
        (
            "short_length.jpg",
            file(&[sos, b"ab\xff\0cd\xff\x75\0\0\0\x03xycd\xff\0ef\xff\xd9"]),
        ),
        (
            "data_after_eoi.jpg",
            file(&[sos, b"ab\xff\xd9cd\xff\0ef\xff\xd9"]),
        ),
        ("no_eoi.jpg", file(&[sos, b"ab\xff\0cd\xff\0ef"])),
        ("ends_in_ff.jpg", file(&[sos, b"ab\xff\0cd\xff"])),
        (
            "bad_segment.jpg",
            file(&[sos, b"ab\xff\0cd\xff\xc4\0\x01\xff\xd9"]),
        ),
        (
            "long_segment.jpg",
            file(&[sos, b"ab\xff\0cd\xff\xc4\xff\0ef\xff\xd9"]),
        ),
        ("empty_scan.jpg", file(&[b"\xff\xda\xff\xd9"])),
        ("no_scan.jpg", file(&[dht, b"\xff\xd9"])),
        ("garbage_no_scan.jpg", file(&[dht, b"xy\xff\xd9zz"])),
        ("two_byte.jpg", b"\xff\xd8\xff\xd9".to_vec()),
        (
            "chunks.jpg",
            file(&[sos, &[7; 200_000], b"\xff\0", &[8; 70_000], b"\xff\xd9"]),
        ),
    ]);
    // no hash for the three files without a scan, or for sof.jpg: ExifTool
    // leaves out the bytes between a scan's last marker and a segment
    assert_eq!(hashed, 2 * 16);
}

/// An IFD entry: tag, format, count, and value or data.
type Entry<'a> = (u16, u16, u32, &'a [u8]);

/// A little-endian TIFF: IFDs, each linked to the next, then `image` at
/// offset 4096. Data longer than 4 bytes goes after its IFD.
fn tiff(ifds: &[&[Entry]], image: &[u8]) -> Vec<u8> {
    let mut out = b"II\x2a\0\x08\0\0\0".to_vec();
    for (i, entries) in ifds.iter().enumerate() {
        let mut data_at = out.len() + 2 + 12 * entries.len() + 4;
        let mut data = Vec::new();
        out.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
        for (tag, format, count, value) in *entries {
            out.extend(tag.to_le_bytes());
            out.extend(format.to_le_bytes());
            out.extend(count.to_le_bytes());
            if value.len() > 4 {
                out.extend(u32::try_from(data_at).unwrap().to_le_bytes());
                data.extend_from_slice(value);
                data_at += value.len();
            } else {
                out.extend_from_slice(value);
                out.resize(out.len() + 4 - value.len(), 0);
            }
        }
        let next = if i + 1 < ifds.len() { data_at } else { 0 };
        out.extend(u32::try_from(next).unwrap().to_le_bytes());
        out.extend(data);
    }
    assert!(out.len() <= 4096);
    out.resize(4096, 0);
    out.extend_from_slice(image);
    out
}

// AddImageDataHash: strips, tiles and the other image-data tags of each IFD,
// hashed in the string order of their tag IDs; sizes that are missing, zero,
// too few, too many, not numbers, or past the end of the file; image data
// longer than one 64 kB read; and offset tags in formats that don't fit.
#[test]
fn tiff_image_data_hashes_like_perl() {
    let longs =
        |values: &[u32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let image: Vec<u8> = (0..150_000_u32).map(|i| (i % 251) as u8).collect();
    let one = longs(&[4096]);
    let two = longs(&[4096, 5000]);
    let three = longs(&[5000, 4096, 4100]);
    let sizes = longs(&[10, 20]);
    let zero = longs(&[0, 20]);
    let past = longs(&[150_000, 100_000]);
    let long = longs(&[140_001]);
    let ten = longs(&[10]);
    let strips = (0x111, 4, 2, &two[..]);
    let strip_sizes = (0x117, 4, 2, &sizes[..]);
    let hashed = check_hashes(&[
        ("strips.tif", tiff(&[&[strips, strip_sizes]], &image)),
        (
            "long.tif",
            tiff(&[&[(0x111, 4, 1, &one), (0x117, 4, 1, &long)]], &image),
        ),
        (
            "past_end.tif",
            tiff(&[&[strips, (0x117, 4, 2, &past)]], &image),
        ),
        (
            "zero_size.tif",
            tiff(&[&[strips, (0x117, 4, 2, &zero)]], &image),
        ),
        (
            "few_sizes.tif",
            tiff(&[&[(0x111, 4, 3, &three), strip_sizes]], &image),
        ),
        (
            "many_sizes.tif",
            tiff(&[&[(0x111, 4, 1, &one), strip_sizes]], &image),
        ),
        ("no_sizes.tif", tiff(&[&[strips]], &image)),
        ("sizes_only.tif", tiff(&[&[strip_sizes]], &image)),
        (
            "text_sizes.tif",
            tiff(&[&[strips, (0x117, 2, 6, b"x 12a\0")]], &image),
        ),
        (
            "some_text_sizes.tif",
            tiff(&[&[strips, (0x117, 2, 5, b"1x 7\0")]], &image),
        ),
        (
            "float_offsets.tif",
            tiff(&[&[(0x111, 11, 1, &one), strip_sizes]], &image),
        ),
        (
            "tiles_and_strips.tif",
            tiff(
                &[&[
                    strips,
                    strip_sizes,
                    (0x144, 4, 3, &three),
                    (0x145, 4, 2, &sizes),
                ]],
                &image,
            ),
        ),
        (
            "two_ifds.tif",
            tiff(
                &[
                    &[strips, strip_sizes],
                    &[(0x144, 4, 1, &one), (0x145, 4, 1, &ten)],
                ],
                &image,
            ),
        ),
        (
            // (a thumbnail isn't image data)
            "thumbnail.tif",
            tiff(
                &[
                    &[strips, strip_sizes],
                    &[(0x201, 4, 1, &one), (0x202, 4, 1, &ten)],
                ],
                &image,
            ),
        ),
        (
            "string_order.tif",
            tiff(
                &[&[
                    strips,
                    strip_sizes,
                    (0x144, 4, 1, &one),
                    (0x145, 4, 1, &ten),
                    (0xbcc0, 4, 1, &one),
                    (0xbcc1, 4, 1, &ten),
                ]],
                &image,
            ),
        ),
    ]);
    // no hash for no_sizes, sizes_only, text_sizes and float_offsets
    assert_eq!(hashed, 2 * 11);
}

// ExifTool's own files, a small CR2 among them, with the request spelled
// several ways and other tags requested along with it.
#[test]
fn image_data_hash_requests_read_like_perl() {
    let mut commands = Vec::new();
    for name in ["Canon.jpg", "Canon1DmkIII.jpg", "CanonRaw.cr2"] {
        for args in [
            "-all -api requesttags=imagedatahash",
            "-all -api RequestTags=ImageDataMD5 -api ImageHashType=md5",
            "-all -api requesttags=foo,File:ImageDataHash#;-?x",
            "-all -api requesttags=imagedatahash -api requesttags=foo",
            "-all -api requesttags=imagedatahash -api requesttags=",
            "-File:ImageDataHash -File:FileName",
            "-ImageDataHash# -File:FileName",
            "-Image* -api requesttags=imagedatahash",
            "-all -x ImageDataHash -api requesttags=imagedatahash",
            "-all -api imagehashtype=SHA256 -api imagehashprogress",
        ] {
            commands.push(read(args, &vendored(name)));
        }
    }
    let stdout = check_commands(&commands);
    for hash in [
        "beac1c0fe63c36c613da570909390efb",
        "f032544d314a2a535a26b164de023b15",
    ] {
        assert!(stdout.contains(hash), "{hash}: {stdout}");
    }
}

// Reads with one ExifTool object: `Init` deletes the last file's hash object,
// and RequestTags takes a list. In Perl, on Canon.jpg:
//   my $e = Image::ExifTool->new; $e->Options(Duplicates => 1);
//   $e->Options(RequestTags => ['imagedatahash', 'File:Make#']);
//   $e->ImageInfo($f, ['all'])->{ImageDataHash}   # beac1c0f...
//   $e->Options(RequestTags => undef);
//   $e->ImageInfo($f, ['all'])->{ImageDataHash}   # undef
//   $e->Options(ImageHashType => 'SHA256');       # and then a SHA256 hash
#[test]
fn each_read_hashes_what_it_asks_for() {
    let mut et = exiftool::new().unwrap();
    let mut read = |option: &str, value: Scalar, tag: &str| {
        exiftool::options_set(&mut et, "Duplicates", Scalar::Int(1)).unwrap();
        exiftool::options_set(&mut et, option, value).unwrap();
        let tags = Scalar::new_array(vec![Scalar::from(tag)]);
        let info = exiftool::image_info(&mut et, vendored("Canon.jpg").as_bytes(), &tags)?;
        Ok(hget(&info, b"ImageDataHash"))
    };
    let canon = "beac1c0fe63c36c613da570909390efb";
    let list = ["imagedatahash", "File:Make#"].map(Scalar::from).to_vec();
    let hash = read("RequestTags", Scalar::new_array(list), "all").unwrap();
    assert_eq!(hash.to_bytes().as_ref(), canon.as_bytes());
    let hash = read("RequestTags", Scalar::Undef, "all").unwrap();
    assert!(!hash.is_defined(), "{hash:?}");
    let hash = read("Struct", Scalar::Int(1), "ImageDataHash").unwrap();
    assert_eq!(hash.to_bytes().as_ref(), canon.as_bytes());
    let sha: Result<Scalar, PerlError> =
        read("ImageHashType", Scalar::from("SHA256"), "ImageDataHash");
    assert!(
        matches!(&sha, Err(PerlError::Unsupported(why)) if why == "ImageHashType SHA256"),
        "{sha:?}"
    );
}

// ExifTool buffers a named pipe, which can't seek, and prints no FileSize
// for it.
#[test]
fn a_named_pipe_is_unsupported() {
    let scratch = Scratch::new();
    let pipe = scratch.write("name.jpg", b"");
    std::fs::remove_file(&pipe).expect("remove");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.expect("mkfifo").success());
    let writer = pipe.clone();
    // (the write fails when the reader closes the pipe first)
    let writer = std::thread::spawn(move || {
        let canon = std::fs::read(vendored("Canon.jpg")).expect("Canon.jpg");
        let _ = std::fs::write(writer, canon);
    });
    let why = unsupported(&read("-all", pipe.to_str().expect("path")));
    writer.join().expect("writer");
    assert_eq!(why, "not a regular file");
}

// Hashes other than MD5, and values that make Options warn ("Invalid
// ImageHashType setting 'sha1'", "Can't set ImageHashType to undef").
#[test]
fn other_image_hashes_are_unsupported() {
    let canon = vendored("Canon.jpg");
    for hash in ["SHA256", "sha512"] {
        assert_eq!(
            unsupported(&read(
                &format!("-File:ImageDataHash -api imagehashtype={hash}"),
                &canon
            )),
            format!("ImageHashType {}", hash.to_uppercase())
        );
    }
    for value in ["sha1", ""] {
        assert_eq!(
            unsupported(&read(&format!("-all -api imagehashtype={value}"), &canon)),
            "ImageHashType setting ExifTool rejects (a warning)"
        );
    }
}

/// `-j ARGS FILES...`
fn read_files(args: &str, files: &[&str]) -> Vec<String> {
    let mut command = command(&format!("-j {args}"), "");
    command.retain(|arg| !arg.is_empty());
    command.extend(files.iter().map(|&file| file.to_owned()));
    command
}

// Several files in one command: files that are missing or that ExifTool can't
// open, an empty name, the same file twice, and the names FILE and DIR, which
// get a hint. ExifTool counts what it read on stderr, and prints no JSON at
// all when no file is there. A file it can't open counts as read; with -Nope,
// which leaves nothing to print, PrintErrors writes its Error to stderr.
#[test]
fn several_files_read_like_perl() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new();
    let locked = scratch.write("locked.jpg", &jpeg_with(&[]));
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    assert!(
        std::fs::File::open(&locked).is_err(),
        "this test can't run as root, who can open any file"
    );
    let locked = locked.to_str().expect("path");
    let missing = locked.replace("locked", "missing");
    let missing = missing.as_str();
    // files that no type's reader accepts, which count as read and have an Error
    let rejected = scratch.write("rejected.jpg", &[0x11, 0x92, 0x05, 0xe3].repeat(500));
    let rejected = rejected.to_str().expect("path");
    let empty = scratch.write("empty.jpg", b"");
    let empty = empty.to_str().expect("path");
    let [canon, nikon, gps, xmp, png] =
        ["Canon.jpg", "Nikon.jpg", "GPS.jpg", "XMP.jpg", "PNG.png"].map(vendored);
    let mut commands = Vec::new();
    for files in [
        &[&canon[..], &nikon, &gps, &xmp, &png][..],
        &[&png, &xmp, &gps, &nikon, &canon],
        &[&canon, &canon],
        &[missing, &canon],
        &[&canon, missing],
        &[&xmp, missing, &canon, missing, &gps],
        &[missing],
        &[missing, missing],
        &[locked],
        &[locked, &canon],
        &[&canon, locked, missing],
        &[rejected],
        &[empty],
        &[rejected, &canon],
        &[&canon, empty, missing, rejected, &gps],
        &["", &canon],
        &[""],
        &["FILE", "DIR", "FILE1"],
        &["DIR"],
    ] {
        for args in [
            "",
            "-G -struct -all",
            "-n -Make -ISO",
            "-Nope",
            "-G -x File:* -fast",
        ] {
            commands.push(read_files(args, files));
        }
    }
    let statuses = check_every_way(commands);
    assert!(statuses.contains(&0) && statuses.contains(&1));
}

// One file or name that isn't ported makes the whole command Unsupported,
// wherever it stands.
#[test]
fn one_unsupported_file_stops_the_command() {
    let canon = vendored("Canon.jpg");
    let images = vendored("");
    let pdf = vendored("PDF.pdf");
    for (file, why) in [
        (images.as_str(), "directory"),
        ("@JSON:{}", "JSON on the command line"),
        (
            "missing\n",
            "a missing file whose name has a null or ends in a newline",
        ),
        (&pdf, "file type PDF (module PDF)"),
    ] {
        for files in [[&canon, file], [file, &canon]] {
            assert_eq!(unsupported(&read_files("", &files)), why, "{files:?}");
        }
    }
}

// The script's text output, on files with maker notes, lists, structures and
// tags of one name in several groups: descriptions, names (-s), names without
// a column (-S), values alone (-s3), groups before each tag (-G) or as
// headings (-g), in any family or several, and duplicate tags (-a).
#[test]
fn text_reads_like_perl() {
    let mut commands = Vec::new();
    for name in [
        "Canon.jpg",
        "GPS.jpg",
        "IPTC.jpg",
        "MWG.jpg",
        "XMP.jpg",
        "QuickTime.mov",
    ] {
        let file = vendored(name);
        for args in [
            "",
            "-all",
            "-a",
            "-s",
            "-S",
            "-s -s",
            "-S -s",
            "-short3 -a",
            "-S -S -G",
            "-s0 -n",
            "-s99999999999999999999 -Make",
            "-G",
            "-G1 -s -a",
            "-G2 -S",
            "-G3",
            "-G4 -a",
            "-G7 -Make -Model",
            "-g",
            "-g1 -a -all",
            "-groupHeadings2 -s",
            "-GroupNames1",
            "-G0:1 -a",
            "-G:1:3 -a -s",
            "-g0:1:4 -a -s",
            "-G9 -Make",
            "-G: -Make",
            "-g -G1",
            "-G -g3",
            "-struct",
            "-struct -a -g1",
            "-g -Make -*Date* -ISO",
            "-G1 -*Date* -Nope",
            "-Nope",
            "-n -s",
            "-AllDates -EXIF:all#",
            "-Keywords -Subject -Creator# -a -G",
            "--EXIF:all -a -G1",
            "-fast -m",
        ] {
            commands.push(command(format!("{args} FILE").trim_start(), &file));
        }
    }
    check_every_way(commands);
}

// A group family past 2**63, alone or in a list. (Perl wraps it to a negative
// index, which gives the last group: `-G0:99999999999999999999 -Make Canon.jpg`
// prints `[EXIF:ID-271]`.)
#[test]
fn huge_group_families_are_unsupported() {
    for args in ["-G99999999999999999999", "-G0:99999999999999999999"] {
        assert_eq!(
            unsupported(&command(
                &format!("{args} -Make FILE"),
                &vendored("Canon.jpg")
            )),
            "a group family past 2**63"
        );
    }
}

// -j with groups as headings, which nests an object for each, and with the
// families, formats and -a that text output takes.
#[test]
fn json_groups_read_like_perl() {
    let mut commands = Vec::new();
    for name in [
        "Canon.jpg",
        "IPTC.jpg",
        "MWG.jpg",
        "XMP.jpg",
        "QuickTime.mov",
    ] {
        let file = vendored(name);
        for args in [
            "-g",
            "-g1",
            "-g1 -struct",
            "-g4",
            "-G4",
            "-G4:0",
            "-g0:1",
            "-G1 -all",
            "-G0:1:2",
            "-g -Make -*Date*",
            "-g2 -Nope",
            "-g3 -s",
            "-S",
            "--a -G",
            "--a",
            "-a -G1 -Nope*",
        ] {
            commands.push(command(&format!("-j {args} FILE"), &file));
        }
    }
    check_every_way(commands);
}

// Values with characters the script replaces or drops: controls and DEL,
// nulls, trailing spaces and invalid UTF-8.
#[test]
fn text_values_are_cleaned_like_perl() {
    let scratch = Scratch::new();
    let mut commands = Vec::new();
    for (i, comment) in [
        &b"a\tb\nc\x7f\x1b"[..],
        b"trailing  \0 \0",
        b"  \0  ",
        b"caf\xe9 \x85\xa0",
        "caf\u{e9}  ".as_bytes(),
        b"\0\0",
    ]
    .iter()
    .enumerate()
    {
        let jpeg = jpeg_with(&[(0xfe, comment.to_vec())]);
        let file = scratch.write(&format!("{i}.jpg"), &jpeg);
        let file = file.to_str().expect("path");
        for args in [
            "-Comment",
            "-s3 -Comment",
            "-Comment#",
            "-G -S -Comment",
            "-j -Comment",
        ] {
            commands.push(command(&format!("{args} FILE"), file));
        }
    }
    check_every_way(commands);
}

// Several files as text: a header before each, and the counts on stdout.
#[test]
fn several_files_read_like_perl_as_text() {
    let scratch = Scratch::new();
    let rejected = scratch.write("rejected.jpg", &[0x11, 0x92, 0x05, 0xe3].repeat(500));
    let missing = rejected.with_file_name("missing.jpg");
    let [rejected, missing] = [&rejected, &missing].map(|f| f.to_str().expect("path"));
    let [canon, gps, png] = ["Canon.jpg", "GPS.jpg", "PNG.png"].map(vendored);
    let mut commands = Vec::new();
    for files in [
        &[&canon[..], &gps, &png][..],
        &[&png, missing, &canon],
        &[missing, &gps],
        &[missing, missing],
        &[missing],
        &[rejected],
        &[&gps, rejected],
        &["", "DIR"],
    ] {
        for args in ["-s", "-g", "-Make -ISO -s3", "-Nope", "-struct -G1"] {
            let mut command = read_files(args, files);
            command.remove(0); // -j
            commands.push(command);
        }
    }
    check_every_way(commands);
}

// Structures as text with -struct: one string in SerializeStruct's format,
// for Apple's property lists too.
#[test]
fn text_structures_read_like_perl() {
    let mut commands = Vec::new();
    for name in ["MWG.jpg", "XMP.jpg", "Apple.jpg"] {
        for args in [
            "-struct -XMP:all",
            "-struct -s3 -RegionInfo",
            "-struct -G1 -a",
        ] {
            commands.push(command(&format!("{args} FILE"), &vendored(name)));
        }
    }
    check_every_way(commands);
}

// ResourceForkSize, which ExifTool prints for every file with a resource fork.
// (macOS changes the access time at each read, so the two reads may differ in it)
#[cfg(target_os = "macos")]
#[test]
fn resource_forks_read_like_perl() {
    let scratch = Scratch::new();
    let canon = std::fs::read(vendored("Canon.jpg")).expect("Canon.jpg");
    let plain = scratch.write("plain.jpg", &canon);
    let forked = scratch.write("forked.jpg", &canon);
    std::fs::write(forked.join("..namedfork/rsrc"), [0; 1234]).expect("resource fork");
    let missing = plain.with_file_name("missing.jpg");
    let [plain, forked, missing] = [&plain, &forked, &missing].map(|f| f.to_str().expect("path"));
    let mut commands = Vec::new();
    for files in [&[forked][..], &[plain, forked, missing], &[forked, plain]] {
        for args in [
            "-G1",
            "-n",
            "-ResourceForkSize",
            "-System:all -ResourceForkSize#",
        ] {
            let json = read_files(&format!("{args} --FileAccessDate"), files);
            commands.push(json[1..].to_vec());
            commands.push(json);
        }
    }
    check_every_way(commands);
}

// Tags that ExifTool reads on macOS with `stat`, `mdls` and `xattr`.
#[cfg(target_os = "macos")]
#[test]
fn macos_tags_are_unsupported() {
    for tag in [
        "-FileCreateDate",
        "-System:FileCreateDate#",
        "-MacOS:all",
        "-MDItemFSName",
        "-MDItem*",
        "-XAttrQuarantine",
        "-xattr*",
    ] {
        let why = unsupported(&read(tag, &vendored("Canon.jpg")));
        assert_eq!(why, "MacOS tags", "{tag}");
    }
}
