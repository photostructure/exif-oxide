//! FoundTag and BuildCompositeTags with embedded documents against vendored
//! ExifTool: GPS directories, whose Composite tags have the SubDoc flag, each
//! read as the main document or a numbered one.

use std::process::Command;

use crate::exiftool::{self, get_group_list, get_tag_table, get_value};
use crate::expr::Context;
use crate::perl::Scalar;
use crate::reader::{hget, hkeys, new_data_pt, DirInfo};
use crate::segment_ports_tests::hex;
use crate::sony_tests::{ifd, u32s, Entry};

/// The arguments are pairs: a document number (0 for the main document) and
/// a GPS directory in hexadecimal.
const SCRIPT: &str = r#"
    use strict;
    use Image::ExifTool;
    my $et = Image::ExifTool->new;
    $et->Init();
    Image::ExifTool::SetByteOrder('II');
    my $table = Image::ExifTool::GetTagTable('Image::ExifTool::GPS::Main');
    my $base = 0;
    while (@ARGV) {
        my ($doc, $data) = (shift, pack 'H*', shift);
        $$et{DOC_NUM} = $doc if $doc;
        my %dirInfo = (
            DataPt => \$data, DataLen => length $data, DirName => 'GPS', Base => $base += 1000,
        );
        $et->ProcessDirectory(\%dirInfo, $table);
        delete $$et{DOC_NUM};
    }
    $et->BuildCompositeTags();
    my $order = $$et{FILE_ORDER};
    foreach (sort { $$order{$a} <=> $$order{$b} } keys %{$$et{VALUE}}) {
        my $groups = join ':', $et->GetGroup($_, -1);
        my $val = $et->GetValue($_, 'PrintConv');
        print "$_ [$groups] $val\n";
    }
    print "$$et{DOC_COUNT}: @{[sort keys %{$$et{HAS_DOC}}]}\n";
"#;

fn text(value: &Scalar) -> String {
    String::from_utf8_lossy(&value.to_bytes()).into_owned()
}

fn perl(directories: &[(i64, Vec<u8>)]) -> String {
    let lib = concat!(env!("CARGO_MANIFEST_DIR"), "/../third-party/exiftool/lib");
    let out = Command::new("perl")
        .args(["-I", lib, "-e", SCRIPT])
        .args(
            directories
                .iter()
                .flat_map(|(doc, data)| [doc.to_string(), hex(data)]),
        )
        .output()
        .expect("perl");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    String::from_utf8(out.stdout).expect("UTF-8")
}

/// The same with the ported subs.
fn native(directories: &[(i64, Vec<u8>)]) -> String {
    let mut et = exiftool::new().expect("new");
    exiftool::init(&mut et).expect("Init");
    exiftool::set_byte_order(&mut et, b"II");
    let table = get_tag_table(b"Image::ExifTool::GPS::Main")
        .expect("GetTagTable")
        .expect("GPS::Main");
    let mut base = 0;
    for (doc, data) in directories {
        if *doc != 0 {
            et.set_member(b"DOC_NUM", Scalar::Int(*doc));
        }
        base += 1000;
        let mut dir_info = DirInfo {
            data_pt: Some(new_data_pt(data.clone())),
            data_len: Some(data.len() as i64),
            dir_name: Some(b"GPS".to_vec()),
            base: Some(base),
            ..DirInfo::default()
        };
        exiftool::process_directory(&mut et, &mut dir_info, &table, None).expect("GPS");
        et.delete_member(b"DOC_NUM");
    }
    exiftool::build_composite_tags(&mut et, false).expect("BuildCompositeTags");
    let order = et.member(b"FILE_ORDER");
    let mut keys = hkeys(&et.member(b"VALUE"));
    keys.sort_by_key(|k| hget(&order, k).to_iv());
    let mut out = String::new();
    for key in keys {
        let groups: Vec<String> = get_group_list(&mut et, &key)
            .expect("GetGroup")
            .iter()
            .map(text)
            .collect();
        let val = get_value(&mut et, &key, Some(b"PrintConv"), Context::Scalar).expect("GetValue");
        out.push_str(&format!(
            "{} [{}] {}\n",
            String::from_utf8_lossy(&key),
            groups.join(":"),
            val.first().map(text).unwrap_or_default(), // (`return undef`)
        ));
    }
    let mut docs = hkeys(&et.member(b"HAS_DOC"));
    docs.sort();
    out.push_str(&format!(
        "{}: {}\n",
        text(&et.member(b"DOC_COUNT")),
        String::from_utf8_lossy(&docs.join(&b" "[..])),
    ));
    out
}

/// A position, its altitude and its time.
fn position(degrees: u32) -> Vec<Entry> {
    let text = |s: &str| [s.as_bytes(), b"\0"].concat();
    vec![
        (1, 2, text("S")),
        (2, 5, u32s(&[degrees, 1, 30, 1, 0, 1])),
        (3, 2, text("E")),
        (4, 5, u32s(&[degrees, 1, 15, 1, 0, 1])),
        (5, 1, vec![1]),
        (6, 5, u32s(&[degrees, 2])),
        (7, 5, u32s(&[10, 1, 20, 1, 30, 1])),
        (0x1d, 2, text("2024:05:06")),
    ]
}

/// Read the directories with both, and require the text in the output.
fn check(directories: &[(i64, Vec<Entry>)], expected: &str) {
    let directories: Vec<(i64, Vec<u8>)> = directories
        .iter()
        .map(|(doc, entries)| (*doc, ifd(0, entries)))
        .collect();
    let perl = perl(&directories);
    assert_eq!(native(&directories), perl);
    assert!(perl.contains(expected), "{perl}");
}

// SubDoc Composite tags are made for the main document and each other one,
// from the tags of that document only.
#[test]
fn composite_tags_of_each_document_match_perl() {
    check(
        &[(0, position(10)), (1, position(20)), (2, position(30))],
        "Composite:Location:Doc2:Copy5:::ID-GPS-GPSLatitude] 30 deg 30' 0.00\" S\n",
    );
    check(
        &[(2, position(20))],
        "Composite:Location:Doc2::::ID-GPS-GPSLatitude] 20 deg 30' 0.00\" S\n",
    );
    // the tags one needs, in two documents
    let (refs, values): (Vec<Entry>, Vec<Entry>) =
        position(10).into_iter().partition(|e| e.0 % 2 == 1);
    check(&[(1, refs.clone()), (2, values.clone())], "\n2: 1 2\n");
    check(&[(0, refs), (1, values)], "\n1: 1\n");
}

// A tag of the main document replaces an earlier one from another document,
// and one of a document replaces only the same document's.
#[test]
fn duplicate_tags_across_documents_match_perl() {
    let main_last = "GPSDateStamp [EXIF:GPS:Time:Main:";
    check(&[(1, position(10)), (0, position(20))], main_last);
    check(
        &[(1, position(10)), (1, position(20)), (2, position(30))],
        "GPSDateStamp [EXIF:GPS:Time:Doc1:",
    );
    check(
        &[
            (0, position(10)),
            (1, position(20)),
            (1, position(30)),
            (0, position(40)),
        ],
        main_last,
    );
}
