//! The read engine: a sub-for-sub port of ExifTool's read path.
//!
//! See `_todo/20261124-P0-read-engine-rebuild.md` for the design. Each module
//! named after an ExifTool file holds one Rust function per Perl sub, in
//! source order, each citing its sub. This crate never depends on the frozen
//! engine in `src/` (no `TagValue`, registry, or `src/generated/`).

/// Ports of APP12.pm subs.
pub mod app12;
/// Ports of Apple.pm subs.
mod apple;
/// Apple.pm and PLIST.pm ports against vendored ExifTool.
#[cfg(test)]
mod apple_tests;
/// Ports of ASF.pm subs.
mod asf;
/// ASF, WMV and WMA files against vendored ExifTool.
#[cfg(test)]
mod asf_tests;
/// ProcessBinaryData against vendored ExifTool.
#[cfg(test)]
mod binary_data_tests;
/// The `exiftool` script's `-b` and `--b` against vendored ExifTool.
#[cfg(test)]
mod binary_output_tests;
/// Ports of BMP.pm subs.
mod bmp;
/// Ports of BPG.pm subs.
mod bpg;
/// Ports of Canon.pm subs.
pub mod canon;
/// Ports of CanonCustom.pm subs.
pub mod canoncustom;
/// Ports of CanonRaw.pm subs.
mod canonraw;
/// CRW files and JPEG CIFF segments against vendored ExifTool.
#[cfg(test)]
mod canonraw_tests;
/// Casio.pm's tables and QVCI segments against vendored ExifTool.
#[cfg(test)]
mod casio_tests;
/// Ports of CBOR.pm subs.
mod cbor;
/// Ports of Charset.pm subs.
mod charset;
/// The ports CR3 files and sample tables need, against vendored ExifTool.
#[cfg(test)]
mod cr3_tests;
/// Ports of DJI.pm subs.
mod dji;
/// DJI.pm ports and the segments of its thermal cameras against vendored
/// ExifTool.
#[cfg(test)]
mod dji_tests;
/// Ports of DNG.pm subs.
mod dng;
/// DNG.pm ports against vendored ExifTool.
#[cfg(test)]
mod dng_tests;
/// Ports of DV.pm subs.
mod dv;
/// Ports of Exif.pm subs.
pub mod exif;
/// Exif.pm, PrintIM.pm and Decode ports against vendored ExifTool.
#[cfg(test)]
mod exif_tests;
/// Ports of ExifTool.pm subs.
pub mod exiftool;
/// Table expressions and code references (task T4 owns the evaluator).
pub mod expr;
/// Ports of FlashPix.pm subs.
pub mod flashpix;
/// FlashPix.pm ports against vendored ExifTool.
#[cfg(test)]
mod flashpix_tests;
/// Ports of FLIR.pm subs.
mod flir;
/// FLIR.pm ports against vendored ExifTool.
#[cfg(test)]
mod flir_tests;
/// Ports of FujiFilm.pm subs.
pub mod fujifilm;
/// FujiFilm.pm's maker-note ports, and GE.pm's table, against vendored
/// ExifTool.
#[cfg(test)]
mod fujifilm_tests;
/// Ports of GeoTiff.pm subs.
mod geotiff;
/// Ports of GIF.pm subs.
mod gif;
/// GIF and BMP files against vendored ExifTool.
#[cfg(test)]
mod gif_tests;
/// Ports of Google.pm subs.
mod google;
/// Trailer.pm's Google trailer against vendored ExifTool.
#[cfg(test)]
mod google_trailer_tests;
/// Ports of GoPro.pm subs.
mod gopro;
/// GoPro.pm ports against vendored ExifTool.
#[cfg(test)]
mod gopro_tests;
/// Ports of GPS.pm subs.
pub mod gps;
/// Ports of H264.pm subs.
mod h264;
/// Ports of HP.pm subs.
mod hp;
/// HP.pm ports against vendored ExifTool.
#[cfg(test)]
mod hp_tests;
/// Ports of ICC_Profile.pm subs.
pub mod icc_profile;
/// ICC_Profile.pm ports and APP2 ICC_Profile chunks against vendored ExifTool.
#[cfg(test)]
mod icc_profile_tests;
/// Ports of ICO.pm subs.
mod ico;
/// Icons and cursors against vendored ExifTool.
#[cfg(test)]
mod ico_tests;
/// Ports of ID3.pm subs.
mod id3;
/// Ports of Import.pm subs.
mod import;
/// Ports of IPTC.pm subs.
pub mod iptc;
/// Ports of ISO.pm subs.
mod iso;
/// QuickTime.pm's reading of the ItemList table.
pub(crate) mod item_list;
/// ItemList, Keys and iTunesInfo tags against vendored ExifTool.
#[cfg(test)]
mod item_list_tests;
/// JPEG 2000, JPEG XL and JUMBF files, and GeoTiff keys, against vendored
/// ExifTool.
#[cfg(test)]
mod jp2_tests;
/// Ports of JPEG.pm subs.
pub mod jpeg;
/// Ports of Jpeg2000.pm subs.
mod jpeg2000;
/// JUMBF boxes, with the CBOR and JSON in them, against vendored ExifTool.
#[cfg(test)]
mod jpeg2000_tests;
/// ProcessJPEG's uncommon segments against vendored ExifTool.
#[cfg(test)]
mod jpeg_tests;
/// The `exiftool` script's JSON writer: EscapeJSON, FormatJSON, ConvertBinary.
pub mod json;
/// Ports of JSON.pm subs.
mod jsonpm;
/// Ports of JVC.pm subs.
mod jvc;
/// JVC.pm ports against vendored ExifTool.
#[cfg(test)]
mod jvc_tests;
/// Ports of Kodak.pm subs.
mod kodak;
/// Kodak.pm ports against vendored ExifTool.
#[cfg(test)]
mod kodak_tests;
/// Ports of KyoceraRaw.pm subs.
mod kyoceraraw;
/// Ports of M2TS.pm subs.
mod m2ts;
/// M2TS, H264 and MPEG ports against vendored ExifTool.
#[cfg(test)]
mod m2ts_tests;
/// Ports of MakerNotes.pm subs.
pub mod makernotes;
/// MakerNotes.pm ports against vendored ExifTool.
#[cfg(test)]
mod makernotes_tests;
/// Ports of Matroska.pm subs.
mod matroska;
/// Matroska.pm ports against vendored ExifTool.
#[cfg(test)]
mod matroska_tests;
/// Ports of Minolta.pm subs.
mod minolta;
/// Ports of MinoltaRaw.pm subs.
pub mod minoltaraw;
/// MRW and DSLR-A100 files against vendored ExifTool.
#[cfg(test)]
mod minoltaraw_tests;
/// MNG and JNG files against vendored ExifTool.
#[cfg(test)]
mod mng_tests;
/// Motorola.pm's table against vendored ExifTool.
#[cfg(test)]
mod motorola_tests;
#[cfg(test)]
mod movie_tests;
/// Ports of MPEG.pm subs.
mod mpeg;
/// MPEG-1 and MPEG-2 files against vendored ExifTool.
#[cfg(test)]
mod mpeg_tests;
/// Ports of MPF.pm subs.
pub mod mpf;
/// Ports of MXF.pm subs.
mod mxf;
/// Ports of Nikon.pm subs.
pub mod nikon;
/// Nikon.pm ports against vendored ExifTool.
#[cfg(test)]
mod nikon_tests;
/// Ports of NikonCapture.pm subs.
pub mod nikoncapture;
/// Ports of NikonSettings.pm subs.
pub mod nikonsettings;
/// Ports of Olympus.pm subs.
mod olympus;
/// Olympus.pm ports against vendored ExifTool.
#[cfg(test)]
mod olympus_tests;
/// Ports of OpenEXR.pm subs.
mod openexr;
/// OpenEXR files against vendored ExifTool.
#[cfg(test)]
mod openexr_tests;
/// Ports of Other.pm subs.
mod other;
/// Ports of Panasonic.pm subs.
mod panasonic;
/// Panasonic.pm ports against vendored ExifTool.
#[cfg(test)]
mod panasonic_tests;
/// Ports of PanasonicRaw.pm subs.
mod panasonicraw;
/// RW2, RWL and RAW files against vendored ExifTool.
#[cfg(test)]
mod panasonicraw_tests;
/// Ports of PCX.pm subs.
mod pcx;
/// PCX files against vendored ExifTool.
#[cfg(test)]
mod pcx_tests;
/// Ports of Pentax.pm subs.
mod pentax;
/// Pentax.pm ports against vendored ExifTool.
#[cfg(test)]
mod pentax_tests;
/// Perl scalar values and the builtins ExifTool's code uses (milestone 1 T2).
pub mod perl;
/// Test-only Perl processes: Perl's own regex matching and the function harness.
#[cfg(test)]
mod perl_oracle;
/// Ports of PhotoCD.pm subs.
mod photocd;
/// Ports of PhotoMechanic.pm subs.
mod photomechanic;
/// Ports of Photoshop.pm subs.
pub mod photoshop;
/// Ports of PLIST.pm subs.
mod plist;
/// Property list files, against vendored ExifTool.
#[cfg(test)]
mod plist_tests;
/// Ports of PNG.pm subs.
mod png;
/// PNG files against vendored ExifTool.
#[cfg(test)]
mod png_tests;
/// Hand ports of statement-level table strings and anonymous subs (T4).
pub mod ported;
/// Ports of PPM.pm subs.
mod ppm;
/// Portable images (PPM.pm and Other.pm) against vendored ExifTool.
#[cfg(test)]
mod ppm_tests;
/// Ports of PrintIM.pm subs.
pub mod printim;
/// Ports of Qualcomm.pm subs.
mod qualcomm;
/// Qualcomm.pm ports against vendored ExifTool.
#[cfg(test)]
mod qualcomm_tests;
/// Ports of QuickTime.pm subs.
mod quicktime;
/// Ports of QuickTimeStream.pl subs.
mod quicktime_stream;
/// QuickTime.pm ports against vendored ExifTool.
#[cfg(test)]
mod quicktime_tests;
/// Ports of Radiance.pm subs.
mod radiance;
/// Radiance HDR files against vendored ExifTool.
#[cfg(test)]
mod radiance_tests;
/// FujiFilm.pm's RAF ports against vendored ExifTool.
#[cfg(test)]
mod raf_tests;
/// Ports of File::RandomAccess subs.
pub mod random_access;
/// The ExifTool object and the plumbing the ported subs share.
pub mod reader;
/// Perl regex matching for the ported subs, on PCRE2.
pub mod regex;
/// Files that no type's reader accepts against vendored ExifTool.
#[cfg(test)]
mod rejected_file_tests;
/// Test support: expression results replayed from Perl traces.
#[cfg(test)]
mod replay;
/// The `exiftool` script's options against vendored ExifTool.
#[cfg(test)]
mod request_tests;
/// Ports of Ricoh.pm subs.
mod ricoh;
/// Ricoh.pm ports against vendored ExifTool.
#[cfg(test)]
mod ricoh_tests;
/// Ports of RIFF.pm subs.
mod riff;
/// WebP, AVI and WAV files against vendored ExifTool.
#[cfg(test)]
mod riff_tests;
/// Ports of Samsung.pm subs.
mod samsung;
/// Samsung.pm ports against vendored ExifTool.
#[cfg(test)]
mod samsung_tests;
/// Ports of Sanyo.pm subs.
mod sanyo;
/// Sanyo.pm ports against vendored ExifTool.
#[cfg(test)]
mod sanyo_tests;
/// Ports of Scalado.pm subs.
pub mod scalado;
/// Photoshop.pm, IPTC.pm and MPF.pm ports against vendored ExifTool.
#[cfg(test)]
mod segment_ports_tests;
/// Sessions with commands that the engine didn't answer.
#[cfg(test)]
mod session_tests;
/// Ports of 7Z.pm subs.
mod seven_z;
/// Sigma.pm's tables against vendored ExifTool.
#[cfg(test)]
mod sigma_tests;
/// Ports of SigmaRaw.pm subs.
mod sigmaraw;
/// X3F files against vendored ExifTool.
#[cfg(test)]
mod sigmaraw_tests;
/// Ports of Sony.pm subs.
pub mod sony;
/// Sony.pm ports against vendored ExifTool.
#[cfg(test)]
mod sony_tests;
/// Embedded documents in ExifTool.pm's ports against vendored ExifTool.
#[cfg(test)]
mod sub_document_tests;
/// Tag tables extracted losslessly from the loaded Perl modules (T1).
pub mod tables;
/// Ports of Text.pm subs.
mod text;
/// The `exiftool` script's text output.
mod text_output;
/// Test support: the evaluations of a production read against Perl's trace.
#[cfg(test)]
mod trace_check;
/// Ports of Trailer.pm subs.
mod trailer;
/// ProcessTrailers and the trailers it reads against vendored ExifTool.
#[cfg(test)]
mod trailer_tests;
/// Ports of WavPack.pm subs.
mod wavpack;
/// Ports of WriteExif.pl subs the read path reaches.
mod writeexif;
/// Ports of Writer.pl subs the read path reaches.
pub mod writer;
/// Ports of WriteXMP.pl subs the read path reaches.
mod writexmp;
/// Ports of XMP.pm subs.
pub mod xmp;
/// The files XMP.pm reads whole, against vendored ExifTool.
#[cfg(test)]
mod xmp_file_tests;
/// XMP.pm ports against vendored ExifTool.
#[cfg(test)]
mod xmp_tests;
/// Ports of XMPStruct.pl subs.
pub mod xmpstruct;
