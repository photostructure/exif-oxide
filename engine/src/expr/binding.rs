//! What the text at an eval site can name: the site's variables by their
//! Perl spelling, the variable that holds the ExifTool object, and where a
//! Perl warning goes.

use std::cell::Cell;

use super::{EvalEnv, EvalSite, Vars};
use crate::perl::{PerlError, Scalar};

/// The scalar variable `$name` of the site, if the site declares it.
pub(crate) fn scalar_var<'v>(vars: &'v mut Vars, name: &str) -> Option<&'v mut Scalar> {
    use Vars::*;
    Some(match (vars, name) {
        (Conv { val, .. }, "val") => val,
        (Conv { tag, .. }, "tag") => tag,
        (Other { val, .. }, "val") => val,
        (Other { conv, .. }, "conv") => conv,
        (Condition { val_pt, .. }, "valPt") => val_pt,
        (Condition { format, .. }, "format") => format,
        (Condition { count, .. }, "count") => count,
        (RawConv { val, .. }, "val") => val,
        (RawConv { tag, .. }, "tag") => tag,
        (RawConv { tag_info, .. }, "tagInfo") => tag_info,
        (RawConv { priority, .. }, "priority") => priority,
        (ValuePtr { value_ptr }, "valuePtr") => value_ptr,
        (ExifStart { value_ptr, .. }, "valuePtr") => value_ptr,
        (ExifStart { val, .. }, "val") => val,
        (Base { start, .. }, "start") => start,
        (Base { base, .. }, "base") => base,
        (FormatSize { size, .. }, "size") => size,
        (FormatSize { var_size, .. }, "varSize") => var_size,
        (Hook { format, .. }, "format") => format,
        (Hook { var_size, .. }, "varSize") => var_size,
        (Hook { size, .. }, "size") => size,
        (Hook { data_pt, .. }, "dataPt") => data_pt,
        (Hook { pos, .. }, "pos") => pos,
        (BinaryStart { val, .. }, "val") => val,
        (BinaryStart { dir_start, .. }, "dirStart") => dir_start,
        (IsOffset { val }, "val") => val,
        (FixOffsets { value_ptr, .. }, "valuePtr") => value_ptr,
        (FixOffsets { val_end, .. }, "valEnd") => val_end,
        (FixOffsets { size, .. }, "size") => size,
        (FixOffsets { tag_id, .. }, "tagID") => tag_id,
        (FixOffsets { w_flag, .. }, "wFlag") => w_flag,
        (ChangeBase { dir_start, .. }, "dirStart") => dir_start,
        (ChangeBase { data_pos, .. }, "dataPos") => data_pos,
        (Validate { val, .. }, "val") => val,
        (Validate { dir_data, .. }, "dirData") => dir_data,
        (Validate { subdir_start, .. }, "subdirStart") => subdir_start,
        (Validate { size, .. }, "size") => size,
        (SerialFormat { size, .. }, "size") => size,
        (IccValidate { type_ }, "type") => type_,
        (RiffBase { start }, "start") => start,
        (CanonRawValidate { dir_data, .. }, "dirData") => dir_data,
        (CanonRawValidate { subdir_start, .. }, "subdirStart") => subdir_start,
        (CanonRawValidate { size, .. }, "size") => size,
        (Jpeg2000Start { value_ptr, .. }, "valuePtr") => value_ptr,
        (Jpeg2000Start { data_pt, .. }, "dataPt") => data_pt,
        _ => return None,
    })
}

/// The array variable `@name` of the site, if the site declares it.
pub(crate) fn array_var<'v>(vars: &'v mut Vars, name: &str) -> Option<&'v mut Vec<Scalar>> {
    use Vars::*;
    Some(match (vars, name) {
        (Conv { val_list, .. }, "val") => val_list,
        (Conv { prt, .. }, "prt") => prt,
        (Conv { raw, .. }, "raw") => raw,
        (RawConv { grps, .. }, "grps") => grps,
        (RawConv { val_list, .. }, "val") => val_list,
        _ => return None,
    })
}

/// The hash variable `%name` of the site (a [`Scalar::HashRef`]), if the
/// site declares it.
pub(crate) fn hash_var(vars: &Vars, name: &str) -> Option<Scalar> {
    match (vars, name) {
        (Vars::FormatSize { val, .. }, "val") | (Vars::SerialFormat { val, .. }, "val") => {
            Some(val.clone())
        }
        _ => None,
    }
}

/// The names the ExifTool object has where the site's eval runs: `$self` in
/// ExifTool.pm's subs, `$et` in the module subs, both where the enclosing
/// sub aliases one to the other (`my $et = $self` before IsOffset in
/// ProcessBinaryData, `my $self = $et` before WrongBase in ProcessExif).
pub(crate) fn reader_names(site: EvalSite) -> &'static [&'static str] {
    use EvalSite::*;
    match site {
        BinaryIsOffset | ExifWrongBase => &["self", "et"],
        ExifFixOffsets | ExifChangeBase | ExifStart | ExifBase | ExifOffsetPt | ExifValidate
        | ExifIsOffset | MakerNotesStart | MakerNotesBase | MakerNotesOffsetPt
        | CanonSerialFormat | IccValidate | RiffBase | CanonRawValidate | Jpeg2000Start => &["et"],
        _ => &["self"],
    }
}

/// Whether the site installs ExifTool's `SetWarning` as the `__WARN__`
/// handler around the eval (GetValue, GetTagInfo, HandleTag, FoundTag).
fn site_catches_warnings(site: EvalSite) -> bool {
    use EvalSite::*;
    matches!(
        site,
        ValueConv | PrintConv | Other | Condition | HandleTagRawConv | FoundTagRawConv
    )
}

thread_local! {
    /// The site of the evaluation in progress, for [`perl_warn`].
    static CURRENT_SITE: Cell<Option<EvalSite>> = const { Cell::new(None) };
}

/// Run `f` as the evaluation at `site`: Perl warnings raised inside it
/// (by the evaluator or by a ported sub) go where that site sends them.
pub(crate) fn at_site<T>(site: EvalSite, f: impl FnOnce() -> T) -> T {
    let outer = CURRENT_SITE.with(|c| c.replace(Some(site)));
    let r = f();
    CURRENT_SITE.with(|c| c.set(outer));
    r
}

/// A Perl `warn` (or a warning Perl raises under `$^W`) during table code.
/// `text` is the message without Perl's `" at FILE line N."`; ExifTool's
/// `CleanWarning` keeps only the text before the first `" at "`, so the
/// location never reaches its output. At a site with ExifTool's
/// `SetWarning` handler the text goes to [`super::Reader::set_warning`]; at
/// the others Perl prints it to stderr, which the engine doesn't reproduce,
/// so the request is Unsupported.
pub fn perl_warn(env: &mut EvalEnv, text: &str) -> Result<(), PerlError> {
    let site = CURRENT_SITE.with(|c| c.get());
    match site {
        Some(site) if site_catches_warnings(site) => {
            env.reader.set_warning(text.as_bytes());
            Ok(())
        }
        Some(site) => Err(PerlError::Unsupported(format!(
            "Perl warning at {site:?}, which prints it to stderr: {text}"
        ))),
        None => panic!("perl_warn outside an evaluation: {text}"),
    }
}

/// Perl's `Argument "..." isn't numeric` warning, for a string `op` uses as
/// a number. Perl warns only the first time a scalar is numified, and a copy
/// made after that doesn't warn either; the engine doesn't keep track. It doesn't
/// need it for the conversions GetInfo runs after ExtractInfo: GetInfo has
/// listed the tags to print by then, and FoundTag never replaces a Warning
/// tag, so the output is the same with the warning or without. (The quoted
/// text isn't escaped or cut short as Perl does, since nothing prints it.)
/// Elsewhere the use is Unsupported.
pub(crate) fn warn_non_numeric(env: &mut EvalEnv, text: &[u8], op: &str) -> Result<(), PerlError> {
    let site = CURRENT_SITE.with(|c| c.get());
    let text = String::from_utf8_lossy(text);
    if matches!(site, Some(EvalSite::ValueConv | EvalSite::PrintConv)) && !env.reader.in_extract() {
        return perl_warn(env, &format!("Argument \"{text}\" isn't numeric in {op}"));
    }
    Err(PerlError::Unsupported(format!(
        "numifying the non-numeric string {text:?} in {op} (Perl warns only on the first numification of a scalar)"
    )))
}
