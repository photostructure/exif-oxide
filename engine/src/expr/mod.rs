//! Evaluation of ExifTool's table expressions and code references.
//!
//! The ported subs (task T3) reach Perl source text in the tables at
//! ExifTool's `#### eval <Kind> (<vars>)` sites: Conditions, RawConv,
//! ValueConv and PrintConv strings, SubDirectory Start/Base/OffsetPt,
//! ProcessBinaryData Format counts and Hooks. They hand each one to [`eval`]
//! with the site and the site's variables, and each code reference a table
//! holds (a ValueConv sub, a conversion hash's `OTHER` sub) to [`call_code`].
//!
//! [`eval`] runs a hand port when the registry has one for the (site, exact
//! text) pair, else the single-expression evaluator (`parse.rs`,
//! `eval.rs`). [`call_code`] runs a code reference's hand port. Anything
//! neither covers returns [`PerlError::Unsupported`], so the request is
//! answered by real ExifTool. Regexes go through [`crate::regex`].

pub(crate) mod binding;
mod eval;
pub mod parse;
pub(crate) mod port;
pub mod registry;

pub use binding::perl_warn;

/// Run `f` as table code evaluated at `site`, so [`perl_warn`] inside it goes
/// where that site sends warnings. [`eval`] and [`call_code`] do this
/// themselves; tests that run a hand port directly use it.
pub fn at_site<T>(site: EvalSite, f: impl FnOnce() -> T) -> T {
    binding::at_site(site, f)
}

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::perl::{PerlError, Scalar};
use crate::tables::CodeRef;

/// An eval site: where in ExifTool a string is evaluated or a code reference
/// called. Each variant names the Perl sub holding the `#### eval` comment;
/// [`EvalSite::package`] is the package the string is compiled in, which
/// decides what unqualified sub names in it resolve to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EvalSite {
    /// ExifTool.pm `GetValue`: `#### eval ValueConv/PrintConv ($val, $self,
    /// @val, @prt, @raw)` with `$convType` 'ValueConv'. Code references are
    /// called as `&$conv($val, $self)`. [`Vars::Conv`].
    ValueConv,
    /// The same site with `$convType` 'PrintConv'. [`Vars::Conv`].
    PrintConv,
    /// ExifTool.pm `GetValue`: a conversion hash's `OTHER` sub, called on a
    /// lookup miss as `&{$$conv{OTHER}}($val, undef, $conv)`. Code only: the
    /// sub runs in the package of the module that defines it, so
    /// [`EvalSite::package`] does not apply. [`Vars::Other`].
    Other,
    /// ExifTool.pm `GetTagInfo`: `#### eval Condition ($self, [$valPt,
    /// $format, $count])`. [`Vars::Condition`].
    Condition,
    /// ExifTool.pm `HandleTag`, for a tag with a SubDirectory: `#### eval
    /// RawConv ($self, $val, $tag, $tagInfo, $priority, @grps)`. Code
    /// references are called as `&$conv($val, $self)`. [`Vars::RawConv`].
    HandleTagRawConv,
    /// ExifTool.pm `HandleTag`: `#### eval Start ($valuePtr)`.
    /// [`Vars::ValuePtr`].
    HandleTagStart,
    /// ExifTool.pm `FoundTag`: `#### eval RawConv ($self, $val, $tag,
    /// $tagInfo, $priority, @grps)`, plus `@val`, which FoundTag fills with
    /// a Composite tag's required values before the eval though the comment
    /// does not list it. Code references are called as
    /// `&$conv($value, $self)`. [`Vars::RawConv`].
    FoundTagRawConv,
    /// ExifTool.pm `ProcessBinaryData`: `#### eval Format size (%val, $size,
    /// $varSize, $self)`. [`Vars::FormatSize`].
    BinaryFormatSize,
    /// ExifTool.pm `ProcessBinaryData`: `#### eval Hook ($format, $varSize,
    /// $size, $dataPt, $pos)`. Void context. [`Vars::Hook`].
    BinaryHook,
    /// ExifTool.pm `ProcessBinaryData`: `#### eval Base ($start,$base)`.
    /// [`Vars::Base`].
    BinaryBase,
    /// ExifTool.pm `ProcessBinaryData`: `#### eval Start ($val, $dirStart)`.
    /// [`Vars::BinaryStart`].
    BinaryStart,
    /// ExifTool.pm `ProcessBinaryData`: `#### eval IsOffset ($val, $et)`.
    /// [`Vars::IsOffset`].
    BinaryIsOffset,
    /// Exif.pm `ProcessExif`: `#### eval FixOffsets ($valuePtr, $valEnd,
    /// $size, $tagID, $wFlag)`. Void context. [`Vars::FixOffsets`].
    ExifFixOffsets,
    /// Exif.pm `ProcessExif`: `#### eval ChangeBase ($dirStart,$dataPos)`.
    /// [`Vars::ChangeBase`].
    ExifChangeBase,
    /// Exif.pm `ProcessExif`: `#### eval Start ($valuePtr, $val)`.
    /// [`Vars::ExifStart`].
    ExifStart,
    /// Exif.pm `ProcessExif`: `#### eval Base ($start,$base)`.
    /// [`Vars::Base`].
    ExifBase,
    /// Exif.pm `ProcessExif`: `#### eval OffsetPt ($valuePtr)`.
    /// [`Vars::ValuePtr`].
    ExifOffsetPt,
    /// Exif.pm `ProcessExif`: `#### eval Validate ($val, $dirData,
    /// $subdirStart, $size)`. [`Vars::Validate`].
    ExifValidate,
    /// Exif.pm `ProcessExif`: `#### eval IsOffset ($val, $et)`.
    /// [`Vars::IsOffset`].
    ExifIsOffset,
    /// Exif.pm `ProcessExif`: `#### eval WrongBase ($self)`.
    /// [`Vars::SelfOnly`].
    ExifWrongBase,
    /// MakerNotes.pm `LocateIFD`: `#### eval Start ($valuePtr)`.
    /// [`Vars::ValuePtr`].
    MakerNotesStart,
    /// MakerNotes.pm `LocateIFD`: `#### eval Base ($start,$base)`.
    /// [`Vars::Base`].
    MakerNotesBase,
    /// MakerNotes.pm `LocateIFD`: `#### eval OffsetPt ($valuePtr)`.
    /// [`Vars::ValuePtr`].
    MakerNotesOffsetPt,
    /// Canon.pm `ProcessSerialData`: `#### eval Format (%val, $size)`.
    /// [`Vars::SerialFormat`].
    CanonSerialFormat,
    /// ICC_Profile.pm `ProcessICC_Profile`: `#### eval Validate ($type)`.
    /// [`Vars::IccValidate`].
    IccValidate,
    /// RIFF.pm `ProcessChunks`: `#### eval Base ($start)`.
    /// [`Vars::RiffBase`].
    RiffBase,
    /// CanonRaw.pm `ProcessCanonRaw`: `#### eval Validate ($dirData,
    /// $subdirStart, $size)`. [`Vars::CanonRawValidate`].
    CanonRawValidate,
    /// Jpeg2000.pm `ProcessJpeg2000Box`: `#### eval Start ($valuePtr,
    /// $dataPt)`. [`Vars::Jpeg2000Start`].
    Jpeg2000Start,
}

impl EvalSite {
    /// The package the site's string evals are compiled in. (For
    /// [`EvalSite::Other`], which evaluates no string, the package of the
    /// GetValue code that calls the sub.)
    pub fn package(self) -> &'static str {
        use EvalSite::*;
        match self {
            ValueConv | PrintConv | Other | Condition | HandleTagRawConv | HandleTagStart
            | FoundTagRawConv | BinaryFormatSize | BinaryHook | BinaryBase | BinaryStart
            | BinaryIsOffset => "Image::ExifTool",
            ExifFixOffsets | ExifChangeBase | ExifStart | ExifBase | ExifOffsetPt
            | ExifValidate | ExifIsOffset | ExifWrongBase => "Image::ExifTool::Exif",
            MakerNotesStart | MakerNotesBase | MakerNotesOffsetPt => "Image::ExifTool::MakerNotes",
            CanonSerialFormat => "Image::ExifTool::Canon",
            IccValidate => "Image::ExifTool::ICC_Profile",
            RiffBase => "Image::ExifTool::RIFF",
            CanonRawValidate => "Image::ExifTool::CanonRaw",
            Jpeg2000Start => "Image::ExifTool::Jpeg2000",
        }
    }

    /// The `<Kind>` of the `#### eval` comment, as the trace recorder's
    /// `kind` field spells it (`OTHER` for [`EvalSite::Other`]).
    pub fn kind(self) -> &'static str {
        use EvalSite::*;
        match self {
            ValueConv => "ValueConv",
            PrintConv => "PrintConv",
            Other => "OTHER",
            Condition => "Condition",
            HandleTagRawConv | FoundTagRawConv => "RawConv",
            HandleTagStart | BinaryStart | ExifStart | MakerNotesStart | Jpeg2000Start => "Start",
            BinaryFormatSize => "Format size",
            BinaryHook => "Hook",
            BinaryBase | ExifBase | MakerNotesBase | RiffBase => "Base",
            BinaryIsOffset | ExifIsOffset => "IsOffset",
            ExifFixOffsets => "FixOffsets",
            ExifChangeBase => "ChangeBase",
            ExifOffsetPt | MakerNotesOffsetPt => "OffsetPt",
            ExifValidate | IccValidate | CanonRawValidate => "Validate",
            ExifWrongBase => "WrongBase",
            CanonSerialFormat => "Format",
        }
    }
}

/// Perl calling context for [`Reader::call`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Scalar,
    List,
}

/// The ExifTool object (`$self`, or `$et` in the modules) as an expression
/// sees it. The engine's reader implements this; the expression code never
/// sees the reader's Rust type.
pub trait Reader {
    /// `$$self{name}`; `None` when the member does not exist (`exists`
    /// false). Hash and array members are references, so changes made
    /// through the returned value are seen by the reader.
    fn member(&self, name: &[u8]) -> Option<Scalar>;

    /// `$$self{name} = value`
    fn set_member(&mut self, name: &[u8], value: Scalar);

    /// `delete $$self{name}`: the old value, or `None`.
    fn delete_member(&mut self, name: &[u8]) -> Option<Scalar>;

    /// `$self->Options(name)`: the option's value (the name matched case
    /// insensitively, as Options does); undef for an unknown option.
    fn option(&self, name: &str) -> Scalar;

    /// ExifTool.pm `SetWarning`: what the `local $SIG{'__WARN__'}` handler
    /// does with a Perl `warn`. Only the GetValue (ValueConv, PrintConv,
    /// OTHER), GetTagInfo Condition, HandleTag RawConv and FoundTag RawConv
    /// sites install it; they turn the last warning into an ExifTool warning
    /// after the evaluation. At the other sites a `warn` goes to Perl's
    /// stderr, which the evaluator does not reproduce.
    fn set_warning(&mut self, text: &[u8]);

    /// `$$self{InExtract}`: whether ExtractInfo is running, so a warning can
    /// still reach the output.
    fn in_extract(&self) -> bool;

    /// `$1` where the table code itself has matched nothing: Perl's is from
    /// the last match in the scopes of the subs that are running.
    fn outer_capture(&self) -> Scalar;

    /// A call into an ExifTool sub that takes the reader first, by its fully
    /// qualified name: `$self->GetValue('Make')` is
    /// `call("Image::ExifTool::GetValue", &[Make], Context::Scalar)`, and
    /// `Image::ExifTool::Exif::ExtractImage($self, ...)` likewise. Scalar
    /// context returns one value. Subs the engine has not ported return
    /// [`PerlError::Unsupported`].
    fn call(
        &mut self,
        sub: &str,
        args: &[Scalar],
        context: Context,
    ) -> Result<Vec<Scalar>, PerlError>;
}

/// The variables an eval site's `#### eval` comment lists, by site shape.
/// The evaluation may change them (an expression assigning `$val`, a Hook
/// setting `$format`); the site reads them back from [`EvalEnv::vars`]
/// afterwards. `$self`/`$et` is [`EvalEnv::reader`]. Binary data pointers
/// (`$valPt`, `$dataPt`, `$dirData`) are [`Scalar::ScalarRef`]s.
#[derive(Clone, Debug)]
pub enum Vars {
    /// `($val, $self, @val, @prt, @raw)` for [`EvalSite::ValueConv`] and
    /// [`EvalSite::PrintConv`]. `val` is `\@val` for a code conversion of a
    /// Composite tag, as GetValue passes it. GetValue's comment leaves out
    /// `$tag`, the tag key (or a structure field's name), which GoPro.pm uses.
    Conv {
        val: Scalar,
        tag: Scalar,
        val_list: Vec<Scalar>,
        prt: Vec<Scalar>,
        raw: Vec<Scalar>,
    },
    /// `($val, undef, $conv)` for [`EvalSite::Other`]: the value and the
    /// conversion hash (a [`Scalar::HashRef`]).
    Other { val: Scalar, conv: Scalar },
    /// `($self, [$valPt, $format, $count])` for [`EvalSite::Condition`];
    /// the three are undef when the caller gave none.
    Condition {
        val_pt: Scalar,
        format: Scalar,
        count: Scalar,
    },
    /// `($self, $val, $tag, $tagInfo, $priority, @grps)` for
    /// [`EvalSite::HandleTagRawConv`] and [`EvalSite::FoundTagRawConv`].
    /// `tag_info` is the tag information hash (a [`Scalar::HashRef`]).
    /// `val_list` is `@val`: at FoundTag, a Composite tag's required raw
    /// values by index (`$val` is then the hash of their tag keys); empty
    /// otherwise.
    RawConv {
        val: Scalar,
        tag: Scalar,
        tag_info: Scalar,
        priority: Scalar,
        grps: Vec<Scalar>,
        val_list: Vec<Scalar>,
    },
    /// `($valuePtr)` for [`EvalSite::HandleTagStart`],
    /// [`EvalSite::ExifOffsetPt`], [`EvalSite::MakerNotesStart`] and
    /// [`EvalSite::MakerNotesOffsetPt`].
    ValuePtr { value_ptr: Scalar },
    /// `($valuePtr, $val)` for [`EvalSite::ExifStart`].
    ExifStart { value_ptr: Scalar, val: Scalar },
    /// `($start,$base)` for [`EvalSite::BinaryBase`], [`EvalSite::ExifBase`]
    /// and [`EvalSite::MakerNotesBase`].
    Base { start: Scalar, base: Scalar },
    /// `(%val, $size, $varSize, $self)` for [`EvalSite::BinaryFormatSize`].
    /// `val` is `%val` as a [`Scalar::HashRef`] (values by index).
    FormatSize {
        val: Scalar,
        size: Scalar,
        var_size: Scalar,
    },
    /// `($format, $varSize, $size, $dataPt, $pos)` for
    /// [`EvalSite::BinaryHook`].
    Hook {
        format: Scalar,
        var_size: Scalar,
        size: Scalar,
        data_pt: Scalar,
        pos: Scalar,
    },
    /// `($val, $dirStart)` for [`EvalSite::BinaryStart`].
    BinaryStart { val: Scalar, dir_start: Scalar },
    /// `($val, $et)` for [`EvalSite::BinaryIsOffset`] and
    /// [`EvalSite::ExifIsOffset`].
    IsOffset { val: Scalar },
    /// `($valuePtr, $valEnd, $size, $tagID, $wFlag)` for
    /// [`EvalSite::ExifFixOffsets`].
    FixOffsets {
        value_ptr: Scalar,
        val_end: Scalar,
        size: Scalar,
        tag_id: Scalar,
        w_flag: Scalar,
    },
    /// `($dirStart,$dataPos)` for [`EvalSite::ExifChangeBase`].
    ChangeBase { dir_start: Scalar, data_pos: Scalar },
    /// `($val, $dirData, $subdirStart, $size)` for
    /// [`EvalSite::ExifValidate`].
    Validate {
        val: Scalar,
        dir_data: Scalar,
        subdir_start: Scalar,
        size: Scalar,
    },
    /// `(%val, $size)` for [`EvalSite::CanonSerialFormat`]; `val` as in
    /// [`Vars::FormatSize`].
    SerialFormat { val: Scalar, size: Scalar },
    /// `($type)` for [`EvalSite::IccValidate`]: the type signature at the
    /// start of the tag's data.
    IccValidate { type_: Scalar },
    /// `($start)` for [`EvalSite::RiffBase`]: an absolute offset in the file.
    RiffBase { start: Scalar },
    /// `($dirData, $subdirStart, $size)` for
    /// [`EvalSite::CanonRawValidate`].
    CanonRawValidate {
        dir_data: Scalar,
        subdir_start: Scalar,
        size: Scalar,
    },
    /// `($valuePtr, $dataPt)` for [`EvalSite::Jpeg2000Start`].
    Jpeg2000Start { value_ptr: Scalar, data_pt: Scalar },
    /// `($self)` only, for [`EvalSite::ExifWrongBase`].
    SelfOnly,
}

/// What an evaluation sees: the reader and the site's variables.
pub struct EvalEnv<'a> {
    /// `$self` (`$et` at the module sites; see `binding::reader_names`).
    pub reader: &'a mut dyn Reader,
    pub vars: Vars,
}

/// `eval $text` at `site`: the value in the site's context (scalar, or
/// boolean for Conditions and Validate; the value is ignored at the void
/// sites, Hook and FixOffsets). A Perl `die` is [`PerlError::Die`] with
/// `$@`'s text; each site handles it as its Perl does (a warning at the
/// sites [`Reader::set_warning`] lists, `warn` and skip for the Format
/// counts, an undef or false result elsewhere).
pub fn eval(site: EvalSite, text: &[u8], env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    if let Some(port) = registry::hand_port(site, text) {
        return binding::at_site(site, || (port.port)(env));
    }
    eval_expression(site, text, env)
}

/// The single-expression evaluator alone, without the hand-port registry:
/// what [`eval`] does for a string that has no hand port. The milestone-1
/// expression experiment measures it on strings that have one too.
pub fn eval_expression(
    site: EvalSite,
    text: &[u8],
    env: &mut EvalEnv,
) -> Result<Scalar, PerlError> {
    binding::at_site(site, || {
        let parsed = parsed(text);
        let expr = parsed.as_ref().as_ref().map_err(|e| {
            PerlError::Unsupported(format!(
                "{} at {site:?} is neither a single expression nor hand-ported ({}): {}",
                site.kind(),
                e.0,
                String::from_utf8_lossy(text)
            ))
        })?;
        eval::eval_scalar(site, expr, env)
    })
}

type Parsed = Rc<Result<parse::Expr, parse::ParseError>>;

thread_local! {
    /// Each table string's parse, kept: the 259-file Canon slice evaluates
    /// its 387 single-expression strings about 60,000 times (about 232 per
    /// file), so without this most evaluations would reparse a text already
    /// parsed.
    static PARSED: RefCell<HashMap<Vec<u8>, Parsed>> = RefCell::new(HashMap::new());
}

/// `text` parsed, once per thread.
fn parsed(text: &[u8]) -> Parsed {
    if let Some(p) = PARSED.with(|c| c.borrow().get(text).cloned()) {
        return p;
    }
    let p = Rc::new(parse::parse(text));
    PARSED.with(|c| c.borrow_mut().insert(text.to_vec(), p.clone()));
    p
}

/// Call a code reference from a table at `site` with the arguments the site
/// passes (see [`EvalSite`]), in scalar context.
pub fn call_code(site: EvalSite, code: &CodeRef, env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let Some(port) = registry::code_port(code) else {
        return Err(PerlError::Unsupported(format!(
            "{} code reference at {site:?} is not ported: {code:?}",
            site.kind()
        )));
    };
    // the Perl arguments, without the ExifTool object (see CodePort)
    let args = match (&env.vars, site) {
        (Vars::Conv { val, .. }, EvalSite::ValueConv | EvalSite::PrintConv)
        | (Vars::RawConv { val, .. }, EvalSite::HandleTagRawConv | EvalSite::FoundTagRawConv) => {
            vec![val.clone()]
        }
        (Vars::Other { val, conv }, EvalSite::Other) => {
            vec![val.clone(), Scalar::Undef, conv.clone()]
        }
        (vars, _) => panic!("code reference at {site:?} with {vars:?}"),
    };
    binding::at_site(site, || (port.port)(env, &args))
}
