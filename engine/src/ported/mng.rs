//! Hand-ported table code from MNG.pm's tables.

use crate::expr::port::string_use;
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{join, PerlError, Scalar};
use crate::regex;

use super::exif::get;

/// MNG::Main DROP ValueConv: the chunk types, four characters each.
fn chunk_types(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let data = val.to_bytes();
    let types: Vec<Scalar> = regex::find_all(b"....", "", &data)?
        .iter()
        .map(|m| Scalar::from(&data[m.start..m.end]))
        .collect();
    Ok(join(&Scalar::from(" "), &types))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[HandPort {
    site: EvalSite::ValueConv,
    text: r#"join(" ",$val=~/..../g)"#,
    port: chunk_types,
}];
