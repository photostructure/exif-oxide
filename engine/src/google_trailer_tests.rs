//! ProcessGoogle against vendored ExifTool: JPEGs built here with a Container
//! in XMP and data after the EOI, read by both sides.

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::replay::tests::repo;
use crate::samsung_tests::trailer;
use crate::xmp_tests::jpeg_with_xmp;

/// A JPEG whose XMP has these elements in Google's two Container namespaces,
/// then `after`.
fn google(elements: &str, after: &[u8]) -> Vec<u8> {
    let jpeg = jpeg_with_xmp(
        "xmlns:Container='http://ns.google.com/photos/1.0/container/' \
         xmlns:Item='http://ns.google.com/photos/1.0/container/item/' \
         xmlns:Device='http://ns.google.com/photos/dd/1.0/device/' \
         xmlns:DContainer='http://ns.google.com/photos/dd/1.0/container/' \
         xmlns:DItem='http://ns.google.com/photos/dd/1.0/item/'",
        elements,
        &[],
        &[],
    );
    [&jpeg, after].concat()
}

// With -struct, ExifTool finds no Google trailer: neither the images and
// videos that the Container of a photo or of a Google Device lists, nor after
// it has read the Samsung trailer that follows them. One Item, and none.
#[test]
fn google_trailers_read_like_perl() {
    let photo = |items: &[&str]| {
        let item = |item: &&str| {
            format!("<rdf:li rdf:parseType='Resource'><Container:Item {item}/></rdf:li>")
        };
        let items: String = items.iter().map(item).collect();
        format!("<Container:Directory><rdf:Seq>{items}</rdf:Seq></Container:Directory>")
    };
    let primary = "Item:Mime='image/jpeg' Item:Semantic='Primary' Item:Padding='0'";
    let gain_map = "Item:Mime='image/jpeg' Item:Semantic='GainMap' Item:Length='20'";
    let motion = "Item:Mime='video/mp4' Item:Semantic='MotionPhoto' Item:Length='20'";
    let device = "<Device:Container rdf:parseType='Resource'><DContainer:Directory><rdf:Seq>\
         <rdf:li rdf:parseType='Resource'><DContainer:Item DItem:Mime='image/jpeg' \
         DItem:DataURI='primary_image' DItem:Length='0'/></rdf:li>\
         <rdf:li rdf:parseType='Resource'><DContainer:Item DItem:Mime='image/jpeg' \
         DItem:DataURI='android/depthmap' DItem:Length='20'/></rdf:li>\
         </rdf:Seq></DContainer:Directory></Device:Container>";
    let image = b"\xff\xd8\xff\xe0jjjjjjjjjjjjjjjj";
    let video = b"\0\0\0\x18ftypmp42mmmmmmmm";
    let samsung = trailer(&[(0x0aa1, "MCC_Data", b"310")]);
    let both = [&image[..], video].concat();
    let semantic = "\"Semantic\": \"GainMap\"";
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (name, data, expected) in [
        ("one", google(&photo(&[primary, gain_map]), image), semantic),
        (
            "two",
            google(&photo(&[primary, gain_map, motion]), &both),
            "\"Semantic\": \"MotionPhoto\"",
        ),
        (
            "device",
            google(device, image),
            "\"DataURI\": \"android/depthmap\"",
        ),
        (
            "Samsung after it",
            google(
                &photo(&[primary, gain_map]),
                &[&image[..], &samsung].concat(),
            ),
            "\"MakerNotes:MCCData\"",
        ),
        ("one item", google(&photo(&[gain_map]), image), semantic),
        (
            "no trailer",
            google(&photo(&[primary, gain_map]), b""),
            semantic,
        ),
        ("no Container", google("", image), "\"File:FileType\""),
    ] {
        let file = dir.write(&format!("{}.jpg", name.replace(' ', "_")), &data);
        let out = check_session(std::slice::from_ref(&file), "-all");
        assert!(out.contains(expected), "{name}: {out}");
        assert!(!out.contains("\"Trailer:"), "{name}: {out}");
        files.push(file);
    }
    check_session(&files, "-all");

    // PhotoStructure's command finds none either: with its -fast, ProcessJPEG
    // doesn't look for trailers, and without it ProcessGoogle finds none
    let requests = repo().join("tools/milestone1/requests.json");
    let requests = std::fs::read(requests).expect("requests.json");
    let requests: serde_json::Value = serde_json::from_slice(&requests).expect("JSON");
    let argv = requests["photostructure_argv"].as_array().expect("argv");
    let argv: Vec<&str> = argv.iter().map(|a| a.as_str().expect("text")).collect();
    assert!(argv.contains(&"-fast"), "{argv:?}");
    for left_out in ["", "-fast"] {
        let commands: Vec<Vec<String>> = files
            .iter()
            .map(|file| {
                let file = file.to_str().expect("path");
                let args = argv.iter().filter(|a| **a != left_out);
                args.map(|a| a.replace("{file}", file)).collect()
            })
            .collect();
        let out = check_commands(&commands);
        assert!(out.contains(semantic), "{out}");
        assert!(!out.contains("\"Trailer:"), "{out}");
    }

    // the files do have trailers: ExifTool reads them without -struct
    let perl = std::process::Command::new("perl")
        .arg(repo().join("third-party/exiftool/exiftool"))
        .args(["-j", "-G", "-all"])
        .args(&files)
        .output()
        .expect("perl");
    let perl = String::from_utf8_lossy(&perl.stdout);
    for (tag, count) in [
        ("\"Trailer:GainMapImage\"", 3),
        ("\"Trailer:MotionPhotoVideo\"", 1),
        ("\"Trailer:DepthMapImage\"", 1),
    ] {
        assert_eq!(perl.matches(tag).count(), count, "{tag}: {perl}");
    }
}
