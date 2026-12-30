//! Hand ports of table code the expression evaluator doesn't run:
//! statement-level strings and anonymous subs, one module per Perl file
//! that defines the table. The named subs table code calls are ported in
//! the module of their Perl file (`crate::exif`, `crate::canon`, ...).

mod afcp;
mod apple;
mod asf;
mod bmp;
mod canon;
mod canonvrd;
mod casio;
mod exif;
mod exiftool;
mod flashpix;
mod flir;
mod fujifilm;
mod gopro;
mod h264;
mod hp;
mod jpeg;
mod jpeg2000;
mod jvc;
mod kodak;
mod makernotes;
mod matroska;
mod mpeg;
mod nikon;
mod olympus;
mod other;
mod panasonic;
mod pentax;
mod png;
mod quicktime;
mod ricoh;
mod riff;
mod samsung;
mod sigma;
mod sony;

use crate::expr::registry::{CodePort, HandPort, Helper};

pub(crate) use exiftool::{utf8_filter, UTF8_FILTER};

pub(crate) static HAND_PORTS: &[&[HandPort]] = &[
    exiftool::HAND_PORTS,
    exif::HAND_PORTS,
    makernotes::HAND_PORTS,
    canon::HAND_PORTS,
    nikon::HAND_PORTS,
    olympus::HAND_PORTS,
    other::HAND_PORTS,
    sony::HAND_PORTS,
    fujifilm::HAND_PORTS,
    panasonic::HAND_PORTS,
    flashpix::HAND_PORTS,
    samsung::HAND_PORTS,
    hp::HAND_PORTS,
    pentax::HAND_PORTS,
    apple::HAND_PORTS,
    kodak::HAND_PORTS,
    jvc::HAND_PORTS,
    ricoh::HAND_PORTS,
    casio::HAND_PORTS,
    sigma::HAND_PORTS,
    quicktime::HAND_PORTS,
    png::HAND_PORTS,
    riff::HAND_PORTS,
    asf::HAND_PORTS,
    bmp::HAND_PORTS,
    flir::HAND_PORTS,
    jpeg::HAND_PORTS,
    jpeg2000::HAND_PORTS,
    gopro::HAND_PORTS,
    mpeg::HAND_PORTS,
    h264::HAND_PORTS,
    matroska::HAND_PORTS,
    afcp::HAND_PORTS,
    canonvrd::HAND_PORTS,
];

pub(crate) static CODE_PORTS: &[&[CodePort]] = &[
    exiftool::CODE_PORTS,
    exif::CODE_PORTS,
    canon::CODE_PORTS,
    nikon::CODE_PORTS,
    olympus::CODE_PORTS,
    other::CODE_PORTS,
    sony::CODE_PORTS,
    fujifilm::CODE_PORTS,
    panasonic::CODE_PORTS,
    pentax::CODE_PORTS,
    apple::CODE_PORTS,
    kodak::CODE_PORTS,
    ricoh::CODE_PORTS,
    casio::CODE_PORTS,
    quicktime::CODE_PORTS,
    png::CODE_PORTS,
    riff::CODE_PORTS,
    asf::CODE_PORTS,
    bmp::CODE_PORTS,
    h264::CODE_PORTS,
];

pub(crate) static HELPERS: &[&[Helper]] = &[
    crate::exiftool::HELPERS,
    crate::asf::HELPERS,
    crate::exif::HELPERS,
    crate::canon::HELPERS,
    crate::canoncustom::HELPERS,
    crate::canonvrd::HELPERS,
    crate::gopro::HELPERS,
    crate::gps::HELPERS,
    crate::icc_profile::HELPERS,
    crate::iptc::HELPERS,
    crate::kodak::HELPERS,
    crate::minolta::HELPERS,
    crate::minoltaraw::HELPERS,
    crate::nikon::HELPERS,
    crate::olympus::HELPERS,
    crate::pentax::HELPERS,
    crate::riff::HELPERS,
    crate::samsung::HELPERS,
    crate::xmp::HELPERS,
];
