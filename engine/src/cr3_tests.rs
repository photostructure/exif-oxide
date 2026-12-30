//! CR3 files and sample tables (QuickTimeStream.pl and Canon.pm's CR3 subs)
//! against vendored ExifTool: whole reads of synthetic files through the
//! `exiftool` script, with `-j -struct -G -all` and with PhotoStructure's
//! request.

use std::fs::OpenOptions;
use std::path::Path;

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::quicktime_tests::*;
use crate::sony_tests::ifd;

/// `uuid` atoms: Canon's in `moov`, and the preview's.
const CANON: &[u8; 16] = b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
const PREVIEW: &[u8; 16] = b"\xea\xf4\x2b\x5e\x1c\x98\x4b\x88\xb9\xfb\xb7\xdc\x40\x6e\x4d\x16";

fn uuid(id: &[u8; 16], data: &[u8]) -> Vec<u8> {
    atom(b"uuid", &[id, data].concat())
}

/// Canon's `uuid` with a compressor version and `boxes`.
fn canon(version: &[u8], boxes: &[Vec<u8>]) -> Vec<u8> {
    uuid(CANON, &[atom(b"CNCV", version), boxes.concat()].concat())
}

/// A file whose `mdat` comes right after its file type, so that its data
/// starts at [`MDAT`].
fn movie(brand: &[u8; 4], mdat: &[u8], moov: &[Vec<u8>]) -> Vec<u8> {
    [
        ftyp(brand),
        atom(b"mdat", mdat),
        atom(b"moov", &moov.concat()),
    ]
    .concat()
}

fn crx(mdat: &[u8], moov: &[Vec<u8>]) -> Vec<u8> {
    let version = canon(b"CanonCR3_001/00.09.00/00.00.00", &[]);
    movie(b"crx ", mdat, &[&[version], moov].concat())
}

/// A movie header with dates that give no warning, which would hide others.
fn header() -> Vec<u8> {
    mvhd(3_800_000_000, 3_800_000_000)
}

/// A sample description table with one entry.
pub(crate) fn stsd(format: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let entry = atom(format, data);
    full(b"stsd", 0, &[&be32(&[1])[..], &entry].concat())
}

/// The sample description of a CR3's JpgFromRaw track.
fn jpeg_stsd() -> Vec<u8> {
    stsd(b"CRAW", &[&[0; 78][..], &atom(b"JPEG", &[0; 4])].concat())
}

fn ctmd_stsd() -> Vec<u8> {
    stsd(b"CTMD", &[0; 8])
}

/// Sample sizes: one for all, or 0 and each one's.
fn stsz(size: u32, count: u32, sizes: &[u32]) -> Vec<u8> {
    full(b"stsz", 0, &be32(&[&[size, count], sizes].concat()))
}

fn stz2(bits: u32, count: u32, sizes: &[u8]) -> Vec<u8> {
    let data = [&be32(&[bits, count])[..], sizes].concat();
    full(b"stz2", 0, &data)
}

fn counted(tag: &[u8; 4], count: u32, numbers: &[u32]) -> Vec<u8> {
    full(tag, 0, &be32(&[&[count], numbers].concat()))
}

fn stco(offsets: &[u32]) -> Vec<u8> {
    counted(b"stco", offsets.len() as u32, offsets)
}

fn co64(offsets: &[u64]) -> Vec<u8> {
    let count = be32(&[offsets.len() as u32]);
    let offsets: Vec<u8> = offsets.iter().flat_map(|o| o.to_be_bytes()).collect();
    full(b"co64", 0, &[count, offsets].concat())
}

/// First chunk and samples per chunk of each run of chunks.
fn stsc(runs: &[[u32; 2]]) -> Vec<u8> {
    let numbers: Vec<u32> = runs.iter().flat_map(|&[a, b]| [a, b, 1]).collect();
    counted(b"stsc", runs.len() as u32, &numbers)
}

/// Sample count and duration of each run of samples.
fn stts(runs: &[[u32; 2]]) -> Vec<u8> {
    counted(b"stts", runs.len() as u32, &runs.concat())
}

/// A CTMD record.
fn record(type_: u16, data: &[u8]) -> Vec<u8> {
    let size = (data.len() as u32 + 12).to_le_bytes();
    let header = [&size[..], &type_.to_le_bytes(), &[0, 0, 0, 1, 0xff, 0xff]].concat();
    [&header[..], data].concat()
}

fn time_stamp(second: u8) -> Vec<u8> {
    record(1, &[0, 0, 0xe8, 7, 2, 29, 13, 14, second, 99])
}

/// A little-endian TIFF.
fn tiff(entries: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    [&b"II\x2a\0\x08\0\0\0"[..], &ifd(8, entries)].concat()
}

/// An ExifInfo record.
fn exif_info(tag: u32, tiff: &[u8]) -> Vec<u8> {
    let size = tiff.len() as u32 + 8;
    [&size.to_le_bytes()[..], &tag.to_le_bytes(), tiff].concat()
}

/// A CR3 with one CTMD track of one sample.
fn one_ctmd(sample: &[u8]) -> Vec<u8> {
    let stbl = [
        ctmd_stsd(),
        stsz(0, 1, &[sample.len() as u32]),
        stco(&[MDAT]),
        stsc(&[[1, 1]]),
        stts(&[[1, 600]]),
    ];
    crx(sample, &[header(), trak(b"meta", &UPRIGHT, 0, &stbl)])
}

#[test]
fn exiftools_cr3_image_matches_perl() {
    let image =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../third-party/exiftool/t/images/CanonRaw.cr3");
    check_commands(&[literal(&image), photostructure(&image)]);
}

// Each part of a CR3: the maker's boxes, previews, and tracks of a JPEG and
// of timed metadata, with the media data before and after `moov`.
#[test]
fn cr3_parts_match_perl() {
    let jpeg = b"\xff\xd8\xff\xdb and the rest of an image";
    let cmt = |tag: &[u8; 4], entries: &[(u16, u16, Vec<u8>)]| atom(tag, &tiff(entries));
    let boxes = [
        atom(b"CCTP", &[0; 40]),
        cmt(b"CMT1", &[(0x10f, 2, b"Canon\0".to_vec())]),
        cmt(b"CMT2", &[(0x9003, 2, b"2024:02:29 13:14:15\0".to_vec())]),
        cmt(b"CMT3", &[(6, 2, b"Canon EOS\0".to_vec())]),
        cmt(b"CMT4", &[(1, 2, b"N\0".to_vec())]),
        atom(b"THMB", &[&[0; 16][..], jpeg].concat()),
        atom(b"CNOP", &atom(b"CNFB", &[0; 4])),
    ];
    let ctmd = time_stamp(15);
    let mdat = [&jpeg[..], &ctmd].concat();
    let moov = |version: &[u8], start: u32| {
        let track = |handler, stsd: Vec<u8>, offset: u32, size: usize| {
            let stbl = [
                stsd,
                stsz(size as u32, 1, &[]),
                co64(&[u64::from(start + offset)]),
                stsc(&[[1, 1]]),
                stts(&[[1, 1]]),
            ];
            trak(handler, &UPRIGHT, 0, &stbl)
        };
        [
            canon(version, &boxes),
            mvhd(3_800_000_000, 3_810_000_000),
            track(b"vide", jpeg_stsd(), 0, jpeg.len()),
            track(b"vide", stsd(b"CRAW", &[0; 78]), 0, jpeg.len()),
            track(b"meta", ctmd_stsd(), jpeg.len() as u32, ctmd.len()),
        ]
    };
    let version = b"CanonCR3_001/00.09.00/00.00.00";
    let rest = |jpeg: &[u8]| uuid(PREVIEW, &[&[0; 0x20][..], jpeg].concat());
    let before = |version: &[u8], preview: &[u8]| {
        let file = movie(b"crx ", &mdat, &moov(version, MDAT));
        [file, rest(preview)].concat()
    };
    let head = |start| [ftyp(b"crx "), atom(b"moov", &moov(version, start).concat())].concat();
    let start = head(0).len() as u32 + 8;
    let after = [head(start), atom(b"mdat", &mdat)].concat();
    let (literal, requested) = check(&[
        ("before.cr3", before(version, jpeg)),
        ("after.cr3", after),
        ("movie.crm", before(b"CanonCRM0001", jpeg)),
        ("lower_case.crm", before(b"canoncrm0001", jpeg)),
        ("other.cr3", before(b"Other", b"not an image")),
    ]);
    let expected = [
        "\"File:FileType\": \"CR3\"",
        "\"File:FileType\": \"CRM\"",
        "\"QuickTime:JpgFromRaw\"",
        "\"MakerNotes:TimeStamp\": \"2024:02:29 13:14:15.99\"",
        "\"MakerNotes:ThumbnailImage\"",
    ];
    assert_has(&literal, &expected);
    assert_has(&requested, &["\"File:ImageDataHash\""]);
}

// Sample tables: sizes shared and separate, in each width, chunk offsets of
// 4 and 8 bytes, runs of chunks, and counts that don't agree. The track of a
// CR3 shows the times and data of its samples; the hash of a movie's audio
// shows its chunks.
#[test]
fn sample_tables_match_perl() {
    let samples: Vec<u8> = (0..12).flat_map(time_stamp).collect();
    let n = time_stamp(0).len() as u32;
    let at = |i: u32| MDAT + i * n;
    let bytes = [n as u8; 5];
    let words = be16(&[n as u16; 5]);
    let one_run = stsc(&[[1, 1]]);
    let first_five = stco(&[at(0), at(1), at(2), at(3), at(4)]);
    let in_twos = [stsc(&[[1, 2]]), stco(&[at(0), at(4), at(8)])].concat();
    let tables: Vec<(&str, Vec<Vec<u8>>)> = vec![
        ("same size", vec![stsz(n, 6, &[]), in_twos.clone()]),
        (
            "each size",
            vec![stsz(0, 6, &[n, n, n, n, n, n]), in_twos.clone()],
        ),
        (
            "more sizes than said",
            vec![stsz(0, 6, &[n, n, n, n, n, n, 9, 9]), in_twos.clone()],
        ),
        (
            "fewer sizes than said",
            vec![stsz(0, 9, &[n, n, n, n, n, n]), in_twos.clone()],
        ),
        (
            "sizes of 0 bytes",
            vec![stsz(0, 6, &[0; 6]), in_twos.clone()],
        ),
        ("no sizes", vec![stsz(0, 0, &[]), in_twos.clone()]),
        ("no samples", vec![stsz(n, 0, &[]), in_twos.clone()]),
        ("no size table", vec![in_twos.clone()]),
        (
            "bytes",
            vec![stz2(8, 5, &bytes), one_run.clone(), first_five.clone()],
        ),
        (
            "words",
            vec![stz2(16, 5, &words), one_run.clone(), first_five.clone()],
        ),
        (
            "words cut short",
            vec![
                stz2(16, 5, &words[..7]),
                one_run.clone(),
                first_five.clone(),
            ],
        ),
        (
            "nibbles",
            vec![stz2(4, 2, &[0x16]), one_run.clone(), stco(&[at(0), at(1)])],
        ),
        (
            "other width",
            vec![stz2(12, 5, &bytes), one_run.clone(), first_five.clone()],
        ),
        (
            "8-byte offsets",
            vec![
                stsz(n, 2, &[]),
                one_run.clone(),
                co64(&[u64::from(at(3)), u64::from(at(1))]),
            ],
        ),
        (
            "runs of chunks",
            vec![
                stsz(n, 8, &[]),
                stsc(&[[1, 1], [2, 2], [4, 3]]),
                stco(&[at(11), at(0), at(2), at(4)]),
            ],
        ),
        (
            "runs past the chunks",
            vec![
                stsz(n, 2, &[]),
                stsc(&[[1, 1], [9, 5]]),
                stco(&[at(0), at(1)]),
            ],
        ),
        (
            "fewer samples than chunks hold",
            vec![stsz(n, 5, &[]), in_twos.clone()],
        ),
        (
            "more samples than chunks hold",
            vec![stsz(n, 7, &[]), in_twos.clone()],
        ),
        (
            "0 samples per chunk",
            vec![stsz(n, 2, &[]), stsc(&[[1, 0]]), stco(&[at(0), at(1)])],
        ),
        (
            "no runs",
            vec![stsz(n, 2, &[]), stsc(&[]), stco(&[at(0), at(1)])],
        ),
        (
            "runs cut short",
            vec![
                stsz(n, 2, &[]),
                counted(b"stsc", 2, &[1, 1, 1]),
                stco(&[at(0), at(1)]),
            ],
        ),
        (
            "no chunks",
            vec![stsz(n, 0, &[]), one_run.clone(), stco(&[])],
        ),
        (
            "no offset count",
            vec![stsz(n, 0, &[]), one_run.clone(), full(b"stco", 0, b"")],
        ),
        (
            "no 8-byte offsets",
            vec![stsz(n, 1, &[]), one_run.clone(), co64(&[])],
        ),
        (
            "two tables",
            vec![
                stsz(9, 9, &[]),
                stsz(n, 1, &[]),
                stco(&[at(5)]),
                stco(&[at(6)]),
                one_run.clone(),
            ],
        ),
        (
            "past the end of the media data",
            vec![stsz(n, 2, &[]), one_run.clone(), stco(&[at(12) - 5, at(0)])],
        ),
        (
            "past the end of the file",
            vec![stsz(n, 2, &[]), one_run.clone(), stco(&[9_999_999, at(0)])],
        ),
        (
            "longer than the file",
            vec![stsz(9_999_999, 1, &[]), one_run.clone(), stco(&[at(0)])],
        ),
        (
            "before the media data",
            vec![stsz(n, 2, &[]), one_run.clone(), stco(&[0, at(0)])],
        ),
    ];
    let times: Vec<(&str, Vec<u8>)> = vec![
        ("one time", stts(&[[6, 200]])),
        ("times", stts(&[[1, 100], [2, 7], [3, 1000]])),
        (
            "times of no samples",
            stts(&[[1, 100], [0, 5], [0, 6], [9, 7]]),
        ),
        ("too few times", stts(&[[2, 100]])),
        ("no times", stts(&[])),
        ("times cut short", counted(b"stts", 3, &[1, 1, 1])),
    ];
    let mut files = Vec::new();
    let mut add = |name: &str, tables: &[Vec<u8>]| {
        let track = trak(b"meta", &UPRIGHT, 0, &[&[ctmd_stsd()], tables].concat());
        files.push((format!("{name}.cr3"), crx(&samples, &[header(), track])));
        for handler in [b"soun", b"vide"] {
            let track = trak(handler, &UPRIGHT, 0, tables);
            let name = format!("{name} {}.mp4", String::from_utf8_lossy(handler));
            files.push((name, movie(b"isom", &samples, &[header(), track])));
        }
    };
    for (name, tables) in &tables {
        add(name, &[&tables[..], &[stts(&[[100, 50]])]].concat());
    }
    for (name, times) in &times {
        add(name, &[stsz(n, 6, &[]), in_twos.clone(), times.clone()]);
    }
    let files: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (&n[..], d.clone())).collect();
    let (literal, requested) = check(&files);
    let expected = [
        "Sample size error",
        "Incorrect sample start/size count",
        "Error reading meta data",
        "\"QuickTime:SampleDuration\"",
    ];
    assert_has(&literal, &expected);
    let expected = [
        "runs off end of mdat",
        "is before start of mdat",
        "\"QuickTime:VideoFrameRate\"",
    ];
    assert_has(&requested, &expected);
}

// The hash of audio in chunks of more than one 64 KB block, of two tracks,
// and of media data after `moov`, whose size isn't known yet.
#[test]
fn audio_hashes_match_perl() {
    let data: Vec<u8> = (0..150_000u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let track = |size: u32, offsets: &[u32]| {
        let count = offsets.len() as u32;
        let tables = [stsz(size, count, &[]), stco(offsets), stsc(&[[1, 1]])];
        trak(b"soun", &UPRIGHT, 0, &tables)
    };
    let first = |track: Vec<u8>| {
        let moov = atom(b"moov", &[header(), track].concat());
        [ftyp(b"isom"), moov, atom(b"mdat", &data)].concat()
    };
    let end = first(track(1, &[0])).len() as u32;
    let (_, requested) = check(&[
        (
            "blocks.mp4",
            movie(b"isom", &data, &[header(), track(140_000, &[MDAT])]),
        ),
        (
            "block.mp4",
            movie(b"isom", &data, &[header(), track(65536, &[MDAT, MDAT + 9])]),
        ),
        (
            "tracks.mp4",
            movie(
                b"isom",
                &data,
                &[header(), track(10, &[MDAT]), track(9, &[MDAT + 10])],
            ),
        ),
        ("inside.mp4", first(track(70_000, &[end - 70_000]))),
        ("past_end.mp4", first(track(70_000, &[end - 66_000]))),
        ("after_end.mp4", first(track(5, &[end + 1, end - 5]))),
    ]);
    assert_has(&requested, &["Error reading soun data"]);
    assert_eq!(requested.matches("File:ImageDataHash").count(), 6);
}

// CTMD records: each type, sizes that are too small or too large, bytes left
// over, and ExifInfo records of each tag.
#[test]
fn timed_metadata_matches_perl() {
    let rational = |a: u32, b: u32| [a.to_le_bytes(), b.to_le_bytes()].concat();
    let exposure = [
        rational(56, 10),
        rational(1, 125),
        400u32.to_le_bytes().into(),
    ]
    .concat();
    let exif = tiff(&[(0x829a, 5, rational(1, 60))]);
    let notes = tiff(&[(7, 2, b"Firmware Version 1.0.0\0".to_vec())]);
    let short = [&11u32.to_le_bytes()[..], &[1, 0], &[0; 8]].concat();
    let long = [&99u32.to_le_bytes()[..], &[1, 0], &[0; 8]].concat();
    let info = |tag, data: &[u8]| record(7, &exif_info(tag, data));
    let both = [exif_info(0x8769, &exif), exif_info(0x927c, &notes)].concat();
    let too_long = [&99u32.to_le_bytes()[..], &0x8769u32.to_le_bytes(), &exif].concat();
    let samples = [
        ("empty", vec![]),
        ("six bytes", vec![1; 6]),
        ("time.x", time_stamp(1)),
        ("unknown", [record(3, &[0xff; 4]), time_stamp(2)].concat()),
        ("focal", record(4, &rational(50, 1))),
        ("focal short", record(4, &[1, 0, 0])),
        ("exposure", record(5, &exposure)),
        ("no data", record(4, &[])),
        ("short record", [time_stamp(3), short].concat()),
        ("long record", [time_stamp(4), long].concat()),
        ("left over", [time_stamp(5), vec![0; 3]].concat()),
        ("info 7", info(0x8769, &exif)),
        ("info 8", record(8, &both)),
        ("info 9", record(9, &both)),
        ("other tag", info(0x1234, &exif)),
        ("tag after", record(7, &[&both[..], &[0; 9]].concat())),
        ("long info", record(7, &too_long)),
        ("not a TIFF", info(0x8769, &[0; 20])),
    ]
    .map(|(name, sample)| (format!("{name}.cr3"), one_ctmd(&sample)));
    let files: Vec<(&str, Vec<u8>)> = samples.iter().map(|(n, d)| (&n[..], d.clone())).collect();
    let (literal, _) = check(&files);
    let expected = [
        "Short CTMD record",
        "Truncated CTMD record",
        "Error parsing Canon CTMD data",
        "\"EXIF:ExposureTime\": \"1/60\"",
        "\"MakerNotes:CanonFirmwareVersion\"",
    ];
    assert_has(&literal, &expected);
    let short = one_ctmd(&record(1, &[0; 9]));
    let why = "CTMD TimeStamp of fewer than 10 bytes (Perl warns)";
    check_unsupported(&[("short.cr3", short, why)]);
}

// Maker notes: in an ExifIFD, where a CR3 shouldn't have them, in the other
// byte order, and with bytes after the TIFF.
#[test]
fn maker_note_boxes_match_perl() {
    let file = |boxes: &[Vec<u8>]| {
        let canon = canon(b"CanonCR3_001/00.09.00/00.00.00", boxes);
        movie(b"crx ", b"", &[canon, header()])
    };
    let make = atom(b"CMT1", &tiff(&[(0x10f, 2, b"Canon\0".to_vec())]));
    let notes = tiff(&[(7, 2, b"Firmware Version 1.0.0\0".to_vec())]);
    let in_exif = tiff(&[(0x927c, 7, notes[8..].to_vec())]);
    let trailer = [&notes[..], b"II\x2a\0\0\0\0\0"].concat();
    let big_endian = b"MM\0\x2a\0\0\0\x08\0\x01\0\x06\0\x02\0\0\0\x04abc\0\0\0\0\0";
    let (literal, _) = check(&[
        (
            "in_exif.cr3",
            file(&[make.clone(), atom(b"CMT2", &in_exif)]),
        ),
        (
            "trailer.cr3",
            file(&[make.clone(), atom(b"CMT3", &trailer)]),
        ),
        (
            "order.cr3",
            file(&[make.clone(), atom(b"CMT3", big_endian)]),
        ),
        ("short.cr3", file(&[make, atom(b"CMT3", b"II\x2a\0")])),
    ]);
    assert_has(
        &literal,
        &["MakerNotes shouldn't exist ExifIFD of CR3 image"],
    );
}

// The maker notes box as a block, when it is asked for.
#[test]
fn requested_maker_notes_match_perl() {
    let notes = tiff(&[(7, 2, b"Firmware Version 1.0.0\0".to_vec())]);
    let trailer = [&notes[..], b"II\x2a\0\0\0\0\0"].concat();
    let scratch = Scratch::new();
    let commands: Vec<Vec<String>> = [&notes, &trailer, &b"II\x2a\0\x08\0\0\0".to_vec()]
        .iter()
        .enumerate()
        .map(|(i, notes)| {
            let canon = canon(b"CanonCR3_001/", &[atom(b"CMT3", notes)]);
            let file = movie(b"crx ", b"", &[canon, header()]);
            let path = scratch.write(&format!("{i}.cr3"), &file);
            let mut command = literal(&path);
            let file = command.pop().expect("file");
            command.extend(["-api", "requesttags=makernotecanon"].map(String::from));
            command.push(file);
            command
        })
        .collect();
    let output = check_commands(&commands);
    assert_has(&output, &["\"MakerNotes:MakerNoteCanon\": \"(Binary data"]);
}

// The scan for GPS data in the media data, which PhotoStructure's `-fast`
// skips: media data of a few bytes, around the 32 KB block size, and over
// 20 MB, where the scan stops.
#[test]
fn media_data_scans_match_perl() {
    let sizes = [0, 1, 11, 12, 13, 100, 0x7fff, 0x8000, 0x8001, 0x8000 * 3];
    let files: Vec<(String, Vec<u8>)> = sizes
        .iter()
        .map(|&n| (format!("{n}.cr3"), crx(&vec![7; n], &[header()])))
        .collect();
    let files: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (&n[..], d.clone())).collect();
    check(&files);
    let gps = |at: usize| {
        let mut data = vec![0; at];
        data.extend(b"\0\0\0\0freeGPS ");
        data.extend([0; 0x8000]);
        data
    };
    let found = "freeGPS or GoPro data in the media data";
    let gopro = b"GP\x06\0\0".to_vec();
    check_unsupported(&[
        ("start.cr3", crx(&gps(0), &[header()]), found),
        ("across.cr3", crx(&gps(0x8000 - 6), &[header()]), found),
        ("gopro.cr3", crx(&gopro, &[header()]), found),
    ]);
    // (past 20 MB nothing is looked at)
    let scratch = Scratch::new();
    let moov = atom(b"moov", &header());
    let size = 24_000_000;
    let path = scratch.write(
        "large.cr3",
        &[ftyp(b"crx "), moov, atom64(b"mdat", size + 16, b"")].concat(),
    );
    let start = std::fs::metadata(&path).expect("file").len();
    let file = OpenOptions::new().write(true).open(&path).expect("open");
    let end = start + size - 40;
    std::os::unix::fs::FileExt::write_all_at(&file, &[&gps(0)[..20], &[0; 20]].concat(), end)
        .expect("write");
    check_commands(&[literal(&path)]);
}

// A `gps ` box without ExtractEmbedded only makes the reader forget the
// sample tables; with it, it leads to freeGPS data.
#[test]
fn gps_boxes() {
    let gps = |n: u32| atom(b"gps ", &be32(&[0x101, n, MDAT, 4, MDAT, 4]));
    check(&[
        ("gps.mp4", movie(b"isom", b"data", &[header(), gps(2)])),
        ("count.mp4", movie(b"isom", b"data", &[header(), gps(9)])),
    ]);
    let cr3 = movie(b"crx ", b"data", &[header(), gps(2)]);
    check_unsupported(&[("gps.cr3", cr3, "'gps ' atom (ProcessFreeGPS)")]);
}
