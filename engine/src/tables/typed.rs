//! Typed, read-only views of ExifTool tag tables.
//!
//! A view wraps a `&'static` hash from the decoded data; nothing is copied.
//! [`check_table`] runs once per table before its first view is handed out,
//! so the typed accessors here never meet a value of the wrong shape, and a
//! key ExifTool adds in a later release fails the check instead of being
//! ignored. The key lists name every key the slice's tables use: the ones
//! documented in `third-party/exiftool/lib/Image/ExifTool/README`, plus the
//! undocumented ones the read path reads (`ReadFromRAF`, `LeicaTrailer`,
//! `PSRaw`, `LongBinary`, `IsPhaseOne` in Exif.pm's ProcessExif;
//! `PossiblePreview`) and the undocumented ones QuickTime.pm's tables hold
//! (`CanCreate`, `IText`, `MediaType`, `NoDecode`, `Triplet`, `WriteLast`;
//! SubDirectory `HasData`, `IgnoreProp`) and Nikon.pm's (`AlwaysDecrypt`,
//! `Encoding`; SubDirectory `DecryptStart`, `DirOffset`), ASF.pm's
//! (SubDirectory `Size`) and FlashPix.pm's (`Multi`; SubDirectory
//! `DirStart`, which only its reader of FPX files reads) and RIFF.pm's
//! (`SetGroups`), Google.pm's (`IsProtobuf`) and GIF.pm's
//! (`IncludeLengthBytes`, `Terminator`) and Matroska.pm's (`NoSave`,
//! `NotEBML`, `SeekInfo`). `Prinonv` and `Printconv` are a misspelled
//! `PrintConv` in NikonCustom.pm and Matroska.pm, which ExifTool ignores too.

use std::fmt;

use super::data::{CodeRef, PerlArray, PerlData, PerlHash, PerlStr};

macro_rules! key_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $($variant:ident = $text:literal,)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($variant,)* }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant,)*];

            /// The key as it appears in the Perl hash.
            pub fn name(self) -> &'static str {
                match self { $($name::$variant => $text,)* }
            }

            pub fn from_name(key: &[u8]) -> Option<$name> {
                match key { $(k if k == $text.as_bytes() => Some($name::$variant),)* _ => None }
            }
        }
    };
}

key_enum! {
    /// Table-level keys: ExifTool's `%specialTags` (ExifTool.pm). Every
    /// other key of a tag table is a tag ID.
    pub enum Directive {
        TableName = "TABLE_NAME",
        ShortName = "SHORT_NAME",
        ProcessProc = "PROCESS_PROC",
        WriteProc = "WRITE_PROC",
        CheckProc = "CHECK_PROC",
        Groups = "GROUPS",
        Format = "FORMAT",
        FirstEntry = "FIRST_ENTRY",
        TagPrefix = "TAG_PREFIX",
        PrintConv = "PRINT_CONV",
        Writable = "WRITABLE",
        TableDesc = "TABLE_DESC",
        Notes = "NOTES",
        IsOffset = "IS_OFFSET",
        IsSubdir = "IS_SUBDIR",
        ExtractUnknown = "EXTRACT_UNKNOWN",
        Namespace = "NAMESPACE",
        Preferred = "PREFERRED",
        SrcTable = "SRC_TABLE",
        Priority = "PRIORITY",
        Avoid = "AVOID",
        WriteGroup = "WRITE_GROUP",
        LangInfo = "LANG_INFO",
        Vars = "VARS",
        DataMember = "DATAMEMBER",
        SetGroup1 = "SET_GROUP1",
        Permanent = "PERMANENT",
        InitTable = "INIT_TABLE",
    }
}

key_enum! {
    /// Keys of a tag information hash. Write-side keys are kept too: the read
    /// path reads some of them (HandleTag reads `Writable`).
    pub enum TagInfoKey {
        AddedUnknown = "AddedUnknown",
        AdjustSize = "AdjustSize",
        AllowGroup = "AllowGroup",
        AlwaysDecrypt = "AlwaysDecrypt",
        AutoSplit = "AutoSplit",
        Avoid = "Avoid",
        Binary = "Binary",
        BitShift = "BitShift",
        BitsPerWord = "BitsPerWord",
        BitsTotal = "BitsTotal",
        BlockExtract = "BlockExtract",
        ByteOrder = "ByteOrder",
        CanCreate = "CanCreate",
        ChangeBase = "ChangeBase",
        Combine = "Combine",
        CompressedPLIST = "CompressedPLIST",
        Condition = "Condition",
        ConvertBinary = "ConvertBinary",
        Count = "Count",
        DataMember = "DataMember",
        DataTag = "DataTag",
        DelCheck = "DelCheck",
        DelGroup = "DelGroup",
        DelValue = "DelValue",
        Deletable = "Deletable",
        Description = "Description",
        Desire = "Desire",
        DontRead = "DontRead",
        Drop = "Drop",
        Encoding = "Encoding",
        EntryBased = "EntryBased",
        FakeTag = "FakeTag",
        FixCount = "FixCount",
        FixFormat = "FixFormat",
        FixedSize = "FixedSize",
        Flags = "Flags",
        Flat = "Flat",
        FlatName = "FlatName",
        Flattened = "Flattened",
        Format = "Format",
        Groups = "Groups",
        Hidden = "Hidden",
        Hook = "Hook",
        IncludeLengthBytes = "IncludeLengthBytes",
        Index = "Index",
        Inhibit = "Inhibit",
        IsComposite = "IsComposite",
        IsImageData = "IsImageData",
        IsList = "IsList",
        IsOffset = "IsOffset",
        IsOverwriting = "IsOverwriting",
        IsPhaseOne = "IsPhaseOne",
        IsProtobuf = "IsProtobuf",
        IText = "IText",
        JumbfSuffix = "JUMBF_Suffix",
        LangCode = "LangCode",
        LargeTag = "LargeTag",
        LeicaTrailer = "LeicaTrailer",
        List = "List",
        LongBinary = "LongBinary",
        MakerNotes = "MakerNotes",
        MakerPreview = "MakerPreview",
        Mandatory = "Mandatory",
        Mask = "Mask",
        MediaType = "MediaType",
        Multi = "Multi",
        Module = "Module",
        Name = "Name",
        Namespace = "Namespace",
        NestedHtmlDump = "NestedHtmlDump",
        NewTagID = "NewTagID",
        NoDecode = "NoDecode",
        NoSave = "NoSave",
        NoSubStruct = "NoSubStruct",
        NonStandard = "NonStandard",
        NotEBML = "NotEBML",
        NotFlat = "NotFlat",
        NotIFD = "NotIFD",
        NotRealPair = "NotRealPair",
        // (MIE.pm has ImageStabilization's `%offOn` outside a PrintConv, which
        // ExifTool never reads)
        OffMisplaced = "0",
        OnMisplaced = "1",
        // (Pentax.pm and Jpeg2000.pm have one misspelled key each and Sony.pm
        // two, which ExifTool never reads)
        NoteMisspelled = "Note",
        Notes = "Notes",
        NotesMisspelled = "NOTES",
        OffsetPair = "OffsetPair",
        OtherLang = "OtherLang",
        Override = "Override",
        PanasonicHack = "PanasonicHack",
        ParentTagInfo = "ParentTagInfo",
        Permanent = "Permanent",
        PossiblePreview = "PossiblePreview",
        Preferred = "Preferred",
        PreservePadding = "PreservePadding",
        Prinonv = "Prinonv",
        PrintConv = "PrintConv",
        PrintConvMisspelled = "Printconv",
        PrintConvColumns = "PrintConvColumns",
        PrintConvInv = "PrintConvInv",
        PrintHex = "PrintHex",
        PrintInt = "PrintInt",
        PrintSort = "PrintSort",
        PrintString = "PrintString",
        Priority = "Priority",
        PropertyPath = "PropertyPath",
        Protected = "Protected",
        ProtectedMisspelled = "Protectd",
        PSRaw = "PSRaw",
        PutFirst = "PutFirst",
        RawConv = "RawConv",
        RawConvInv = "RawConvInv",
        RawJoin = "RawJoin",
        ReadFromRAF = "ReadFromRAF",
        Relist = "Relist",
        Require = "Require",
        Resource = "Resource",
        RootTagInfo = "RootTagInfo",
        SeekInfo = "SeekInfo",
        SeparateTable = "SeparateTable",
        SetBase = "SetBase",
        SetGroups = "SetGroups",
        SetResourceName = "SetResourceName",
        Shift = "Shift",
        SrcTagInfo = "SrcTagInfo",
        Struct = "Struct",
        StructType = "StructType",
        SubDirectory = "SubDirectory",
        SubDirectoryMisspelled = "Subdirectory",
        SubDoc = "SubDoc",
        SubIFD = "SubIFD",
        Table = "Table",
        TagID = "TagID",
        Terminator = "Terminator",
        Triplet = "Triplet",
        TruncateOK = "TruncateOK",
        Units = "Units",
        Unknown = "Unknown",
        Validate = "Validate",
        ValueConv = "ValueConv",
        ValueConvInv = "ValueConvInv",
        Writable = "Writable",
        WriteAlso = "WriteAlso",
        WriteCheck = "WriteCheck",
        WriteCondition = "WriteCondition",
        WriteGroup = "WriteGroup",
        WriteHook = "WriteHook",
        WriteLast = "WriteLast",
        WriteNothing = "WriteNothing",
        WriteOnly = "WriteOnly",
        WritePseudo = "WritePseudo",
        WrongBase = "WrongBase",
        ITXt = "iTXt",
    }
}

key_enum! {
    /// Keys of a `SubDirectory` hash.
    pub enum SubDirKey {
        TagTable = "TagTable",
        Start = "Start",
        OffsetPt = "OffsetPt",
        Base = "Base",
        EntryBased = "EntryBased",
        MaxSubdirs = "MaxSubdirs",
        ByteOrder = "ByteOrder",
        Validate = "Validate",
        ProcessProc = "ProcessProc",
        WriteProc = "WriteProc",
        DirName = "DirName",
        FixBase = "FixBase",
        AutoFix = "AutoFix",
        FixOffsets = "FixOffsets",
        RelativeBase = "RelativeBase",
        Multi = "Multi",
        Magic = "Magic",
        HasData = "HasData",
        IgnoreProp = "IgnoreProp",
        DecryptStart = "DecryptStart",
        DirOffset = "DirOffset",
        Size = "Size",
        DirStart = "DirStart",
    }
}

/// A tag table: a package hash looked up by name (see
/// [`super::get_tag_table`]). Copying the view is free; two views are the
/// same table when [`TagTable::raw`] points at the same hash.
#[derive(Clone, Copy)]
pub struct TagTable {
    pub(super) name: &'static str,
    pub(super) raw: &'static PerlHash,
}

impl TagTable {
    /// The full table name, such as `Image::ExifTool::Canon::Main`.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The whole hash: directives and tag entries.
    pub fn raw(&self) -> &'static PerlHash {
        self.raw
    }

    pub fn directive(&self, d: Directive) -> Option<&'static PerlData> {
        self.raw.get(d.name().as_bytes())
    }

    /// The entry for a tag ID, following a reference to a shared list (as
    /// Exif::Main's MakerNote entry refers to `@MakerNotes::Main`). `None`
    /// for a directive key.
    pub fn entry(&self, tag_id: &[u8]) -> Option<TagEntry> {
        if Directive::from_name(tag_id).is_some() {
            return None;
        }
        self.raw.get(tag_id).map(TagEntry::of)
    }

    /// Tag entries (directives skipped), in Perl's `sort keys` order.
    pub fn entries(&self) -> impl Iterator<Item = (&'static PerlStr, TagEntry)> {
        self.raw
            .iter()
            .filter(|(k, _)| Directive::from_name(k.as_bytes()).is_none())
            .map(|(k, v)| (k, TagEntry::of(v)))
    }
}

impl fmt::Debug for TagTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TagTable({})", self.name)
    }
}

/// One table entry, as Perl's GetTagInfoList reads it.
#[derive(Clone, Copy, Debug)]
pub enum TagEntry {
    /// A bare string: the tag name (GetTagInfoList turns it into
    /// `{ Name => $string }` on first use).
    Name(&'static PerlStr),
    /// One tag information hash.
    Info(TagInfo),
    /// A list of tag information hashes; the first whose Condition passes is
    /// used.
    Variants(Variants),
}

impl TagEntry {
    fn of(value: &'static PerlData) -> TagEntry {
        match value.follow() {
            PerlData::Str(s) => TagEntry::Name(s),
            PerlData::Hash(h) => TagEntry::Info(TagInfo { raw: h }),
            PerlData::Array(a) => TagEntry::Variants(Variants { raw: a }),
            other => unreachable!("check_table admits no entry like {other:?}"),
        }
    }
}

/// A list of tag information hashes, in declaration order.
#[derive(Clone, Copy, Debug)]
pub struct Variants {
    raw: &'static PerlArray,
}

impl Variants {
    pub fn raw(&self) -> &'static PerlArray {
        self.raw
    }

    pub fn len(&self) -> usize {
        self.raw.len()
    }

    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }

    /// The tag info at `index`; panics when out of range.
    pub fn get(&self, index: usize) -> TagInfo {
        TagInfo::of(self.raw.get(index).expect("variant index in range"))
    }

    pub fn iter(&self) -> impl Iterator<Item = TagInfo> {
        self.raw.iter().map(TagInfo::of)
    }
}

/// A tag information hash. Two views are the same tag info (Perl compares
/// these by reference) when [`TagInfo::same`] is true.
#[derive(Clone, Copy)]
pub struct TagInfo {
    raw: &'static PerlHash,
}

impl TagInfo {
    fn of(value: &'static PerlData) -> TagInfo {
        TagInfo {
            raw: value
                .as_hash()
                .expect("check_table admits only hashes as tag infos"),
        }
    }

    pub fn raw(&self) -> &'static PerlHash {
        self.raw
    }

    pub fn same(&self, other: &TagInfo) -> bool {
        std::ptr::eq(self.raw, other.raw)
    }

    pub fn get(&self, key: TagInfoKey) -> Option<&'static PerlData> {
        self.raw.get(key.name().as_bytes())
    }

    fn get_str(&self, key: TagInfoKey) -> Option<&'static PerlStr> {
        self.get(key).map(|v| v.as_str().expect("checked string"))
    }

    fn get_conv(&self, key: TagInfoKey) -> Option<Conv> {
        self.get(key).and_then(Conv::of)
    }

    /// `Name`. Absent when the table entry relies on GetTagTable/SetupTagTable
    /// to make it from the tag ID.
    pub fn name(&self) -> Option<&'static PerlStr> {
        self.get_str(TagInfoKey::Name)
    }

    /// `Condition`, Perl source text.
    pub fn condition(&self) -> Option<&'static PerlStr> {
        self.get_str(TagInfoKey::Condition)
    }

    /// `Format`: a format name, possibly with a Perl count expression.
    pub fn format(&self) -> Option<&'static PerlStr> {
        self.get_str(TagInfoKey::Format)
    }

    /// `Hook`, Perl source text.
    pub fn hook(&self) -> Option<&'static PerlStr> {
        self.get_str(TagInfoKey::Hook)
    }

    pub fn groups(&self) -> Option<&'static PerlHash> {
        self.get(TagInfoKey::Groups)
            .map(|v| v.as_hash().expect("checked hash"))
    }

    pub fn raw_conv(&self) -> Option<Conv> {
        self.get_conv(TagInfoKey::RawConv)
    }

    pub fn value_conv(&self) -> Option<Conv> {
        self.get_conv(TagInfoKey::ValueConv)
    }

    pub fn print_conv(&self) -> Option<Conv> {
        self.get_conv(TagInfoKey::PrintConv)
    }

    pub fn sub_directory(&self) -> Option<SubDirectory> {
        self.get(TagInfoKey::SubDirectory).map(|v| SubDirectory {
            raw: v.as_hash().expect("checked hash"),
        })
    }
}

impl fmt::Debug for TagInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "TagInfo({name:?})"),
            None => write!(f, "TagInfo(unnamed)"),
        }
    }
}

/// A `RawConv`, `ValueConv` or `PrintConv` (or an `…Inv`) value. Perl
/// source text stays text here; evaluating it is the expression evaluator's
/// job (task T4).
#[derive(Clone, Copy, Debug)]
pub enum Conv {
    /// Perl source text.
    Expr(&'static PerlStr),
    Code(&'static CodeRef),
    /// A lookup hash; may hold `OTHER` (a code ref), `BITMASK` (a hash) and
    /// `Notes` besides the values.
    Hash(&'static PerlHash),
    /// One conversion per value of a list; elements are `undef` or anything
    /// [`Conv::of`] accepts.
    List(&'static PerlArray),
}

impl Conv {
    /// The conversion a value holds; `None` for `undef`.
    pub fn of(value: &'static PerlData) -> Option<Conv> {
        match value.follow() {
            PerlData::Undef => None,
            PerlData::Str(s) => Some(Conv::Expr(s)),
            PerlData::Code(c) => Some(Conv::Code(c)),
            PerlData::Hash(h) => Some(Conv::Hash(h)),
            PerlData::Array(a) => Some(Conv::List(a)),
            other => unreachable!("check_table admits no conversion like {other:?}"),
        }
    }
}

/// A `SubDirectory` hash.
#[derive(Clone, Copy, Debug)]
pub struct SubDirectory {
    raw: &'static PerlHash,
}

impl SubDirectory {
    pub fn raw(&self) -> &'static PerlHash {
        self.raw
    }

    pub fn get(&self, key: SubDirKey) -> Option<&'static PerlData> {
        self.raw.get(key.name().as_bytes())
    }

    /// `TagTable`: the name of the table to process the directory with.
    pub fn tag_table(&self) -> Option<&'static PerlStr> {
        self.get(SubDirKey::TagTable)
            .map(|v| v.as_str().expect("checked string"))
    }

    /// `ProcessProc`: a code reference, or a sub's full name as a string
    /// (QuickTime.pm's `'Image::ExifTool::PLIST::ProcessBinaryPLIST'`).
    /// ProcessDirectory calls either with `&$proc`, so a name is returned
    /// as the named sub it resolves to.
    pub fn process_proc(&self) -> Option<CodeRef> {
        self.get(SubDirKey::ProcessProc).map(|v| match v {
            PerlData::Code(c) => c.clone(),
            PerlData::Str(name) => CodeRef::Named(name.to_str().expect("checked sub name").into()),
            other => unreachable!("check_sub_directory admits no ProcessProc like {other:?}"),
        })
    }
}

/// Check that a hash is a tag table the typed views can read: every entry is
/// a name, a tag info or a list of tag infos; every tag info and SubDirectory
/// key is a known one; and the typed accessors' values have their shapes.
pub(super) fn check_table(name: &str, table: &'static PerlHash) -> Result<(), String> {
    for (key, value) in table.iter() {
        let at = || format!("{name}{{{key:?}}}");
        if Directive::from_name(key.as_bytes()).is_some() {
            continue;
        }
        match value.follow() {
            PerlData::Str(_) => {}
            PerlData::Hash(info) => check_tag_info(info).map_err(|e| format!("{}: {e}", at()))?,
            PerlData::Array(list) => {
                for (i, item) in list.iter().enumerate() {
                    let info = item
                        .as_hash()
                        .ok_or_else(|| format!("{}[{i}]: not a hash: {item:?}", at()))?;
                    check_tag_info(info).map_err(|e| format!("{}[{i}]: {e}", at()))?;
                }
            }
            other => return Err(format!("{}: entry is {other:?}", at())),
        }
    }
    Ok(())
}

fn check_tag_info(info: &'static PerlHash) -> Result<(), String> {
    for (key, value) in info.iter() {
        let k = TagInfoKey::from_name(key.as_bytes())
            .ok_or_else(|| format!("unknown tag info key {key:?}"))?;
        let ok = match k {
            TagInfoKey::Name | TagInfoKey::Condition | TagInfoKey::Format | TagInfoKey::Hook => {
                value.as_str().is_some()
            }
            TagInfoKey::Groups => value.as_hash().is_some(),
            TagInfoKey::RawConv | TagInfoKey::ValueConv | TagInfoKey::PrintConv => {
                conv_shape(value)
            }
            TagInfoKey::SubDirectory => {
                let sub = value.as_hash().ok_or("SubDirectory is not a hash")?;
                check_sub_directory(sub)?;
                true
            }
            _ => true,
        };
        if !ok {
            return Err(format!("{key:?} has an unexpected shape: {value:?}"));
        }
    }
    Ok(())
}

fn conv_shape(value: &'static PerlData) -> bool {
    match value.follow() {
        PerlData::Undef | PerlData::Str(_) | PerlData::Code(_) | PerlData::Hash(_) => true,
        PerlData::Array(items) => items.iter().all(|item| {
            matches!(
                item.follow(),
                PerlData::Undef | PerlData::Str(_) | PerlData::Code(_) | PerlData::Hash(_)
            )
        }),
        _ => false,
    }
}

fn check_sub_directory(sub: &'static PerlHash) -> Result<(), String> {
    for (key, value) in sub.iter() {
        let k = SubDirKey::from_name(key.as_bytes())
            .ok_or_else(|| format!("unknown SubDirectory key {key:?}"))?;
        let ok = match k {
            SubDirKey::TagTable => value.as_str().is_some(),
            // (a name must be fully qualified: `&$proc` would resolve a bare
            //  one in the calling package, which process_proc can't name)
            SubDirKey::ProcessProc => {
                value.as_code().is_some()
                    || value
                        .as_str()
                        .is_some_and(|name| name.to_str().is_some_and(|n| n.contains("::")))
            }
            _ => true,
        };
        if !ok {
            return Err(format!(
                "SubDirectory {key:?} has an unexpected shape: {value:?}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leak(json: &str) -> &'static PerlHash {
        let data = PerlData::from_json(&serde_json::from_str(json).unwrap()).unwrap();
        Box::leak(Box::new(data)).as_hash().unwrap()
    }

    #[test]
    fn unknown_tag_info_keys_fail_the_check() {
        let err = check_table(
            "T",
            leak(r#"{"GROUPS": {"0": "X"}, "1": {"Name": "A", "NewKey": 1}}"#),
        )
        .unwrap_err();
        assert!(err.contains("unknown tag info key \"NewKey\""), "{err}");
    }

    #[test]
    fn unknown_sub_directory_keys_fail_the_check() {
        let err = check_table(
            "T",
            leak(r#"{"1": {"Name": "A", "SubDirectory": {"TagTable": "X", "Odd": 1}}}"#),
        )
        .unwrap_err();
        assert!(err.contains("unknown SubDirectory key"), "{err}");
    }

    #[test]
    fn typed_shapes_are_checked() {
        assert!(check_table("T", leak(r#"{"1": {"Name": ["A"]}}"#)).is_err());
        assert!(check_table("T", leak(r#"{"1": {"PrintConv": [{"@scalar_ref": 1}]}}"#)).is_err());
        assert!(check_table("T", leak(r#"{"1": [{"Name": "A"}, "B"]}"#)).is_err());
        assert!(check_table("T", leak(r#"{"1": 5}"#)).is_err());
        assert!(check_table(
            "T",
            leak(r#"{"1": "A", "2": [{"Name": "B", "PrintConv": [null, "$val"]}]}"#)
        )
        .is_ok());
    }
}
