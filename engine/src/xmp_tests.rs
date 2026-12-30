//! XMP against vendored ExifTool: whole JPEGs built here with an XMP segment,
//! read by both sides (`check_session`).

use crate::exif_tests::{jpeg_with_exif, Entry};
use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::replay::tests::repo;
use crate::trace_check::tests::check_file;

/// A JPEG with an XMP segment, whose one rdf:Description has `attributes` and
/// `elements`, then a little-endian Exif segment with IFD0 `ifd0` and ExifIFD
/// `exif`.
pub(crate) fn jpeg_with_xmp(
    attributes: &str,
    elements: &str,
    ifd0: &[Entry],
    exif: &[Entry],
) -> Vec<u8> {
    let xmp = format!(
        "http://ns.adobe.com/xap/1.0/\0<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?>\n\
         <x:xmpmeta xmlns:x='adobe:ns:meta/'>\n\
         <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\n\
         <rdf:Description rdf:about='' {attributes}>{elements}</rdf:Description>\n\
         </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end='w'?>"
    );
    let jpeg = jpeg_with_exif("II", ifd0, &[(0x8769, exif)]);
    let len = (2 + xmp.len() as u16).to_be_bytes();
    [&jpeg[..2], b"\xff\xe1", &len, xmp.as_bytes(), &jpeg[2..]].concat()
}

// The crd table, which Init_crd fills with the crs tags: simple tags, a
// structure, a list, and one that has its own name.
#[test]
fn camera_raw_defaults_read_like_perl() {
    let dir = Scratch::new();
    let elements = "<crd:ToneCurve><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>255, 255</rdf:li>\
         </rdf:Seq></crd:ToneCurve>\
         <crd:Look rdf:parseType='Resource'><crd:Name>Adobe Color</crd:Name>\
         <crd:Amount>1.000000</crd:Amount></crd:Look>";
    let mut files = Vec::new();
    for (name, both) in [("crd", ""), ("both", "crs:Tint='+7' crs:Version='11.0'")] {
        let attributes = format!(
            "xmlns:crd='http://ns.adobe.com/camera-raw-defaults/1.0/' \
             xmlns:crs='http://ns.adobe.com/camera-raw-settings/1.0/' \
             crd:Version='13.2' crd:Tint='-3' crd:Exposure2012='+0.50' crd:HasSettings='True' \
             crd:NoSuchTag='1' {both}"
        );
        let jpeg = jpeg_with_xmp(&attributes, elements, &[], &[]);
        files.push(dir.write(&format!("{name}.jpg"), &jpeg));
        check_file(&files[files.len() - 1]);
    }
    let out = check_session(&files, "-all");
    assert!(out.contains("\"XMP:Exposure2012\""), "{out}");
}

// Microsoft.pm's XMP tables: Photo 1.0, with and without the slash that some
// software ends its URI with; the 1.1 panorama tags under the prefix that
// Microsoft writes; and the 1.2 face regions. Then Exif's StitchInfo, whose
// table is in the same module.
#[test]
fn microsoft_tags_read_like_perl() {
    let dir = Scratch::new();
    let photo = |uri: &str| {
        format!(
            "xmlns:MicrosoftPhoto='{uri}' MicrosoftPhoto:Rating='75' \
             MicrosoftPhoto:LensModel='50mm' \
             MicrosoftPhoto:DateAcquired='2010-03-04T05:06:07.123Z'"
        )
    };
    let keywords = "<MicrosoftPhoto:LastKeywordXMP><rdf:Bag><rdf:li>a</rdf:li>\
         <rdf:li>b</rdf:li></rdf:Bag></MicrosoftPhoto:LastKeywordXMP>";
    let regions = "<MP:RegionInfo rdf:parseType='Resource'>\
         <MPRI:DateRegionsValid>2010-03-04T05:06:07Z</MPRI:DateRegionsValid>\
         <MPRI:Regions><rdf:Bag>\
         <rdf:li MPReg:Rectangle='0.1, 0.2, 0.3, 0.4' MPReg:PersonDisplayName='A'/>\
         <rdf:li MPReg:Rectangle='0.5, 0.6, 0.1, 0.1' MPReg:PersonLiveIdCID='7'/>\
         </rdf:Bag></MPRI:Regions></MP:RegionInfo>";
    let stitch: Vec<u8> = [
        2u32.to_le_bytes(),
        4u32.to_le_bytes(),
        257u32.to_le_bytes(),
        (-0.5f32).to_le_bytes(),
        0.5f32.to_le_bytes(),
        (-0.25f32).to_le_bytes(),
        0.25f32.to_le_bytes(),
    ]
    .concat();
    let ifd0: [Entry; 1] = [(0x4748, 7, 28, &stitch)];
    let mut files = Vec::new();
    for (name, attributes, elements, ifd0) in [
        (
            "photo",
            photo("http://ns.microsoft.com/photo/1.0"),
            keywords,
            &[][..],
        ),
        (
            "slash",
            photo("http://ns.microsoft.com/photo/1.0/"),
            keywords,
            &[],
        ),
        (
            "panorama",
            "xmlns:prefix0='http://ns.microsoft.com/photo/1.1' \
             prefix0:PanoramicStitchCameraMotion='3DRotation' \
             prefix0:PanoramicStitchMapType='Horizontal-Spherical' \
             prefix0:PanoramicStitchPhi0='-0.25' prefix0:WhiteBalance0='1.5'"
                .into(),
            "",
            &[],
        ),
        (
            "regions",
            "xmlns:MP='http://ns.microsoft.com/photo/1.2/' \
             xmlns:MPRI='http://ns.microsoft.com/photo/1.2/t/RegionInfo#' \
             xmlns:MPReg='http://ns.microsoft.com/photo/1.2/t/Region#'"
                .into(),
            regions,
            &[],
        ),
        ("stitch", String::new(), "", &ifd0[..]),
    ] {
        let jpeg = jpeg_with_xmp(&attributes, elements, ifd0, &[]);
        let file = dir.write(&format!("{name}.jpg"), &jpeg);
        check_file(&file);
        files.push(file);
    }
    let out = check_session(&files, "-all");
    for tag in [
        "XMP:RatingPercent",
        "XMP:RegionInfoMP",
        "XMP:PanoramicStitchMapType",
        "MakerNotes:PanoramicStitchMapType",
    ] {
        assert!(out.contains(tag), "{tag}: {out}");
    }
}

// Google.pm's XMP tables: simple tags, dates, base64 data, and the structures
// of the Container and Device namespaces.
#[test]
fn google_tags_read_like_perl() {
    let dir = Scratch::new();
    let photos = |names: &[(&str, &str)]| -> String {
        names
            .iter()
            .map(|(ns, path)| format!("xmlns:{ns}='http://ns.google.com/photos/{path}/' "))
            .collect()
    };
    let pose = "<Pose:PositionX>1.5</Pose:PositionX><Pose:RotationW>-0.5</Pose:RotationW>\
         <Pose:Timestamp>1500000000123</Pose:Timestamp>";
    let device = format!(
        "<Device:Profiles><rdf:Seq><rdf:li rdf:parseType='Resource'>\
         <Device:Profile rdf:parseType='Resource'><Profile:Type>DepthPhoto</Profile:Type>\
         <Profile:CameraIndices><rdf:Seq><rdf:li>0</rdf:li><rdf:li>1</rdf:li></rdf:Seq>\
         </Profile:CameraIndices></Device:Profile></rdf:li></rdf:Seq></Device:Profiles>\
         <Device:Cameras><rdf:Seq><rdf:li rdf:parseType='Resource'>\
         <Device:Camera rdf:parseType='Resource'>\
         <Camera:DepthMap rdf:parseType='Resource'><DepthMap:Near>0.3</DepthMap:Near>\
         <DepthMap:Format>RangeInverse</DepthMap:Format></Camera:DepthMap>\
         <Camera:Pose rdf:parseType='Resource'>{pose}</Camera:Pose>\
         </Device:Camera></rdf:li></rdf:Seq></Device:Cameras>\
         <Device:Pose rdf:parseType='Resource'>{pose}</Device:Pose>\
         <Device:EarthPos rdf:parseType='Resource'><EarthPose:Latitude>-12.5</EarthPose:Latitude>\
         <EarthPose:Longitude>7.25</EarthPose:Longitude><EarthPose:Altitude>40</EarthPose:Altitude>\
         <EarthPose:Timestamp>0</EarthPose:Timestamp></Device:EarthPos>\
         <Device:VendorInfo rdf:parseType='Resource'><VendorInfo:Model>M</VendorInfo:Model>\
         </Device:VendorInfo>"
    );
    // (without Mime, which makes ExifTool look for a trailer)
    let item = |semantic: &str| {
        format!(
            "<rdf:li rdf:parseType='Resource'><Container:Item \
             Item:Semantic='{semantic}' Item:Length='0' Item:Padding='0'/></rdf:li>"
        )
    };
    let directory = format!(
        "<Container:Directory><rdf:Seq>{}{}</rdf:Seq></Container:Directory>",
        item("Primary"),
        item("MotionPhoto"),
    );
    let device_directory = "<Device:Container rdf:parseType='Resource'>\
         <Container:Directory><rdf:Seq><rdf:li rdf:parseType='Resource'>\
         <Container:Item Item:Length='5' Item:DataURI='primary_image'/>\
         </rdf:li></rdf:Seq></Container:Directory></Device:Container>";
    let data = "QUJDREVGRw==";
    let cases = [
        (
            "camera",
            photos(&[("GCamera", "1.0/camera"), ("GCreations", "1.0/creations")])
                + "GCamera:BurstID='b' GCamera:MotionPhoto='1' GCamera:MicroVideoOffset='1234' \
                   GCamera:MotionPhotoPresentationTimestampUs='-1' GCreations:Type='t' \
                   GCreations:CameraBurstID='c'",
            "<GCamera:SpecialTypeID><rdf:Bag><rdf:li>one</rdf:li><rdf:li>two</rdf:li></rdf:Bag>\
             </GCamera:SpecialTypeID>"
                .to_owned(),
            "\"XMP:SpecialTypeID\": [\"one\",\"two\"]",
        ),
        (
            "panorama",
            photos(&[("GPano", "1.0/panorama")])
                + "GPano:UsePanoramaViewer='True' GPano:PoseHeadingDegrees='12.5' \
                   GPano:ProjectionType='equirectangular' GPano:SourcePhotosCount='7' \
                   GPano:FirstPhotoDate='2012-11-07T21:03:13.465Z' \
                   GPano:FullPanoWidthPixels='4000'",
            String::new(),
            "\"XMP:FirstPhotoDate\": \"2012:11:07 21:03:13.465Z\"",
        ),
        (
            "depth",
            photos(&[
                ("GDepth", "1.0/depthmap"),
                ("GImage", "1.0/image"),
                ("GAudio", "1.0/audio"),
                ("GFocus", "1.0/focus"),
            ]) + &format!(
                "GDepth:Format='RangeLinear' GDepth:Near='1' GDepth:Far='2.5' \
                 GDepth:Mime='image/png' GDepth:Data='{data}' GDepth:Confidence='QQ' \
                 GDepth:MeasureType='Other' GImage:Mime='image/jpeg' GImage:Data='{data}' \
                 GAudio:Mime='audio/mp4a-latm' GAudio:Data='' GFocus:BlurAtInfinity='0.01'"
            ),
            String::new(),
            "\"XMP:DepthImage\": \"(Binary data 7 bytes",
        ),
        (
            "spherical",
            "xmlns:GSpherical='http://ns.google.com/videos/1.0/spherical/' \
             GSpherical:Spherical='true' GSpherical:StitchingSoftware='s' \
             GSpherical:Timestamp='1400454971'"
                .into(),
            String::new(),
            "\"XMP:TimeStamp\": \"2014:",
        ),
        (
            "container",
            photos(&[
                ("Container", "1.0/container"),
                ("Item", "1.0/container/item"),
            ]),
            directory,
            "\"XMP:ContainerDirectory\": [{",
        ),
        (
            "device",
            photos(&[
                ("Device", "dd/1.0/device"),
                ("Profile", "dd/1.0/profile"),
                ("Camera", "dd/1.0/camera"),
                ("DepthMap", "dd/1.0/depthmap"),
                ("Pose", "dd/1.0/pose"),
                ("EarthPose", "dd/1.0/earthpose"),
                ("VendorInfo", "dd/1.0/vendorinfo"),
            ]),
            device,
            "\"Timestamp\": \"2017:07:1",
        ),
        (
            "device container",
            photos(&[
                ("Device", "dd/1.0/device"),
                ("Container", "dd/1.0/container"),
                ("Item", "dd/1.0/item"),
            ]),
            device_directory.into(),
            "\"DataURI\": \"primary_image\"",
        ),
    ];
    let mut files = Vec::new();
    for (name, attributes, elements, _) in &cases {
        let jpeg = jpeg_with_xmp(attributes, elements, &[], &[]);
        let file = dir.write(&format!("{name}.jpg"), &jpeg);
        check_file(&file);
        files.push(file);
    }
    let out = check_session(&files, "-all");
    for (name, _, _, expected) in &cases {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// The HDR+ maker notes, which are encrypted and compressed, aren't read. The
// cause names each.
#[test]
fn google_hdrp_notes_are_unsupported() {
    let dir = Scratch::new();
    for (name, table) in [
        ("hdrp_makernote", "HDRPMakerNote"),
        ("HdrPlusMakernote", "HDRPlusMakerNote"),
        ("shot_log_data", "ShotLogData"),
        ("PortraitRequest", "HDRPMakerNote"),
    ] {
        let attributes = format!(
            "xmlns:GCamera='http://ns.google.com/photos/1.0/camera/' GCamera:{name}='SERSUAM='"
        );
        let jpeg = jpeg_with_xmp(&attributes, "", &[], &[]);
        let cause = unsupported_cause(&dir.write(&format!("{name}.jpg"), &jpeg));
        let expected = format!("HDR+ data (Image::ExifTool::Google::{table})");
        assert_eq!(cause, expected);
    }
}

// MWG.pm's XMP tables: face regions with their areas, usages and extensions,
// keywords nested past the six levels the table names, and collections. Then
// files with Artist, IPTC, XMP and Photoshop data in the same session: loading
// MWG.pm for its tables adds no Composite tags, doesn't set $strict, and
// leaves EXIF:Artist a single value.
#[test]
fn mwg_tags_read_like_perl() {
    let dir = Scratch::new();
    let namespaces = "xmlns:mwg-rs='http://www.metadataworkinggroup.com/schemas/regions/' \
         xmlns:mwg-kw='http://www.metadataworkinggroup.com/schemas/keywords/' \
         xmlns:mwg-coll='http://www.metadataworkinggroup.com/schemas/collections/' \
         xmlns:stArea='http://ns.adobe.com/xmp/sType/Area#' \
         xmlns:stDim='http://ns.adobe.com/xap/1.0/sType/Dimensions#' \
         xmlns:dc='http://purl.org/dc/elements/1.1/' \
         xmlns:xmpMM='http://ns.adobe.com/xap/1.0/mm/' \
         xmlns:stRef='http://ns.adobe.com/xap/1.0/sType/ResourceRef#' \
         xmlns:apple-fi='http://ns.apple.com/faceinfo/1.0/' \
         xmlns:no-such='http://example.com/no-such/' \
         xmlns:rdfs='http://www.w3.org/2000/01/rdf-schema#'";
    let regions = "<mwg-rs:Regions rdf:parseType='Resource'>\
         <mwg-rs:AppliedToDimensions stDim:w='4032' stDim:h='3024' stDim:unit='pixel'/>\
         <mwg-rs:RegionList><rdf:Bag>\
         <rdf:li><rdf:Description mwg-rs:Type='Face' mwg-rs:Name='A' mwg-rs:Rotation='0.5'>\
         <mwg-rs:Area stArea:x='0.5' stArea:y='0.4' stArea:w='0.1' stArea:h='0.2' \
         stArea:unit='normalized'/></rdf:Description></rdf:li>\
         <rdf:li rdf:parseType='Resource'><mwg-rs:Type>Focus</mwg-rs:Type>\
         <mwg-rs:FocusUsage>EvaluatedNotUsed</mwg-rs:FocusUsage>\
         <mwg-rs:Description>d</mwg-rs:Description>\
         <mwg-rs:Extensions rdf:parseType='Resource'><dc:format>f</dc:format>\
         <dc:creator><rdf:Seq><rdf:li>c1</rdf:li><rdf:li>c2</rdf:li></rdf:Seq></dc:creator>\
         <dc:title><rdf:Alt><rdf:li xml:lang='x-default'>t</rdf:li></rdf:Alt></dc:title>\
         <xmpMM:DerivedFrom rdf:parseType='Resource'>\
         <stRef:documentID>id</stRef:documentID></xmpMM:DerivedFrom>\
         <apple-fi:AngleInfoYaw>90</apple-fi:AngleInfoYaw>\
         <apple-fi:NoSuchTag>n</apple-fi:NoSuchTag><no-such:Tag>u</no-such:Tag>\
         <mwg-rs:Own>o</mwg-rs:Own></mwg-rs:Extensions></rdf:li>\
         <rdf:li rdf:parseType='Resource'><mwg-rs:Type>Pet</mwg-rs:Type>\
         <mwg-rs:Extensions rdf:parseType='Resource'>\
         <apple-fi:AngleInfoYaw>270</apple-fi:AngleInfoYaw><dc:format>f2</dc:format>\
         </mwg-rs:Extensions></rdf:li>\
         <rdf:li rdf:parseType='Resource'><mwg-rs:Type>NoSuchType</mwg-rs:Type>\
         <rdfs:seeAlso rdf:resource='http://example.com/'/></rdf:li>\
         </rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>";
    let mut hierarchy = String::new();
    for level in (1..=7).rev() {
        let children = if hierarchy.is_empty() {
            String::new()
        } else {
            format!("<mwg-kw:Children><rdf:Bag>{hierarchy}</rdf:Bag></mwg-kw:Children>")
        };
        hierarchy = format!(
            "<rdf:li rdf:parseType='Resource'><mwg-kw:Keyword>k{level}</mwg-kw:Keyword>\
             <mwg-kw:Applied>True</mwg-kw:Applied>{children}</rdf:li>"
        );
    }
    let keywords = format!(
        "<mwg-kw:Keywords rdf:parseType='Resource'><mwg-kw:Hierarchy><rdf:Bag>{hierarchy}\
         </rdf:Bag></mwg-kw:Hierarchy></mwg-kw:Keywords>"
    );
    let collections = "<mwg-coll:Collections><rdf:Bag>\
         <rdf:li mwg-coll:CollectionName='c' mwg-coll:CollectionURI='u'/>\
         </rdf:Bag></mwg-coll:Collections>";
    let artist: [Entry; 1] = [(0x13b, 2, 9, b"one; two\0")];
    let mut files = Vec::new();
    for (name, elements) in [
        ("regions", regions),
        ("keywords", &keywords),
        ("collections", collections),
        ("artist", ""),
    ] {
        let jpeg = jpeg_with_xmp(namespaces, elements, &artist, &[]);
        let file = dir.write(&format!("{name}.jpg"), &jpeg);
        check_file(&file);
        files.push(file);
    }
    for name in ["MWG.jpg", "IPTC.jpg", "XMP.jpg", "Writer.jpg"] {
        files.push(repo().join("third-party/exiftool/t/images").join(name));
    }
    let out = check_session(&files, "-all");
    for expected in [
        "\"FocusUsage\": \"Evaluated, Not Used\"",
        "\"Type\": \"Unknown (NoSuchType)\"",
        "\"Keyword\": \"k7\"",
        "\"CollectionURI\": \"u\"",
        "\"EXIF:Artist\": \"one; two\"",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

/// An extended XMP segment, marker and length included: the chunk `data` at
/// `offset` of `size` bytes with a GUID.
pub(crate) fn extended_xmp(guid: &str, size: u32, offset: u32, data: &[u8]) -> Vec<u8> {
    let body = [
        b"http://ns.adobe.com/xmp/extension/\0",
        guid.as_bytes(),
        &size.to_be_bytes(),
        &offset.to_be_bytes(),
        data,
    ]
    .concat();
    let len = (2 + body.len() as u16).to_be_bytes();
    [b"\xff\xe1", &len[..], &body].concat()
}

// Extended XMP in chunks: in and out of order, missing, repeated and
// overlapping ones, sizes that don't match the data, GUIDs that the main XMP
// doesn't name, and each value of the ExtendedXMP option. Then ExifTool's own
// test image.
#[test]
fn extended_xmp_reads_like_perl() {
    let dir = Scratch::new();
    let (one, two) = ("0123456789ABCDEF0123456789ABCDEF", "F".repeat(32));
    let two = two.as_str();
    let xmp = |tag: &str| {
        format!(
            "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
             xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
             rdf:about='' xmlns:GDepth='http://ns.google.com/photos/1.0/depthmap/' \
             xmlns:dc='http://purl.org/dc/elements/1.1/' dc:format='{tag}' \
             GDepth:Data='QUJDREVGRw=='><dc:subject><rdf:Bag><rdf:li>{tag}</rdf:li></rdf:Bag>\
             </dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"
        )
        .into_bytes()
    };
    let (first, other) = (xmp("first"), xmp("other"));
    let size = first.len() as u32;
    let at = |from: u32, to: u32| &first[from as usize..to as usize];
    let chunk = |from: u32, to: u32| extended_xmp(one, size, from, at(from, to));
    let whole = chunk(0, size);
    let second = extended_xmp(two, other.len() as u32, 0, &other);
    let sized = |size: u32, offset: u32| extended_xmp(one, size, offset, &first);
    let named = |guid: &str| format!("xmpNote:HasExtendedXMP='{guid}'");
    let (good, wrong) = (named(one), named(two));
    let standard = "standard extended XMP (GUID";
    // (name, main XMP, segments, options, expected text)
    type Case<'a> = (&'a str, &'a str, Vec<Vec<u8>>, &'a [&'a str], &'a str);
    let cases: Vec<Case> = vec![
        (
            "in order",
            &good,
            vec![chunk(0, 90), chunk(90, size)],
            &[],
            "\"first\"",
        ),
        (
            "out of order",
            &good,
            vec![chunk(200, size), chunk(0, 90), chunk(90, 200)],
            &[],
            "\"first\"",
        ),
        (
            "missing",
            &good,
            vec![chunk(0, 90), chunk(100, size)],
            &[],
            "Incomplete extended XMP",
        ),
        (
            "no start",
            &good,
            vec![chunk(90, size)],
            &[],
            "Incomplete extended XMP",
        ),
        (
            "repeated",
            &good,
            vec![whole.clone(), whole.clone()],
            &[],
            "\"first\"",
        ),
        (
            "overlapping",
            &good,
            vec![chunk(0, 90), chunk(80, size)],
            &[],
            "Incomplete extended XMP",
        ),
        (
            "overlap unused",
            &good,
            vec![chunk(0, 90), chunk(80, 95), chunk(90, size)],
            &[],
            "\"first\"",
        ),
        (
            "replaced",
            &good,
            vec![chunk(0, 90), chunk(0, 80), chunk(90, size)],
            &[],
            "Incomplete",
        ),
        (
            "size too large",
            &good,
            vec![sized(size + 1, 0)],
            &[],
            "Incomplete extended XMP",
        ),
        (
            "size too small",
            &good,
            vec![sized(size - 1, 0)],
            &[],
            "Incomplete extended XMP",
        ),
        (
            "huge size",
            &good,
            vec![sized(u32::MAX, 0)],
            &[],
            "Incomplete extended XMP",
        ),
        (
            "huge offset",
            &good,
            vec![whole.clone(), sized(size, u32::MAX)],
            &[],
            "\"first\"",
        ),
        (
            "size zero",
            &good,
            vec![sized(0, 0)],
            &[],
            "XMP:HasExtendedXMP",
        ),
        (
            "sizes differ",
            &good,
            vec![sized(7, 0), whole.clone()],
            &[],
            "Inconsistent extended XMP size",
        ),
        (
            "bad GUID",
            &good,
            vec![extended_xmp(&"-".repeat(32), size, 0, &first)],
            &[],
            "Invalid extended XMP GUID",
        ),
        (
            "no data",
            &good,
            vec![extended_xmp(one, size, 0, b"")],
            &[],
            "Invalid extended XMP segment",
        ),
        (
            "one byte",
            &good,
            vec![extended_xmp(one, 1, 0, b"<")],
            &[],
            "XMP:HasExtendedXMP",
        ),
        (
            "not named",
            "",
            vec![whole.clone()],
            &[],
            "Ignored non-standard extended XMP",
        ),
        (
            "other named",
            &wrong,
            vec![whole.clone()],
            &[],
            "Ignored non-standard extended XMP",
        ),
        (
            "two",
            &good,
            vec![second.clone(), whole.clone()],
            &[],
            "Ignored non-standard extended XMP",
        ),
        (
            "two again",
            &good,
            vec![second.clone(), whole.clone()],
            &["-api", "ExtendedXMP=2"],
            "Reading non-standard",
        ),
        (
            "two undef",
            &good,
            vec![second.clone(), whole.clone()],
            &["-api", "ExtendedXMP="],
            "Ignored standard",
        ),
        (
            "off",
            &good,
            vec![whole.clone()],
            &["-api", "ExtendedXMP=0"],
            "Ignored standard",
        ),
        (
            "by GUID",
            &good,
            vec![second.clone(), whole.clone()],
            &["-api", "extendedxmp=FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"],
            standard,
        ),
        ("fast", &good, vec![whole.clone()], &["-fast"], "\"first\""),
        (
            // (the hash is of the image data, so ExifTool reads on to the
            // second SOS)
            "two scans",
            &good,
            vec![chunk(0, 90)],
            &["-api", "RequestTags=ImageDataHash"],
            "ABCDEF) [x2]\"",
        ),
    ];
    let mut commands: Vec<Vec<String>> = Vec::new();
    let mut run = |options: &[&str], file: &str| {
        let argv = ["-j", "-struct", "-G", "-all"];
        let argv = argv.iter().chain(options).chain([&file]);
        commands.push(argv.map(|a| a.to_string()).collect());
    };
    for (name, main, segments, options, _) in &cases {
        let main = format!("xmlns:xmpNote='http://ns.adobe.com/xmp/note/' {main}");
        let jpeg = jpeg_with_xmp(&main, "", &[], &[]);
        let (soi, rest) = jpeg.split_at(2);
        let rest = rest.strip_suffix(b"\xff\xd9").expect("EOI");
        let second_scan = b"\xff\xda\0\x02\xff\xd9";
        let jpeg = [soi, &segments.concat(), rest, second_scan].concat();
        let file = dir.write(&format!("{name}.jpg"), &jpeg);
        if options.is_empty() {
            check_file(&file);
        }
        run(options, file.to_str().expect("path"));
    }
    let own = repo().join("third-party/exiftool/t/images/ExtendedXMP.jpg");
    check_file(&own);
    run(&[], own.to_str().expect("path"));
    let out = check_commands(&commands);
    let answers: Vec<&str> = out.split("\"SourceFile\"").skip(1).collect();
    assert_eq!(answers.len(), cases.len() + 1);
    for ((name, .., expected), answer) in std::iter::zip(&cases, answers) {
        assert!(answer.contains(expected), "{name}: {answer}");
    }
}

// The Composite GPS references of XMP coordinates without a direction return
// Perl's `$1` after a failed match. That is undef, or what GetInfo's own match
// left there after an earlier tag with a trailing "#".
#[test]
fn gps_references_without_a_direction_read_like_perl() {
    let dir = Scratch::new();
    let mut commands: Vec<Vec<String>> = Vec::new();
    for (i, coordinate) in ["", "x", "0", "12,30.5S", "-3.5"].into_iter().enumerate() {
        let attributes = format!(
            "xmlns:exif='http://ns.adobe.com/exif/1.0/' exif:GPSLatitude='{coordinate}' \
             exif:GPSLongitude='{coordinate}' exif:GPSDestLatitude='{coordinate}' \
             exif:GPSDestLongitude='{coordinate}'"
        );
        let file = dir.write(
            &format!("{i}.jpg"),
            &jpeg_with_xmp(&attributes, "", &[], &[]),
        );
        check_file(&file);
        // (File:FileType, so that there is something to print)
        let last = ["-File:FileType", file.to_str().expect("path")];
        for tags in [
            &["-all"][..],
            &["-GPSLatitudeRef#", "-GPSLongitudeRef#"],
            &["-GPSLatitude#", "-GPSLatitudeRef#", "-GPSLongitudeRef#"],
            &[
                "-Composite:GPSLatitudeRef",
                "-FileSize#",
                "-GPSLatitudeRef#",
            ],
            &["-Composite:GPSLatitude#", "-Composite:GPSLongitudeRef#"],
            &["-all"],
        ] {
            let argv = ["-j", "-struct", "-G"].iter().chain(tags);
            let argv = argv.chain(&last);
            commands.push(argv.map(|a| a.to_string()).collect());
        }
    }
    let out = check_commands(&commands);
    assert!(out.contains("\"Composite:GPSLatitudeRef\": \"\""), "{out}");
}

// PLUS.pm's table: vocabulary values with and without their URL, known and
// not; its structures and lists; and Media Summary Codes, whose parts
// `%mediaMatrix`'s OTHER sub describes.
#[test]
fn plus_tags_read_like_perl() {
    let dir = Scratch::new();
    let url = "http://ns.useplus.org/ldf/vocab/";
    let elements = format!(
        "<plus:Version>1.2.0</plus:Version>\
         <plus:Licensor><rdf:Seq><rdf:li rdf:parseType='Resource'>\
         <plus:LicensorName>n</plus:LicensorName>\
         <plus:LicensorTelephoneType1>{url}work</plus:LicensorTelephoneType1>\
         <plus:LicensorTelephoneType2>{url}no-such</plus:LicensorTelephoneType2>\
         </rdf:li></rdf:Seq></plus:Licensor>\
         <plus:ImageFileConstraints><rdf:Bag><rdf:li>{url}IF-MFN</rdf:li>\
         <rdf:li>IF-MMD</rdf:li><rdf:li>{url}{url}IF-MFT</rdf:li></rdf:Bag>\
         </plus:ImageFileConstraints>\
         <plus:ModelReleaseStatus rdf:resource='{url}MR-NAP'/>\
         <plus:LicensorNotes><rdf:Alt><rdf:li xml:lang='x-default'>note</rdf:li>\
         <rdf:li xml:lang='fr-FR'>nte</rdf:li></rdf:Alt></plus:LicensorNotes>\
         <plus:LicenseStartDate>2026-01-02T03:04:05</plus:LicenseStartDate>\
         <plus:NoSuchTag>1</plus:NoSuchTag>"
    );
    let namespace = "xmlns:plus='http://ns.useplus.org/ldf/xmp/1.0/'";
    let mut files = vec![dir.write("tags.jpg", &jpeg_with_xmp(namespace, &elements, &[], &[]))];
    for (i, code) in [
        "|PLUS|V0121|U002|1IAA1UNA2BOO3PSB4SAA|1IBD1UNB9ZZZ|",
        "|plus|v0121|u000|1iaa, 1unb; 2-b-o-o|",
        "|PLUS|V12|X|1IA|",
        "|PLUS|V0121\n|U1|1I\u{e9}AZ|2",
        "|PLUS||||",
        "PLUS V0121 U001; 1IAA",
        "",
    ]
    .into_iter()
    .enumerate()
    {
        let element = format!("<plus:MediaSummaryCode>{code}</plus:MediaSummaryCode>");
        let jpeg = jpeg_with_xmp(namespace, &element, &[], &[]);
        files.push(dir.write(&format!("{i}.jpg"), &jpeg));
    }
    for file in &files {
        check_file(file);
    }
    let out = check_session(&files, "-all");
    for expected in [
        "\"XMP:ModelReleaseStatus\": \"Not Applicable\"",
        "\"PLUS V0121 (LDF Version 1.21) U002 (2 Media Usages:) 1IAA (1 Usage Item:)",
        "; 1IBD (30 Usage Items:) 1UNB (Usage Number B)",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

// PrintLensID for the lens IDs that Adobe writes: a Canon lens found by its
// focal range, IDs that name one Nikon lens or none, Leica lenses, and a maker
// without a lens lookup.
#[test]
fn adobe_lens_ids_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    let rational = |values: &[(u32, u32)]| {
        let bytes = |&(n, d): &(u32, u32)| [n.to_le_bytes(), d.to_le_bytes()].concat();
        values.iter().flat_map(bytes).collect::<Vec<u8>>()
    };
    let info = rational(&[(24, 1), (105, 1), (4, 1), (4, 1)]);
    let unknown = rational(&[(50, 1), (50, 1), (0, 0), (0, 0)]);
    let (focal, aperture) = (rational(&[(50, 1)]), rational(&[(4, 1)]));
    for (i, (make, id, info)) in [
        ("Canon", "237", Some(&info)),
        ("Canon", "237", None),
        ("Canon", "61182", Some(&info)),
        ("Canon", "9999", Some(&info)),
        // 4 and 0xb0 name one Nikon lens each, 0x0c and 0xffff none
        ("NIKON CORPORATION", "4", Some(&unknown)),
        ("NIKON CORPORATION", "176", None),
        ("NIKON CORPORATION", "65535", None),
        ("NIKON CORPORATION", "12", Some(&info)),
        // LensInfo that agrees with the focal length and one that doesn't
        ("SONY", "28", Some(&info)),
        ("SONY", "28", Some(&unknown)),
        ("SONY", "128", Some(&info)),
        // (through Panasonic.pm's leicaLensTypes)
        ("Leica Camera AG", "6 0", Some(&info)),
        ("Leica Camera AG", "6 2", None),
        ("LEICA", "99", None),
        ("SAMSUNG", "9", Some(&info)),
        ("SAMSUNG", "99", None),
        ("Acme", "12", Some(&info)),
    ]
    .into_iter()
    .enumerate()
    {
        for av in [false, true] {
            let make = format!("{make}\0");
            let mut exif: Vec<Entry> = Vec::new();
            if av {
                exif.push((0x9205, 5, 1, &aperture));
            }
            exif.push((0x920a, 5, 1, &focal));
            if let Some(info) = info {
                exif.push((0xa432, 5, 4, info));
            }
            let attributes =
                format!("xmlns:aux='http://ns.adobe.com/exif/1.0/aux/' aux:LensID='{id}'");
            let ifd0: [Entry; 1] = [(0x10f, 2, make.len() as u32, make.as_bytes())];
            let jpeg = jpeg_with_xmp(&attributes, "", &ifd0, &exif);
            files.push(dir.write(&format!("{i}-{av}.jpg"), &jpeg));
        }
    }
    let out = check_session(&files, "-all");
    assert_eq!(out.matches("\"Composite:LensID\"").count(), files.len());
    assert!(out.contains("\"Unknown (12)\""), "{out}");
}

// ID 160 names two Nikon lenses, which ExifTool lists in an order that changes
// from run to run.
#[test]
fn a_nikon_lens_id_of_several_lenses_is_unsupported() {
    let dir = Scratch::new();
    let attributes = "xmlns:aux='http://ns.adobe.com/exif/1.0/aux/' aux:LensID='160'";
    let ifd0: [Entry; 1] = [(0x10f, 2, 18, b"NIKON CORPORATION\0")];
    let file = dir.write("160.jpg", &jpeg_with_xmp(attributes, "", &ifd0, &[]));
    let file = file.to_str().expect("UTF-8").as_bytes();
    let args: [&[u8]; 5] = [b"-j", b"-struct", b"-G", b"-all", file];
    let error = crate::json::exiftool_main(&args).expect_err("an error");
    assert!(
        error.to_string().contains("several Nikon lenses"),
        "{error}"
    );
}
