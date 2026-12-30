//! Hand-ported table code from AFCP.pm's tables.

use crate::expr::port::{reader_call, string_use};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};
use crate::regex;

use super::exif::get;

/// AFCP::Main Nail and PrVw RawConv: the image from its first ff d8 ff at or
/// after byte 10, or else from byte 18.
fn image(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let val = val.to_bytes();
    // (pos($val) = 10 is the end of a shorter value)
    let start = match regex::find_at(br"\xff\xd8\xff", "", &val, val.len().min(10))? {
        Some(m) => m.end - 3,
        None => 18,
    };
    let Some(img) = val.get(start..) else {
        return Err(PerlError::Unsupported(
            "AFCP image shorter than its header (Perl warns)".into(),
        ));
    };
    let img = Scalar::new_scalar_ref(Scalar::from(img));
    let tag = get(env, "tag");
    reader_call(env, "Image::ExifTool::ValidateImage", &[img, tag])
}

pub(crate) static HAND_PORTS: &[HandPort] = &[HandPort {
    site: EvalSite::FoundTagRawConv,
    text: r"
            pos($val) = 10;
            my $start = ($val =~ /\xff\xd8\xff/g) ? pos($val) - 3 : 18;
            my $img = substr($val, $start);
            return $self->ValidateImage(\$img, $tag);
        ",
    port: image,
}];
