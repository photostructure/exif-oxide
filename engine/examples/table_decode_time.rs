//! Prints how long decoding the embedded tag tables takes in a fresh process:
//! the first get_tag_table, each package's JSON decode, and the typed check of
//! every tag table. The first lookup also decodes the packages Exif::Main
//! refers to (MakerNotes, JPEG), so their own decode lines show cache hits.
//! Run: cargo run --release -p exif-oxide-engine --example table_decode_time

use std::time::{Duration, Instant};

use exif_oxide_engine::tables;

fn main() {
    let start = Instant::now();
    let first = tables::get_tag_table("Image::ExifTool::Exif::Main")
        .unwrap()
        .unwrap();
    let first_lookup = start.elapsed();
    println!("first get_tag_table({}): {first_lookup:?}", first.name());

    let mut decode = Duration::ZERO;
    for package in tables::embedded_packages() {
        let t = Instant::now();
        tables::exiftool_version(package).unwrap();
        let elapsed = t.elapsed();
        decode += elapsed;
        println!("decode {package}: {elapsed:?}");
    }
    let t = Instant::now();
    let mut n = 0;
    for name in tables::tag_table_names() {
        tables::get_tag_table(name).unwrap().unwrap();
        n += 1;
    }
    let check = t.elapsed();
    println!("typed check of {n} tag tables: {check:?}");
    println!(
        "all slice tables, cold: {:?}",
        first_lookup + decode + check
    );
}
