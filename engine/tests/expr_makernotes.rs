//! The Conditions of MakerNotes.pm's `@MakerNotes::Main` against Perl.
//! GetTagInfo tries them in order, so one the engine can't evaluate stops
//! every maker listed after it.

#[path = "expr/support.rs"]
mod support;

use std::collections::BTreeSet;
use std::path::Path;

use exif_oxide_engine::tables;
use serde_json::{json, Value};
use support::{
    argv_options, check_expr_cases, decode, expr_record, perl_expr_results, replay, ExprCase,
    Outcome,
};

/// Maker notes that select each entry: the entry's Name without
/// "MakerNote", Make, Model, TIFF_TYPE, and the first bytes of the data.
#[rustfmt::skip]
const MAKER_NOTES: &[(&str, &str, &str, &str, &[u8])] = &[
    ("Apple", "Apple", "iPhone 15", "", b"Apple iOS\0\0\x01MM\0\x02"),
    ("Nikon", "NIKON", "E995", "", b"Nikon\0\x02\x10\0\0MM\0\x2a\0\0\0\x08"),
    ("Canon", "Canon", "Canon EOS 20D", "", b"\x05\0\x01\0\x03\0"),
    ("Casio", "CASIO", "QV-3000EX", "", b"\0\x14\0\x01\0\x03"),
    ("Casio2", "CASIO COMPUTER CO.,LTD.", "EX-Z750", "", b"QVC\0\0\0\0\x20"),
    ("DJIInfo", "DJI", "FC7303", "", b"[ae_dbg_info: 1]"),
    ("DJI", "DJI", "FC220", "", b"\x0c\0\x01\0\x02\0"),
    ("FLIR", "FLIR Systems AB", "FLIR T400", "", b"\x05\0\x01\0\x0b\0"),
    ("FujiFilm", "FUJIFILM", "FinePix S5600", "", b"FUJIFILM\x0c\0\0\0"),
    ("GE", "General Imaging Co.", "A1030", "", b"GE\0\0\0\0"),
    ("GE2", "GEDSC IMAGING CORP.", "E1486 TW", "", b"GE\x0c\0\0\0\x16\0\0\0"),
    ("Google", "Google", "Pixel 6", "", b"HDRP\x02abc"),
    ("Hasselblad", "Hasselblad", "CFV-50c", "", b"\x07\0\x01\0"),
    ("HP", "Hewlett-Packard", "hp PhotoSmart 720", "", b"Hewlett-Packard\0"),
    ("HP2", "Hewlett-Packard", "hp PhotoSmart E427", "", b"610\x01\x07"),
    ("HP4", "Hewlett-Packard", "HP Photosmart M627", "", b"IIII\x05\0"),
    ("HP6", "Hewlett-Packard", "HP Photosmart M425", "", b"IIII\x06\0"),
    ("ISL", "SAMSUNG TECHWIN Co.", "GX20", "", b"ISLMAKERNOTE000\0II"),
    ("JVC", "JVC", "GC-FM2", "", b"JVC \x05\0"),
    ("JVCText", "Victor Company of Japan", "GC-QX3", "", b"VER:0100"),
    ("Kodak1a", "EASTMAN KODAK COMPANY", "DC4800", "", b"KDK INFO 1"),
    ("Kodak1b", "EASTMAN KODAK COMPANY", "C360", "", b"KDK0100"),
    ("Kodak2", "Minolta Co., Ltd.", "DiMAGE", "", b"\x01\0\x01\0\0\0\x04\0abcd"),
    ("Kodak2", "HP", "PhotoSmart 618", "", b"\x01\0\0\0\n\0\0\0Eastman Kodak"),
    ("Kodak3", "EASTMAN KODAK COMPANY", "DC240", "", b"\0\0\0\0\0\0\0\0\0\0\0\0\x07\xcf"),
    ("Kodak4", "Eastman Kodak Company", "DC200", "",
        b"0123456789012345678901234567890123456789\nJPG"),
    ("Kodak5", "EASTMAN KODAK COMPANY", "KODAK CX4200", "", b"\0\0\0\0"),
    ("Kodak5", "EASTMAN KODAK COMPANY", "KODAK X", "", b"\0\x3a\x08\0"),
    ("Kodak6a", "EASTMAN KODAK COMPANY", "KODAK DX3215 ZOOM", "", b"\0\0\0\0"),
    ("Kodak6b", "EASTMAN KODAK COMPANY", "KODAK DX3700", "", b"\0\0\0\0"),
    ("Kodak7", "EASTMAN KODAK COMPANY", "C310", "", b"KCGDR41234567 \0"),
    ("Kodak8a", "EASTMAN KODAK COMPANY", "P850", "", b"\0\x10\0\n\0\x03\0\0\0\x01"),
    ("Kodak8b", "JK Imaging Kodak", "AZ251", "", b"MM\0\x2a\0\0\0\x08\0\x10\0\0"),
    ("Kodak8c", "EASTMAN KODAK COMPANY", "M1033", "", b"II\x2a\0\x08\0\0\0\x10\0"),
    ("Kodak9", "BenQ", "DC E1020", "", b"IIII\x02\x00\xff12345678901232007/01/02 03"),
    ("Kodak10", "EASTMAN KODAK COMPANY", "Z1015 IS", "", b"II\x20\0\x01\0"),
    ("Kodak11", "JK Imaging, Ltd.", "KODAK PIXPRO S-1", "", b"II\x2a\0\x08\0\0\0\n\0\0\0"),
    ("Kodak12", "JK Imaging, Ltd.", "KODAK PIXPRO AZ901", "", b"MM\0\x2a\0\0\0\x08\0\0\0\n"),
    ("KodakUnknown", "Kodak", "660", "", b"\xff\xff\xff\xff"),
    ("Kyocera", "KYOCERA", "FC-M400R", "", b"KYOCERA            \0"),
    ("Minolta", "KONICA MINOLTA", "DiMAGE A2", "", b"\x0c\0\0\0\x07\0"),
    ("Minolta2", "Minolta Co., Ltd.", "DiMAGE E323", "", b"MINOL\0\0\0"),
    ("Minolta3", "Konica Minolta Camera, Inc.", "DiMAGE G400", "", b"MLY0abcd"),
    ("Motorola", "Motorola", "XT1068", "", b"MOT\0\0\x01"),
    ("Nikon2", "NIKON", "E950", "", b"Nikon\0\x01\0\x0b\0"),
    ("Nikon3", "NIKON CORPORATION", "NIKON D1", "", b"\0\x20\0\x01"),
    ("Nintendo", "Nintendo", "Nintendo 3DS", "", b"\x01\0\x01\x11"),
    ("Olympus", "SEIKO EPSON CORP.", "CP-800", "", b"EPSON\0\x01\0"),
    ("Olympus2", "OLYMPUS IMAGING CORP.", "E-600", "", b"OLYMPUS\0II\x03\0"),
    ("Olympus3", "OM Digital Solutions", "OM-1", "", b"OM SYSTEM\0\0\0II\x04\0"),
    ("Leica", "LEICA", "DIGILUX 2", "", b"LEICA\0\0\0"),
    ("Leica2", "Leica Camera AG", "M8 Digital Camera", "", b"LEICA\0\0\0"),
    ("Leica3", "Leica Camera AG", "R9 - Digital Back DMR", "", b"\x05\0\x0b\0"),
    ("Leica4", "Leica Camera AG", "M9", "", b"LEICA0\x03\0"),
    ("Leica5", "LEICA CAMERA AG", "LEICA X1", "", b"LEICA\0\x01\0"),
    ("Leica6", "Leica Camera AG", "S2", "", b"\0\0"),
    ("Leica7", "Leica Camera AG", "LEICA M MONOCHROM (Typ 246)", "", b"LEICA\0\x02\xff"),
    ("Leica8", "LEICA CAMERA AG", "LEICA Q (Typ 116)", "", b"LEICA\0\x08\0"),
    ("Leica9", "Leica Camera AG", "LEICA M10", "", b"LEICA\0\x02\0"),
    ("Leica10", "LEICA CAMERA AG", "D-Lux 7", "", b"LEICA CAMERA AG\0"),
    ("Panasonic", "Panasonic", "DMC-LC5", "", b"Panasonic\0\0\0"),
    ("Panasonic2", "Panasonic", "NV-DS65", "", b"MKED\0"),
    ("Panasonic3", "Panasonic", "DC-FT7", "", b"Panasonic\0\0\0"),
    ("Pentax", "PENTAX Corporation", "PENTAX K10D", "", b"AOC\0MM"),
    ("Pentax2", "Asahi Optical Co.,Ltd", "PENTAX Optio 330", "", b"\x10\0\x01\0"),
    ("Pentax3", "Asahi Optical Co.,Ltd.", "PENTAX Optio 430RS", "", b"AOC\0II"),
    ("Pentax4", "PENTAX Corporation", "PENTAX Optio E20", "", b"0100\x01"),
    ("Pentax5", "PENTAX", "PENTAX Q", "", b"PENTAX \0II"),
    ("Pentax6", "PENTAX", "PENTAX Optio S1", "", b"S1\0\0\0\0\0\0\x0c\0\0\0"),
    ("PhaseOne", "Phase One", "P 25", "", b"IIIITwaR"),
    ("PhaseOne", "Leaf", "Aptus", "", b"MMMMRaw\n"),
    ("ReconyxHyperFire", "RECONYX", "HC500", "", b"\x01\xf1\x03\0"),
    ("ReconyxHyperFire", "RECONYX", "HC500", "", b"\x01\xf1\x04\0"),
    ("ReconyxUltraFire", "RECONYX", "XR6", "", b"RECONYXUF\0"),
    ("ReconyxHyperFire2", "RECONYX", "HF2", "", b"RECONYXH2\0"),
    ("ReconyxMicroFire", "RECONYX", "MS7", "", b"RECONYXMF\0"),
    ("ReconyxHyperFire4K", "RECONYX", "HP4K", "", b"RECONYXHF4K\0"),
    ("RicohPentax", "RICOH IMAGING COMPANY, LTD.", "RICOH GR III", "", b"RICOH\0II\x2a\0"),
    ("Ricoh", "RICOH", "Caplio R7", "", b"Ricoh\0\0\0"),
    ("Ricoh2", "RICOH", "HZ15", "", b"MM\0\x2a\0\0\0\x08\0\x10\0\0"),
    ("Ricoh2", "RICOH IMAGING COMPANY, LTD.", "RICOH WG-M1", "", b"\x01\0"),
    ("RicohText", "RICOH", "RDC-5300", "", b"Rv0102"),
    ("Samsung1a", "SAMSUNG TECHWIN", "ES20", "", b"STMN100\n\0\0\0\0"),
    ("Samsung1b", "Samsung Techwin", "D70", "", b"STMN100\0\x01\0\0\0"),
    ("Samsung2", "SAMSUNG", "NX10", "SRW", b"\xff\0"),
    ("Samsung2", "samsung", "SM-G920F", "APP1", b"\x07\0\x01\0\x07\0\x04\0\0\x000100"),
    ("Sanyo", "SANYO Electric Co.,Ltd.", "SR6", "", b"SANYO\0\x01\0"),
    ("SanyoC4", "SANYO Electric Co.,Ltd.", "C4", "", b"SANYO\0\x01\0"),
    ("SanyoPatch", "SANYO Electric Co.,Ltd.", "J1", "", b"SANYO\0\x01\0"),
    ("Sigma", "SIGMA", "SIGMA SD1", "", b"SIGMA\0\0\0\n\x03"),
    ("Sigma", "Sigma", "BF", "", b"\x01\0"),
    ("Sony", "SONY", "DSC-P8", "", b"SONY DSC \0\0\0"),
    ("Sony2", "SONY", "DSC-S650", "", b"SONY PI\0"),
    ("Sony3", "SONY", "DSC-S45", "", b"PREMI\0"),
    ("Sony4", "SONY", "DSC-H200", "", b"SONY PIC\0"),
    ("Sony5", "HASSELBLAD", "HV", "", b"\x20\0\x01\x20"),
    ("SonyEricsson", "Sony Ericsson", "C510", "", b"SEMC MS\0"),
    ("SonySRF", "SONY", "DSC-F828", "", b"\x01\0\x01\0"),
    ("UnknownText", "Acme", "X1", "", b"hello world\r\n\0\0"),
    ("UnknownBinary", "EPSON", "Perfection 4990", "", b"LSI1\0\x01"),
    ("Unknown", "Acer", "CP-8660", "", b"\xff\xd8\xff\xdb"),
];

/// The Name and Condition of each entry of `@MakerNotes::Main`, in order.
fn conditions() -> Vec<(&'static str, Option<&'static str>)> {
    let list = tables::package_var("@Image::ExifTool::MakerNotes::Main")
        .unwrap()
        .unwrap();
    let text = |key: &[u8], entry: &'static tables::PerlData| {
        entry
            .as_hash()
            .unwrap()
            .get(key)
            .map(|v| v.as_str().unwrap().to_str().unwrap())
    };
    list.as_array()
        .unwrap()
        .iter()
        .map(|entry| (text(b"Name", entry).unwrap(), text(b"Condition", entry)))
        .collect()
}

fn case(text: &'static str, make: Value, header: &[u8], count: Value, runs: bool) -> ExprCase {
    let hex: String = header.iter().map(|b| format!("{b:02x}")).collect();
    ExprCase {
        kind: "Condition",
        sub: "Image::ExifTool::GetTagInfo",
        text,
        vars: json!({
            "$valPt": {"scalar_ref": {"bytes": hex}},
            "$format": "undef",
            "$count": count,
        }),
        members: json!({"Make": make, "Model": "", "TIFF_TYPE": ""}),
        runs,
    }
}

#[test]
fn every_maker_note_condition_matches_perl() {
    let conditions = conditions();
    let mut cases = Vec::new();
    for (_, make, model, tiff_type, header) in MAKER_NOTES {
        let count = json!({"iv": header.len().to_string()});
        for text in conditions.iter().filter_map(|(_, text)| *text) {
            let mut c = case(text, json!(make), header, count.clone(), true);
            c.members["Model"] = json!(model);
            c.members["TIFF_TYPE"] = json!(tiff_type);
            cases.push(c);
        }
    }
    let perl = perl_expr_results(&cases);
    let options = argv_options();
    let mut answers = cases.iter().zip(&perl);
    let mut selected = BTreeSet::new();
    for (name, make, model, ..) in MAKER_NOTES {
        let mut first = None;
        for (entry, text) in &conditions {
            let applies = text.is_none() || {
                let (c, p) = answers.next().unwrap();
                let outcome = replay(&expr_record(c, p), Path::new("/nonexistent"), &options);
                assert_eq!(
                    outcome,
                    Outcome::Pass,
                    "{entry} for {make} {model}; Perl: {p}"
                );
                decode(&p["result"], Path::new("/nonexistent"))
                    .unwrap()
                    .is_true()
            };
            if applies && first.is_none() {
                first = Some(*entry);
            }
        }
        assert_eq!(first.unwrap(), format!("MakerNote{name}"), "{make} {model}");
        selected.insert(first.unwrap());
    }
    let names: BTreeSet<&str> = conditions.iter().map(|(name, _)| *name).collect();
    assert_eq!(selected, names);
}

// The branches of the two hand-ported Conditions the headers above don't
// reach: an undefined count, a Sigma note without a version, no Make, and a
// Phase One block large enough to call OverrideFileType, which isn't ported.
#[test]
fn phase_one_and_sigma_conditions_match_perl() {
    let conditions = conditions();
    let text = |name: &str| {
        let entry = conditions.iter().find(|(n, _)| *n == name).unwrap();
        entry.1.unwrap()
    };
    let (phase_one, sigma) = (text("MakerNotePhaseOne"), text("MakerNoteSigma"));
    let count = |n: i64| json!({"iv": n.to_string()});
    let cases = [
        case(phase_one, json!("Leaf"), b"IIIITwaR", json!(null), true),
        case(phase_one, json!("Leaf"), b"IIII\nwaR", count(1000000), true),
        case(phase_one, json!("Leaf"), b"IIIITwaR", count(1000001), false),
        case(phase_one, json!("Leaf"), b"MMMMRaw", count(1000001), true),
        case(sigma, json!("Foveon"), b"SIGMA\0\0\0\n\n", count(10), true),
        case(sigma, json!("SIGMA"), b"SIGMA\0\0\0\n", count(9), true),
        case(sigma, json!(null), b"SIGMA\0\0\0\n\x03", count(10), true),
    ];
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
