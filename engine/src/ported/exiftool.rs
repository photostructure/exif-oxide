//! Hand-ported table code from ExifTool.pm's tables (Extra, the Composite tags ExifTool.pm defines),
//! and the Filter option expression that exiftool-vendored sends.

use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{perl_warn, EvalEnv};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::writer::make_tiff_header;
use crate::writexmp::encode_base64;
use crate::xmp::fix_utf8;

pub(crate) static HAND_PORTS: &[HandPort] = &[];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Named("Image::ExifTool::ConvertFileSize"),
        port: convert_file_size,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool.pm", 1519),
        port: file_permissions_print_conv,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool.pm", 2252),
        port: jfif_thumbnail_tiff,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool.pm", 2275),
        port: jfxx_palette_thumbnail_tiff,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool.pm", 2289),
        port: jfxx_rgb_thumbnail_tiff,
    },
];

/// exiftool-vendored's `-api Filter=` expression, ported by [`utf8_filter`].
/// Its `caller` loop finds out whether the value is the content of a scalar
/// reference (binary data).
pub(crate) const UTF8_FILTER: &str = r#"if (Image::ExifTool::IsUTF8(\$_) < 0) { my $binary; { package DB; for (my $i = 0; ; ++$i) { my @caller = caller($i); last unless @caller; next unless $caller[3] eq "Image::ExifTool::Filter"; my $arg = $DB::args[2]; if (ref($arg) && ref($$arg) eq "SCALAR") { $binary = 1; last; } } } unless ($binary) { my $raw = $_; tr/\0//d; Image::ExifTool::XMP::FixUTF8( \$_, Image::ExifTool::PackUTF8(0xfffd) ) if Image::ExifTool::IsUTF8(\$_) < 0; $_ = { "__etvInvalidUtf8V1" => { replacement => "s:" . $_, rawBase64 => "b64:" . Image::ExifTool::XMP::EncodeBase64($raw, 1) } }; } }"#;

/// [`UTF8_FILTER`]: replace a string that isn't valid UTF-8 with a hash of
/// its repaired text and its bytes in base64. `binary` is the expression's
/// `$binary`.
pub(crate) fn utf8_filter(val: &mut Scalar, binary: bool) {
    let raw = val.to_bytes().into_owned();
    // (FixUTF8 changes exactly the strings that IsUTF8 returns -1 for)
    if binary || !fix_utf8(&mut raw.clone(), None) {
        return;
    }
    let mut text = raw.clone();
    text.retain(|&b| b != 0); // tr/\0//d
    fix_utf8(&mut text, Some("\u{fffd}".as_bytes()));
    let marked = PerlHash::from([
        (
            b"replacement".to_vec(),
            Scalar::Str([b"s:", &text[..]].concat()),
        ),
        (
            b"rawBase64".to_vec(),
            Scalar::Str([b"b64:", &encode_base64(&raw)[..]].concat()),
        ),
    ]);
    *val = Scalar::new_hash(PerlHash::from([(
        b"__etvInvalidUtf8V1".to_vec(),
        Scalar::new_hash(marked),
    )]));
}

/// `\&ConvertFileSize`, the Extra table's FileSize PrintConv, called as
/// `&$conv($val, $self)`, so ConvertFileSize gets the ExifTool object.
fn convert_file_size(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    crate::exiftool::convert_file_size(env, &args[0], true)
}

/// The JFIF tables' ThumbnailTIFF ValueConv subs: the raw thumbnail as a
/// TIFF image that `make` builds, or without the Binary option its size.
fn thumbnail_tiff(
    env: &mut EvalEnv,
    val: &[u8],
    make: impl Fn(&mut EvalEnv) -> Vec<u8>,
) -> Result<Scalar, PerlError> {
    let image = if env.reader.option("Binary").is_true() {
        make(env)
    } else {
        format!("Binary data {} bytes", val.len()).into_bytes()
    };
    Ok(Scalar::new_scalar_ref(Scalar::Str(image)))
}

/// JFIF::Main ThumbnailTIFF ValueConv: raw RGB data.
fn jfif_thumbnail_tiff(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args[0].to_bytes();
    thumbnail_tiff(env, &val, |env| {
        let size = |name: &[u8]| env.reader.member(name).unwrap_or_default().to_iv();
        let (w, h) = (size(b"JFIFThumbnailWidth"), size(b"JFIFThumbnailHeight"));
        [&make_tiff_header(w, h, 3, 8, None, b""), &val[..]].concat()
    })
}

/// JFIF::Extension ThumbnailTIFF ValueConv, 0x11: raw palette-color data,
/// which the RawConv makes longer than 770 bytes.
fn jfxx_palette_thumbnail_tiff(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args[0].to_bytes();
    thumbnail_tiff(env, &val, |_| {
        let (w, h) = (i64::from(val[0]), i64::from(val[1]));
        let header = make_tiff_header(w, h, 1, 8, None, &val[2..770]);
        [&header, &val[770..]].concat()
    })
}

/// JFIF::Extension ThumbnailTIFF ValueConv, 0x13: raw RGB data, which the
/// RawConv makes longer than 2 bytes.
fn jfxx_rgb_thumbnail_tiff(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args[0].to_bytes();
    thumbnail_tiff(env, &val, |_| {
        let (w, h) = (i64::from(val[0]), i64::from(val[1]));
        [&make_tiff_header(w, h, 3, 8, None, b""), &val[2..]].concat()
    })
}

/// The Extra table's FilePermissions PrintConv, an anonymous sub: the
/// octal permissions value as an `ls -l` mode string.
///
/// ```perl
/// my ($mask, $val) = (0400, oct(shift));
/// my %types = ( 0010000 => 'p', 0020000 => 'c', 0040000 => 'd',
///               0060000 => 'b', 0120000 => 'l', 0140000 => 's' );
/// my $str = $types{$val & 0170000} || '-';
/// while ($mask) {
///     foreach (qw(r w x)) {
///         $str .= $val & $mask ? $_ : '-';
///         $mask >>= 1;
///     }
/// }
/// return $str;
/// ```
fn file_permissions_print_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = oct(env, &args[0])?;
    let mut mask: u64 = 0o400;
    let mut s: Vec<u8> = match val & 0o170000 {
        0o010000 => b"p".to_vec(), // FIFO
        0o020000 => b"c".to_vec(), // character special file
        0o040000 => b"d".to_vec(), // directory
        0o060000 => b"b".to_vec(), // block special file
        0o120000 => b"l".to_vec(), // sym link
        0o140000 => b"s".to_vec(), // socket link
        _ => b"-".to_vec(),
    };
    while mask != 0 {
        for c in [b'r', b'w', b'x'] {
            s.push(if val & mask != 0 { c } else { b'-' });
            mask >>= 1;
        }
    }
    Ok(Scalar::Str(s))
}

/// Perl's `oct(shift)` for the values this PrintConv gets: undef (0, with
/// Perl's warning) and strings of octal digits (what the FilePermissions
/// ValueConv `sprintf("%.3o", $val)` makes). Other strings (Perl's `0x`,
/// `0b` and `0o` prefixes, underscores, digits 8 and 9 with their warning,
/// overflow) are Unsupported.
fn oct(env: &mut EvalEnv, v: &Scalar) -> Result<u64, PerlError> {
    if !v.is_defined() {
        perl_warn(env, "Use of uninitialized value shift() in oct")?;
        return Ok(0);
    }
    let bytes = v.to_bytes();
    let digits = bytes.trim_ascii_start();
    if digits.is_empty() || digits.len() > 21 || !digits.iter().all(|b| (b'0'..=b'7').contains(b)) {
        return Err(PerlError::Unsupported(format!(
            "oct of {:?}",
            String::from_utf8_lossy(&bytes)
        )));
    }
    Ok(digits.iter().fold(0u64, |n, d| n * 8 + u64::from(d - b'0')))
}
