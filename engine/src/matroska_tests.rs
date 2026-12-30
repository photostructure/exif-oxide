//! Matroska.pm ports against vendored ExifTool: ExifTool's own Matroska.mkv,
//! and files made here.

use std::path::Path;

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::quicktime_tests::{check_unsupported, literal, photostructure};
use crate::replay::tests::repo;

/// An element: its ID with the length bits, a size in 8 bytes, and its data.
fn el(id: u32, data: &[u8]) -> Vec<u8> {
    sized(id, data.len() as u64, data)
}

/// An element whose size field says `size`.
fn sized(id: u32, size: u64, data: &[u8]) -> Vec<u8> {
    let size = (size | 1 << 56).to_be_bytes();
    [&id_bytes(id)[..], &size, data].concat()
}

/// An element of unknown size.
fn unsized_el(id: u32, data: &[u8]) -> Vec<u8> {
    [&id_bytes(id)[..], &[0xff], data].concat()
}

fn id_bytes(id: u32) -> Vec<u8> {
    let bytes = id.to_be_bytes();
    let start = bytes.iter().position(|&b| b != 0).expect("an ID");
    bytes[start..].to_vec()
}

/// An unsigned element of 1 byte.
fn num(id: u32, val: u8) -> Vec<u8> {
    el(id, &[val])
}

/// A master element.
fn master(id: u32, elements: &[Vec<u8>]) -> Vec<u8> {
    el(id, &elements.concat())
}

const EBML: u32 = 0x1a45_dfa3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114d_9b74;
const SEEK: u32 = 0x4dbb;
const SEEK_ID: u32 = 0x53ab;
const SEEK_POSITION: u32 = 0x53ac;
const INFO: u32 = 0x1549_a966;
const DURATION: u32 = 0x4489;
const TIMECODE_SCALE: u32 = 0x002a_d7b1;
const DATE: u32 = 0x4461;
const TITLE: u32 = 0x7ba9;
const CLUSTER: u32 = 0x1f43_b675;
const TRACKS: u32 = 0x1654_ae6b;
const TRACK: u32 = 0xae;
const TRACK_NUMBER: u32 = 0xd7;
const TRACK_UID: u32 = 0x73c5;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const FRAME_DURATION: u32 = 0x23_e383;
const VIDEO: u32 = 0xe0;
const WIDTH: u32 = 0xb0;
const HEIGHT: u32 = 0xba;
const AUDIO: u32 = 0xe1;
const ATTACHMENTS: u32 = 0x1941_a469;
const ATTACHED_FILE: u32 = 0x61a7;
const FILE_DATA: u32 = 0x465c;
const CHAPTERS: u32 = 0x1043_a770;
const TAGS: u32 = 0x1254_c367;
const TAG: u32 = 0x7373;
const TARGETS: u32 = 0x63c0;
const TAG_TRACK_UID: u32 = 0x63c5;
const SIMPLE_TAG: u32 = 0x67c8;
const TAG_NAME: u32 = 0x45a3;
const TAG_STRING: u32 = 0x4487;
const TAG_LANGUAGE: u32 = 0x447a;
const VOID: u32 = 0xec;

/// The EBML header of a file of this type.
fn header(doc_type: &[u8]) -> Vec<u8> {
    let elements = [
        num(0x4286, 1),
        num(0x42f7, 1),
        num(0x42f2, 4),
        el(0x4282, doc_type),
        num(0x4287, 4),
    ];
    master(EBML, &elements)
}

/// A file with a segment of these elements.
fn mkv(elements: &[Vec<u8>]) -> Vec<u8> {
    [header(b"matroska"), master(SEGMENT, elements)].concat()
}

/// A file whose tag element holds these.
pub(crate) fn tagged(elements: &[Vec<u8>]) -> Vec<u8> {
    mkv(&[master(TAGS, &[master(TAG, elements)])])
}

/// A SimpleTag element with this name and text, and more elements.
pub(crate) fn simple(name: &[u8], text: &[u8], more: &[Vec<u8>]) -> Vec<u8> {
    let elements = [el(TAG_NAME, name), el(TAG_STRING, text), more.concat()];
    master(SIMPLE_TAG, &elements)
}

pub(crate) fn language(code: &[u8]) -> Vec<u8> {
    el(TAG_LANGUAGE, code)
}

/// A SimpleTag element for the first of these names that holds one for the
/// next, and so on, each with more elements.
fn nested(names: &[&[u8]], more: &[Vec<u8>]) -> Vec<u8> {
    let names = names.iter().rev();
    names.fold(Vec::new(), |inner, name| {
        simple(name, &[b"of ", *name].concat(), &[more.concat(), inner])
    })
}

fn track(number: u8, uid: &[u8], type_: u8, more: &[Vec<u8>]) -> Vec<u8> {
    let elements = [
        num(TRACK_NUMBER, number),
        el(TRACK_UID, uid),
        num(TRACK_TYPE, type_),
        more.concat(),
    ];
    master(TRACK, &elements)
}

/// Read each (file name, data, expected text) in one session as JSON, and
/// require the text in ExifTool's output for that file; then all of them in the
/// reverse order with PhotoStructure's request, and as text with every tag and
/// its group 1.
fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let written = cases.iter().map(|(name, data, _)| dir.write(name, data));
    let files: Vec<_> = written.collect();
    let text = |file: &Path| -> Vec<String> {
        let file = file.to_str().expect("path");
        ["-a", "-G1", "-s", file].map(String::from).into()
    };
    let out = check_commands(&files.iter().map(|f| literal(f)).collect::<Vec<_>>());
    let json: Vec<_> = out.split("}]\n").collect();
    let reversed: Vec<_> = files.iter().rev().map(|f| photostructure(f)).collect();
    check_commands(&reversed);
    let out = check_commands(&files.iter().map(|f| text(f)).collect::<Vec<_>>());
    let texts = out.split("ExifToolVersion").skip(1);
    let mut missing = String::new();
    for (((name, _, expected), json), text) in cases.iter().zip(json).zip(texts) {
        if !json.contains(expected) && !text.contains(expected) {
            missing += &format!("no {expected} for {name}: {json}\n{text}\n");
        }
    }
    assert!(missing.is_empty(), "{missing}");
}

#[test]
fn exiftools_own_file_reads_like_perl() {
    let file = repo().join("third-party/exiftool/t/images/Matroska.mkv");
    let files = [file.clone(), file];
    for tag in ["-all", "-duration#", "-Matroska:all", "-fast"] {
        check_session(&files, tag);
    }
}

#[test]
fn whole_movies_read_like_perl() {
    let video = track(
        1,
        b"\x01\x02",
        1,
        &[
            el(FRAME_DURATION, &40_000_000u32.to_be_bytes()),
            el(CODEC_ID, b"V_VP9"),
            el(0x258688, "Vidéo".as_bytes()),
            num(0x9c, 0),
            num(0x88, 1),
            master(
                VIDEO,
                &[
                    el(WIDTH, &[7, 0x80]),
                    el(HEIGHT, &[4, 0x38]),
                    num(0x54b2, 3),
                    num(0x9a, 2),
                    num(0x53b8, 1),
                    el(0x2f_b523, &2.2f32.to_be_bytes()),
                ],
            ),
        ],
    );
    let audio = track(
        2,
        b"\x03\x04\0\x05",
        2,
        &[
            el(FRAME_DURATION, &24_000_000u32.to_be_bytes()),
            el(CODEC_ID, b"A_OPUS"),
            el(0x258688, b"Opus"),
            el(0x22_b59c, b"eng"),
            master(
                AUDIO,
                &[
                    el(0xb5, &48_000f64.to_be_bytes()),
                    num(0x9f, 2),
                    num(0x6264, 16),
                ],
            ),
        ],
    );
    let subtitle = track(
        3,
        b"\x06",
        0x11,
        &[
            el(FRAME_DURATION, &[1]),
            el(CODEC_ID, b"S_TEXT/UTF8"),
            el(0x258688, b"SubRip"),
        ],
    );
    let info = |more: &[Vec<u8>]| {
        let elements = [
            el(TIMECODE_SCALE, &1_000_000u32.to_be_bytes()),
            el(DURATION, &3_723_500f32.to_be_bytes()),
            el(DATE, &812_345_678_250_000_000i64.to_be_bytes()),
            el(TITLE, "A title\0hidden".as_bytes()),
            el(0x73a4, &[1; 16]),
            el(0x7384, "naïve.mkv".as_bytes()),
        ];
        master(INFO, &[elements.concat(), more.concat()])
    };
    let atom = |start: u32, name: &[u8]| {
        let display = [el(0x85, name), el(0x437c, b"eng"), el(0x437e, b"us")];
        master(
            0xb6,
            &[
                el(0x73c4, &[9]),
                el(0x91, &start.to_be_bytes()),
                el(0x92, &(start + 1_500_000_000).to_be_bytes()),
                master(0x80, &display),
            ],
        )
    };
    let edition = master(0x45b9, &[atom(0, b"One"), atom(2_000_000_000, b"Two")]);
    let attached = master(
        ATTACHED_FILE,
        &[
            el(0x467e, b"a font"),
            el(0x466e, b"font.ttf"),
            el(0x4660, b"font/ttf"),
            el(FILE_DATA, b"\0\x01\0\0data"),
            el(0x46ae, &[0xab]),
        ],
    );
    let targets = |uid: &[u8]| master(TARGETS, &[num(0x68ca, 50), el(TAG_TRACK_UID, uid)]);
    let tags = master(
        TAGS,
        &[
            master(
                TAG,
                &[
                    targets(b"\x03\x04"),
                    simple(b"DURATION", b"00:00:05.0", &[]),
                    simple(b"BPS", b"128000", &[language(b"eng")]),
                ],
            ),
            master(TAG, &[simple(b"ARTIST", b"Someone", &[])]),
            master(TAG, &[targets(b"\x77"), simple(b"TITLE", b"no track", &[])]),
        ],
    );
    let everything = |cluster: Vec<u8>| {
        let elements = [
            el(VOID, &[0; 100]),
            info(&[]),
            master(TRACKS, &[video.clone(), audio.clone(), subtitle.clone()]),
            el(CHAPTERS, &edition),
            el(ATTACHMENTS, &attached),
        ];
        [elements.concat(), cluster, tags.clone()].concat()
    };
    let cluster = master(CLUSTER, &[num(0xe7, 0), el(0xa3, &[0x81, 0, 0, 0x80, 1])]);
    // The Position of a Seek element counts from the start of the segment's
    // data, and ExifTool adds the SeekHead's own offset to it.
    let with_seek = |doc_type: &[u8], target: u32, error: i64| {
        let rest = everything(cluster.clone());
        let head = |position: u64| {
            let seek = |id: u32, position: u64| {
                let id = el(SEEK_ID, &id.to_be_bytes());
                master(SEEK, &[id, el(SEEK_POSITION, &position.to_be_bytes())])
            };
            master(SEEK_HEAD, &[seek(INFO, 0), seek(target, position)])
        };
        let start = header(doc_type).len() + 12;
        let tags_at = start + head(0).len() + rest.len() - tags.len();
        // (its data starts 12 bytes after its ID, and the offset is the one
        //  after the ID in the buffer, which starts 4 bytes into the file)
        let position = tags_at as i64 - start as i64 + error;
        let data = [head(position as u64), rest].concat();
        [header(doc_type), el(SEGMENT, &data)].concat()
    };
    check(&[
        ("movie.mkv", mkv(&[everything(Vec::new())]), "Track2"),
        // (nothing after the first cluster is read)
        (
            "clusters.mkv",
            mkv(&[everything(cluster.clone())]),
            "Chapter2",
        ),
        ("seek.webm", with_seek(b"webm", TAGS, 0), "Someone"),
        ("seek_off.mkv", with_seek(b"matroska", TAGS, 3), "SubRip"),
        ("seek_past.mkv", with_seek(b"matroska", TAGS, 9999), "Opus"),
        ("seek_back.mkv", with_seek(b"matroska", TAGS, -700), "Opus"),
        (
            "seek_other.mkv",
            with_seek(b"matroska", 0x1c53_bb6b, 0),
            "V_VP9",
        ),
        (
            "live.webm",
            [
                header(b"webm"),
                unsized_el(
                    SEGMENT,
                    &[info(&[]), unsized_el(CLUSTER, &cluster), tags.clone()].concat(),
                ),
            ]
            .concat(),
            "\"File:FileType\": \"WEBM\"",
        ),
        (
            "audio.mkv",
            mkv(&[master(TRACKS, &[audio.clone(), subtitle.clone()])]),
            "\"File:FileType\": \"MKA\"",
        ),
        (
            "subtitle.mkv",
            mkv(&[master(TRACKS, &[subtitle])]),
            "\"File:FileType\": \"MKS\"",
        ),
        (
            "complex.mkv",
            mkv(&[master(TRACKS, &[audio, track(9, b"9", 3, &[])])]),
            "\"File:FileType\": \"MKV\"",
        ),
        ("info.mka", mkv(&[info(&[])]), "1:02:04"),
        (
            "wrong_name.jpg",
            mkv(&[video]),
            "\"File:FileTypeExtension\": \"mkv\"",
        ),
    ]);
}

#[test]
fn element_values_read_like_perl() {
    let info = |elements: &[Vec<u8>]| mkv(&[master(INFO, elements)]);
    let date = |data: &[u8]| info(&[el(DATE, data)]);
    let width = |data: &[u8]| mkv(&[master(VIDEO, &[el(WIDTH, data)])]);
    let float = |id: u32, data: &[u8]| mkv(&[master(AUDIO, &[el(id, data)])]);
    check(&[
        // ConvertUnixTime rounds to a nanosecond, which a double can't hold
        ("date.mkv", date(&[0; 8]), "2001:01:01 00:00:00Z"),
        (
            "date_fraction.mkv",
            date(&123_456_789i64.to_be_bytes()),
            "2001:01:01 00:00:00.123456",
        ),
        (
            "date_before.mkv",
            date(&(-1_500_000_000i64).to_be_bytes()),
            "2000:12:31 23:59:58.499999762Z",
        ),
        (
            "date_zero.mkv",
            date(&(-978_307_200_000_000_000i64).to_be_bytes()),
            "0000:00:00 00:00:00Z",
        ),
        ("date_short.mkv", date(&[0x80]), "2000:12:31 23:59:59"),
        ("date_max.mkv", date(&i64::MAX.to_be_bytes()), "2293:"),
        ("date_long.mkv", date(&[0, 1, 0, 0, 0, 0, 0, 0, 0]), "2003:"),
        ("number_empty.mkv", width(&[]), "\"Matroska:ImageWidth\": 0"),
        (
            "number_64.mkv",
            width(&[0xff; 8]),
            "\"Matroska:ImageWidth\": \"18446744073709551615\"",
        ),
        (
            "number_72.mkv",
            width(&[0xff; 9]),
            "\"Matroska:ImageWidth\": 4.72236648286965e+21",
        ),
        ("number_inf.mkv", width(&[0xff; 200]), "ImageWidth"),
        (
            "float_empty.mkv",
            float(0xb5, &[]),
            "Illegal float size (0)",
        ),
        (
            "float_2.mkv",
            float(0xb5, &[1, 2]),
            "Illegal float size (2)",
        ),
        (
            "float_10.mkv",
            float(0xb5, &[0x3f, 0x80, 0, 0, 0x40, 0, 0, 0, 1, 2]),
            "\"Matroska:AudioSampleRate\": \"1 2\"",
        ),
        (
            "float_nan.mkv",
            float(0xb5, &[0x7f, 0xc0, 0, 0]),
            "AudioSampleRate",
        ),
        (
            "duration_without_scale.mkv",
            info(&[el(DURATION, &5_500f32.to_be_bytes())]),
            "\"Matroska:Duration\": 5.5",
        ),
        (
            "duration_zero_scale.mkv",
            info(&[
                num(TIMECODE_SCALE, 0),
                el(DURATION, &90_000_000f64.to_be_bytes()),
            ]),
            "\"Matroska:TimecodeScale\": \"0 ms\"",
        ),
        (
            "duration_days.mkv",
            info(&[
                el(TIMECODE_SCALE, &1_000_000u32.to_be_bytes()),
                el(DURATION, &200_000_000f64.to_be_bytes()),
            ]),
            "2 days 7:33:20",
        ),
        (
            "frame_rate.mkv",
            mkv(&[
                track(1, b"a", 1, &[num(FRAME_DURATION, 0)]),
                track(
                    2,
                    b"b",
                    1,
                    &[el(FRAME_DURATION, &33_366_667u32.to_be_bytes())],
                ),
            ]),
            "\"Matroska:VideoFrameRate\": 29.97",
        ),
        (
            "bad_utf8.mkv",
            info(&[el(TITLE, b"caf\xe9 \xff")]),
            "caf? ?",
        ),
        (
            "strings.mkv",
            info(&[el(TITLE, b""), el(0x4d80, b"\0after"), el(0x5741, b"007")]),
            "\"Matroska:WritingApp\": \"007\"",
        ),
        (
            "unknown_type.mkv",
            mkv(&[track(200, b"", 0x99, &[el(CODEC_ID, b"X")])]),
            "Unknown (0x99)",
        ),
        (
            "doc_type.mkv",
            [header(b"webm\0x"), el(SEGMENT, &[])].concat(),
            "\"File:FileType\": \"WEBM\"",
        ),
    ]);
}

// Track and chapter groups end with the element they belong to.
#[test]
fn groups_read_like_perl() {
    let title = |text: &[u8]| el(TITLE, text);
    let targets = |uid: &[u8]| master(TARGETS, &[el(TAG_TRACK_UID, uid)]);
    check(&[
        (
            "track_order.mkv",
            mkv(&[
                master(
                    TRACK,
                    &[
                        num(TRACK_TYPE, 1),
                        el(TRACK_UID, b"early"),
                        num(TRACK_NUMBER, 5),
                        title(b"in the track"),
                        master(VIDEO, &[num(WIDTH, 9), num(TRACK_NUMBER, 6)]),
                        title(b"after the video"),
                    ],
                ),
                title(b"after the track"),
                master(
                    TAG,
                    &[
                        targets(b"early"),
                        title(b"not in a group"),
                        targets(b"early"),
                    ],
                ),
            ]),
            "Track6",
        ),
        (
            "tag_groups.mkv",
            mkv(&[
                track(3, b"uid", 2, &[]),
                master(
                    TAG,
                    &[
                        targets(b"uid"),
                        simple(b"TITLE", b"in the group", &[]),
                        targets(b"other"),
                        simple(b"ARTIST", b"still", &[]),
                    ],
                ),
                simple(b"COMMENT", b"no group", &[]),
            ]),
            "[Track3]        Artist",
        ),
        // (at the top level a group never ends)
        (
            "top_level.mkv",
            [
                header(b"matroska"),
                num(TRACK_NUMBER, 7),
                title(b"one"),
                master(INFO, &[title(b"two")]),
                el(TRACK_UID, b"top"),
                el(TAG_TRACK_UID, b"top"),
                title(b"three"),
            ]
            .concat(),
            "Track7",
        ),
        (
            "chapters.mkv",
            mkv(&[
                master(INFO, &[title(b"info"), master(0xb6, &[num(0x91, 1)])]),
                master(
                    0xb6,
                    &[num(0x91, 1), master(0xb6, &[num(0x91, 2)]), num(0x92, 3)],
                ),
                master(INFO, &[title(b"info again")]),
            ]),
            "Chapter3",
        ),
    ]);
}

#[test]
fn simple_tags_read_like_perl() {
    let cases = [
        (
            "known.mkv",
            tagged(&[
                simple(b"TITLE", b"t", &[]),
                simple(b"IMDB", b"tt1", &[]),
                simple(b"KEYWORDS", b"one,two, three,  four,", &[]),
                simple(b"INSTRUMENTS", b"drum", &[]),
                simple(b"DATE_RELEASED", b"2024-05-06", &[]),
                simple(b"DATE_RECORDED", b"2024-05-06 07:08:09", &[]),
                simple(b"DATE_ENCODED", b"2024", &[]),
                simple(b"_STATISTICS_WRITING_DATE_UTC", b"2024-05-06 07:08:09", &[]),
            ]),
            "\"three\"",
        ),
        (
            "unknown.mkv",
            tagged(&[
                simple(b"MY_OWN_TAG", b"1", &[]),
                simple(b"major_brand", b"isom", &[]),
                simple(b"X", b"2", &[]),
                simple("ÜBER titel!".as_bytes(), b"3", &[]),
                simple(b"", b"4", &[]),
                simple(b"0", b"5", &[simple(b"inner", b"6", &[])]),
                simple(b"9_lives", b"7", &[]),
                simple(b"_a__b_c_", b"8", &[]),
            ]),
            "\"Matroska:MyOwnTag\"",
        ),
        // (ExifTool keeps the structure that holds the third level, and drops
        //  what holds only the second)
        (
            "two_levels.mkv",
            tagged(&[nested(&[b"ORIGINAL", b"TITLE"], &[])]),
            "\"Matroska:Title\": \"of TITLE\"",
        ),
        (
            "three_levels.mkv",
            tagged(&[nested(&[b"ORIGINAL", b"ARTIST", b"URL"], &[])]),
            "\"Matroska:OriginalURL\": \"of URL\"",
        ),
        (
            "five_levels.mkv",
            tagged(&[nested(&[b"SAMPLE", b"a", b"b_c", b"d", b"e"], &[])]),
            "\"Matroska:SampleTag_ABCTag_E\": \"of e\"",
        ),
        (
            "languages.mkv",
            tagged(&[
                simple(b"TITLE", b"plain", &[]),
                simple(b"TITLE", b"English", &[language(b"eng")]),
                simple(b"TITLE", b"other", &[language(b"und"), language(b"fr-CA")]),
                simple(b"MOOD_X", b"unknown", &[language(b"ger")]),
                simple(b"KEYWORDS", b"eins, zwei", &[language(b"ger")]),
                simple(b"SUBJECT", b"no language", &[language(b"")]),
            ]),
            "\"Matroska:Title-fr-CA\": \"other\"",
        ),
        // (a nested tag with a language gets another name the second time)
        (
            "nested_languages.mkv",
            tagged(&[
                nested(&[b"ORIGINAL", b"ARTIST", b"EMAIL"], &[language(b"eng")]),
                nested(&[b"ORIGINAL", b"ARTIST", b"EMAIL"], &[language(b"eng")]),
            ]),
            "\"Matroska:Email-eng\": \"of EMAIL\"",
        ),
        (
            "country.mkv",
            tagged(&[
                nested(&[b"COUNTRY", b"x", b"LAW_RATING"], &[]),
                nested(&[b"COUNTRY", b"x", b"LABEL"], &[language(b"fre")]),
                nested(&[b"ORIGINAL", b"x", b"COUNTRY", b"y", b"RATING"], &[]),
            ]),
            "\"Matroska:LawRating-eng-ofCOUNTRY\"",
        ),
        // (an ID made for a nested tag, and for a language, as a name)
        (
            "made_ids.mkv",
            tagged(&[
                nested(&[b"SAMPLE", b"x", b"MOOD"], &[]),
                simple(b"SAMPLE/MOOD", b"slash", &[]),
                simple(b"LYRICS", b"text", &[language(b"eng")]),
                simple(b"LYRICS-eng", b"hyphen", &[]),
                simple(b"a/b", b"unknown", &[]),
                simple(b"a-b", b"unknown", &[]),
            ]),
            "SampleMood                      : slash",
        ),
        (
            "without_text.mkv",
            tagged(&[
                master(SIMPLE_TAG, &[el(TAG_NAME, b"PRODUCER")]),
                master(
                    SIMPLE_TAG,
                    &[el(TAG_NAME, b"PRODUCER"), el(0x4485, b"\0\x01")],
                ),
                simple(b"PUBLISHER", b"", &[num(0x4484, 1)]),
                simple(b"THANKS_TO", b"one", &[el(TAG_STRING, b"two")]),
            ]),
            "\"Matroska:ThanksTo\": \"two\"",
        ),
        // (elements that ExifTool doesn't read as tags inside a structure)
        (
            "other_elements.mkv",
            tagged(&[simple(
                b"PERIOD",
                b"now",
                &[
                    el(VOID, b"void"),
                    el(TITLE, b"not a tag"),
                    master(VIDEO, &[num(WIDTH, 3)]),
                    el(FILE_DATA, b"data"),
                ],
            )]),
            "\"Matroska:Period\": \"now\"",
        ),
        (
            "cut.mkv",
            {
                let mut data = tagged(&[simple(b"TITLE", b"never finished", &[])]);
                data.truncate(data.len() - 1);
                data
            },
            "DocType",
        ),
        (
            "spherical.webm",
            tagged(&[simple(
                b"SPHERICAL-VIDEO",
                b"<rdf:SphericalVideo xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' \
                  xmlns:GSpherical='http://ns.google.com/videos/1.0/spherical/'>\
                  <GSpherical:Spherical>true</GSpherical:Spherical>\
                  <GSpherical:SourceCount>4</GSpherical:SourceCount></rdf:SphericalVideo>",
                &[],
            )]),
            "\"XMP:SourceCount\": 4",
        ),
    ];
    check(&cases);
    // and again after the tables have every tag
    let twice: Vec<_> = cases.iter().chain(&cases).collect();
    let dir = Scratch::new();
    let written = twice
        .iter()
        .enumerate()
        .map(|(i, (name, data, _))| literal(&dir.write(&format!("{i}_{name}"), data)));
    check_commands(&written.collect::<Vec<_>>());
    let xml = dir.write("block.mkv", &cases[cases.len() - 1].1);
    check_session(&[xml], "-SphericalVideoXML");
}

// The sizes of elements: past the end of the file or of what holds them, in
// every length, unknown, and around ExifTool's 64 kB blocks and 10 MB limit.
#[test]
fn element_sizes_read_like_perl() {
    let title = |text: &[u8]| el(TITLE, text);
    let after = || title(b"after");
    let whole = |segment: Vec<u8>| [header(b"matroska"), segment].concat();
    let vint = |size: &[u8], data: &[u8]| {
        let element = [&id_bytes(TITLE)[..], size, data].concat();
        mkv(&[element, el(0x4d80, b"after")])
    };
    let blob = |len: usize| el(FILE_DATA, &vec![7; len]);
    let file = |bytes: &[u8]| master(ATTACHMENTS, &[master(ATTACHED_FILE, &[bytes.into()])]);
    let app = "\"Matroska:MuxingApp\": \"after\"";
    let mut cases = vec![
        ("size_1.mkv", vint(&[0x83], b"abc"), app),
        ("size_2.mkv", vint(&[0x40, 3], b"abc"), app),
        ("size_3.mkv", vint(&[0x20, 0, 3], b"abc"), app),
        ("size_7.mkv", vint(&[2, 0, 0, 0, 0, 0, 3], b"abc"), app),
        // (a first byte of 0, then up to 14 more)
        (
            "size_9.mkv",
            vint(&[0, 0x80, 0, 0, 0, 0, 0, 0, 3], b"abc"),
            app,
        ),
        (
            "size_10.mkv",
            vint(&[0, 0x40, 0, 0, 0, 0, 0, 0, 0, 3], b"abc"),
            app,
        ),
        ("size_0.mkv", vint(&[0, 0, 3], b"abc"), "DocType"),
        ("size_huge.mkv", vint(&[0, 1, 1], &[1; 30]), "DocType"),
        ("size_unknown.mkv", vint(&[0xff], b"abc"), "DocType"),
        ("size_unknown_2.mkv", vint(&[0x7f, 0xff], b"abc"), "DocType"),
        (
            "size_not_unknown.mkv",
            vint(&[0x7f, 0xfe], b""),
            "corrupted",
        ),
        (
            "past_parent.mkv",
            mkv(&[
                master(INFO, &[sized(TITLE, 500, b"text"), after()]),
                el(0x4d80, b"next"),
            ]),
            "Invalid or corrupted Info master element",
        ),
        (
            "master_past_parent.mkv",
            mkv(&[
                master(INFO, &[sized(TRACK, 5000, b"text"), after()]),
                el(0x4d80, b"next"),
            ]),
            "Invalid or corrupted Info master element",
        ),
        // (the end of the master element isn't in the buffer)
        (
            "past_parent_far.mkv",
            whole(el(
                SEGMENT,
                &[master(INFO, &[sized(TITLE, 90_000, &[0; 70_000])]), after()].concat(),
            )),
            "\"Matroska:Title\": \"after\"",
        ),
        (
            "parent_past_end.mkv",
            whole(sized(SEGMENT, 90_000, &sized(TITLE, 95_000, b"text"))),
            "Invalid or corrupted SegmentHeader master element",
        ),
        (
            "element_past_end.mkv",
            whole(sized(SEGMENT, 90_000, &sized(TITLE, 1000, b"text"))),
            "DocType",
        ),
        (
            "unknown_ids.mkv",
            mkv(&[el(0x4001, b"x"), after()]),
            "after",
        ),
        (
            "reserved_id.mkv",
            mkv(&[vec![0xff, 0x81, 0], after()]),
            "DocType",
        ),
        // (1e20 + 8192 rounds to 1e20, and 1e20 + 8193 doesn't)
        (
            "live_near.mkv",
            whole(unsized_el(
                SEGMENT,
                &[el(VOID, &[0; 8000]), unsized_el(INFO, &after())].concat(),
            )),
            "\"Matroska:Title\": \"after\"",
        ),
        (
            "live_far.mkv",
            whole(unsized_el(
                SEGMENT,
                &[el(VOID, &[0; 30_000]), unsized_el(INFO, &after())].concat(),
            )),
            "Invalid or corrupted SegmentHeader master element",
        ),
        (
            "big.mkv",
            mkv(&[file(&blob(200_000)), after()]),
            "200000 bytes",
        ),
        (
            "too_big.mkv",
            mkv(&[file(&blob(10_200_000)), after()]),
            "\"Matroska:Title\": \"after\"",
        ),
        (
            "unknown_big.mkv",
            mkv(&[el(VOID, &[0; 300_000]), after()]),
            "\"Matroska:Title\": \"after\"",
        ),
        (
            "missing_4gb.mkv",
            whole(sized(
                SEGMENT,
                1 << 40,
                &[sized(VOID, 1 << 32, b""), after()].concat(),
            )),
            "DocType",
        ),
        (
            "missing_everything.mkv",
            whole(sized(
                SEGMENT,
                (1 << 56) - 2,
                &sized(VOID, (1 << 56) - 9000, b""),
            )),
            "DocType",
        ),
        // (a relative seek of 2**64 or more goes back one byte)
        (
            "seek_back_one.mkv",
            whole(unsized_el(
                SEGMENT,
                &[
                    &id_bytes(VOID)[..],
                    &[0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                    &after(),
                ]
                .concat(),
            )),
            "DocType",
        ),
        (
            "header_too_long.mkv",
            sized(EBML, 500, b"\x42\x86\x81\x01"),
            "Truncated Matroska header",
        ),
        ("header_only.mkv", header(b"matroska"), "DocTypeVersion"),
        (
            "header_empty.mkv",
            sized(EBML, 0, &after()),
            "File format error",
        ),
        (
            "header_unknown_size.mkv",
            unsized_el(EBML, &after()),
            "File format error",
        ),
        ("four_bytes.mkv", id_bytes(EBML), "File format error"),
    ];
    // element headers around the first block's end
    let names: Vec<_> = (0..30).map(|i| format!("block_{i}.mkv")).collect();
    for (i, name) in names.iter().enumerate() {
        let used = mkv(&[el(VOID, &[])]).len();
        let void = vec![0; 65536 - used - 25 + i];
        cases.push((name, mkv(&[el(VOID, &void), after()]), "\"after\""));
    }
    check(&cases);
}

#[test]
fn what_perl_warns_about_is_unsupported() {
    let deep = (0..250).fold(Vec::new(), |inner, _| simple(b"a", b"b", &[inner]));
    let no_name = master(SIMPLE_TAG, &[el(TAG_STRING, b"text")]);
    let inside = |inner: Vec<u8>| tagged(&[simple(b"TITLE", b"t", &[inner])]);
    check_unsupported(&[
        // (first, because it adds nested tags)
        (
            "deep.mkv",
            tagged(&[deep]),
            "deep recursion in Matroska tags (a Perl warning)",
        ),
        (
            "no_name.mkv",
            tagged(&[no_name]),
            "a Matroska SimpleTag without a TagName (Perl warns)",
        ),
        (
            "notes.mkv",
            tagged(&[simple(b"NOTES", b"text", &[])]),
            "a Matroska tag named like a table setting (Perl warns)",
        ),
        (
            "itself.mkv",
            inside(master(VIDEO, &[master(AUDIO, &[])])),
            "a Matroska SimpleTag that contains itself",
        ),
        (
            "date_empty.mkv",
            mkv(&[el(DATE, &[])]),
            "a signed Matroska integer without data (Perl warns)",
        ),
        (
            "seal.mkv",
            mkv(&[b"\x08SEAL\x84<x/>".to_vec()]),
            "process proc Image::ExifTool::XMP::ProcessSEAL",
        ),
    ]);
}
