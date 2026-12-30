//! ExifTool's tag tables, as Perl holds them after loading the modules.
//!
//! `engine/extract/extract_tables.pl` dumps every package variable of the
//! slice's packages, and the file-scope lexicals their subs close over, to
//! `engine/data/tables/<Package>.json`;
//! `engine/extract/validate_tables.pl` checks those files against Perl. The
//! files are embedded in the binary and each package's file is decoded on the
//! first lookup in that package.
//!
//! The data is the state after `require` of the modules, including module
//! init code (MakerNotes.pm's loop that sets `Writable`, `Format` and `Binary`
//! on `@MakerNotes::Main`). It is before any ported sub runs:
//!
//! - GetTagTable/SetupTagTable have not filled in `TABLE_NAME`, default
//!   `GROUPS`, `Name` from the tag ID, `TagID`, `Table`, expanded `Flags`,
//!   `BitShift` or `Index`.
//! - AddCompositeTags has not run: each module's `Composite` table is as
//!   declared, the global `Image::ExifTool::Composite` table holds only its
//!   directives, and [`load_time_calls`] lists the calls each module makes
//!   while loading.
//!
//! Expressions (Condition, RawConv, ValueConv, PrintConv, Format counts,
//! Hook) are Perl source text here.

mod data;
mod typed;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

pub use data::{CodeRef, PerlArray, PerlData, PerlHash, PerlStr};
pub use typed::{
    Conv, Directive, SubDirKey, SubDirectory, TagEntry, TagInfo, TagInfoKey, TagTable, Variants,
};

/// The lookup names a package whose tables are not embedded (not in the
/// slice); the request needs real ExifTool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotExtracted {
    pub package: String,
}

/// A call a module body made while loading, recorded instead of run.
#[derive(Debug)]
pub struct LoadTimeCall {
    /// The full sub name, such as `Image::ExifTool::AddCompositeTags`.
    pub sub: String,
    pub args: Vec<PerlStr>,
}

/// GetTagTable (ExifTool.pm) as a lookup: the tag table with this full name.
///
/// `Ok(None)` where Perl's GetTagTable returns undef: the package is embedded
/// but has no non-empty hash of that name. Panics if the embedded data for the
/// table fails the typed check (a defect in the extracted data; the crate's
/// tests check every table).
pub fn get_tag_table(name: &str) -> Result<Option<TagTable>, NotExtracted> {
    let package = package(owner_of(name))?;
    let var = format!("%{name}");
    let Some((key, PerlData::Hash(hash))) = package.vars.get_key_value(var.as_str()) else {
        return Ok(None);
    };
    if hash.is_empty() {
        return Ok(None);
    }
    package.checked[key.as_ref()].get_or_init(|| {
        typed::check_table(name, hash).unwrap_or_else(|e| panic!("embedded table data: {e}"))
    });
    Ok(Some(TagTable {
        name: &key[1..],
        raw: hash,
    }))
}

/// A variable by its id: sigil and full name for a package variable, such as
/// `%Image::ExifTool::Canon::canonLensTypes` or
/// `@Image::ExifTool::Exif::formatSize`; `my ` before that for a file-scope
/// lexical that a sub closes over, named with the package the sub was
/// compiled in, such as `my %Image::ExifTool::formatSize`. `Ok(None)` when the
/// package has no such non-empty hash or array, or defined scalar.
pub fn package_var(id: &str) -> Result<Option<&'static PerlData>, NotExtracted> {
    let package = package(owner_of(variable_name(id)))?;
    Ok(package.vars.get(id))
}

/// The value a [`PerlData::Ref`] id names: a package variable or a shared
/// value. Panics on an id the data does not hold; the extractor and
/// validator guarantee every id in the data resolves.
pub fn resolve(id: &str) -> &'static PerlData {
    let var = variable_name(id);
    let var = &var[..var.find(['{', '[']).unwrap_or(var.len())];
    let package = package(owner_of(var)).unwrap_or_else(|e| panic!("reference {id} into {e:?}"));
    package
        .vars
        .get(id)
        .or_else(|| package.shared.get(id))
        .unwrap_or_else(|| panic!("reference {id} is not in the embedded data"))
}

/// The calls a package's module made to ported subs while loading, in order.
pub fn load_time_calls(package_name: &str) -> Result<&'static [LoadTimeCall], NotExtracted> {
    Ok(&package(package_name)?.load_time_calls)
}

/// The ExifTool version a package's data was extracted from.
pub fn exiftool_version(package_name: &str) -> Result<&'static str, NotExtracted> {
    Ok(&package(package_name)?.exiftool_version)
}

/// The packages whose data is embedded.
pub fn embedded_packages() -> impl Iterator<Item = &'static str> {
    EMBEDDED.iter().map(|(name, _)| *name)
}

/// Names of the embedded package hashes that are tag tables: those holding
/// at least one `%specialTags` key, other than `%specialTags` itself and the
/// XMP structure definitions (hashes holding a key that XMP.pm's
/// `%specialStruct` lists and `%specialTags` does not, such as STRUCT_NAME).
/// Defaults hashes that hold only directives, such as XMP.pm's
/// `%xmpTableDefaults`, also match. Perl has no such list; GetTagTable
/// accepts any hash name. This is for checking the data.
pub fn tag_table_names() -> impl Iterator<Item = &'static str> {
    let struct_only: Vec<&'static [u8]> = package_var("%Image::ExifTool::XMP::specialStruct")
        .expect("XMP is embedded")
        .expect("%specialStruct")
        .as_hash()
        .expect("hash")
        .iter()
        .map(|(k, _)| k.as_bytes())
        .filter(|k| Directive::from_name(k).is_none())
        .collect();
    embedded_packages().flat_map(move |p| {
        let package = package(p).expect("embedded");
        let mut names: Vec<&'static str> = package
            .vars
            .iter()
            .filter_map(|(id, value)| match value {
                PerlData::Hash(h)
                    if id.starts_with('%')
                        && id.as_ref() != "%Image::ExifTool::specialTags"
                        && h.iter()
                            .any(|(k, _)| Directive::from_name(k.as_bytes()).is_some())
                        && !h.iter().any(|(k, _)| struct_only.contains(&k.as_bytes())) =>
                {
                    Some(&id[1..])
                }
                _ => None,
            })
            .collect();
        names.sort_unstable();
        names
    })
}

/// An id without its `my ` and sigil.
fn variable_name(id: &str) -> &str {
    id.strip_prefix("my ")
        .unwrap_or(id)
        .trim_start_matches(['%', '@', '$'])
}

/// The package a variable belongs to: the name without its last `::` part.
fn owner_of(var: &str) -> &str {
    var.rsplit_once("::").map_or("main", |(package, _)| package)
}

macro_rules! embed {
    ($($package:literal => $file:literal,)*) => {
        const EMBEDDED: &[(&str, &str)] = &[
            $(($package, include_str!(concat!("../../data/tables/", $file))),)*
        ];
    };
}

embed! {
    "Image::ExifTool" => "Image-ExifTool.json",
    "Image::ExifTool::APE" => "Image-ExifTool-APE.json",
    "Image::ExifTool::APP12" => "Image-ExifTool-APP12.json",
    "Image::ExifTool::ASF" => "Image-ExifTool-ASF.json",
    "Image::ExifTool::Apple" => "Image-ExifTool-Apple.json",
    "Image::ExifTool::BMP" => "Image-ExifTool-BMP.json",
    "Image::ExifTool::CBOR" => "Image-ExifTool-CBOR.json",
    "Image::ExifTool::Canon" => "Image-ExifTool-Canon.json",
    "Image::ExifTool::CanonCustom" => "Image-ExifTool-CanonCustom.json",
    "Image::ExifTool::CanonRaw" => "Image-ExifTool-CanonRaw.json",
    "Image::ExifTool::Casio" => "Image-ExifTool-Casio.json",
    "Image::ExifTool::Charset" => "Image-ExifTool-Charset.json",
    "Image::ExifTool::DJI" => "Image-ExifTool-DJI.json",
    "Image::ExifTool::DNG" => "Image-ExifTool-DNG.json",
    "Image::ExifTool::ICO" => "Image-ExifTool-ICO.json",
    "Image::ExifTool::M2TS" => "Image-ExifTool-M2TS.json",
    "Image::ExifTool::H264" => "Image-ExifTool-H264.json",
    "Image::ExifTool::MNG" => "Image-ExifTool-MNG.json",
    "Image::ExifTool::Matroska" => "Image-ExifTool-Matroska.json",
    "Image::ExifTool::Exif" => "Image-ExifTool-Exif.json",
    "Image::ExifTool::FLIR" => "Image-ExifTool-FLIR.json",
    "Image::ExifTool::FlashPix" => "Image-ExifTool-FlashPix.json",
    "Image::ExifTool::Font" => "Image-ExifTool-Font.json",
    "Image::ExifTool::FujiFilm" => "Image-ExifTool-FujiFilm.json",
    "Image::ExifTool::GE" => "Image-ExifTool-GE.json",
    "Image::ExifTool::GIF" => "Image-ExifTool-GIF.json",
    "Image::ExifTool::GPS" => "Image-ExifTool-GPS.json",
    "Image::ExifTool::GeoTiff" => "Image-ExifTool-GeoTiff.json",
    "Image::ExifTool::GoPro" => "Image-ExifTool-GoPro.json",
    "Image::ExifTool::Google" => "Image-ExifTool-Google.json",
    "Image::ExifTool::HP" => "Image-ExifTool-HP.json",
    "Image::ExifTool::ICC_Profile" => "Image-ExifTool-ICC_Profile.json",
    "Image::ExifTool::ID3" => "Image-ExifTool-ID3.json",
    "Image::ExifTool::IPTC" => "Image-ExifTool-IPTC.json",
    "Image::ExifTool::ISO" => "Image-ExifTool-ISO.json",
    "Image::ExifTool::Import" => "Image-ExifTool-Import.json",
    "Image::ExifTool::JFIF" => "Image-ExifTool-JFIF.json",
    "Image::ExifTool::JPEG" => "Image-ExifTool-JPEG.json",
    "Image::ExifTool::JSON" => "Image-ExifTool-JSON.json",
    "Image::ExifTool::JVC" => "Image-ExifTool-JVC.json",
    "Image::ExifTool::Jpeg2000" => "Image-ExifTool-Jpeg2000.json",
    "Image::ExifTool::Kodak" => "Image-ExifTool-Kodak.json",
    "Image::ExifTool::MPEG" => "Image-ExifTool-MPEG.json",
    "Image::ExifTool::MPF" => "Image-ExifTool-MPF.json",
    "Image::ExifTool::MWG" => "Image-ExifTool-MWG.json",
    "Image::ExifTool::MakerNotes" => "Image-ExifTool-MakerNotes.json",
    "Image::ExifTool::Microsoft" => "Image-ExifTool-Microsoft.json",
    "Image::ExifTool::Minolta" => "Image-ExifTool-Minolta.json",
    "Image::ExifTool::MinoltaRaw" => "Image-ExifTool-MinoltaRaw.json",
    "Image::ExifTool::Motorola" => "Image-ExifTool-Motorola.json",
    "Image::ExifTool::Nikon" => "Image-ExifTool-Nikon.json",
    "Image::ExifTool::NikonCapture" => "Image-ExifTool-NikonCapture.json",
    "Image::ExifTool::NikonCustom" => "Image-ExifTool-NikonCustom.json",
    "Image::ExifTool::NikonSettings" => "Image-ExifTool-NikonSettings.json",
    "Image::ExifTool::Olympus" => "Image-ExifTool-Olympus.json",
    "Image::ExifTool::OpenEXR" => "Image-ExifTool-OpenEXR.json",
    "Image::ExifTool::Other" => "Image-ExifTool-Other.json",
    "Image::ExifTool::PCX" => "Image-ExifTool-PCX.json",
    "Image::ExifTool::PLIST" => "Image-ExifTool-PLIST.json",
    "Image::ExifTool::PLUS" => "Image-ExifTool-PLUS.json",
    "Image::ExifTool::PNG" => "Image-ExifTool-PNG.json",
    "Image::ExifTool::Panasonic" => "Image-ExifTool-Panasonic.json",
    "Image::ExifTool::PanasonicRaw" => "Image-ExifTool-PanasonicRaw.json",
    "Image::ExifTool::Pentax" => "Image-ExifTool-Pentax.json",
    "Image::ExifTool::PhotoMechanic" => "Image-ExifTool-PhotoMechanic.json",
    "Image::ExifTool::Photoshop" => "Image-ExifTool-Photoshop.json",
    "Image::ExifTool::PrintIM" => "Image-ExifTool-PrintIM.json",
    "Image::ExifTool::Protobuf" => "Image-ExifTool-Protobuf.json",
    "Image::ExifTool::Qualcomm" => "Image-ExifTool-Qualcomm.json",
    "Image::ExifTool::QuickTime" => "Image-ExifTool-QuickTime.json",
    "Image::ExifTool::RIFF" => "Image-ExifTool-RIFF.json",
    "Image::ExifTool::Radiance" => "Image-ExifTool-Radiance.json",
    "Image::ExifTool::Ricoh" => "Image-ExifTool-Ricoh.json",
    "Image::ExifTool::Samsung" => "Image-ExifTool-Samsung.json",
    "Image::ExifTool::Sanyo" => "Image-ExifTool-Sanyo.json",
    "Image::ExifTool::Scalado" => "Image-ExifTool-Scalado.json",
    "Image::ExifTool::Shortcuts" => "Image-ExifTool-Shortcuts.json",
    "Image::ExifTool::Sigma" => "Image-ExifTool-Sigma.json",
    "Image::ExifTool::SigmaRaw" => "Image-ExifTool-SigmaRaw.json",
    "Image::ExifTool::Sony" => "Image-ExifTool-Sony.json",
    "Image::ExifTool::SonyIDC" => "Image-ExifTool-SonyIDC.json",
    "Image::ExifTool::Unknown" => "Image-ExifTool-Unknown.json",
    "Image::ExifTool::XMP" => "Image-ExifTool-XMP.json",
}

struct Package {
    exiftool_version: String,
    load_time_calls: Vec<LoadTimeCall>,
    vars: HashMap<Box<str>, PerlData>,
    shared: HashMap<Box<str>, PerlData>,
    /// One entry per hash variable: set once [`typed::check_table`] passed.
    checked: HashMap<Box<str>, OnceLock<()>>,
}

static DECODED: [OnceLock<Package>; EMBEDDED.len()] = [const { OnceLock::new() }; EMBEDDED.len()];

fn package(name: &str) -> Result<&'static Package, NotExtracted> {
    let index = EMBEDDED
        .iter()
        .position(|(p, _)| *p == name)
        .ok_or_else(|| NotExtracted {
            package: name.to_owned(),
        })?;
    Ok(DECODED[index].get_or_init(|| {
        let (package, json) = EMBEDDED[index];
        decode_package(package, json).unwrap_or_else(|e| panic!("embedded {package} data: {e}"))
    }))
}

fn decode_package(name: &str, json: &str) -> Result<Package, String> {
    let doc: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let field = |key: &str| doc.get(key).ok_or_else(|| format!("no {key:?}"));
    if field("package")?.as_str() != Some(name) {
        return Err(format!("file holds package {}", field("package")?));
    }
    if field("format")?.as_i64() != Some(1) {
        return Err(format!("unknown format {}", field("format")?));
    }
    let members = |key: &str| -> Result<HashMap<Box<str>, PerlData>, String> {
        let object = field(key)?
            .as_object()
            .ok_or_else(|| format!("{key:?} is not an object"))?;
        object
            .iter()
            .map(|(id, v)| {
                Ok((
                    id.as_str().into(),
                    PerlData::from_json(v).map_err(|e| format!("{id}: {e}"))?,
                ))
            })
            .collect()
    };
    let vars = members("vars")?;
    let shared = members("shared")?;
    let mut load_time_calls = Vec::new();
    for call in field("load_time_calls")?
        .as_array()
        .ok_or("load_time_calls is not an array")?
    {
        let parts = call
            .as_array()
            .filter(|p| !p.is_empty())
            .ok_or("load-time call is not [sub, args...]")?;
        let args = parts[1..]
            .iter()
            .map(|a| match PerlData::from_json(a)? {
                PerlData::Str(s) => Ok(s),
                other => Err(format!("load-time call argument {other:?}")),
            })
            .collect::<Result<_, String>>()?;
        load_time_calls.push(LoadTimeCall {
            sub: parts[0].as_str().ok_or("sub name")?.to_owned(),
            args,
        });
    }
    let checked = vars
        .keys()
        .filter(|id| id.starts_with('%'))
        .map(|id| (id.clone(), OnceLock::new()))
        .collect();
    Ok(Package {
        exiftool_version: field("exiftool_version")?
            .as_str()
            .ok_or("exiftool_version")?
            .to_owned(),
        load_time_calls,
        vars,
        shared,
        checked,
    })
}
