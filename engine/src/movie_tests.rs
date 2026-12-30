//! QuickTime.pm's MOV and MP4 parts against vendored ExifTool: sample
//! descriptions, UserData, and text in several languages, in whole reads of
//! synthetic files (see [`crate::quicktime_tests`]).

use crate::cr3_tests::stsd;
use crate::icc_profile_tests::{check_session, Scratch};
use crate::quicktime_tests::{
    assert_has, atom, be16, be32, check, check_literal, ftyp, full, hdlr, mvhd, sequence, trak,
    UPRIGHT,
};
use crate::samsung_tests::{trailer, MCC, TIME};
use crate::sony_tests::{ifd, jpeg_from};

/// Packed ISO 639-2 codes.
const ENGLISH: u16 = 0x15c7;
const FRENCH: u16 = 0x1a41;
const GERMAN: u16 = 0x10b5;

fn header() -> Vec<u8> {
    mvhd(3_800_000_000, 0)
}

/// A movie with these user data boxes.
fn user_data(boxes: &[Vec<u8>]) -> Vec<u8> {
    let udta = atom(b"udta", &boxes.concat());
    sequence(b"isom", &[header(), udta])
}

/// International text: a length, a language, and the text.
fn text(lang: u16, text: &[u8]) -> Vec<u8> {
    [&be16(&[text.len() as u16, lang])[..], text].concat()
}

/// A 3gp text box: version and flags, a language, and the text.
fn text_3gp(tag: &[u8; 4], lang: u16, text: &[u8]) -> Vec<u8> {
    full(tag, 0, &[&be16(&[lang])[..], text].concat())
}

#[test]
fn exiftools_movies_match_perl() {
    let images = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../third-party/exiftool/t/images/"
    );
    // (the first 1,024 bytes hold no Keys, which aren't ported)
    let movie = std::fs::read(format!("{images}QuickTime.mov")).expect("QuickTime.mov");
    check(&[("head.mov", movie[..1024].to_vec())]);
}

// Text in several languages: the default language, others, Macintosh codes,
// an invalid code, UTF-16, lengths with and without the 4 bytes of the
// header, text cut short, and null padding.
#[test]
fn international_text_matches_perl() {
    let title = |entries: &[Vec<u8>]| user_data(&[atom(b"\xa9nam", &entries.concat())]);
    let long = |extra: u16, lang, data: &[u8]| {
        [&be16(&[data.len() as u16 + extra, lang])[..], data].concat()
    };
    let (literal, _) = check(&[
        ("default.mp4", title(&[text(0, b"plain")])),
        ("utf8.mp4", title(&[text(0, "caf\u{e9}".as_bytes())])),
        ("mac.mp4", title(&[text(0, b"caf\x8e")])),
        ("english.mp4", title(&[text(ENGLISH, b"English")])),
        ("undefined.mp4", title(&[text(0x55c4, b"undefined")])),
        (
            "two.mp4",
            title(&[text(ENGLISH, b"English"), text(FRENCH, b"Fran\xc3\xa7ais")]),
        ),
        ("french.mp4", title(&[text(FRENCH, b"seul")])),
        (
            "same.mp4",
            title(&[text(FRENCH, b"un"), text(FRENCH, b"deux")]),
        ),
        (
            "others.mp4",
            title(&[text(GERMAN, b"eins"), text(FRENCH, b"un")]),
        ),
        ("mac_french.mp4", title(&[text(1, b"caf\x8e")])),
        ("mac_unknown.mp4", title(&[text(0x3ff, b"text")])),
        ("mac_undefined.mp4", title(&[text(0x7fff, b"text")])),
        ("invalid.mp4", title(&[text(0x400, b"text")])),
        ("read_only.mp4", title(&[text(0x8000 | FRENCH, b"text")])),
        ("utf16.mp4", title(&[text(0, b"\xfe\xff\0a\x20\xac")])),
        ("nulls.mp4", title(&[text(0, b"text\0\0")])),
        ("null_line.mp4", title(&[text(0, b"text\0\n")])),
        ("length.mp4", title(&[long(4, FRENCH, b"text")])),
        ("too_long.mp4", title(&[long(5, 0, b"text")])),
        ("negative.mp4", title(&[be16(&[3, 0])])),
        (
            "padded.mp4",
            title(&[text(0, b"text"), vec![0; 8], text(FRENCH, b"texte")]),
        ),
        ("empty.mp4", title(&[])),
        ("short.mp4", title(&[vec![0; 3]])),
        ("empty_text.mp4", title(&[text(0, b"")])),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:Title\": \"caf\u{e9}\"",
            "\"QuickTime:Title-fra\": \"Fran\u{e7}ais\"",
            "\"QuickTime:Title\": \"seul\"",
            "\"QuickTime:Title-fr\": \"caf\u{e9}\"",
            "\"QuickTime:Title-un\"",
            "\"QuickTime:Title-err\"",
            "\"QuickTime:Title\": \"a\u{20ac}\"",
        ],
    );
}

// ItemList tags with a format whose values aren't in `data` atoms: ExifTool
// takes the numbers after the first as the tag's groups.
#[test]
fn numbers_in_place_of_text_match_perl() {
    let count = |numbers: &[u16]| {
        let ilst = atom(b"ilst", &atom(b"\xa9mvc", &be16(numbers)));
        user_data(&[full(b"meta", 0, &[hdlr(b"mdir", b"\0"), ilst].concat())])
    };
    let (literal, _) = check(&[
        ("one.m4a", count(&[7])),
        ("three.m4a", count(&[1, 2, 3])),
        ("none.m4a", count(&[])),
        ("odd.m4a", {
            let ilst = atom(b"ilst", &atom(b"\xa9mvi", b"\0\x01\0"));
            user_data(&[full(b"meta", 0, &[hdlr(b"mdir", b"\0"), ilst].concat())])
        }),
    ]);
    assert_has(&literal, &["\"2:MovementCount\": 1"]);
}

// Tags that aren't text, that aren't in the table, and that are added to it
// while reading: the later files of the session have them already.
#[test]
fn unlisted_user_data_matches_perl() {
    let entry = |tag: &[u8; 4]| atom(tag, &text(0, b"text"));
    let (literal, _) = check(&[
        ("new.mp4", user_data(&[entry(b"\xa9qqq")])),
        (
            "again.mp4",
            user_data(&[entry(b"\xa9qqq"), entry(b"\xa9qqr")]),
        ),
        ("one_escape.mp4", user_data(&[entry(b"\xa9q q")])),
        ("escapes.mp4", user_data(&[entry(b"\xa9\0 q")])),
        (
            "dji.mp4",
            user_data(&[entry(b"\xa9dji"), entry(b"\xa9mdl")]),
        ),
        ("other.mp4", user_data(&[entry(b"qqqq")])),
        (
            "new_french.mp4",
            user_data(&[atom(b"\xa9qqq", &text(FRENCH, b"texte"))]),
        ),
        ("last.mp4", user_data(&[entry(b"\xa9qqq")])),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:UserData_qqq\": \"text\"",
            "\"QuickTime:Unknown_0xa9002071\"",
            "\"QuickTime:UserData_qqq-fra\": \"texte\"",
        ],
    );
}

// The 3gp text boxes, whose headers have 4 to 14 bytes.
#[test]
fn text_boxes_match_perl() {
    let rating = |data: &[u8]| full(b"rtng", 0, &[b"abcdCRIT", data].concat());
    let class = |data: &[u8]| full(b"clsf", 0, &[b"abcd\x01\x02", data].concat());
    let (literal, _) = check(&[
        (
            "titles.3gp",
            user_data(&[
                text_3gp(b"titl", ENGLISH, b"title\0"),
                text_3gp(b"titl", FRENCH, b"titre\0"),
                text_3gp(b"auth", FRENCH, b"\xfe\xff\0a\0b\0\0"),
                text_3gp(b"dscp", 0, b""),
            ]),
        ),
        (
            "ratings.3gp",
            user_data(&[
                rating(&[&be16(&[ENGLISH])[..], b"PG\0"].concat()),
                class(&[&be16(&[ENGLISH])[..], b"class\0"].concat()),
            ]),
        ),
        (
            "french.3gp",
            user_data(&[
                rating(&[&be16(&[FRENCH])[..], b"PG\0"].concat()),
                class(&[&be16(&[FRENCH])[..], b"classe\0"].concat()),
            ]),
        ),
        (
            "short.3gp",
            user_data(&[atom(b"titl", &[0; 5]), rating(b"")]),
        ),
        (
            "types.3gp",
            user_data(&[
                full(b"kgtt", 0, b"type\0"),
                full(b"tnam", 0, &text(0, b"name\0")),
            ]),
        ),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:Title\": \"title\"",
            "\"QuickTime:Title-fra\": \"titre\"",
            "\"QuickTime:Author-fra\": \"ab\"",
            "Entity=abcd Criteria=CRIT PG",
            "Entity=abcd Index=258 class",
        ],
    );
}

/// A `loci` box: a name, a role, longitude, latitude and altitude in
/// degrees and metres, and what follows.
fn loci(lang: u16, name: &[u8], role: u8, place: [f64; 3], rest: &[u8]) -> Vec<u8> {
    let place = place.map(|n| (n * 65536.0) as i32 as u32);
    let data = [name, &[role], &be32(&place), rest].concat();
    text_3gp(b"loci", lang, &data)
}

#[test]
fn locations_match_perl() {
    let place = [-12.5, 34.25, 100.125];
    let coordinates = |value: &[u8]| user_data(&[atom(b"\xa9xyz", &text(ENGLISH, value))]);
    let literal = check_literal(&[
        (
            "loci.3gp",
            user_data(&[loci(ENGLISH, b"name\0", 0, place, b"earth\0note\0")]),
        ),
        (
            "utf16.3gp",
            user_data(&[loci(
                0,
                b"\xfe\xff\0a\0b\0\0",
                3,
                place,
                b"\xfe\xff\0c\0\0\xfe\xff\0d\0\0",
            )]),
        ),
        (
            "french.3gp",
            user_data(&[loci(FRENCH, b"\0", 9, [0.0, 0.0, -1.0], b"\0")]),
        ),
        (
            "mixed.3gp",
            user_data(&[loci(0, b"a\0", 1, place, b"\xfe\xff\x01\0b\0")]),
        ),
        ("no_end.3gp", user_data(&[text_3gp(b"loci", 0, b"name")])),
        (
            "no_place.3gp",
            user_data(&[text_3gp(b"loci", 0, b"name\0\0")]),
        ),
        (
            "utf16_no_end.3gp",
            user_data(&[text_3gp(b"loci", 0, b"\xfe\xff\0a\0")]),
        ),
        ("degrees.mp4", coordinates(b"+12.5000-034.2500+100.125/")),
        ("no_altitude.mp4", coordinates(b"-12.5+034.25/")),
        ("below.mp4", coordinates(b"+12.5-034.25-5.50/")),
        ("minutes.mp4", coordinates(b"+1230.5-03415.25+7/")),
        ("seconds.mp4", coordinates(b"-123030.5+0341515.25-8/")),
    ]);
    assert_has(
        &literal,
        &[
            "name Role=shooting Lat=34.25000 Lon=-12.50000 Alt=100.12 Body=earth Notes=note",
            "(none) Role=unknown(9)",
            "\"QuickTime:GPSCoordinates\": \"12 deg 30' 0.00\\\" N, 34 deg 15' 0.00\\\" W, 100.125 m Above Sea Level\"",
            "5.5 m Below Sea Level",
            "\"Composite:GPSAltitudeRef\"",
        ],
    );
}

// The user data tags whose conversions are Perl code.
#[test]
fn user_data_values_match_perl() {
    let keywords = |rest: &[u8]| atom(b"kywd", &[&[0; 4][..], &be16(&[FRENCH]), rest].concat());
    let garmin = b"\xf7\x6c\xd7\x6a\x07\x5b\x4a\x1e\xb3\x1c\x0e\x7f\xab\x7e\x09\xd4";
    let chapter =
        |time: u64, title: &[u8]| [&time.to_be_bytes()[..], &[title.len() as u8], title].concat();
    let chapters = |count: u8, list: &[Vec<u8>]| {
        atom(
            b"chpl",
            &[&[1, 0, 0, 0, 0, 0, 0, 0, count][..], &list.concat()].concat(),
        )
    };
    let date = |value: &[u8]| atom(b"date", value);
    let (literal, _) = check(&[
        ("words.mp4", user_data(&[atom(b"kywd", b"one\0\0two\0")])),
        (
            "keywords.mp4",
            user_data(&[keywords(b"\x02\x03one\x06\xfe\xff\0a\0b")]),
        ),
        (
            "keywords_cut.mp4",
            user_data(&[keywords(b"\x03\x03one\x09two")]),
        ),
        ("keywords_none.mp4", user_data(&[keywords(b"\x02")])),
        ("keywords_short.mp4", user_data(&[atom(b"kywd", &[0; 6])])),
        (
            "years.mp4",
            user_data(&[
                full(b"yrrc", 0, &be16(&[2024])),
                atom(b"urat", &[0, 0, 0, 0, 0, 0, 0, 5]),
            ]),
        ),
        (
            "years_short.mp4",
            user_data(&[atom(b"yrrc", &[0; 5]), atom(b"urat", &[0; 7])]),
        ),
        (
            "make.mp4",
            user_data(&[
                atom(b"manu", b"\0\0\0\0\x15\xc7Maker\0rest"),
                atom(b"modl", b"Model\0"),
            ]),
        ),
        (
            "garmin.mp4",
            user_data(&[
                atom(
                    b"uuid",
                    &[&garmin[..], &[0; 8], b"\x05model", b"rest"].concat(),
                ),
                atom(b"uuid", b"VIRBactioncamera1.23"),
            ]),
        ),
        (
            "garmin_short.mp4",
            user_data(&[atom(b"uuid", &[&garmin[..], &[0; 8], b"\x05mod"].concat())]),
        ),
        (
            "tiff.mp4",
            user_data(&[atom(b"nail", &[&be32(&[2, 2])[..], b"abcdef"].concat())]),
        ),
        (
            "tiff_short.mp4",
            user_data(&[atom(b"nail", &be32(&[0xffff_ffff, 0xffff_ffff]))]),
        ),
        (
            "motion.mp4",
            user_data(&[atom(b"vrot", &be32(&[1, 1, 3, 2, 5, 4]))]),
        ),
        (
            "time.mp4",
            user_data(&[atom(b"time", &be32(&[1_600_000_000, 7]))]),
        ),
        (
            "dates.mp4",
            user_data(&[
                date(b"2024-05-06T07:08:09+0200"),
                atom(b"\xa9day", &text(0, b"2024-05-06T07:08:09Z")),
            ]),
        ),
        ("year.mp4", user_data(&[date(b"2024-05")])),
        ("no_date.mp4", user_data(&[date(b"today")])),
        (
            "chapters.mp4",
            user_data(&[chapters(
                3,
                &[
                    chapter(0, b"start"),
                    chapter(36_615_000_000, b"later on"),
                    chapter(599_999_999, b"end"),
                ],
            )]),
        ),
        (
            "chapters_cut.mp4",
            user_data(&[chapters(3, &[chapter(10_000_000, b"start"), vec![0; 8]])]),
        ),
        ("chapters_short.mp4", user_data(&[atom(b"chpl", &[0; 8])])),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:Keywords\": \"one, two\"",
            "\"QuickTime:Keywords\": \"(fra) one, ab\"",
            "\"QuickTime:Year\": 2024",
            "\"QuickTime:Make\": \"Maker\"",
            "\"QuickTime:GarminModel\": \"model\"",
            "\"QuickTime:DateTimeOriginal\": \"2024:05:06 07:08:09+02:00\"",
            "[1:01:01.500] later on",
            "[0:01:00.000] end",
        ],
    );
}

// User data inside a track is named after the track. Tags of one track
// number are added to the table once for the session.
#[test]
fn user_data_in_tracks_matches_perl() {
    let track = |boxes: &[Vec<u8>]| {
        let track = trak(b"vide", &UPRIGHT, 0, &[]);
        let udta = atom(b"udta", &boxes.concat());
        atom(b"trak", &[&track[8..], &udta].concat())
    };
    let movie = |tracks: &[Vec<u8>]| sequence(b"isom", &[&[header()], tracks].concat());
    let boxes = [
        atom(b"name", b"name"),
        atom(b"\xa9nam", &text(0, b"title")),
        text_3gp(b"titl", FRENCH, b"titre"),
        atom(b"tnam", &[&[0; 4][..], &text(0, b"text")].concat()),
        atom(b"date", b"2024-05-06T07:08:09Z"),
        atom(b"LOOP", &be32(&[1])),
        // (its tag information depends on the value)
        atom(b"thmb", b"\0\0\0\0\0\0\0\0\xff\xd8\xff\xdbrest"),
        atom(b"qqqq", b"text"),
        atom(b"\xa9qqs", &text(0, b"text")),
        // a directory
        atom(b"hinf", &atom(b"totl", &be32(&[7]))),
    ];
    let (literal, _) = check(&[
        ("one.mp4", movie(&[track(&boxes)])),
        ("two.mp4", movie(&[track(&boxes), track(&boxes[..3])])),
        (
            "both.mp4",
            sequence(
                b"isom",
                &[
                    header(),
                    track(&boxes[2..5]),
                    atom(b"udta", &boxes[2..5].concat()),
                ],
            ),
        ),
        ("again.mp4", movie(&[track(&boxes)])),
    ]);
    assert_has(
        &literal,
        &[
            // (TrackName is Track1Name too, and comes later)
            "\"QuickTime:Track1Name\": \"text\"",
            "\"QuickTime:Track2Name\": \"name\"",
            "\"QuickTime:Track1Title-fra\": \"titre\"",
            "\"QuickTime:TotalBytes\": 7",
        ],
    );
}

/// A sample description of an audio track: its format, 28 bytes of numbers,
/// and child atoms at offset 36.
fn audio(format: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
    let numbers = [
        &be16(&[0, 0, 0, 1, 0, 0])[..],
        b"appl",
        &be16(&[2, 16, 0, 0, 44100, 0]),
    ]
    .concat();
    stsd(format, &[&numbers[..], &children.concat()].concat())
}

#[test]
fn audio_descriptions_match_perl() {
    let sound = |brand: &[u8; 4], stsd: Vec<u8>| {
        sequence(brand, &[header(), trak(b"soun", &UPRIGHT, 0, &[stsd])])
    };
    let layout = |flags: u16, numbers: &[u32]| {
        full(
            b"chan",
            0,
            &[&be16(&[flags, 0])[..], &be32(numbers)].concat(),
        )
    };
    let wave = atom(
        b"wave",
        &[atom(b"frma", b"mp4a"), atom(b"enda", &be16(&[1]))].concat(),
    );
    let bitmap = layout(1, &[3, 2, 1, 0, 0, 0, 0, 2, 7, 1, 2, 3]);
    let (literal, _) = check(&[
        ("plain.mp4", sound(b"mp42", audio(b"mp4a", &[]))),
        ("wave.mov", sound(b"qt  ", audio(b"mp4a", &[wave]))),
        ("bitmap.mov", sound(b"qt  ", audio(b"sowt", &[bitmap]))),
        (
            "layout.mov",
            sound(b"qt  ", audio(b"in24", &[layout(121, &[0, 0])])),
        ),
        ("control.mov", sound(b"qt  ", audio(b"ms\0\x11", &[]))),
        ("protected.m4a", sound(b"M4A ", audio(b"drms", &[]))),
        ("protected.mp4", sound(b"mp41", audio(b"drms", &[]))),
        ("mp4s.mp4", sound(b"mp41", audio(b"mp4s", &[]))),
        (
            "speech.3gp",
            sound(b"3gp4", audio(b"samr", &[atom(b"damr", b"vend\x03")])),
        ),
        (
            "bitrate.mp4",
            sound(
                b"mp42",
                audio(b"mp4a", &[atom(b"btrt", &be32(&[0, 128_000, 96_000]))]),
            ),
        ),
        ("short.mp4", sound(b"mp42", stsd(b"mp4a", &[0; 10]))),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:AudioFormat\": \"mp4a\"",
            "\"QuickTime:Endianness\": \"Little-endian (Intel, II)\"",
            "\"QuickTime:EncoderVendor\": \"vend\"",
            "\"File:FileType\": \"M4P\"",
        ],
    );
}

// What else a track can have: apertures, references, a time code's font,
// spherical video, and hints.
#[test]
fn track_parts_match_perl() {
    // a track with more boxes in itself and in its media information
    let track = |handler: &[u8; 4], stbl: &[Vec<u8>], more: &[Vec<u8>], minf: &[u8]| {
        let track = trak(handler, &UPRIGHT, 0, stbl);
        let information = atom(b"mdia", &atom(b"minf", minf));
        let boxes = [&track[8..], &more.concat(), &information].concat();
        sequence(b"qt  ", &[header(), atom(b"trak", &boxes)])
    };
    let size = |tag: &[u8; 4]| full(tag, 0, &be32(&[1920 << 16, 1080 << 16]));
    let tapt = atom(
        b"tapt",
        &[size(b"clef"), size(b"prof"), size(b"enof")].concat(),
    );
    let tref = |entries: &[Vec<u8>]| atom(b"tref", &entries.concat());
    let font = [&be16(&[0, 3, 12, 0, 1, 2, 3, 4, 5, 6])[..], b"\x04caf\x8e"].concat();
    let gmin = full(b"gmin", 0, &be16(&[0x40, 1, 2, 3, 0x180, 0]));
    let tmcd = atom(b"tmcd", &full(b"tcmi", 0, &font));
    let gmhd = atom(b"gmhd", &[gmin, tmcd].concat());
    let sphere = [
        full(b"st3d", 0, b"\x01"),
        atom(b"sv3d", &full(b"svhd", 0, b"maker\0")),
    ]
    .concat();
    let video = stsd(b"avc1", &[&[0; 78][..], &sphere].concat());
    let hints = atom(
        b"udta",
        &[
            atom(b"hnti", &atom(b"rtp ", b"sdp v=0")),
            atom(
                b"hinf",
                &[
                    atom(b"maxr", &be32(&[1000, 5678])),
                    atom(b"payt", &[&be32(&[96])[..], b"\x04text"].concat()),
                ]
                .concat(),
            ),
        ]
        .concat(),
    );
    let (literal, _) = check(&[
        ("aperture.mov", track(b"vide", &[], &[tapt], b"")),
        (
            "references.mov",
            track(
                b"vide",
                &[],
                &[tref(&[
                    atom(b"tmcd", &be32(&[2])),
                    atom(b"mpod", &be32(&[1, 5])),
                    atom(b"cdsc", &be32(&[1])),
                ])],
                b"",
            ),
        ),
        ("time_code.mov", track(b"tmcd", &[], &[], &gmhd)),
        ("sphere.mov", track(b"vide", &[video], &[], b"")),
        ("hints.mov", track(b"hint", &[], &[hints], b"")),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:CleanApertureDimensions\": \"1920x1080\"",
            "\"QuickTime:ElementaryStreamTrack\": 5",
            "\"QuickTime:FontName\": \"caf\u{e9}\"",
            "\"QuickTime:Stereoscopic3D\": \"Stereoscopic Top-Bottom\"",
            "\"QuickTime:MetadataSource\": \"maker\"",
            "(SDP) v=0",
            "5678 bytes in 1.000 s",
            "\"QuickTime:PayloadType\": \"96, text\"",
        ],
    );
}

// The XMP of a spherical video, and its block when it is requested.
#[test]
fn spherical_video_xmp_matches_perl() {
    let id = b"\xff\xcc\x82\x63\xf8\x55\x4a\x93\x88\x14\x58\x7a\x02\x52\x1f\xdd";
    let movie = |xmp: &[u8]| {
        let track = atom(b"trak", &atom(b"uuid", &[&id[..], xmp].concat()));
        [ftyp(b"isom"), atom(b"moov", &[header(), track].concat())].concat()
    };
    let xmp = b"<?xml version='1.0'?><rdf:SphericalVideo \
        xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' \
        xmlns:GSpherical='http://ns.google.com/videos/1.0/spherical/'>\
        <GSpherical:Spherical>true</GSpherical:Spherical>\
        <GSpherical:StereoMode>top-bottom</GSpherical:StereoMode></rdf:SphericalVideo>";
    let files = [("spherical.mp4", movie(xmp)), ("empty.mp4", movie(b""))];
    let (literal, _) = check(&files);
    assert_has(&literal, &["\"XMP:StereoMode\": \"top-bottom\""]);
    let dir = Scratch::new();
    let files = files.map(|(name, data)| dir.write(name, &data));
    let block = check_session(&files, "-SphericalVideoXML");
    let size = format!("(Binary data {} bytes", xmp.len());
    assert_has(&block, &[&size]);
}

// Sony's user media box: numbered tags, each with a language and an
// encoding.
#[test]
fn numbered_metadata_matches_perl() {
    let entry = |tag: u32, lang: u16, encoding: u16, data: &[u8]| {
        let size = data.len() as u16 + 10;
        [
            &be16(&[size])[..],
            &be32(&[tag]),
            &be16(&[lang, encoding]),
            data,
        ]
        .concat()
    };
    let movie = |count: u16, entries: &[Vec<u8>]| {
        let id = b"USMT!\xd2\x4f\xce\xbb\x88\x69\x5c\xfa\xc9\xc7\x40";
        let mtdt = atom(b"MTDT", &[&be16(&[count])[..], &entries.concat()].concat());
        let uuid = atom(b"uuid", &[&id[..], &mtdt].concat());
        [ftyp(b"mp42"), atom(b"moov", &[header(), uuid].concat())].concat()
    };
    let title = entry(1, 0x55c4, 1, b"\0T\0i\0t\0l\0e");
    let (literal, _) = check(&[
        (
            "all.mp4",
            movie(
                6,
                &[
                    title.clone(),
                    entry(1, FRENCH, 1, b"\0T\0i\0t\0r\0e"),
                    entry(3, 0, 0, b"2024/05/06 07:08:09"),
                    entry(10, 0, 0, &be16(&[0, 1, 0x8000, 7])),
                    entry(11, 0, 0, &be16(&[0xfe20])),
                    entry(99, 0, 0, b"unknown"),
                ],
            ),
        ),
        ("french.mp4", movie(1, &[entry(4, FRENCH, 0, b"logiciel")])),
        (
            "cut.mp4",
            movie(3, &[title.clone(), be16(&[40, 0, 1, 0, 1])]),
        ),
        ("small.mp4", movie(3, &[be16(&[9, 0, 1, 0, 1]), title])),
        ("none.mp4", movie(2, &[])),
    ]);
    assert_has(
        &literal,
        &[
            "\"QuickTime:Title\": \"Title\"",
            "\"QuickTime:Title-fra\": \"Titre\"",
            "\"QuickTime:ProductionDate\": \"2024:05:06 07:08:09\"",
            "Main track; Read only; Priority 7",
            "\"QuickTime:TimeZone\": \"-08:00\"",
            "\"QuickTime:Software-fra\": \"logiciel\"",
        ],
    );
}

// Images in user data that are read as sub-documents: Canon's thumbnail and
// Sigma's preview. What follows each has the movie's byte order, file and
// document again.
#[test]
fn sub_document_images_match_perl() {
    let camera = |make| {
        let time = (0x9003, 2, b"2024:05:06 07:08:09\0".to_vec());
        jpeg_from(make, "model", &[time], |_| Vec::new())
    };
    let canon = |image: &[u8]| {
        user_data(&[
            atom(b"CNTH", &atom(b"CNDA", image)),
            atom(b"\xa9nam", &text(0, b"title")),
            atom(b"LOOP", &be32(&[1])),
        ])
    };
    let sigma = |image: &[u8]| {
        let mut header = [0; 32];
        header[6..10].copy_from_slice(&(image.len() as u32).to_le_bytes());
        atom(b"SIGM", &[&header[..], image].concat())
    };
    let tiff = ifd(8, &[(0x10f, 2, b"Maker in a TIFF\0".to_vec())]);
    let tiff = [&b"II\x2a\0\x08\0\0\0"[..], &tiff].concat();
    let (literal, _) = check(&[
        ("canon.mov", canon(&camera("Canon"))),
        // (a JPEG that ends in its first segment, twice)
        (
            "cut.mov",
            user_data(&[
                atom(b"CNTH", &atom(b"CNDA", &camera("Canon")[..40])),
                sigma(&camera("Canon")[..40]),
            ]),
        ),
        ("tiff.mov", canon(&tiff)),
        ("sigma.mov", user_data(&[sigma(&camera("SIGMA"))])),
        (
            "sigma_twice.mov",
            user_data(&[sigma(&camera("SIGMA")), sigma(&camera("Other"))]),
        ),
        ("sigma_none.mov", user_data(&[sigma(b"none")])),
        ("sigma_tiff.mov", user_data(&[atom(b"SIGM", &tiff)])),
        ("sigma_length.mov", user_data(&[atom(b"SIGM", &[1; 40])])),
        ("again.mov", canon(&camera("Canon"))),
    ]);
    assert_has(
        &literal,
        &[
            "\"EXIF:Make\": \"SIGMA\"",
            "\"EXIF:DateTimeOriginal\": \"2024:05:06 07:08:09\"",
            "\"EXIF:Make\": \"Maker in a TIFF\"",
            "\"MakerNotes:ThumbnailImage\"",
            "\"QuickTime:PreviewImage\"",
        ],
    );
}

// Samsung's trailer in an atom of its own, whole, cut short, and with bytes
// after it.
#[test]
fn samsung_atoms_match_perl() {
    let samsung = |data: &[u8]| [sequence(b"mp42", &[header()]), atom(b"sefd", data)].concat();
    let whole = trailer(&[TIME, MCC]);
    let (literal, _) = check(&[
        ("whole.mp4", samsung(&whole)),
        ("cut.mp4", samsung(&whole[40..])),
        ("more.mp4", samsung(&[&whole[..], b"more"].concat())),
        ("empty.mp4", samsung(b"")),
    ]);
    assert_has(&literal, &["\"MakerNotes:TimeStamp\": \""]);
}

// Makers' notes in user data. The offsets of FujiFilm's are from the
// directory, and those of Pentax's from the start of the box.
#[test]
fn makers_user_data_matches_perl() {
    let make = |start| ifd(start, &[(0x10f, 2, b"Maker of cameras\0".to_vec())]);
    let quality = |start| ifd(start, &[(0x229, 2, b"serial number\0".to_vec())]);
    let (literal, _) = check(&[
        (
            "fujifilm.mov",
            user_data(&[atom(b"MVTG", &[&[0; 16][..], &make(0)].concat())]),
        ),
        (
            "pentax.mov",
            user_data(&[atom(b"PXMN", &[&b"PENTAX \0II"[..], &quality(10)].concat())]),
        ),
        (
            "pentax_thumbnail.mov",
            user_data(&[atom(b"thmb", &[&b"PENTAX \0II"[..], &quality(10)].concat())]),
        ),
    ]);
    assert_has(
        &literal,
        &["\"EXIF:Make\": \"Maker of cameras\"", "\"serial number\""],
    );
}
