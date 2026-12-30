//! Hand ports: table code that the evaluator doesn't run, and the subs that
//! table code calls.
//!
//! - [`HandPort`]: a table string, keyed by its eval site and exact text.
//!   A hand port overrides the evaluator for that (site, text).
//! - [`CodePort`]: a code ref in a table (`\&Sub`, or an anonymous `sub
//!   {...}` named by file and line).
//! - [`Helper`]: a named sub that table code calls, ported in the Rust
//!   module of its Perl file (`crate::exif` for Exif.pm, ...).
//!
//! Each Rust module lists its ports in `HAND_PORTS`, `CODE_PORTS` or
//! `HELPERS`; `crate::ported` collects the lists.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};
use crate::tables::CodeRef;

/// A table string ported by hand.
pub struct HandPort {
    pub site: EvalSite,
    /// The exact text from the table.
    pub text: &'static str,
    pub port: fn(&mut EvalEnv) -> Result<Scalar, PerlError>,
}

/// Identifies a code ref: a named sub, or an anonymous sub by the file
/// (relative to ExifTool's `lib`) and line of its first statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeKey {
    Named(&'static str),
    Anon(&'static str, u32),
}

/// A code ref from a table, ported by hand. `port` gets the arguments
/// ExifTool passes, without the ExifTool object, which it reaches through
/// [`EvalEnv::reader`]: `[$val]` for a conversion or RawConv (`($val,
/// $self)` in Perl), `[$val, undef, $conv]` for an `OTHER` sub.
pub struct CodePort {
    pub code: CodeKey,
    pub port: fn(&mut EvalEnv, &[Scalar]) -> Result<Scalar, PerlError>,
}

/// A named sub that table code calls.
pub struct Helper {
    /// The fully qualified Perl name.
    pub name: &'static str,
    /// The Perl arguments, without the ExifTool object when the sub takes
    /// it first (see `takes_reader`).
    pub port: fn(&mut EvalEnv, &[Scalar]) -> Result<Scalar, PerlError>,
    /// Whether the sub's first parameter is the ExifTool object (`$et` or
    /// `$self`), as for a method.
    pub takes_reader: bool,
    /// Whether the sub gives exactly one value in list context (every
    /// `return` has a scalar expression), so it can be called as an
    /// argument of `sprintf` or `join`.
    pub one_value: bool,
}

/// Every module's hand-ported table strings.
fn all_hand_ports() -> impl Iterator<Item = &'static HandPort> {
    crate::ported::HAND_PORTS
        .iter()
        .flat_map(|list| list.iter())
}

fn all_code_ports() -> impl Iterator<Item = &'static CodePort> {
    crate::ported::CODE_PORTS
        .iter()
        .flat_map(|list| list.iter())
}

fn all_helpers() -> impl Iterator<Item = &'static Helper> {
    crate::ported::HELPERS.iter().flat_map(|list| list.iter())
}

pub fn hand_port(site: EvalSite, text: &[u8]) -> Option<&'static HandPort> {
    static MAP: OnceLock<HashMap<(EvalSite, &'static [u8]), &'static HandPort>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for p in all_hand_ports() {
            let old = m.insert((p.site, p.text.as_bytes()), p);
            assert!(
                old.is_none(),
                "two hand ports for {:?} {:?}",
                p.site,
                p.text
            );
        }
        m
    })
    .get(&(site, text))
    .copied()
}

pub fn code_port(code: &CodeRef) -> Option<&'static CodePort> {
    static MAP: OnceLock<HashMap<String, &'static CodePort>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for p in all_code_ports() {
            let key = match p.code {
                CodeKey::Named(name) => name.to_string(),
                CodeKey::Anon(file, line) => format!("{file}:{line}"),
            };
            let old = m.insert(key, p);
            assert!(old.is_none(), "two ports for {:?}", p.code);
        }
        m
    });
    let key = match code {
        CodeRef::Named(name) => name.to_string(),
        CodeRef::Anon { file, line } => format!("{file}:{line}"),
    };
    map.get(&key).copied()
}

pub fn helper(name: &str) -> Option<&'static Helper> {
    static MAP: OnceLock<HashMap<&'static str, &'static Helper>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for h in all_helpers() {
            let old = m.insert(h.name, h);
            assert!(old.is_none(), "two ports of {}", h.name);
        }
        m
    })
    .get(name)
    .copied()
}
