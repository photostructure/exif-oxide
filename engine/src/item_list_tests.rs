//! QuickTime.pm's ItemList, Keys and iTunesInfo tags against vendored
//! ExifTool, in whole reads of synthetic files (see
//! [`crate::quicktime_tests`]).

use crate::quicktime_tests::{
    assert_has, atom, be16, be32, check, check_literal, check_unsupported, full, hdlr, mvhd,
    sequence, trak, UPRIGHT,
};

const ENGLISH: u16 = 0x15c7;
const FRENCH: u16 = 0x1a41;

pub(crate) const UTF8: u32 = 1;
const UTF16: u32 = 2;
const SIGNED: u32 = 0x15;
const UNSIGNED: u32 = 0x16;
const FLOAT: u32 = 0x17;
const DOUBLE: u32 = 0x18;

/// A `data` atom for a language and a country.
fn data_in(flags: u32, ctry: u16, lang: u16, value: &[u8]) -> Vec<u8> {
    let data = [&be32(&[flags])[..], &be16(&[ctry, lang]), value].concat();
    atom(b"data", &data)
}

pub(crate) fn data(flags: u32, value: &[u8]) -> Vec<u8> {
    data_in(flags, 0, 0, value)
}

/// A movie with these iTunes items in its user data.
pub(crate) fn items(entries: &[Vec<u8>]) -> Vec<u8> {
    let ilst = atom(b"ilst", &entries.concat());
    let meta = full(b"meta", 0, &[hdlr(b"mdir", b"\0"), ilst].concat());
    sequence(b"mp42", &[mvhd(3_800_000_000, 0), atom(b"udta", &meta)])
}

/// A `keys` atom.
fn keys(names: &[&[u8]]) -> Vec<u8> {
    let entries: Vec<Vec<u8>> = names.iter().map(|name| atom(b"mdta", name)).collect();
    let count = be32(&[names.len() as u32]);
    full(b"keys", 0, &[&count[..], &entries.concat()].concat())
}

/// A `meta` atom with keys and what each stands for.
fn keys_meta(entries: &[(&[u8], &[Vec<u8>])]) -> Vec<u8> {
    let names: Vec<&[u8]> = entries.iter().map(|e| e.0).collect();
    let values: Vec<Vec<u8>> = entries
        .iter()
        .zip(1u32..)
        .map(|(e, i)| atom(&i.to_be_bytes(), &e.1.concat()))
        .collect();
    let ilst = atom(b"ilst", &values.concat());
    atom(b"meta", &[hdlr(b"mdta", b""), keys(&names), ilst].concat())
}

/// A QuickTime movie with these keys.
pub(crate) fn keys_movie(entries: &[(&[u8], &[Vec<u8>])]) -> Vec<u8> {
    sequence(b"qt  ", &[mvhd(3_800_000_000, 0), keys_meta(entries)])
}

// Every format of a data atom, for tags with and without a format and a
// conversion of their own.
#[test]
fn item_values_match_perl() {
    let title = |value: Vec<u8>| atom(b"\xa9nam", &value);
    let (literal, _) = check(&[
        (
            "texts.mp4",
            items(&[
                title(data(UTF8, "caf\u{e9}".as_bytes())),
                atom(b"\xa9ART", &data(UTF16, b"\0a\x20\xac")),
                atom(b"\xa9alb", &data(4, b"null\0")),
                atom(b"\xa9cmt", &data(5, b"\0a\0\0")),
                atom(b"\xa9day", &data(UTF8, b"2024-05-06T07:08:09Z")),
                atom(b"\xa9gen", &data(UTF8, b"")),
                atom(b"covr", &data(UTF8, b"null\0")),
            ]),
        ),
        (
            "numbers.mp4",
            items(&[
                atom(b"catg", &data(SIGNED, &[0xff])),
                atom(b"keyw", &data(SIGNED, &be16(&[0xfffe]))),
                atom(b"perf", &data(SIGNED, &be32(&[0xffff_fffd]))),
                atom(b"purd", &data(SIGNED, &be32(&[0xffff_ffff, 0xffff_fffc]))),
                atom(b"purl", &data(UNSIGNED, &[0xff])),
                atom(b"soaa", &data(UNSIGNED, &be16(&[0xfffe]))),
                atom(b"soal", &data(UNSIGNED, &be32(&[0xffff_fffd]))),
                atom(b"soar", &data(UNSIGNED, &be32(&[1, 2]))),
                atom(b"soco", &data(SIGNED, &[1, 2, 3])),
                atom(b"sonm", &data(FLOAT, &1.5f32.to_be_bytes())),
                atom(b"sosn", &data(DOUBLE, &0.1f64.to_be_bytes())),
                atom(b"rate", &data(0, &[7])),
                atom(b"tven", &data(0, &be16(&[7]))),
                atom(b"tvnn", &data(0, &[1, 2, 3])),
                atom(b"tvsh", &data(FLOAT, &[1, 2])),
                atom(b"titl", &data(SIGNED, &[])),
            ]),
        ),
        (
            "formats.mp4",
            items(&[
                atom(b"tmpo", &data(SIGNED, &be16(&[120]))),
                atom(b"cpil", &data(SIGNED, &[1])),
                atom(b"pgap", &data(0, &[1])),
                atom(b"atID", &data(SIGNED, &[200])),
                atom(b"cnID", &data(SIGNED, &be32(&[0xffff_ffff]))),
                atom(b"geID", &data(SIGNED, &be16(&[14]))),
                atom(b"plID", &data(SIGNED, &be32(&[0, 7]))),
                atom(b"tves", &data(SIGNED, &be32(&[0, 7]))),
                atom(b"tvsn", &data(SIGNED, &[1, 2, 3])),
                atom(b"stik", &data(SIGNED, &[10])),
                atom(b"disk", &data(0, &be16(&[0, 1, 2]))),
                atom(b"trkn", &data(0, &be16(&[0, 3, 0, 0]))),
                atom(b"gstd", &data(UTF8, b"83500")),
            ]),
        ),
        (
            "tracks.mp4",
            items(&[
                atom(b"disk", &data(0, &be16(&[0, 1]))),
                atom(b"trkn", &data(0, &be16(&[0, 3, 12, 0]))),
            ]),
        ),
        (
            "binary.mp4",
            items(&[
                atom(
                    b"covr",
                    &[data(0xd, b"\xff\xd8\xff\xdb"), data(0xe, b"png")].concat(),
                ),
                title(data(0x1b, b"bitmap")),
                atom(b"CDEK", &data(UTF8, b"unknown")),
                atom(b"qqqq", &data(UTF8, b"not in the table")),
                atom(b"\xa9qqq", &data(UTF8, b"added to the table")),
            ]),
        ),
        // other atoms in an item, and sizes that end it
        (
            "others.mp4",
            items(&[
                title(
                    [
                        data(UTF8, b"first"),
                        atom(b"name", b"what follows data"),
                        data(UTF8, b"second"),
                    ]
                    .concat(),
                ),
                atom(b"\xa9alb", &[data(UTF8, b"short"), vec![0; 15]].concat()),
                atom(b"\xa9ART", &[data(UTF8, b"zero"), vec![0; 16]].concat()),
                atom(
                    b"\xa9cmt",
                    &[data(UTF8, b"long"), be32(&[99, 0, 0, 0])].concat(),
                ),
                atom(
                    b"\xa9wrt",
                    &[&be32(&[9])[..], b"data\0\0\0\x01", &[0; 12]].concat(),
                ),
                // (not a data atom, so international text)
                atom(b"\xa9grp", b"\0\x04\0\0text"),
            ]),
        ),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:Artist\": \"a\u{20ac}\"",
            "\"QuickTime:Category\": -1",
            "\"QuickTime:PurchaseDate\": -4",
            "\"QuickTime:SortName\": 1.5",
            "\"QuickTime:DiskNumber\": \"1 of 2\"",
            "\"QuickTime:TrackNumber\": 3",
            "\"QuickTime:TrackNumber\": \"3 of 12\"",
            "\"QuickTime:UserData_qqq\": \"added to the table\"",
        ],
    );
}

#[test]
fn item_languages_match_perl() {
    let country = |code: &[u8; 2]| u16::from_be_bytes(*code);
    let title = |entries: &[Vec<u8>]| items(&[atom(b"\xa9nam", &entries.concat())]);
    let (literal, _) = check(&[
        (
            "languages.mp4",
            title(&[
                data_in(UTF8, 0, ENGLISH, b"English"),
                data_in(UTF8, 0, FRENCH, b"French"),
                data_in(UTF8, country(b"CA"), FRENCH, b"Canadian French"),
                data_in(UTF8, country(b"GB"), ENGLISH, b"British"),
                data_in(UTF8, country(b"US"), 0, b"American"),
                data_in(UTF8, country(b"ZZ"), FRENCH, b"French again"),
                data_in(UTF8, country(b"us"), 0, b"no country"),
                data_in(UTF8, 5, 255, b"lists"),
                data_in(UTF8, 0, 0x400, b"no language"),
            ]),
        ),
        // (the first language is the default one too)
        (
            "one.mp4",
            title(&[data_in(UTF8, country(b"FR"), FRENCH, b"French")]),
        ),
        (
            "other_atom.mp4",
            title(&[
                data_in(UTF8, 0, FRENCH, b"French"),
                atom(b"name", &[&be32(&[0])[..], &be16(&[0, FRENCH])].concat()),
            ]),
        ),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:Title-fra-CA\": \"Canadian French\"",
            "\"QuickTime:Title-eng-GB\": \"British\"",
            "\"QuickTime:Title-und-US\": \"American\"",
            "\"QuickTime:Title-err\": \"no language\"",
            "\"QuickTime:Title\": \"French\"",
        ],
    );
}

// Keys from the Keys, ItemList and UserData tables, and unknown ones, whose
// names are made from the key.
#[test]
fn keys_match_perl() {
    let text = |text: &str| [data(UTF8, text.as_bytes())];
    let float = |n: f32| [data(FLOAT, &n.to_be_bytes())];
    let (literal, _) = check(&[
        (
            "apple.mov",
            keys_movie(&[
                (b"com.apple.quicktime.make", &text("Apple")),
                (b"com.apple.quicktime.model", &text("iPhone 15 Pro")),
                (b"com.apple.quicktime.software", &text("17.5")),
                (
                    b"com.apple.quicktime.creationdate",
                    &text("2024-05-06T07:08:09-0700"),
                ),
                (
                    b"com.apple.quicktime.location.accuracy.horizontal",
                    &text("4.5"),
                ),
                (b"com.apple.quicktime.location.role", &text("1")),
                (
                    b"com.apple.quicktime.live-photo.auto",
                    &[data(UNSIGNED, &[1])],
                ),
                (
                    b"com.apple.quicktime.live-photo.vitality-score",
                    &float(0.5),
                ),
                (b"com.apple.quicktime.content.identifier", &text("ID")),
                (
                    b"com.apple.quicktime.full-frame-rate-playback-intent",
                    &text("0"),
                ),
            ]),
        ),
        (
            "android.mp4",
            keys_movie(&[
                (b"com.android.version", &text("14")),
                (b"com.android.capture.fps", &float(30.0)),
                (b"com.xiaomi.hdr10", &[data(SIGNED, &be32(&[1]))]),
            ]),
        ),
        (
            "tables.mov",
            keys_movie(&[
                (b"\xa9nam", &text("in ItemList")),
                (b"man\xa9", &text("reversed")),
                (b"yek\xa9", &text("reversed, in neither")),
                (b"manu", &text("in UserData")),
                (b"disk", &[data(0, &be16(&[0, 1, 2]))]),
                (b"covr", &[data(0xd, b"\xff\xd8\xff\xdb")]),
            ]),
        ),
        (
            "unknown.mov",
            keys_movie(&[
                (b"com.example.some_key-name with space", &text("a")),
                (b"com.apple.quicktime.new_Key.name", &text("b")),
                (b"x", &text("c")),
                (b"7_up", &text("d")),
                (b"\xe9\xe9word!", &text("e")),
                (b"!!!", &text("no name")),
                (b"", &text("empty")),
                (b"0", &text("false")),
                (b"end\0after a null", &text("f")),
                (b"com.", &text("only a domain")),
            ]),
        ),
        (
            "languages.mov",
            keys_movie(&[(
                b"com.apple.quicktime.title",
                &[
                    data_in(UTF8, 0, ENGLISH, b"English"),
                    data_in(UTF8, 0, FRENCH, b"French"),
                ],
            )]),
        ),
        // (no key 2)
        ("missing.mov", {
            let ilst = atom(b"ilst", &atom(b"\0\0\0\x02", &data(UTF8, b"text")));
            let meta = [hdlr(b"mdta", b""), keys(&[b"title"]), ilst].concat();
            sequence(b"qt  ", &[mvhd(3_800_000_000, 0), atom(b"meta", &meta)])
        }),
        ("cut.mov", {
            let list = keys(&[b"title", b"author"]);
            let list = atom(b"keys", &list[8..list.len() - 3]);
            let value = |i: u32, text| atom(&i.to_be_bytes(), &data(UTF8, text));
            let ilst = atom(b"ilst", &[value(1, b"one"), value(2, b"two")].concat());
            let meta = [hdlr(b"mdta", b""), list, ilst].concat();
            sequence(b"qt  ", &[mvhd(3_800_000_000, 0), atom(b"meta", &meta)])
        }),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:CreationDate\": \"2024:05:06 07:08:09-07:00\"",
            "\"QuickTime:LocationRole\": \"Real Location\"",
            "\"QuickTime:AndroidCaptureFPS\": 30",
            "\"QuickTime:Title\": \"reversed\"",
            "\"QuickTime:Make\": \"in UserData\"",
            "\"QuickTime:ExampleSomeKey-nameWithSpace\": \"a\"",
            "\"QuickTime:NewKeyName\": \"b\"",
            "\"QuickTime:Tag_X\": \"c\"",
            "\"QuickTime:Title-fra\": \"French\"",
        ],
    );
}

#[test]
fn key_positions_match_perl() {
    let place = [data(UTF8, b"+12.5000-034.2500+100.125/")];
    let literal = check_literal(&[(
        "place.mov",
        keys_movie(&[(b"com.apple.quicktime.location.ISO6709", &place)]),
    )]);
    assert_has(&literal, &["\"Composite:GPSPosition\""]);
}

/// Three files whose first keys have different names, formats and
/// languages, and one with no keys.
fn session_files() -> Vec<(&'static str, Vec<u8>)> {
    let title = [
        data_in(UTF8, 0, FRENCH, b"French"),
        data_in(UTF8, 0, ENGLISH, b"English"),
    ];
    let track = {
        let track = trak(b"vide", &UPRIGHT, 0, &[]);
        let meta = keys_meta(&[
            (
                b"com.apple.quicktime.camera.lens_model",
                &[data(UTF8, b"lens")],
            ),
            (
                b"com.apple.quicktime.camera.framereadouttimeinmicroseconds",
                &[data(UTF8, b"5000")],
            ),
        ]);
        atom(b"trak", &[&track[8..], &meta].concat())
    };
    let user_items = {
        let ilst = atom(b"ilst", &atom(b"\xa9nam", &data(UTF8, b"an item")));
        let meta = full(b"meta", 0, &[hdlr(b"mdir", b"\0"), ilst].concat());
        atom(b"udta", &meta)
    };
    vec![
        ("title.mov", keys_movie(&[(b"title", &title)])),
        (
            "mute.mov",
            keys_movie(&[
                (b"player.movie.audio.mute", &[data(0, &[1])]),
                (b"title", &title[1..]),
            ]),
        ),
        (
            "track.mov",
            sequence(
                b"qt  ",
                &[
                    mvhd(3_800_000_000, 0),
                    track,
                    keys_meta(&[(b"author", &title), (b"own_key", &title)]),
                    user_items,
                ],
            ),
        ),
        ("none.mov", keys_movie(&[])),
    ]
}

// The tags of one file's keys stay in the ItemList table for the files read
// after it, with their languages, until those files' keys replace them.
#[test]
fn keys_of_a_session_match_perl_in_both_orders() {
    let mut files = session_files();
    let (literal, _) = check(&files);
    assert_has(
        &literal,
        &[
            "\"QuickTime:LensModel\": \"lens\"",
            "\"QuickTime:FrameReadoutTime\": \"5000 microseconds\"",
            "\"QuickTime:Mute\": \"On\"",
        ],
    );
    files.reverse();
    check(&files);
}

// What ExifTool reads with Charset/ShiftJIS.pm, and text that ends past the end
// of its value.
#[test]
fn unported_items_are_unsupported() {
    let text = |value: &[u8]| items(&[triplet(b"com.apple.iTunes", b"\xa9abc", value)]);
    let past_the_end = "international text in an iTunesInfo triplet";
    check_unsupported(&[
        (
            "text.m4a",
            text(&[&b"  !!"[..], &[b'x'; 8218]].concat()),
            past_the_end,
        ),
        ("binary.m4a", text(b"\0\x04\0\0text"), past_the_end),
        (
            "japanese.m4a",
            items(&[atom(b"\xa9nam", &data(3, b"text"))]),
            "decoding from character set ShiftJIS",
        ),
    ]);
}

/// An iTunesInfo triplet.
pub(crate) fn triplet(mean: &[u8], name: &[u8], value: &[u8]) -> Vec<u8> {
    let entries = [
        full(b"mean", 0, mean),
        full(b"name", 0, name),
        data(UTF8, value),
    ];
    atom(b"----", &entries.concat())
}

#[test]
fn itunes_triplets_match_perl() {
    const APPLE: &[u8] = b"com.apple.iTunes";
    // {"key": "value"}
    const PLIST: &[u8] = b"bplist00\xd1\x01\x02SkeyUvalue\x08\x0b\x0f\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x15";
    let norm = b" 00000A2B 00000000 000000F1";
    let known = items(&[
        triplet(APPLE, b"iTunNORM", norm),
        triplet(APPLE, b"iTunSMPB", b" 00000000 00000840"),
        triplet(APPLE, b"tool", &be32(&[0x1234])),
        triplet(APPLE, b"LABEL", b"label"),
        triplet(APPLE, b"IMDB_ID", b"tt1"),
        triplet(b"org.example", b"LABEL", b"label of example"),
    ]);
    let unknown = items(&[
        triplet(APPLE, b"my_new tag!", b"text"),
        triplet(APPLE, b"my_new tag!", b"more text"),
        triplet(APPLE, b"binary", b"line\nline"),
        triplet(APPLE, b"\xe9", b"no name"),
        triplet(APPLE, b"empty", b""),
    ]);
    let partial = |entries: &[Vec<u8>]| items(&[atom(b"----", &entries.concat())]);
    let (mean, name) = (full(b"mean", 0, APPLE), full(b"name", 0, b"LABEL"));
    let (literal, _) = check(&[
        ("known.m4a", known),
        // (whose directories are 8 bytes shorter than ExifTool says)
        (
            "directories.m4a",
            items(&[
                triplet(APPLE, b"Encoding Params", b"vers\0\0\0\x01brat\0\x01\xf4\0"),
                triplet(APPLE, b"iTunMOVI", PLIST),
            ]),
        ),
        ("unknown.m4a", unknown.clone()),
        ("again.m4a", unknown),
        (
            "many.m4a",
            partial(&[
                mean.clone(),
                name.clone(),
                data(UTF8, b"one"),
                data(UTF8, b"two"),
            ]),
        ),
        (
            "order.m4a",
            partial(&[data(UTF8, b"too early"), mean.clone(), name.clone()]),
        ),
        ("no_mean.m4a", partial(&[name.clone(), data(UTF8, b"text")])),
        (
            "false_name.m4a",
            partial(&[mean.clone(), full(b"name", 0, b"0"), data(UTF8, b"text")]),
        ),
        (
            "short.m4a",
            partial(&[mean, atom(b"name", b"abc"), name, atom(b"data", b"text")]),
        ),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:VolumeNormalization\": \"A2B 0 F1\"",
            "\"QuickTime:iTunTool\": \"0x00001234\"",
            // (each triplet is a directory of its own, so this isn't a list)
            "\"QuickTime:My_newtag\": \"more text\"",
            "\"QuickTime:Label\": [\"one\",\"two\"]",
        ],
    );
}
