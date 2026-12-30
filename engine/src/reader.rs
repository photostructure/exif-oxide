//! The ExifTool object (`$self`) and the plumbing the ported subs share.
//!
//! Nothing here translates an ExifTool sub; the ports live in the files
//! named after their Perl files (`exiftool.rs`, `exif.rs`, ...). This file
//! holds what Perl gets for free: the object hash, hash and array access on
//! [`Scalar`] references, the tag tables as mutable Perl hashes, the
//! directory-information hash, dispatch of code references to their Rust
//! ports, and the calls into the expression evaluator.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use md5::Md5;

use crate::expr::{self, Context, EvalEnv, EvalSite, Reader, Vars};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::quicktime_stream::SampleTables;
use crate::random_access::RandomAccess;
use crate::tables::{self, CodeRef, PerlData};

/// `\$data`: the data a directory is read from. Shared and mutable, as a
/// Perl scalar reference is (DoProcessTIFF appends to it; LocateIFD can
/// patch an entry count in place).
pub type DataPt = Rc<RefCell<Vec<u8>>>;

pub fn new_data_pt(bytes: Vec<u8>) -> DataPt {
    Rc::new(RefCell::new(bytes))
}

/// An ExifTool object: the Perl object hash plus the file-scope state of
/// ExifTool.pm that the read path changes while it runs.
pub struct ExifTool {
    /// `$self`: every member ExifTool keeps in its object hash, as Perl
    /// values (`$$self{VALUE}`, `$$self{TAG_INFO}`, `$$self{Make}`, ...).
    pub(crate) members: PerlHash,
    /// ExifTool.pm's `$currentByteOrder` (and the `%unpackStd` it selects):
    /// `II` or `MM`.
    pub(crate) byte_order: [u8; 2],
    /// Whether this file set `byte_order`. If not, Perl's is the one an
    /// earlier file of the session left.
    pub(crate) byte_order_set: bool,
    /// How many ProcessDirectory calls are running.
    pub(crate) dir_depth: usize,
    /// ExifTool.pm's `$evalWarning`, set by `SetWarning`.
    pub(crate) eval_warning: Option<Vec<u8>>,
    /// `$1` as GetInfo leaves it for the table code GetValue runs. Its loop
    /// over the tags with a trailing "#" is the only place from which such
    /// code can see the match of a running sub.
    pub(crate) get_info_capture: Scalar,
    /// `$$self{RAF}`: the open file. The only RandomAccess object on the
    /// ported read path but for those over an embedded JPEG
    /// ([`DirInfo::raf_data`]), so a directory-information hash records only
    /// whether it carries it ([`DirInfo::raf`]).
    pub(crate) raf: Option<RandomAccess>,
    /// `$$self{ImageDataHash}`: the Digest::MD5 object, when the hash was
    /// requested.
    pub(crate) image_data_hash: Option<Md5>,
    /// `$$self{ItemPropertyContainer}`: the directory, table and process
    /// proc of the HEIF `ipco` box that ProcessMOV puts off.
    pub(crate) item_property_container: Option<(DirInfo, Scalar, Option<Scalar>)>,
    /// `$$self{ee}`: the sample tables of the track being read.
    pub(crate) ee: Option<SampleTables>,
}

impl ExifTool {
    /// `$$self{name}`, undef when absent.
    pub fn member(&self, name: &[u8]) -> Scalar {
        self.members.get(name).cloned().unwrap_or_default()
    }

    /// `$$self{name} = value`
    pub fn set_member(&mut self, name: &[u8], value: Scalar) {
        self.members.insert(name.to_vec(), value);
    }

    /// `delete $$self{name}`
    pub fn delete_member(&mut self, name: &[u8]) -> Option<Scalar> {
        self.members.remove(name)
    }

    /// `$$self{name}` as a hash, created empty when absent (Perl's
    /// autovivification of `$$self{name}{...}`).
    pub fn member_hash(&mut self, name: &[u8]) -> Scalar {
        let slot = self.members.entry(name.to_vec()).or_default();
        if !slot.is_defined() {
            *slot = Scalar::new_hash(PerlHash::new());
        }
        slot.clone()
    }

    /// `$$self{OPTIONS}{name}`
    pub fn option(&self, name: &str) -> Scalar {
        hget(&self.member(b"OPTIONS"), name.as_bytes())
    }

    /// `$$self{OPTIONS}{name} = value`
    pub fn set_option(&mut self, name: &str, value: Scalar) {
        let options = self.member_hash(b"OPTIONS");
        hset(&options, name.as_bytes(), value);
    }
}

// ---------------------------------------------------------------------------
// Perl hash and array access on references

/// `$$h{key}`: undef when the key is absent. `h` must be a hash reference.
pub fn hget(h: &Scalar, key: &[u8]) -> Scalar {
    match h {
        Scalar::HashRef(map) => map.borrow().get(key).cloned().unwrap_or_default(),
        Scalar::Undef => Scalar::Undef,
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// `exists $$h{key}`
pub fn hexists(h: &Scalar, key: &[u8]) -> bool {
    match h {
        Scalar::HashRef(map) => map.borrow().contains_key(key),
        Scalar::Undef => false,
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// `$$h{key} = value`
pub fn hset(h: &Scalar, key: &[u8], value: Scalar) {
    match h {
        Scalar::HashRef(map) => {
            map.borrow_mut().insert(key.to_vec(), value);
        }
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// `delete $$h{key}`
pub fn hdelete(h: &Scalar, key: &[u8]) -> Option<Scalar> {
    match h {
        Scalar::HashRef(map) => map.borrow_mut().remove(key),
        Scalar::Undef => None,
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// `$$h{key}` as a hash, created when absent (autovivification).
pub fn hhash(h: &Scalar, key: &[u8]) -> Scalar {
    let Scalar::HashRef(map) = h else {
        panic!("not a hash reference: {h:?}")
    };
    let mut map = map.borrow_mut();
    let slot = map.entry(key.to_vec()).or_default();
    if !slot.is_defined() {
        *slot = Scalar::new_hash(PerlHash::new());
    }
    slot.clone()
}

/// `keys %$h`, in Perl's `sort keys` order (byte order).
pub fn hkeys(h: &Scalar) -> Vec<Vec<u8>> {
    match h {
        Scalar::HashRef(map) => map.borrow().keys().cloned().collect(),
        Scalar::Undef => Vec::new(),
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// `scalar(%$h)` as a truth value: whether the hash has any keys.
pub fn hnonempty(h: &Scalar) -> bool {
    match h {
        Scalar::HashRef(map) => !map.borrow().is_empty(),
        Scalar::Undef => false,
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// `@$a` (empty for undef).
pub fn aitems(a: &Scalar) -> Vec<Scalar> {
    match a {
        Scalar::ArrayRef(items) => items.borrow().clone(),
        Scalar::Undef => Vec::new(),
        other => panic!("not an array reference: {other:?}"),
    }
}

/// `push @$a, value`
pub fn apush(a: &Scalar, value: Scalar) {
    match a {
        Scalar::ArrayRef(items) => items.borrow_mut().push(value),
        other => panic!("not an array reference: {other:?}"),
    }
}

/// Two references are the same Perl reference (`$a eq $b` on references).
pub fn same_ref(a: &Scalar, b: &Scalar) -> bool {
    match (a, b) {
        (Scalar::HashRef(x), Scalar::HashRef(y)) => Rc::ptr_eq(x, y),
        (Scalar::ArrayRef(x), Scalar::ArrayRef(y)) => Rc::ptr_eq(x, y),
        (Scalar::ScalarRef(x), Scalar::ScalarRef(y)) => Rc::ptr_eq(x, y),
        (Scalar::CodeRef(x), Scalar::CodeRef(y)) => x == y,
        _ => false,
    }
}

/// An integer value used as a byte offset or count. Perl keeps these as
/// numbers of any kind; the ported code needs an exact integer and refuses
/// anything else rather than truncating. It adds these to file positions and
/// multiplies them by value sizes, so it also refuses one past 2**53, far
/// beyond any file, to keep the results within 64 bits.
pub fn as_offset(value: &Scalar) -> Result<i64, PerlError> {
    match value.num() {
        crate::perl::Num::IV(i) if i.unsigned_abs() <= 1 << 53 => Ok(i),
        _ if !value.is_defined() => Ok(0),
        other => Err(PerlError::Unsupported(format!(
            "offset {other:?}, not an integer within 2**53"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Tag tables as Perl hashes

/// The extracted package data, as the ported code sees it: mutable Perl
/// hashes. ExifTool changes its tables while it runs (SetupTagTable fills in
/// `Name`, `Table` and `TagID`; GetTagInfoList turns a bare name into a
/// hash; AddCompositeTags fills the Composite table), so each thread gets
/// its own copy, made on first use, with references shared as in Perl: the
/// same extracted `@ref` id always gives the same [`Scalar`] reference.
#[derive(Default)]
pub(crate) struct PackageState {
    /// Converted values by `@ref` id or variable id.
    by_id: HashMap<String, Scalar>,
    /// ExifTool.pm's `%allTables` (tables GetTagTable has set up).
    pub(crate) all_tables: HashMap<Vec<u8>, Scalar>,
    /// ExifTool.pm's `@tableOrder`.
    pub(crate) table_order: Vec<Vec<u8>>,
    /// Modules whose bodies have run (`%INC`).
    pub(crate) loaded: Vec<String>,
    /// ExifTool.pm's `%compositeID`.
    pub(crate) composite_id: HashMap<Vec<u8>, Vec<Vec<u8>>>,
    /// Whether the current command is at its last file.
    last_file: bool,
    /// Whether the current command has read its last file to the end.
    files_read: bool,
    /// Whether the session has a command that the engine didn't answer, and
    /// whose files it didn't read to the end.
    unanswered: bool,
    /// What the engine read past in the current file.
    skipped: Option<Skipped>,
    /// Whether the session has an ICC profile that the engine read past.
    profile_skipped: bool,
    /// The flattened structure fields that were added while ExifTool's tables
    /// were known: the table's name and the field's ID.
    known_fields: HashSet<(Vec<u8>, Vec<u8>)>,
}

/// Data that the engine can't read, but whose effect on ExifTool's reading is
/// known, so that it reads on to the end of the file (see [`read_past`]).
struct Skipped {
    /// Why the command has no answer.
    cause: String,
    /// Names of tags whose values depend on the order of a Perl hash.
    hash_order: HashSet<Vec<u8>>,
}

thread_local! {
    pub(crate) static PACKAGES: RefCell<PackageState> = RefCell::new(PackageState::default());
}

/// Marks the session when a command ends without an answer before its last file
/// is read (see [`file_is_read`]). ExifTool answers that command instead, and
/// what it adds to its tables while reading stays there for the session's later
/// commands, unknown to the engine.
///
/// So whether the engine answers a file can depend on the commands before it:
/// after one that stops while its file is read, a file may be Unsupported
/// that is answered in the other order. This is intended. Every answer the
/// engine does give is still ExifTool's.
pub(crate) struct Unanswered(());

impl Unanswered {
    /// At the start of a command.
    pub(crate) fn new() -> Self {
        PACKAGES.with(|p| p.borrow_mut().files_read = false);
        Unanswered(())
    }
}

/// The current command comes to its next file, and `last` says whether it is
/// the last one. When the engine stops at an earlier file, or before it opens
/// this one, ExifTool still reads the files that are left.
pub(crate) fn start_file(last: bool) {
    PACKAGES.with(|p| {
        let mut packages = p.borrow_mut();
        packages.last_file = last;
        packages.files_read = false;
    });
}

/// The current file is read to its end. After a command's last file, the engine
/// has made the changes to its tables that ExifTool makes. What ExifTool still
/// adds after this (ExtractMPImages' tags) depends only on the tag's ID.
pub(crate) fn file_is_read() {
    PACKAGES.with(|p| {
        let mut packages = p.borrow_mut();
        packages.files_read = packages.last_file;
    });
}

/// Read on after data that the engine can't read. The command has no answer,
/// for this cause, but its tables stay ExifTool's if the rest of the file is
/// read. This is only for data whose reader changes nothing that a later file's
/// answer, or the rest of this file's reading, depends on.
pub(crate) fn read_past(cause: String) {
    PACKAGES.with(|p| {
        p.borrow_mut().skipped.get_or_insert(Skipped {
            cause,
            hash_order: HashSet::new(),
        });
    });
}

/// [`read_past`] a place where the values of the tags with these names depend on
/// the order of a Perl hash.
pub(crate) fn read_past_hash_order(cause: String, names: Vec<Vec<u8>>) {
    read_past(cause);
    PACKAGES.with(|p| {
        let mut packages = p.borrow_mut();
        let skipped = packages.skipped.as_mut().expect("read_past sets it");
        skipped.hash_order.extend(names);
    });
}

/// Whether `$$self{VALUE}{$tag}` depends on the order of a Perl hash.
pub(crate) fn depends_on_hash_order(tag: &[u8]) -> bool {
    let depends = |skipped: &Skipped| skipped.hash_order.contains(tag);
    PACKAGES.with(|p| p.borrow().skipped.as_ref().is_some_and(depends))
}

/// [`read_past`] an ICC profile. A profile only changes ICC_Profile.pm's tables,
/// which are unknown from here on (see [`needs_known_profiles`]).
pub(crate) fn read_past_profile(cause: String) {
    read_past(cause);
    PACKAGES.with(|p| p.borrow_mut().profile_skipped = true);
}

/// At the end of a file: why it has no answer, if the engine read past anything.
pub(crate) fn take_skipped() -> Option<String> {
    PACKAGES
        .with(|p| p.borrow_mut().skipped.take())
        .map(|skipped| skipped.cause)
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        if PACKAGES.with(|p| p.borrow().files_read) {
            return;
        }
        PACKAGES.with(|p| p.borrow_mut().unanswered = true);
        crate::item_list::forget_keys();
        // (which that command's PNG file may have set)
        crate::png::set_color_type(Scalar::Undef);
    }
}

/// A place where an entry that ExifTool added to a table for an earlier file
/// changes the answer: Unsupported after a command that the engine didn't
/// answer. A ported sub that adds a tag needs this wherever the tag's
/// information depends on more than its ID, or another sub looks it up.
pub(crate) fn needs_known_tables(what: &str) -> Result<(), PerlError> {
    known_if(PACKAGES.with(|p| !p.borrow().unanswered), what)
}

/// [`needs_known_tables`] for ICC_Profile.pm's tables.
pub(crate) fn needs_known_profiles(what: &str) -> Result<(), PerlError> {
    let known = PACKAGES.with(|p| {
        let packages = p.borrow();
        !packages.unanswered && !packages.profile_skipped
    });
    known_if(known, what)
}

fn known_if(known: bool, what: &str) -> Result<(), PerlError> {
    if !known {
        return Err(PerlError::Unsupported(format!(
            "{what}, after a command that the engine didn't answer"
        )));
    }
    Ok(())
}

/// XMP.pm's AddFlattenedTags has set up this structure field. It does so once
/// for a session, no two structures share a field's ID, and nothing changes the
/// entry afterwards. So if the tables are known now, the entry is ExifTool's for
/// the rest of the session.
pub(crate) fn field_is_added(table: &Scalar, id: &[u8]) {
    PACKAGES.with(|p| {
        let mut packages = p.borrow_mut();
        if !packages.unanswered {
            packages.known_fields.insert(field_key(table, id));
        }
    });
}

/// [`needs_known_tables`] for a structure field's entry (see [`field_is_added`]).
pub(crate) fn needs_known_field(table: &Scalar, id: &[u8], what: &str) -> Result<(), PerlError> {
    if PACKAGES.with(|p| p.borrow().known_fields.contains(&field_key(table, id))) {
        return Ok(());
    }
    needs_known_tables(what)
}

fn field_key(table: &Scalar, id: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let name = hget(table, b"TABLE_NAME").to_bytes().into_owned();
    (name, id.to_vec())
}

/// A package variable as a Perl value, by its id (`%Image::ExifTool::Exif::Main`,
/// `my @Image::ExifTool::availableOptions`). Undef when the package has no
/// such variable; Unsupported when the package's data is not embedded.
pub fn package_var(id: &str) -> Result<Scalar, PerlError> {
    if let Some(v) = PACKAGES.with(|p| p.borrow().by_id.get(id).cloned()) {
        return Ok(v);
    }
    let data = tables::package_var(id)
        .map_err(|e| PerlError::Unsupported(format!("package {} is not embedded", e.package)))?;
    let Some(data) = data else {
        return Ok(Scalar::Undef);
    };
    let value = to_scalar(data);
    PACKAGES.with(|p| p.borrow_mut().by_id.insert(id.to_owned(), value.clone()));
    Ok(value)
}

/// Assign to a package scalar, such as `$Image::ExifTool::PNG::colorType`.
pub(crate) fn set_package_var(id: &str, value: Scalar) {
    PACKAGES.with(|p| p.borrow_mut().by_id.insert(id.to_owned(), value));
}

/// Convert extracted data to a Perl value. Hashes and arrays become
/// references (a package hash `%X` is held as the reference `\%X`).
fn to_scalar(data: &'static PerlData) -> Scalar {
    match data {
        PerlData::Undef => Scalar::Undef,
        PerlData::Int(i) => Scalar::Int(*i),
        PerlData::Float(f) => Scalar::Float(*f),
        PerlData::Str(s) => {
            assert!(!s.is_utf8(), "UTF-8 flagged strings are not modeled: {s:?}");
            Scalar::Str(s.as_bytes().to_vec())
        }
        PerlData::Array(items) => Scalar::new_array(items.iter().map(to_scalar).collect()),
        PerlData::Hash(hash) => Scalar::new_hash(
            hash.iter()
                .map(|(k, v)| {
                    assert!(!k.is_utf8(), "UTF-8 flagged keys are not modeled: {k:?}");
                    (k.as_bytes().to_vec(), to_scalar(v))
                })
                .collect(),
        ),
        PerlData::ScalarRef(inner) => Scalar::new_scalar_ref(to_scalar(inner)),
        PerlData::Code(code) => Scalar::CodeRef(code_name(code).into()),
        // \*STDOUT (the TextOut option): a reference, as `ref` needs.
        PerlData::GlobRef(name) | PerlData::Glob(name) => {
            Scalar::new_scalar_ref(Scalar::from(name.as_ref()))
        }
        PerlData::Regexp { pattern, flags } => {
            panic!("qr// values are not modeled: {pattern:?} {flags}")
        }
        PerlData::Ref(id) => {
            if let Some(v) = PACKAGES.with(|p| p.borrow().by_id.get(id.as_ref()).cloned()) {
                return v;
            }
            // Register an empty hash or array under the id before converting
            // its contents, so data that refers to itself (XMP2.pl's ics
            // TagStructure, XMP.pm's crs CorrectionMasks) gets this same reference
            // back instead of recursing forever.
            let target = tables::resolve(id);
            let shell = match target {
                PerlData::Hash(_) => Scalar::new_hash(PerlHash::new()),
                PerlData::Array(_) => Scalar::new_array(Vec::new()),
                _ => {
                    let value = to_scalar(target);
                    return PACKAGES.with(|p| {
                        p.borrow_mut()
                            .by_id
                            .entry(id.to_string())
                            .or_insert(value)
                            .clone()
                    });
                }
            };
            PACKAGES.with(|p| p.borrow_mut().by_id.insert(id.to_string(), shell.clone()));
            match (to_scalar(target), &shell) {
                (Scalar::HashRef(full), Scalar::HashRef(s)) => {
                    *s.borrow_mut() = std::mem::take(&mut *full.borrow_mut());
                }
                (Scalar::ArrayRef(full), Scalar::ArrayRef(s)) => {
                    *s.borrow_mut() = std::mem::take(&mut *full.borrow_mut());
                }
                _ => unreachable!("a hash converts to a hash reference, an array to an array"),
            }
            shell
        }
    }
}

/// The name a [`Scalar::CodeRef`] holds for a code reference: the sub's
/// full name, or `file:line` (with a `/` in the file) for an anonymous sub.
pub fn code_name(code: &CodeRef) -> String {
    match code {
        CodeRef::Named(name) => name.to_string(),
        CodeRef::Anon { file, line } => format!("{file}:{line}"),
    }
}

/// The code reference a [`Scalar::CodeRef`] name stands for (see
/// [`code_name`]).
pub fn code_ref_of(name: &str) -> CodeRef {
    match name.rsplit_once(':') {
        Some((file, line)) if file.contains('/') => CodeRef::Anon {
            file: file.into(),
            line: line.parse().expect("anonymous sub line"),
        },
        _ => CodeRef::Named(name.into()),
    }
}

// ---------------------------------------------------------------------------
// Directory information

/// A directory-information hash (`%dirInfo`), with the keys the ported read
/// path sets or reads. `None` is a key that does not exist.
#[derive(Clone, Default, Debug)]
pub struct DirInfo {
    pub data_pt: Option<DataPt>,
    pub data_pos: Option<i64>,
    pub data_len: Option<i64>,
    pub dir_start: Option<i64>,
    pub dir_len: Option<i64>,
    pub base: Option<i64>,
    /// `RAF`: whether the hash carries `$$self{RAF}` (see [`ExifTool::raf`]).
    pub raf: bool,
    /// `RAF`, when it is a new `File::RandomAccess` over this data instead.
    pub raf_data: Option<Vec<u8>>,
    pub dir_name: Option<Vec<u8>>,
    pub name: Option<Vec<u8>>,
    pub parent: Option<Vec<u8>>,
    pub multi: Option<Scalar>,
    pub tag_info: Option<Scalar>,
    pub dir_id: Option<Scalar>,
    pub fix_base: Option<Scalar>,
    pub fix_offsets: Option<Scalar>,
    pub entry_based: Option<Scalar>,
    pub sub_ifd: Option<Scalar>,
    pub subdir: Option<Scalar>,
    pub maker_note_addr: Option<i64>,
    pub no_fix_base: bool,
    pub relative: Option<Scalar>,
    pub fixed_by: Option<i64>,
    pub min_offset: Option<i64>,
    pub not_dup: bool,
    pub dir_end: Option<i64>,
    pub bytes_from_end: Option<i64>,
    pub image_data: Option<Vec<u8>>,
    /// `LastFPXR`: whether this is the last FPXR segment of a JPEG.
    pub last_fpxr: bool,
    /// `Offset`: how far before the end of the file a trailer ends.
    pub offset: Option<i64>,
    /// `ZeroOffsetOK`: whether a value's offset may be less than 8.
    pub zero_offset_ok: bool,
    /// `TestBuff`: ExtractInfo's first bytes of the file.
    pub test_buff: Option<Vec<u8>>,
    /// `Value`: what ProcessBinaryPLIST read. (Also the error string that
    /// ProcessX3FDirectory returns.)
    pub value: Option<Scalar>,
    /// `HasData`: whether a QuickTime directory's atoms can hold `data` atoms.
    pub has_data: bool,
    /// `MixedTags`: whether ProcessBinaryData ignores the table's IDs that
    /// aren't integers.
    pub mixed_tags: bool,
    /// `Nesting`: how many CIFF directories this one is inside.
    pub nesting: i64,
    /// `BlockInfo`: the tag information for extracting the directory as a
    /// block.
    pub block_info: Option<Scalar>,
    /// `NoBlockSave`: whether FoundXMP already saved this JUMBF data.
    pub no_block_save: bool,
    /// `XMPParseOpts`: the subs of another module that ParseXMPElement calls.
    pub xmp_parse_opts: Option<Scalar>,
}

// ---------------------------------------------------------------------------
// Expressions

/// What an evaluation left: its result (outer `Err` only for
/// Unsupported; inner `Err` is a Perl `die` with `$@`'s text) and the site
/// variables after it ran.
pub struct Evaluated {
    pub result: Result<Scalar, String>,
    pub vars: Vars,
}

/// `eval $text` at an eval site, through the expression evaluator.
pub fn eval_string(
    et: &mut ExifTool,
    site: EvalSite,
    text: &[u8],
    vars: Vars,
) -> Result<Evaluated, PerlError> {
    #[cfg(test)]
    if crate::replay::active() {
        return crate::replay::eval(et, site, Err(text), vars);
    }
    #[cfg(test)]
    crate::trace_check::begin(et, site, Err(text), &vars);
    let mut env = EvalEnv { reader: et, vars };
    let result = expr::eval(site, text, &mut env);
    let vars = env.vars;
    #[cfg(test)]
    crate::trace_check::end(et, &result, &vars);
    finish(result, vars)
}

/// `&$code(...)` for a code reference from a table, through the evaluator's
/// hand ports.
pub fn call_code(
    et: &mut ExifTool,
    site: EvalSite,
    code: &str,
    vars: Vars,
) -> Result<Evaluated, PerlError> {
    #[cfg(test)]
    if crate::replay::active() {
        return crate::replay::eval(et, site, Ok(code), vars);
    }
    #[cfg(test)]
    crate::trace_check::begin(et, site, Ok(code), &vars);
    let code = code_ref_of(code);
    let mut env = EvalEnv { reader: et, vars };
    let result = expr::call_code(site, &code, &mut env);
    let vars = env.vars;
    #[cfg(test)]
    crate::trace_check::end(et, &result, &vars);
    finish(result, vars)
}

pub(crate) fn finish(
    result: Result<Scalar, PerlError>,
    vars: Vars,
) -> Result<Evaluated, PerlError> {
    let result = match result {
        Ok(v) => Ok(v),
        Err(PerlError::Die(msg)) => Err(msg),
        Err(unsupported) => return Err(unsupported),
    };
    Ok(Evaluated { result, vars })
}

impl Reader for ExifTool {
    fn member(&self, name: &[u8]) -> Option<Scalar> {
        self.members.get(name).cloned()
    }

    fn set_member(&mut self, name: &[u8], value: Scalar) {
        ExifTool::set_member(self, name, value);
    }

    fn delete_member(&mut self, name: &[u8]) -> Option<Scalar> {
        ExifTool::delete_member(self, name)
    }

    fn option(&self, name: &str) -> Scalar {
        crate::exiftool::options_get(self, name)
    }

    fn set_warning(&mut self, text: &[u8]) {
        #[cfg(test)]
        crate::trace_check::warned(text);
        crate::exiftool::set_warning(self, text);
    }

    fn in_extract(&self) -> bool {
        ExifTool::member(self, b"InExtract").is_true()
    }

    fn outer_capture(&self) -> Scalar {
        self.get_info_capture.clone()
    }

    fn call(
        &mut self,
        sub: &str,
        args: &[Scalar],
        context: Context,
    ) -> Result<Vec<Scalar>, PerlError> {
        crate::exiftool::call_sub(self, sub, args, context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // XMP2.pl's ics TagStructure holds a SubLabels field whose Struct is the
    // structure itself:
    //   perl -Ithird-party/exiftool/lib -MImage::ExifTool -MImage::ExifTool::XMP \
    //     -e 'Image::ExifTool::GetTagTable("Image::ExifTool::XMP::ics");
    //         my $s = $Image::ExifTool::XMP::ics{TagStructure}{Struct};
    //         print $s == $$s{SubLabels}{Struct} ? "same\n" : "different\n"'
    // prints "same".
    #[test]
    fn self_referential_table_data_keeps_reference_identity() {
        let ics = package_var("%Image::ExifTool::XMP::ics").expect("XMP is embedded");
        let structure = hget(&hget(&ics, b"TagStructure"), b"Struct");
        let sub_labels = hget(&hget(&structure, b"SubLabels"), b"Struct");
        assert!(same_ref(&structure, &sub_labels));
    }
}
