//! Hand-ported table code from OpenEXR.pm's table.

use crate::expr::registry::HandPort;
use crate::expr::EvalSite;

use super::other::altitude_print_conv;

pub(crate) static HAND_PORTS: &[HandPort] = &[HandPort {
    site: EvalSite::PrintConv,
    text: r#"
            $val = int($val * 10) / 10;
            return(($val =~ s/^-// ? "$val m Below" : "$val m Above") . " Sea Level");
        "#,
    port: altitude_print_conv,
}];
