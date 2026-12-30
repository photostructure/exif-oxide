//! Ports of subs from `lib/Image/ExifTool.pm`, in source order.
//!
//! Each function cites the Perl sub it translates. A branch that the
//! milestone-1 read path does not port returns [`PerlError::Unsupported`]
//! instead of a partial result. `$self` is [`ExifTool`]; Perl's `die` is
//! [`PerlError::Die`].

use std::collections::{BTreeMap, HashMap};

use md5::{Digest, Md5};

use crate::charset;
use crate::expr::port::{arg, group, numeric_use, reader_call, string_use};
use crate::expr::registry::Helper;
use crate::expr::{perl_warn, EvalEnv};
use crate::expr::{Context, EvalSite, Vars};
use crate::perl::sprintf;
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::ported::{utf8_filter, UTF8_FILTER};
use crate::random_access::RandomAccess;
use crate::reader::{
    aitems, apush, as_offset, call_code, depends_on_hash_order, eval_string, file_is_read, hdelete,
    hexists, hget, hhash, hkeys, hnonempty, hset, new_data_pt, package_var, same_ref, take_skipped,
    DataPt, DirInfo, ExifTool, PACKAGES,
};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

fn s(text: &str) -> Scalar {
    Scalar::from(text)
}

/// A package variable of ExifTool.pm by its id suffix, such as
/// `my %formatSize` or `%fileTypeLookup`.
fn et_var(id: &str) -> Scalar {
    let full = match id.split_once(' ') {
        Some(("my", rest)) => format!("my {}Image::ExifTool::{}", &rest[..1], &rest[1..]),
        _ => format!("{}Image::ExifTool::{}", &id[..1], &id[1..]),
    };
    package_var(&full).expect("ExifTool.pm data is embedded")
}

/// `$specialTags{$key}`
pub(crate) fn is_special_tag(key: &[u8]) -> bool {
    hget(&et_var("%specialTags"), key).is_true()
}

/// A sub the evaluator calls through [`crate::expr::Reader::call`].
pub(crate) fn call_sub(
    et: &mut ExifTool,
    sub: &str,
    args: &[Scalar],
    context: Context,
) -> Result<Vec<Scalar>, PerlError> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let one = |v: Scalar| Ok(vec![v]);
    match sub {
        "Image::ExifTool::GetValue" => {
            let tag = arg(0).to_bytes().into_owned();
            let type_ = args
                .get(1)
                .filter(|t| t.is_defined())
                .map(|t| t.to_bytes().into_owned());
            get_value(et, &tag, type_.as_deref(), context)
        }
        "Image::ExifTool::Warn" => one(Scalar::from_bool(warn(
            et,
            &arg(0).to_bytes(),
            as_offset(&arg(1))?,
        )?)),
        "Image::ExifTool::FoundTag" => {
            let key = found_tag(et, &arg(0), arg(1), &args[2.min(args.len())..])?;
            one(key.map_or(Scalar::Undef, Scalar::Str))
        }
        "Image::ExifTool::ExtractInfo" => {
            let (Scalar::ScalarRef(data), true) = (arg(0), hget(&arg(1), b"ReEntry").is_true())
            else {
                return unsupported("ExtractInfo without data and ReEntry from an expression");
            };
            let data = data.borrow().to_bytes().into_owned();
            extract_info_reentry(et, data)?;
            Ok(Vec::new())
        }
        "Image::ExifTool::GetGroup" => {
            if arg(0).ref_type().is_some() {
                return unsupported("GetGroup of a tag information hash");
            }
            let tag = arg(0).to_bytes().into_owned();
            let family = args.get(1).filter(|f| f.is_defined());
            match (family, context) {
                // a single family; family -1 or none in list context is the list
                (Some(f), _) if is_digits(&f.to_bytes()) => {
                    one(get_group(et, &tag, Some(f.to_iv()))?)
                }
                (None, Context::Scalar) => one(get_group(et, &tag, None)?),
                (None, Context::List) => get_group_list(et, &tag),
                (Some(f), Context::List) if f.to_bytes().as_ref() == b"-1" => {
                    get_group_list(et, &tag)
                }
                _ => unsupported("GetGroup with a family list"),
            }
        }
        "Image::ExifTool::ConvertFileName" => {
            one(Scalar::Str(convert_file_name(et, &arg(0).to_bytes())?))
        }
        "Image::ExifTool::Decode" => {
            if args.len() > 3 {
                return unsupported("Decode to a given character set");
            }
            one(decode_in_order(
                et,
                arg(0),
                &arg(1).to_bytes(),
                &arg(2).to_bytes(),
            )?)
        }
        "Image::ExifTool::ValidateImage" => one(validate_image(et, &arg(0), &arg(1).to_bytes())?),
        "Image::ExifTool::ExtractBinary" => {
            let tag = args
                .get(2)
                .filter(|t| t.is_defined())
                .map(|t| t.to_bytes().into_owned());
            one(extract_binary(et, &arg(0), &arg(1), tag.as_deref())?)
        }
        "Image::ExifTool::Exif::ExtractImage" => {
            let tag = args
                .get(2)
                .filter(|t| t.is_defined())
                .map(|t| t.to_bytes().into_owned());
            one(crate::exif::extract_image(
                et,
                &arg(0),
                &arg(1),
                tag.as_deref(),
            )?)
        }
        // (SetARW gives it only `DirStart` in the open file and `AllowOutOfOrderTags`)
        "Image::ExifTool::Exif::ValidateIFD" => {
            let offset = as_offset(&hget(&arg(0), b"DirStart"))?;
            let out_of_order = hget(&arg(0), b"AllowOutOfOrderTags").is_true();
            let valid = crate::writeexif::validate_ifd(et, offset, out_of_order)?;
            one(Scalar::Int(i64::from(valid)))
        }
        "Image::ExifTool::Exif::RebuildTIFF" => crate::exif::rebuild_tiff(et),
        "Image::ExifTool::Exif::IdentifyRawFile" => {
            crate::exif::identify_raw_file(et, &arg(0))?;
            Ok(Vec::new())
        }
        "Image::ExifTool::SetPriorityDir" => {
            set_priority_dir(et);
            Ok(Vec::new())
        }
        "Image::ExifTool::OverrideFileType" => {
            if arg(1).is_defined() {
                return unsupported("OverrideFileType with a MIME type");
            }
            let norm_ext = arg(2).is_defined().then(|| arg(2).to_bytes().into_owned());
            override_file_type(et, &arg(0).to_bytes(), None, norm_ext.as_deref());
            Ok(Vec::new())
        }
        "Image::ExifTool::Apple::ConvertPLIST" => one(crate::apple::convert_plist(et, &arg(0))?),
        "Image::ExifTool::Canon::ReadODD" => one(crate::canon::read_odd(et, &arg(0))?),
        "Image::ExifTool::FLIR::GetImageType" => one(crate::flir::get_image_type(
            et,
            &arg(0),
            &arg(1).to_bytes(),
        )?),
        "Image::ExifTool::Jpeg2000::ProcessJXLCodestream" => {
            let Scalar::ScalarRef(data) = arg(0) else {
                return unsupported("ProcessJXLCodestream of a non-reference");
            };
            let data = data.borrow().to_bytes().into_owned();
            let found = crate::jpeg2000::process_jxl_codestream(et, &data)?;
            one(Scalar::Int(found))
        }
        "Image::ExifTool::MPF::ExtractMPImages" => one(crate::mpf::extract_mp_images(et)?),
        "Image::ExifTool::NextTagKey" => {
            let key = next_tag_key(et, &arg(0).to_bytes());
            one(key.map_or(Scalar::Undef, Scalar::Str))
        }
        "Image::ExifTool::QuickTime::CalcRotation" => one(crate::quicktime::calc_rotation(et)?),
        "Image::ExifTool::QuickTime::CalcSampleRate" => {
            let Scalar::ScalarRef(table) = arg(0) else {
                return unsupported("CalcSampleRate of a non-reference");
            };
            let table = table.borrow().to_bytes().into_owned();
            one(crate::quicktime::calc_sample_rate(et, &table)?)
        }
        "Image::ExifTool::QuickTime::EEWarn" => {
            crate::quicktime::ee_warn(et)?;
            Ok(Vec::new())
        }
        "Image::ExifTool::QuickTime::ParseItemLocation" => {
            crate::quicktime::parse_item_location(et, &arg(0).to_bytes())?;
            one(Scalar::Undef)
        }
        "Image::ExifTool::QuickTime::ParseContentDescribes" => {
            crate::quicktime::parse_content_describes(et, &arg(0).to_bytes())?;
            one(Scalar::Undef)
        }
        "Image::ExifTool::QuickTime::ParseItemInfoEntry" => {
            crate::quicktime::parse_item_info_entry(et, &arg(0).to_bytes())?;
            one(Scalar::Undef)
        }
        "Image::ExifTool::QuickTime::ParseItemPropAssoc" => {
            crate::quicktime::parse_item_prop_assoc(et, &arg(0).to_bytes())?;
            one(Scalar::Undef)
        }
        "Image::ExifTool::RIFF::CalcDuration" => one(crate::riff::calc_duration(et, args)?),
        "Image::ExifTool::GetByteOrder" => one(Scalar::Str(et.byte_order.to_vec())),
        "Image::ExifTool::SetByteOrder" => {
            one(Scalar::from_bool(set_byte_order(et, &arg(0).to_bytes())))
        }
        "Image::ExifTool::Options" => {
            if args.len() > 1 {
                return unsupported("Options set from an expression");
            }
            one(options_get(et, &arg(0).to_bytes_str()))
        }
        _ => unsupported(format!("call to {sub}")),
    }
}

trait ToStr {
    fn to_bytes_str(&self) -> String;
}

impl ToStr for Scalar {
    fn to_bytes_str(&self) -> String {
        String::from_utf8_lossy(&self.to_bytes()).into_owned()
    }
}

/// `SetWarning`: `$evalWarning = $_[0]`.
pub(crate) fn set_warning(et: &mut ExifTool, text: &[u8]) {
    et.eval_warning = Some(text.to_vec());
}

/// `CleanWarning($str)`: the text before the first `" at "`, trailing
/// whitespace removed; `None` (undef) for no warning.
pub fn clean_warning(et: &ExifTool, text: Option<&[u8]>) -> Option<Vec<u8>> {
    let text = match text {
        Some(t) => t.to_vec(),
        None => et.eval_warning.clone()?,
    };
    // $str = $1 if $str =~ /(.*?) at /s;
    let mut out = match text.windows(4).position(|w| w == b" at ") {
        Some(p) => text[..p].to_vec(),
        None => text,
    };
    // $str =~ s/\s+$//s;
    while out.last().is_some_and(|&b| perl_space(b)) {
        out.pop();
    }
    Some(out)
}

/// Perl's `\s` on a byte (ASCII whitespace, including vertical tab).
fn perl_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// `new`: an ExifTool object with default options.
pub fn new() -> Result<ExifTool, PerlError> {
    let mut et = ExifTool {
        members: PerlHash::new(),
        byte_order: *b"MM",
        byte_order_set: false,
        dir_depth: 0,
        eval_warning: None,
        get_info_capture: Scalar::Undef,
        raf: None,
        image_data_hash: None,
        item_property_container: None,
        ee: None,
    };
    // make sure our main Exif tag table has been loaded
    get_tag_table(b"Image::ExifTool::Exif::Main")?;
    clear_options(&mut et)?;
    et.set_member(b"VALUE", Scalar::new_hash(PerlHash::new()));
    et.set_member(b"PATH", Scalar::new_array(Vec::new()));
    et.set_member(b"DEL_GROUP", Scalar::new_hash(PerlHash::new()));
    et.set_member(b"SAVE_COUNT", Scalar::Int(0));
    et.set_member(b"NV_COUNT", Scalar::Int(0));
    et.set_member(b"FILE_SEQUENCE", Scalar::Int(0));
    et.set_member(b"FILES_WRITTEN", Scalar::Int(0));
    et.set_member(b"INDENT2", s(""));
    et.set_member(b"ALT_EXIFTOOL", Scalar::new_hash(PerlHash::new()));
    // $self->SetNewGroups(@defaultWriteGroups): the writer's group
    // priorities. Not ported; nothing on the read path reads them.
    Ok(et)
}

/// `ImageInfo($self, $file, \@tags)`, the form the `exiftool` script uses:
/// returns the information hash (tag key to value).
pub fn image_info(et: &mut ExifTool, file: &[u8], tags: &Scalar) -> Result<Scalar, PerlError> {
    let save_options = hash_copy(&et.member(b"OPTIONS"));
    et.delete_member(b"FILENAME");
    et.set_member(b"FILENAME", Scalar::Undef);
    et.set_member(b"RAF", Scalar::Undef);
    et.raf = None;
    parse_arguments(et, &[Scalar::Str(file.to_vec()), tags.clone()])?;
    extract_info(et)?;
    let info = get_info(et, None)?;
    et.set_member(b"OPTIONS", save_options);
    Ok(info)
}

/// A shallow copy of a hash (`{ %$h }`).
pub(crate) fn hash_copy(h: &Scalar) -> Scalar {
    match h {
        Scalar::HashRef(map) => Scalar::new_hash(map.borrow().clone()),
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// `Options($self, $param)`: an option's value, the name matched case
/// insensitively when it isn't an exact key.
pub(crate) fn options_get(et: &ExifTool, param: &str) -> Scalar {
    let options = et.member(b"OPTIONS");
    let mut param = param.to_owned();
    if !hexists(&options, param.as_bytes()) {
        // $plus = $param =~ s/\+$//;
        if param.ends_with('+') {
            param.pop();
        }
        // my ($fixed) = grep /^$param$/i, keys %$options;
        if let Some(fixed) = hkeys(&options)
            .into_iter()
            .find(|k| k.eq_ignore_ascii_case(param.as_bytes()))
        {
            param = String::from_utf8(fixed).expect("ASCII option name");
        }
    }
    let old = hget(&options, param.as_bytes());
    if matches!(old, Scalar::HashRef(_)) && (param == "Compact" || param == "XMPShorthand") {
        return hget(&old, param.as_bytes());
    }
    old
}

/// `Options($self, $param, $value)` for the options the ported read path
/// sets. The options whose setting has side effects other than storing the
/// value (Lang, the Charsets, UserParam, RequestTags, IgnoreTags, Compact,
/// NoWarning, Escape, TimeZone, ...) return Unsupported, except List,
/// ListJoin and Exclude.
pub fn options_set(et: &mut ExifTool, param: &str, new_val: Scalar) -> Result<(), PerlError> {
    let options = et.member(b"OPTIONS");
    let mut param = param.to_owned();
    if !hexists(&options, param.as_bytes()) {
        if let Some(fixed) = hkeys(&options)
            .into_iter()
            .find(|k| k.eq_ignore_ascii_case(param.as_bytes()))
        {
            param = String::from_utf8(fixed).expect("ASCII option name");
        }
    }
    match param.as_str() {
        "Exclude" if new_val.is_defined() => {
            // clone Exclude list and expand shortcuts
            let exclude = match &new_val {
                Scalar::ArrayRef(items) => items.borrow().clone(),
                tag => vec![tag.clone()],
            };
            let exclude = Scalar::new_array(exclude);
            expand_shortcuts(&exclude, true)?; // (also remove '#' suffix)
            hset(&options, b"Exclude", exclude);
        }
        "ListJoin" => {
            hset(&options, b"ListJoin", new_val.clone());
            // set the old List and ListSep options for backward compatibility
            if new_val.is_defined() {
                hset(&options, b"List", Scalar::Int(0));
                hset(&options, b"ListSep", new_val);
            } else {
                hset(&options, b"List", Scalar::Int(1));
            }
        }
        "List" => {
            hset(&options, b"List", new_val.clone());
            // set the new ListJoin option for forward compatibility
            let join = if new_val.is_true() {
                Scalar::Undef
            } else {
                hget(&options, b"ListSep")
            };
            hset(&options, b"ListJoin", join);
        }
        "RequestTags" => {
            if !new_val.is_defined() {
                hset(&options, b"RequestTags", Scalar::Undef); // clear the list
                return Ok(());
            }
            // parse list from delimited string if necessary: $newVal =~ /[-\w?*:]+/g
            let req_list = match &new_val {
                Scalar::ArrayRef(items) => items.borrow().clone(),
                text => text
                    .to_bytes()
                    .split(|&b| !(b.is_ascii_alphanumeric() || b"_-?*:".contains(&b)))
                    .filter(|t| !t.is_empty())
                    .map(Scalar::from)
                    .collect(),
            };
            let req_list = Scalar::new_array(req_list);
            expand_shortcuts(&req_list, false)?;
            // add to existing list
            if !hget(&options, b"RequestTags").is_true() {
                hset(&options, b"RequestTags", Scalar::new_array(Vec::new()));
            }
            let list = hget(&options, b"RequestTags");
            for tag in aitems(&req_list) {
                // /^(.*:)?([-\w?*]*)#?$/ or next;
                let Some((group, name)) = split_requested_tag(&tag.to_bytes()) else {
                    continue;
                };
                if !(name.is_empty() || name == b"0") {
                    apush(&list, Scalar::Str(name.to_ascii_lowercase()));
                }
                // add requested groups with trailing colon
                for key in requested_groups(group) {
                    apush(&list, Scalar::Str(key));
                }
            }
        }
        "ImageHashType" => {
            let value = new_val.to_bytes().to_ascii_uppercase();
            if !matches!(value.as_slice(), b"MD5" | b"SHA256" | b"SHA512") {
                return unsupported("ImageHashType setting ExifTool rejects (a warning)");
            }
            hset(&options, b"ImageHashType", Scalar::Str(value));
        }
        // (KeepUTCTime also sets %static_vars; see `init`. ExifTool stores
        //  ImageHashProgress like any name it doesn't know, and never reads it)
        "Struct" | "Duplicates" | "PrintConv" | "Sort" | "Sort2" | "Composite" | "FastScan"
        | "Unknown" | "Binary" | "NoPDFList" | "IgnoreMinorErrors" | "MakerNotes" | "TextOut"
        | "KeepUTCTime" | "Filter" | "ImageHashProgress" | "Geolocation" | "ExtendedXMP"
        | "QuickTimeUTC" => {
            hset(&options, param.as_bytes(), new_val);
        }
        other => return unsupported(format!("Options({other})")),
    }
    Ok(())
}

/// `ClearOptions`: the default options from `@availableOptions`.
pub fn clear_options(et: &mut ExifTool) -> Result<(), PerlError> {
    let opts = Scalar::new_hash(PerlHash::new());
    et.set_member(b"OPTIONS", opts.clone());
    // $$opts{$$_[0]} = $$_[1] foreach @availableOptions;
    for option in aitems(&et_var("my @availableOptions")) {
        let item = aitems(&option);
        let name = item[0].to_bytes().into_owned();
        // (references are shared with @availableOptions, as in Perl)
        hset(&opts, &name, item[1].clone());
    }
    // delete $$self{CUR_LANG}; delete $$self{ESCAPE_PROC};
    et.delete_member(b"CUR_LANG");
    et.delete_member(b"ESCAPE_PROC");
    // %Image::ExifTool::UserDefined::Options: no config file is loaded.
    Ok(())
}

/// `ExtractInfo($self, undef)`, as ImageInfo calls it once ParseArguments
/// has set `FILENAME`: the JPEG and TIFF paths. Returns 1 if this was a
/// valid image, 0 otherwise.
pub fn extract_info(et: &mut ExifTool) -> Result<i64, PerlError> {
    let options = et.member(b"OPTIONS");
    let fast = hget(&options, b"FastScan");
    let fast = if fast.is_true() { fast.to_iv() } else { 0 };
    let req = et.member(b"REQ_TAG_LOOKUP");
    let req_all = hget(&options, b"RequestAll");
    let req_all = if req_all.is_true() {
        req_all.to_iv()
    } else {
        0
    };
    // (the internal ReEntry form is extract_info_reentry)
    // if (defined $_[0] or $$options{HtmlDump} or $$req{validate})
    if hget(&options, b"HtmlDump").is_true() || hget(&req, b"validate").is_true() {
        return unsupported("ExtractInfo with HtmlDump or Validate");
    }
    if options_get(et, "PrintCSV").is_true() {
        return unsupported("PrintCSV option");
    }
    init(et)?;
    et.set_member(b"InExtract", Scalar::Int(1));
    et.delete_member(b"MAKER_NOTE_FIXUP");
    et.delete_member(b"MAKER_NOTE_BYTE_ORDER");

    // return our version number
    let version = et_var("$VERSION").concat(&et_var("$RELEASE"));
    found_tag(et, &s("ExifToolVersion"), version, &[])?;
    for tag in [
        "now",
        "newguid",
        "newuuid",
        "filesequence",
        "processingtime",
    ] {
        if hget(&req, tag.as_bytes()).is_true() || req_all != 0 {
            return unsupported(format!("requested tag {tag}"));
        }
    }
    // create Hash object if ImageDataHash is requested
    // (Init just deleted any earlier one)
    if hget(&req, b"imagedatahash").is_true() {
        let hash_type = options_get(et, "ImageHashType");
        if hash_type.to_bytes().as_ref() != b"MD5" {
            return unsupported(format!("ImageHashType {}", hash_type.to_bytes_str()));
        }
        et.image_data_hash = Some(Md5::new());
    }
    let seq = et.member(b"FILE_SEQUENCE").add(&Scalar::Int(1));
    et.set_member(b"FILE_SEQUENCE", seq);

    let filename = et.member(b"FILENAME");
    let mut raf_open = et.raf.is_some();
    let mut file_stat: Option<FileStat> = None;
    let mut is_dir = false;
    let mut rsize = 0;
    let realname = filename.to_bytes().into_owned();
    if !raf_open {
        if filename.is_defined() && !realname.is_empty() {
            if realname == b"-" {
                return unsupported("reading from stdin");
            }
            // $realname =~ /\|$/ and ... (pipe)
            if realname.ends_with(b"|") {
                return unsupported("reading from a pipe");
            }
            let (dir, name) = split_file_name(&realname);
            found_tag(et, &s("FileName"), Scalar::Str(name.clone()), &[])?;
            if hget(&req, b"basename").is_true()
                || (req_all != 0 && !hget(&et.member(b"EXCL_TAG_LOOKUP"), b"basename").is_true())
            {
                return unsupported("BaseName");
            }
            if !dir.is_empty() {
                found_tag(et, &s("Directory"), Scalar::Str(dir), &[])?;
            }
            if hget(&req, b"filepath").is_true()
                || (req_all != 0 && !hget(&et.member(b"EXCL_TAG_LOOKUP"), b"filepath").is_true())
            {
                return unsupported("FilePath");
            }
            // get size of resource fork on Mac OS
            if cfg!(target_os = "macos") {
                let fork = [&realname[..], b"/..namedfork/rsrc"].concat();
                rsize = os_path(&fork)?.metadata().map_or(0, |fork| fork.len());
            }
            // open the file
            match open(&realname)? {
                Some(file) => {
                    // (Perl stats the open handle before anything reads it;
                    //  reading first could change the access time)
                    file_stat = Some(fstat(&file)?);
                    et.raf = Some(RandomAccess::new(file));
                    // ($$self{RAF} holds the object; the port keeps it in et.raf)
                    et.set_member(b"RAF", Scalar::new_scalar_ref(s("File::RandomAccess")));
                    raf_open = true;
                }
                None if is_directory(&realname)? => is_dir = true,
                None => {
                    error(et, b"Error opening file", false)?;
                    if hnonempty(&et.member(b"ALT_EXIFTOOL")) {
                        done_extract(et)?;
                    }
                }
            }
        } else {
            error(et, b"No file specified", false)?;
        }
    }

    let mut type_: Option<Vec<u8>> = None;
    // (Perl's `while ($raf or $isDir) { ... last; }` is a cheap goto)
    if raf_open || is_dir {
        // (in-memory data, $$raf{FILE_PT} undef, is not on this path)
        if is_dir {
            // (`@stat = stat $filename` and the DIR file type)
            return unsupported("directory");
        }
        let stat = file_stat.take().expect("stat of the open file");
        found_tag(et, &s("FileSize"), Scalar::from_uv(stat.size), &[])?;
        if rsize != 0 {
            found_tag(et, &s("ResourceForkSize"), Scalar::from_uv(rsize), &[])?;
        }
        found_tag(et, &s("FileModifyDate"), Scalar::Int(stat.mtime), &[])?;
        found_tag(et, &s("FileAccessDate"), Scalar::Int(stat.atime), &[])?;
        // my $cTag = $^O eq 'MSWin32' ? 'FileCreateDate' : 'FileInodeChangeDate';
        found_tag(et, &s("FileInodeChangeDate"), Scalar::Int(stat.ctime), &[])?;
        // File::StatX (FileCreateDate on Linux) is not installed on the Perl
        // this port matches.
        found_tag(
            et,
            &s("FilePermissions"),
            Scalar::from_uv(stat.mode as u64),
            &[],
        )?;
        let sys = hget(&options, b"SystemTags");
        if sys.is_true() || (req_all != 0 && !sys.is_defined()) {
            return unsupported("SystemTags");
        }
        for tag in [
            "fileattributes",
            "filedevicenumber",
            "fileinodenumber",
            "filehardlinks",
            "fileuserid",
            "filegroupid",
            "filedeviceid",
            "fileblocksize",
            "fileblockcount",
        ] {
            if hget(&req, tag.as_bytes()).is_true() {
                return unsupported(format!("requested tag {tag}"));
            }
        }
        // extract MDItem tags if requested (FileCreateDate, MDItem and XAttr
        // tags, which Image::ExifTool::MacOS reads with `stat`, `mdls` and `xattr`)
        if cfg!(target_os = "macos")
            && (hget(&req, b"macos:").is_true()
                || hget(&req, b"filecreatedate").is_true()
                || hkeys(&req)
                    .iter()
                    .any(|key| key.starts_with(b"mditem") || key.starts_with(b"xattr")))
        {
            return unsupported("MacOS tags");
        }
        // do whatever else we can with directories, then return
        if is_dir || (stat.mode & 0o170000) == 0o040000 {
            return unsupported("directory");
        }
        // (RandomAccess would have to buffer a pipe or a device, and such a
        //  file has no FileSize)
        if (stat.mode & 0o170000) != 0o100000 {
            return unsupported("not a regular file");
        }
        let read = process_file(et, &realname, fast);
        let skipped = take_skipped();
        // (after a read error, ExifTool may read more of the file)
        if read.is_ok() && et.raf.as_ref().expect("open file").error().is_none() {
            file_is_read();
        }
        if let Some(cause) = skipped {
            return unsupported(cause);
        }
        type_ = read?;
        et.set_member(b"PATH", Scalar::new_array(Vec::new()));
        done_extract(et)?;
        // $raf->Close(): the file is closed.
        let raf = et.raf.take().expect("open file");
        // (ExifTool reads on after a read error as if the file ended there)
        if let Some(e) = raf.error() {
            return unsupported(format!("read failed: {e}"));
        }
    }
    number_warnings(et);
    if et.member(b"Cleanup").is_true() {
        return unsupported("Cleanup routines");
    }
    et.delete_member(b"InExtract");
    // ($type may be undef without an Error when processing sub-documents)
    if type_.is_none() || hexists(&et.member(b"VALUE"), b"Error") {
        return Ok(0);
    }
    Ok(1)
}

/// `ExtractInfo($self, \$data, { ReEntry => 1 })`: read an image inside the
/// file being read. No caller uses what it returns.
fn extract_info_reentry(et: &mut ExifTool, data: Vec<u8>) -> Result<(), PerlError> {
    let fast = et.option("FastScan");
    let fast = if fast.is_true() { fast.to_iv() } else { 0 };
    // save necessary members for restoring later
    let saved = [&b"PROCESSED"[..], b"EXIF_DATA", b"EXIF_POS", b"FILE_TYPE"]
        .map(|name| (name, et.member(name)));
    let save_order = et.byte_order;
    let raf = et.raf.replace(RandomAccess::from_data(data));
    et.set_member(b"PROCESSED", Scalar::new_hash(PerlHash::new()));
    et.delete_member(b"EXIF_DATA");
    et.delete_member(b"EXIF_POS");

    let realname = et.member(b"FILENAME").to_bytes().into_owned();
    process_file(et, &realname, fast)?;
    number_warnings(et);

    // restore necessary members when exiting re-entrant code
    et.raf = raf;
    for (name, value) in saved {
        et.set_member(name, value);
    }
    set_byte_order(et, &save_order);
    Ok(())
}

/// ExtractInfo's search for the type of the file, or of the image inside
/// it, in `$$self{RAF}`, and the reading of it. Returns `$type`.
fn process_file(
    et: &mut ExifTool,
    realname: &[u8],
    fast: i64,
) -> Result<Option<Vec<u8>>, PerlError> {
    let mut type_ = None;
    // get list of file types to check
    let ext = get_file_extension(realname);
    et.set_member(b"FILE_EXT", ext.clone().map_or(Scalar::Undef, Scalar::Str));
    let module_name = et_var("my %moduleName");
    let magic_number = et_var("%magicNumber");
    // set $recognizedExt if this file type is recognized by extension only
    let recognized_ext = ext.clone().filter(|e| {
        !hget(&magic_number, e).is_defined()
            && hexists(&module_name, e)
            && hget(&module_name, e).is_defined()
            && !hget(&module_name, e).is_true()
    });
    let mut file_type_list = get_file_type_list(realname);
    if fast >= 4 {
        return unsupported("FastScan 4");
    }
    let mut no_magic: Vec<&[u8]> = Vec::new();
    // ($tiffType is the file extension, undef for a name without one)
    let tiff_type: Option<Vec<u8>>;
    if !file_type_list.is_empty() {
        // add remaining types to end of list so we test them all
        let first = file_type_list.clone();
        for t in aitems(&et_var("@fileTypes")) {
            let t = t.to_bytes().into_owned();
            if !first.contains(&t) {
                file_type_list.push(t);
            }
        }
        tiff_type = ext.clone();
        if fast != 3 {
            no_magic.push(b"MXF");
            no_magic.push(b"DV");
        }
    } else {
        file_type_list = aitems(&et_var("@fileTypes"))
            .iter()
            .map(|t| t.to_bytes().into_owned())
            .collect();
        tiff_type = Some(b"TIFF".to_vec());
    }
    let raf = et.raf.as_mut().expect("open file");
    let pos = raf.tell() as i64;
    let mut buff = Vec::new();
    let test_len = et_var("$testLen").to_iv();
    let mut err: Option<Vec<u8>> = None;
    if raf.read(&mut buff, test_len) > 0 {
        if !raf.seek(pos, 0) {
            err = Some(b"Error seeking in file".to_vec());
        }
    } else if raf.error().is_some() {
        return unsupported("unreadable file");
    }
    let mut dir_info = DirInfo {
        raf: true,
        base: Some(pos),
        test_buff: Some(buff.clone()),
        ..DirInfo::default()
    };
    let weak_magic = et_var("my %weakMagic");
    // (None is the end of list marker, '')
    let mut types = file_type_list.into_iter().map(Some).chain([None]);
    while err.is_none() {
        let mut unk_header = false;
        let Some(next) = types.next() else {
            break;
        };
        let t = if let Some(t) = next {
            let magic = hget(&magic_number, &t);
            if magic.is_true() {
                // next if $buff !~ /^$magicNumber{$type}/s and not $noMagic{$type};
                if !regex::magic_number_matches(&magic.to_bytes(), &buff)?
                    && !no_magic.contains(&t.as_slice())
                {
                    continue;
                }
            } else {
                // keep checking for other types if we recognize this file only by extension
                if hexists(&module_name, &t)
                    && hget(&module_name, &t).is_defined()
                    && !hget(&module_name, &t).is_true()
                {
                    continue;
                }
                if fast > 2 {
                    continue;
                }
            }
            if hget(&weak_magic, &t).is_true() && recognized_ext.is_some() {
                continue;
            }
            t
        } else if recognized_ext.is_some() {
            return unsupported("type recognized by extension only");
        } else {
            // last ditch effort to scan past unknown header for JPEG/TIFF
            let start = br"(\xff\xd8\xff|MM\0\x2a|II\x2a\0)";
            let Some(m) = regex::find_at(start, "", &buff, 0)? else {
                continue;
            };
            let t = if buff[m.start] == 0xff {
                "JPEG"
            } else {
                "TIFF"
            };
            let skip = m.start as i64;
            dir_info.base = Some(pos + skip);
            if !et.raf.as_mut().expect("open file").seek(pos + skip, 0) {
                err = Some(b"Error seeking in file".to_vec());
                break;
            }
            let text = format!("Processing {t}-like data after unknown {skip}-byte header");
            warn(et, text.as_bytes(), 0)?;
            unk_header = !et.member(b"DOC_NUM").is_true();
            t.into()
        };
        // save file type in member variable
        et.set_member(b"FILE_TYPE", Scalar::Str(t.clone()));
        dir_info.parent = if t == b"TIFF" {
            tiff_type.clone()
        } else {
            Some(t.clone())
        };
        if fast > 2 {
            return unsupported("FastScan 3");
        }
        let module = hget(&module_name, &t);
        // $module = $type unless defined $module;
        let module = if module.is_defined() {
            module
        } else {
            Scalar::Str(t.clone())
        };
        // my $func = "Process$type"; (in ExifTool.pm when $module is '')
        if !module.to_bytes().is_empty()
            && !matches!(
                &t[..],
                b"7Z"
                    | b"ASF"
                    | b"BMP"
                    | b"CRW"
                    | b"DR4"
                    | b"DV"
                    | b"FLIR"
                    | b"FPF"
                    | b"GIF"
                    | b"ISO"
                    | b"JP2"
                    | b"JUMBF"
                    | b"JXL"
                    | b"M2TS"
                    | b"MKV"
                    | b"MOV"
                    | b"MP3"
                    | b"MPEG"
                    | b"MRW"
                    | b"MXF"
                    | b"ORF"
                    | b"PCD"
                    | b"PFM2"
                    | b"PLIST"
                    | b"PNG"
                    | b"RAF"
                    | b"RAW"
                    | b"RIFF"
                    | b"TXT"
                    | b"VRD"
                    | b"WV"
                    | b"X3F"
                    | b"XMP"
            )
        {
            return unsupported(format!(
                "file type {} (module {})",
                String::from_utf8_lossy(&t),
                module.to_bytes_str()
            ));
        }
        // load module if necessary
        match &t[..] {
            // (these modules, which aren't in the slice, have only their own
            // table, and `use` the modules named here)
            b"7Z" | b"DV" | b"PCD" | b"RAW" | b"TXT" => {}
            b"MXF" => require_module("Image::ExifTool::GPS")?,
            b"PFM2" => require_module("Image::ExifTool::Exif")?,
            b"WV" => {
                require_module("Image::ExifTool::RIFF")?;
                require_module("Image::ExifTool::APE")?;
            }
            _ if module.is_true() => {
                require_module(&format!("Image::ExifTool::{}", module.to_bytes_str()))?
            }
            _ => {}
        }
        let path = et.member(b"PATH");
        apush(&path, Scalar::Str(t.clone()));
        let result = match t.as_slice() {
            b"JPEG" => process_jpeg(et, &mut dir_info)?,
            b"TIFF" => process_tiff(et, &mut dir_info, None)?,
            b"7Z" => crate::seven_z::process_7z(et)?,
            b"ASF" => crate::asf::process_asf(et)?,
            b"BMP" => crate::bmp::process_bmp(et)?,
            b"CRW" => crate::canonraw::process_crw(et, None)?,
            b"DR4" => crate::canonvrd::process_dr4(et, &mut dir_info, None)?,
            b"DV" => crate::dv::process_dv(et)?,
            b"FLIR" => crate::flir::process_flir(et, &mut dir_info, None)?,
            b"FPF" => crate::flir::process_fpf(et)?,
            b"GIF" => crate::gif::process_gif(et)?,
            b"ISO" => crate::iso::process_iso(et)?,
            b"JP2" => crate::jpeg2000::process_jp2(et, &mut dir_info)?,
            b"JUMBF" => crate::jpeg2000::process_jumbf(et)?,
            b"JXL" => crate::jpeg2000::process_jxl(et, &mut dir_info)?,
            b"M2TS" => crate::m2ts::process_m2ts(et)?,
            b"MKV" => crate::matroska::process_mkv(et)?,
            b"MOV" => crate::quicktime::process_mov(et, &mut dir_info, None)?,
            b"MP3" => crate::id3::process_mp3(et)?,
            b"MPEG" => crate::mpeg::process_mpeg(et)?,
            b"MRW" => crate::minoltaraw::process_mrw(et, &mut dir_info)?,
            b"MXF" => crate::mxf::process_mxf(et)?,
            b"ORF" => crate::olympus::process_orf(et, &mut dir_info)?,
            b"PCD" => crate::photocd::process_pcd(et)?,
            b"PFM2" => crate::other::process_pfm2(et)?,
            b"PLIST" => crate::plist::process_plist(et, &mut dir_info, None)?,
            b"PNG" => crate::png::process_png(et)?,
            b"RAF" => crate::fujifilm::process_raf(et, &mut dir_info)?,
            b"RAW" => crate::kyoceraraw::process_raw(et)?,
            b"RIFF" => crate::riff::process_riff(et)?,
            b"TXT" => crate::text::process_txt(et, &dir_info)?,
            b"VRD" => crate::canonvrd::process_vrd(et, &mut dir_info)?,
            b"WV" => crate::wavpack::process_wv(et)?,
            b"X3F" => crate::sigmaraw::process_x3f(et)?,
            b"XMP" => crate::xmp::process_xmp(et, &mut dir_info, None)?,
            _ => return unsupported(format!("Process{}", String::from_utf8_lossy(&t))),
        };
        if let Scalar::ArrayRef(items) = &path {
            items.borrow_mut().pop();
        }
        if result != 0 {
            if unk_header {
                delete_tag(et, b"FileType");
                delete_tag(et, b"FileTypeExtension");
                delete_tag(et, b"MIMEType");
            }
            type_ = Some(t);
            break;
        }
        // seek back to try again from the same position in the file
        if !et.raf.as_mut().expect("open file").seek(pos, 0) {
            err = Some(b"Error seeking in file".to_vec());
        }
    }
    if err.is_none() && type_.is_none() && !et.member(b"DOC_NUM").is_true() {
        err = Some(unreadable_file(et, realname, &buff)?);
    }
    if let Some(err) = err {
        error(et, &err, false)?;
    } else if options_get(et, "ScanForXMP").is_true() {
        return unsupported("ScanForXMP");
    }
    // extract binary EXIF data block only if requested
    // (nothing ported sets TAGS_FROM_FILE)
    if hget(&et.member(b"REQ_TAG_LOOKUP"), b"exif").is_true() {
        let exif_data = et.member(b"EXIF_DATA");
        if exif_data.to_bytes().len() > 16 {
            found_tag(et, &s("EXIF"), exif_data, &[])?;
        }
    }
    Ok(type_)
}

/// ExtractInfo's `$err` for a file that no reader accepts, which starts with
/// `buff`.
fn unreadable_file(et: &mut ExifTool, realname: &[u8], buff: &[u8]) -> Result<Vec<u8>, PerlError> {
    let Some(&ch) = buff.first() else {
        return Ok(b"File is empty".to_vec());
    };
    if buff.len() < 16 || buff.iter().any(|&b| b != ch) {
        // my $fileType = GetFileType($realname) || '';
        // (in scalar context: the extension, if it stands for several types)
        let types = get_file_type_list(realname);
        let file_type = match &types[..] {
            [] => return Ok(b"Unknown file type".to_vec()),
            [only] => only.clone(),
            _ => get_file_extension(realname).unwrap_or_else(|| realname.to_ascii_uppercase()),
        };
        return Ok(if file_type == b"RAW" {
            b"Unsupported RAW file type".to_vec()
        } else {
            b"File format error".to_vec()
        });
    }
    // provide some insight into the content of some corrupted files
    let mut err = if et.option("FastScan").is_true() {
        b"File header is all".to_vec()
    } else {
        let mut num = 0;
        loop {
            let mut buff = Vec::new();
            if et.raf.as_mut().expect("open file").read(&mut buff, 65536) == 0 {
                num = 0;
                break;
            }
            if let Some(at) = buff.iter().position(|&b| b != ch) {
                num += at as i64;
                break;
            }
            num += buff.len() as i64;
        }
        if num != 0 {
            let vars = Vars::ValuePtr {
                value_ptr: Scalar::Undef,
            };
            let mut env = EvalEnv { reader: et, vars };
            let size = convert_file_size(&mut env, &Scalar::Int(num), false)?;
            [b"First ", &size.to_bytes()[..], b" of file is"].concat()
        } else {
            b"Entire file is".to_vec()
        }
    };
    err.extend(match ch {
        0 => b" binary zeros".to_vec(),
        b' ' => b" ASCII spaces".to_vec(),
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
            [b" ASCII '", &[ch][..], b"' characters"].concat()
        }
        _ => format!(" binary 0x{ch:02x}'s").into_bytes(),
    });
    Ok(err)
}

/// ExtractInfo's numbers for warnings with multiple occurrences.
fn number_warnings(et: &mut ExifTool) {
    let was_warned = et.member(b"WAS_WARNED");
    if hnonempty(&was_warned) {
        let value_hash = et.member(b"VALUE");
        let mut tag = b"Warning".to_vec();
        let mut i = 1;
        while hget(&value_hash, &tag).is_true() {
            let val = hget(&value_hash, &tag);
            let n = hget(&was_warned, &val.to_bytes());
            if n.is_true() && n.num_gt(&Scalar::Int(1)) {
                let mut new = val.to_bytes().into_owned();
                new.extend_from_slice(format!(" [x{}]", n.to_bytes_str()).as_bytes());
                hset(&value_hash, &tag, Scalar::Str(new));
            }
            tag = format!("Warning ({i})").into_bytes();
            i += 1;
        }
    }
}

/// What ExtractInfo reads from Perl's `stat`.
pub struct FileStat {
    size: u64,
    mode: u32,
    atime: i64,
    mtime: i64,
    ctime: i64,
}

/// `stat` of an open file on Windows: Unsupported, because ExifTool takes the
/// times from `GetFileTime`, and Windows has no mode bits, so what Perl's
/// `stat` gives for them isn't known here.
#[cfg(windows)]
pub fn fstat(_file: &std::fs::File) -> Result<FileStat, PerlError> {
    unsupported("file system tags on Windows")
}

/// `stat` of an open file (Perl's `-f $$raf{FILE_PT}; stat _`).
#[cfg(unix)]
pub fn fstat(file: &std::fs::File) -> Result<FileStat, PerlError> {
    use std::os::unix::fs::MetadataExt;
    let meta = file
        .metadata()
        .map_err(|e| PerlError::Unsupported(format!("stat failed: {e}")))?;
    Ok(FileStat {
        size: meta.size(),
        mode: meta.mode(),
        atime: meta.atime(),
        mtime: meta.mtime(),
        ctime: meta.ctime(),
    })
}

/// `GetInfo($self, @args)`, or `GetInfo($self, undef)` for `None`: the hash
/// of requested tag values, and `IO_TAG_LIST` filled with the found tags in
/// order.
pub fn get_info(et: &mut ExifTool, args: Option<&[Scalar]>) -> Result<Scalar, PerlError> {
    // save necessary members to allow GetInfo to be called from within ExtractInfo
    let mut saved_members = Vec::new();
    if et.member(b"InExtract").is_true() {
        for name in [&b"REQUESTED_TAGS"[..], b"REQ_TAG_LOOKUP", b"IO_TAG_LIST"] {
            saved_members.push((name, et.member(name)));
        }
    }
    if let Some(args) = args {
        // save original options
        saved_members.push((b"OPTIONS", hash_copy(&et.member(b"OPTIONS"))));
        // must set FILENAME so it isn't parsed from the arguments
        if !et.member(b"FILENAME").is_defined() {
            et.set_member(b"FILENAME", s(""));
        }
        parse_arguments(et, args)?;
    }
    // get reference to list of tags for which we will return info
    let (rtn_tags, by_value, wild_tags) = set_found_tags(et)?;
    let mut rtn_tags = rtn_tags;

    // build hash of tag information
    et.get_info_capture = Scalar::Undef;
    let info = Scalar::new_hash(PerlHash::new());
    let mut ignored = std::collections::BTreeSet::new();
    let conv = if et.option("PrintConv").is_true() {
        "PrintConv"
    } else {
        "ValueConv"
    };
    for tag in &rtn_tags {
        let val = first(get_value(et, tag, Some(conv.as_bytes()), Context::Scalar)?);
        if !val.is_defined() {
            ignored.insert(tag.clone());
            continue;
        }
        hset(&info, tag, val);
    }
    // override specified tags with ValueConv value if necessary
    if !by_value.is_empty() {
        // first determine the number of times each non-ValueConv value is used
        let mut non_val: std::collections::BTreeMap<Vec<u8>, i64> = Default::default();
        for t in &rtn_tags {
            *non_val.entry(t.clone()).or_default() += 1;
        }
        for &i in &by_value {
            *non_val.entry(rtn_tags[i].clone()).or_default() -= 1;
        }
        // loop through ValueConv tags, updating tag keys and returned values
        for &i in &by_value {
            let tag = rtn_tags[i].clone();
            let val = first(get_value(et, &tag, Some(b"ValueConv"), Context::Scalar)?);
            if !val.is_defined() {
                continue;
            }
            // generate a new tag key like "Tag #" or "Tag #(1)": $vtag =~ s/( |$)/ #/;
            let mut vtag = tag.clone();
            let space = vtag.iter().position(|&b| b == b' ');
            et.get_info_capture = s(if space.is_some() { " " } else { "" });
            match space {
                Some(p) => vtag.splice(p..p + 1, *b" #"),
                None => {
                    // ($ matches before a final newline too)
                    let at = if vtag.last() == Some(&b'\n') {
                        vtag.len() - 1
                    } else {
                        vtag.len()
                    };
                    vtag.splice(at..at, *b" #")
                }
            };
            let value = et.member(b"VALUE");
            if !hget(&value, &vtag).is_defined() {
                hset(&value, &vtag, hget(&value, &tag));
                for m in [&b"TAG_INFO"[..], b"TAG_EXTRA", b"FILE_ORDER"] {
                    let h = et.member_hash(m);
                    hset(&h, &vtag, hget(&h, &tag));
                }
                // remove existing PrintConv entry unless we are using it too
                if non_val.get(&tag).copied().unwrap_or(0) == 0 {
                    hdelete(&info, &tag);
                }
            }
            rtn_tags[i] = vtag.clone(); // store ValueConv value with new tag key
            hset(&info, &vtag, val); // return ValueConv value
        }
    }
    // remove ignored tags from the list
    let req_tags = aitems(&et.member(b"REQUESTED_TAGS"));
    if !ignored.is_empty() {
        if req_tags.is_empty() {
            rtn_tags.retain(|t| !ignored.contains(t));
            et.set_member(b"FOUND_TAGS", tag_list(&rtn_tags));
        } else if !wild_tags.is_empty() {
            // only remove tags specified by wildcard
            let mut wild = wild_tags.iter().peekable();
            let mut good = Vec::new();
            for (i, tag) in rtn_tags.iter().enumerate() {
                if wild.peek() == Some(&&i) {
                    wild.next();
                    if !ignored.contains(tag) {
                        good.push(tag.clone());
                    }
                } else {
                    good.push(tag.clone());
                }
            }
            rtn_tags = good;
            et.set_member(b"FOUND_TAGS", tag_list(&rtn_tags));
        }
    }
    // return sorted tag list if provided with a list reference
    let io_tag_list = et.member(b"IO_TAG_LIST");
    if io_tag_list.is_defined() {
        // use file order by default if no tags specified
        let mut sort = et.option("Sort");
        if !(!req_tags.is_empty() || (sort.is_true() && sort.to_bytes().as_ref() != b"Input")) {
            sort = s("File");
        }
        let sort2 = et.option("Sort2");
        let sorted = get_tag_list(et, &rtn_tags, &sort, &sort2)?;
        let Scalar::ArrayRef(items) = &io_tag_list else {
            panic!("IO_TAG_LIST is not an array reference")
        };
        *items.borrow_mut() = sorted.into_iter().map(Scalar::Str).collect();
    }
    // restore original options and member variables
    for (name, value) in saved_members {
        et.set_member(name, value);
    }
    Ok(info)
}

fn tag_list(tags: &[Vec<u8>]) -> Scalar {
    Scalar::new_array(tags.iter().cloned().map(Scalar::Str).collect())
}

/// The first value of a list-context result, or undef (a sub's return value
/// in scalar context when it returns one value or none).
pub(crate) fn first(values: Vec<Scalar>) -> Scalar {
    values.into_iter().next().unwrap_or_default()
}

/// `GetTagList($self, \@tags, $sort, $sort2)`: the tags in sort order.
pub fn get_tag_list(
    et: &mut ExifTool,
    found_tags: &[Vec<u8>],
    sort: &Scalar,
    sort2: &Scalar,
) -> Result<Vec<Vec<u8>>, PerlError> {
    let file_order = et.member(b"FILE_ORDER");
    // make sure a FILE_ORDER entry exists for all tags
    for tag in found_tags {
        if !hget(&file_order, tag).is_defined() {
            hset(&file_order, tag, Scalar::Int(999));
        }
    }
    let sort = if sort.is_true() {
        sort.clone()
    } else {
        et.option("Sort")
    };
    // return original list if no sort order specified
    if !sort.is_true() || sort.to_bytes().as_ref() == b"Input" {
        return Ok(found_tags.to_vec());
    }
    let sort = sort.to_bytes();
    if sort.as_ref() == b"Tag" || sort.as_ref() == b"Alpha" {
        let mut tags = found_tags.to_vec();
        tags.sort();
        return Ok(tags);
    }
    let by_file_order = |a: &Vec<u8>, b: &Vec<u8>| {
        hget(&file_order, a)
            .num_cmp(&hget(&file_order, b))
            .unwrap_or(std::cmp::Ordering::Equal)
    };
    if let Some(m) = crate::regex::find(r"/^Group(\d*(:\d+)*)/", &sort)? {
        // my $family = $1 || 0;
        let family = match crate::regex::group(&sort, &m, 1) {
            Some(b"") | None => b"0",
            Some(family) => family,
        };
        // want to maintain a basic file order with the groups
        // ordered in the way they appear in the file
        let mut group_count: std::collections::HashMap<Vec<u8>, i64> = Default::default();
        let mut group_order: std::collections::HashMap<Vec<u8>, i64> = Default::default();
        let mut num_groups = 0;
        let mut in_file_order = found_tags.to_vec();
        in_file_order.sort_by(by_file_order);
        for tag in &in_file_order {
            let group = get_groups(et, tag, family)?;
            let num = *group_count.entry(group).or_insert_with(|| {
                num_groups += 1;
                num_groups
            });
            group_order.insert(tag.clone(), num);
        }
        let sort2 = if sort2.is_true() {
            sort2.clone()
        } else {
            et.option("Sort2")
        };
        if sort2.is_true() {
            match sort2.to_bytes().as_ref() {
                b"Tag" | b"Alpha" => return unsupported("Group sort with Tag order"),
                b"Descr" => return unsupported("Group sort with Descr order"),
                _ => {}
            }
        }
        let mut tags = found_tags.to_vec();
        tags.sort_by(|a, b| {
            group_order[a]
                .cmp(&group_order[b])
                .then_with(|| by_file_order(a, b))
        });
        return Ok(tags);
    }
    if sort.as_ref() == b"Descr" {
        return unsupported("Descr sort order");
    }
    // sort { $$fileOrder{$a} <=> $$fileOrder{$b} } @$foundTags
    let mut tags = found_tags.to_vec();
    tags.sort_by(by_file_order);
    Ok(tags)
}

/// `GetValue($self, $tag, $type)` for a tag key or tag name
/// ([`get_field_value`] is the structure-field form). The list a
/// list-context call returns; a scalar context call returns at most one
/// value.
pub fn get_value(
    et: &mut ExifTool,
    tag: &[u8],
    type_: Option<&[u8]>,
    context: Context,
) -> Result<Vec<Scalar>, PerlError> {
    get_value_of(et, tag.to_vec(), None, type_, context)
}

/// `GetValue($self, $tagInfo, $type, $rawFieldValue)` for a structure
/// field (ConvertStruct's call), in scalar context: the field's value
/// converted with its tag information.
pub fn get_field_value(
    et: &mut ExifTool,
    tag_info: &Scalar,
    type_: &[u8],
    value: Scalar,
) -> Result<Scalar, PerlError> {
    let tag = hget(tag_info, b"Name").to_bytes().into_owned();
    let field = Some((tag_info.clone(), value));
    Ok(first(get_value_of(
        et,
        tag,
        field,
        Some(type_),
        Context::Scalar,
    )?))
}

/// GetValue's body. `field` is the tag information and raw value of a
/// structure field, and `tag` then the field's Name.
fn get_value_of(
    et: &mut ExifTool,
    mut tag: Vec<u8>,
    field: Option<(Scalar, Scalar)>,
    type_: Option<&[u8]>,
    context: Context,
) -> Result<Vec<Scalar>, PerlError> {
    let raw_value = et.member(b"VALUE");

    // get specific tag key if tag has a group name
    // (a tag information hash stringifies with no ':' and matches no key)
    if field.is_some() {
    } else if tag
        .iter()
        .rposition(|&b| b == b':')
        .is_some_and(|p| p > 0 && p + 1 < tag.len())
    {
        return unsupported("GetValue of a tag with a group name");
    } else if !hget(&raw_value, &tag).is_defined() && !tag.contains(&b' ') {
        // fix case of tag name
        if let Some(m) = hkeys(&raw_value)
            .into_iter()
            .find(|k| k.eq_ignore_ascii_case(&tag))
        {
            tag = m;
        }
    }
    // figure out what conversions to do
    let type_: Vec<u8> = match type_ {
        Some(t) => {
            if t == b"Rational" {
                return Ok(vec![hget(
                    &hget(&et.member(b"TAG_EXTRA"), &tag),
                    b"Rational",
                )]);
            }
            if t == b"Bin" {
                return Ok(vec![hget(&hget(&et.member(b"TAG_EXTRA"), &tag), b"BinVal")]);
            }
            t.to_vec()
        }
        None => {
            if et.option("PrintConv").is_true() {
                b"PrintConv".to_vec()
            } else {
                b"ValueConv".to_vec()
            }
        }
    };

    // start with the raw value
    let mut conv_types: Vec<&str> = Vec::new();
    let mut value_conv = Scalar::Undef;
    let mut both = Scalar::Undef;
    let (mut value, tag_info) = if let Some((tag_info, value)) = field {
        // get the value of a structure field
        // (note: type "Both" is not allowed for structure fields)
        if type_ != b"Raw" {
            conv_types.push("ValueConv");
            if type_ != b"ValueConv" {
                conv_types.push("PrintConv");
            }
        }
        (value, tag_info)
    } else {
        let mut value = hget(&raw_value, &tag);
        if !value.is_defined() {
            return Ok(Vec::new());
        }
        let tag_info = hget(&et.member(b"TAG_INFO"), &tag);
        if hget(&tag_info, b"Struct").is_true() && value.ref_type().is_some() {
            // require 'Image/ExifTool/XMPStruct.pl'; (which uses XMP.pm)
            require_module("Image::ExifTool::XMP")?;
            // convert strucure field values
            if type_ != b"Both" {
                // (note: ConvertStruct handles the filtering and escaping too if necessary)
                return Ok(vec![crate::xmpstruct::convert_struct(
                    et, &tag_info, &value, &type_, None,
                )?]);
            }
            let value_conv =
                crate::xmpstruct::convert_struct(et, &tag_info, &value, b"ValueConv", None)?;
            let value =
                crate::xmpstruct::convert_struct(et, &tag_info, &value, b"PrintConv", None)?;
            // (must not save these in $$self{BOTH} because the values may have been escaped)
            return Ok(vec![value_conv, value]);
        }
        if type_ != b"Raw" {
            // use values we calculated already if we stored them
            both = hget(&et.member(b"BOTH"), &tag);
            if both.is_true() {
                let pair = aitems(&both);
                if type_ == b"PrintConv" {
                    value = pair[1].clone();
                } else if type_ == b"ValueConv" {
                    value = pair[0].clone();
                    if !value.is_defined() {
                        value = pair[1].clone();
                    }
                } else {
                    value_conv = pair[0].clone();
                    value = pair[1].clone();
                }
            } else {
                conv_types.push("ValueConv");
                if type_ != b"ValueConv" {
                    conv_types.push("PrintConv");
                }
            }
        }
        (value, tag_info)
    };

    // do the conversions
    let mut val_list: Vec<Scalar> = Vec::new();
    let mut prt: Vec<Scalar> = Vec::new();
    let mut raw: Vec<Scalar> = Vec::new();
    for conv_type in conv_types {
        // don't convert a scalar reference or structure
        if value.ref_type() == Some("SCALAR") && !hget(&tag_info, b"ConvertBinary").is_true() {
            break;
        }
        let mut conv = hget(&tag_info, conv_type.as_bytes());
        if !conv.is_defined() {
            if conv_type == "ValueConv" {
                if !hget(&tag_info, b"Binary").is_true() {
                    continue;
                }
                conv = s("\\$val"); // return scalar reference for binary values
            } else {
                // use PRINT_CONV from tag table if PrintConv doesn't exist
                conv = hget(&hget(&tag_info, b"Table"), b"PRINT_CONV");
                if !conv.is_defined() {
                    continue;
                }
                if hexists(&tag_info, conv_type.as_bytes()) {
                    continue;
                }
            }
        }
        // save old ValueConv value if we want Both
        if type_ == b"Both" && conv_type == "PrintConv" {
            value_conv = value.clone();
        }
        let mut conv_list: Option<Vec<Scalar>> = None;
        // split into list if conversion is an array
        if let Scalar::ArrayRef(list) = &conv {
            let list = list.borrow().clone();
            conv = list.first().cloned().unwrap_or_default();
            let mut val_items = match &value {
                Scalar::ArrayRef(items) => items.borrow().clone(),
                v => perl::split_awk(v, 0),
            };
            // reorganize list if specified
            let relist = hget(&tag_info, b"Relist");
            if relist.is_true() {
                let item = |old_index: &Scalar| {
                    let i = usize::try_from(old_index.to_iv()).expect("a Relist index");
                    val_items.get(i).filter(|v| v.is_defined()).cloned()
                };
                let mut new_list = Vec::new();
                for old_index in aitems(&relist) {
                    if let Scalar::ArrayRef(indices) = &old_index {
                        let join: Vec<Scalar> = indices.borrow().iter().filter_map(item).collect();
                        if !join.is_empty() {
                            new_list.push(perl::join(&s(" "), &join));
                        }
                    } else {
                        new_list.extend(item(&old_index));
                    }
                }
                val_items = new_list;
            }
            value = Scalar::new_array(val_items.clone());
            conv_list = Some(list);
            if val_items.is_empty() {
                return Ok(Vec::new());
            }
        }
        // initialize array so we can iterate over values in list
        let mut vals: Option<Vec<Scalar>> = None;
        let mut i = 0;
        let mut val = match &value {
            Scalar::ArrayRef(items) => {
                if hget(&tag_info, b"RawJoin").is_defined() {
                    perl::join(&s(" "), &items.borrow())
                } else {
                    let items = items.borrow().clone();
                    let v = items.first().cloned().unwrap_or_default();
                    vals = Some(items);
                    v
                }
            }
            v => v.clone(),
        };
        let mut values: Vec<Scalar> = Vec::new();
        // loop through all values in list
        loop {
            let mut converted;
            if conv.is_defined() {
                // get values of required tags if this is a Composite tag
                if matches!(val, Scalar::HashRef(_)) && val_list.is_empty() {
                    if et.member(b"ESCAPE_PROC").is_true() {
                        return unsupported("Escape option");
                    }
                    // (JSON.pm and CBOR.pm store one in a tag of their tables)
                    if hget(&val, b"_ordered_keys_").is_defined() {
                        return unsupported(
                            "a structure in a tag with a conversion (a Perl warning)",
                        );
                    }
                    // temporarily delete filter so it isn't applied to the Require'd values
                    let options = et.member(b"OPTIONS");
                    let old_filter = hdelete(&options, b"Filter").unwrap_or_default();
                    let mut missing = false;
                    let require = hget(&tag_info, b"Require");
                    for key in hkeys(&val) {
                        let k = hget(&val, &key);
                        if !k.is_defined() {
                            continue;
                        }
                        let index = index_of(&key)?;
                        let key_tag = k.to_bytes().into_owned();
                        set_index(&mut raw, index, hget(&raw_value, &key_tag));
                        let both = get_value(et, &key_tag, Some(b"Both"), Context::List)?;
                        let mut both = both.into_iter();
                        let v = both.next().unwrap_or_default();
                        let p = both.next().unwrap_or_default();
                        let defined = v.is_defined();
                        set_index(&mut val_list, index, v);
                        set_index(&mut prt, index, p);
                        if !defined && hget(&require, &key).is_true() {
                            missing = true;
                            break;
                        }
                    }
                    if old_filter.is_defined() {
                        hset(&options, b"Filter", old_filter);
                    }
                    if missing {
                        return Ok(Vec::new());
                    }
                    // set $val to $val[0], or \@val for a CODE ref conversion
                    val = if matches!(conv, Scalar::CodeRef(_)) {
                        Scalar::new_array(val_list.clone())
                    } else {
                        val_list.first().cloned().unwrap_or_default()
                    };
                }
                if let Scalar::HashRef(_) = &conv {
                    // look up converted value in hash
                    converted = hget(&conv, &val.to_bytes());
                    if !converted.is_defined() {
                        let bitmask = hget(&conv, b"BITMASK");
                        if bitmask.is_true() {
                            // GetValue calls DecodeBits outside any eval, so a
                            // warning would go to stderr
                            converted = decode_bits(
                                &val,
                                &bitmask,
                                &hget(&tag_info, b"BitsPerWord"),
                                &mut |w| unsupported(format!("DecodeBits warning on stderr: {w}")),
                            )?;
                        } else {
                            // use alternate conversion routine if available
                            let other = hget(&conv, b"OTHER");
                            if other.is_true() {
                                et.eval_warning = None;
                                let Scalar::CodeRef(code) = &other else {
                                    return unsupported("OTHER is not a code reference");
                                };
                                let done = call_code(
                                    et,
                                    EvalSite::Other,
                                    code,
                                    Vars::Other {
                                        val: val.clone(),
                                        conv: conv.clone(),
                                    },
                                )?;
                                if let Err(die) = &done.result {
                                    return unsupported(format!("OTHER sub died: {die}"));
                                }
                                converted = done.result.expect("checked");
                                if et.eval_warning.is_some() {
                                    let w = clean_warning(et, None).unwrap_or_default();
                                    let mut msg = format!("{conv_type} ").into_bytes();
                                    msg.extend_from_slice(&tag);
                                    msg.extend_from_slice(b": ");
                                    msg.extend_from_slice(&w);
                                    warn(et, &msg, 0)?;
                                }
                            }
                            if !converted.is_defined() {
                                converted = if hget(&tag_info, b"PrintHex").is_true()
                                    && val.is_defined()
                                    && is_int(&val.to_bytes())
                                    && conv_type == "PrintConv"
                                {
                                    Scalar::Str(perl::sprintf(b"Unknown (0x%x)", &[val.clone()])?)
                                } else {
                                    let mut text = b"Unknown (".to_vec();
                                    text.extend_from_slice(&val.to_bytes());
                                    text.push(b')');
                                    Scalar::Str(text)
                                };
                            }
                        }
                    }
                    // override with our localized language PrintConv if available
                    if et.member(b"CUR_LANG").is_true() {
                        return unsupported("Lang option");
                    }
                } else {
                    // call subroutine or do eval to convert value
                    et.eval_warning = None;
                    let site = if conv_type == "ValueConv" {
                        EvalSite::ValueConv
                    } else {
                        EvalSite::PrintConv
                    };
                    let vars = Vars::Conv {
                        val: val.clone(),
                        tag: Scalar::Str(tag.clone()),
                        val_list: val_list.clone(),
                        prt: prt.clone(),
                        raw: raw.clone(),
                    };
                    let done = match &conv {
                        Scalar::CodeRef(code) => {
                            let done = call_code(et, site, code, vars)?;
                            if let Err(die) = &done.result {
                                return unsupported(format!("{conv_type} sub died: {die}"));
                            }
                            done
                        }
                        text => {
                            let done = eval_string(et, site, &text.to_bytes(), vars)?;
                            if let Err(die) = &done.result {
                                // $@ and $evalWarning = $@;
                                et.eval_warning = Some(die.clone().into_bytes());
                            }
                            done
                        }
                    };
                    converted = done.result.unwrap_or_default();
                    // (@val, @prt and @raw are GetValue's lexicals: changes
                    //  an expression makes are seen by the next conversion)
                    if let Vars::Conv {
                        val_list: v,
                        prt: p,
                        raw: r,
                        ..
                    } = done.vars
                    {
                        val_list = v;
                        prt = p;
                        raw = r;
                    }
                    if et.eval_warning.is_some() {
                        let w = clean_warning(et, None).unwrap_or_default();
                        let mut msg = format!("{conv_type} ").into_bytes();
                        msg.extend_from_slice(&tag);
                        msg.extend_from_slice(b": ");
                        msg.extend_from_slice(&w);
                        warn(et, &msg, 0)?;
                    }
                }
            } else {
                converted = val.clone();
            }
            let Some(list) = &vals else {
                value = converted;
                break;
            };
            // must store a separate copy of each binary data value in the list
            if let Scalar::ScalarRef(inner) = &converted {
                let copy = inner.borrow().clone();
                converted = Scalar::new_scalar_ref(copy);
            }
            // save this converted value and step to next value in list
            if converted.is_defined() {
                values.push(converted.clone());
            }
            i += 1;
            if i >= list.len() {
                value = if values.is_empty() {
                    converted
                } else {
                    Scalar::new_array(values)
                };
                break;
            }
            val = list[i].clone();
            if let Some(cl) = &conv_list {
                let next = cl.get(i).cloned().unwrap_or_default();
                if next.is_true() && next.to_bytes().as_ref() == b"REPEAT" {
                    conv_list = None;
                } else {
                    conv = next;
                }
            }
        }
        // return undefined now if no value
        if !value.is_defined() {
            return Ok(Vec::new());
        }
        // join back into single value if split for conversion list
        if conv_list.is_some() {
            if let Scalar::ArrayRef(items) = &value {
                let sep = if conv_type == "PrintConv" { "; " } else { " " };
                let joined = perl::join(&s(sep), &items.borrow());
                value = joined;
            }
        }
    }
    if type_ == b"Both" {
        // save both (unescaped) values because we often need them again
        if !both.is_true() {
            hset(
                &et.member_hash(b"BOTH"),
                &tag,
                Scalar::new_array(vec![value_conv.clone(), value.clone()]),
            );
        }
        if et.member(b"ESCAPE_PROC").is_true() {
            return unsupported("Escape option");
        } else if !value_conv.is_defined() {
            value_conv = value.clone();
        }
        filter(&et.option("Filter"), &mut value, false)?;
        return Ok(match context {
            Context::List => vec![value_conv, value],
            Context::Scalar => vec![value],
        });
    }
    if et.member(b"ESCAPE_PROC").is_true() {
        return unsupported("Escape option");
    }
    // filter if necessary
    let filter_text = et.option("Filter");
    if filter_text.is_true() && type_ == b"PrintConv" {
        filter(&filter_text, &mut value, false)?;
    }
    if let Scalar::ArrayRef(items) = &value {
        if et.option("ListItem").is_defined() {
            return unsupported("ListItem option");
        } else if context == Context::List {
            return Ok(items.borrow().clone());
        } else if type_ == b"PrintConv" && !et.option("List").is_true() {
            // join PrintConv values in delimited string if List option not used
            let items = items.borrow().clone();
            if items.iter().any(|v| v.ref_type().is_some()) {
                return Ok(vec![value]);
            }
            value = perl::join(&et.option("ListSep"), &items);
        }
    }
    Ok(vec![value])
}

/// A Require/Desire hash key as an array index.
fn index_of(key: &[u8]) -> Result<usize, PerlError> {
    std::str::from_utf8(key)
        .ok()
        .and_then(|k| k.parse().ok())
        .ok_or_else(|| PerlError::Unsupported(format!("non-numeric index {key:?}")))
}

/// `$a[$i] = $v`, extending the array with undef as Perl does.
fn set_index(a: &mut Vec<Scalar>, i: usize, v: Scalar) {
    if a.len() <= i {
        a.resize(i + 1, Scalar::Undef);
    }
    a[i] = v;
}

/// `GetDescription($self, $tag)`: the tag's description, made from its name
/// when its information has none. The Lang option (`$$self{CUR_LANG}`) is
/// not ported.
pub fn get_description(et: &mut ExifTool, tag: &[u8]) -> Result<Vec<u8>, PerlError> {
    let tag_info = hget(&et.member(b"TAG_INFO"), tag);
    if tag_info.is_true() {
        let desc = hget(&tag_info, b"Description");
        if desc.is_true() {
            return Ok(desc.to_bytes().into_owned());
        }
    }
    // just make the tag more readable if description doesn't exist
    let desc = make_description(&get_tag_name(tag), None)?;
    // save description in tag information
    if tag_info.is_true() {
        hset(&tag_info, b"Description", Scalar::from(&desc[..]));
    }
    Ok(desc)
}

/// `GetGroup($self, $tag, $family)` for a tag key and a numeric family
/// (0 to 8) or undef with a scalar result (family 0). [`get_group_list`]
/// is the list form, and [`get_groups`] takes several families.
pub fn get_group(et: &mut ExifTool, tag: &[u8], family: Option<i64>) -> Result<Scalar, PerlError> {
    let mut tag_info = hget(&et.member(b"TAG_INFO"), tag);
    if !tag_info.is_true() {
        tag_info = Scalar::new_hash(PerlHash::new());
    }
    let mut ex = hget(&et.member(b"TAG_EXTRA"), tag);
    if !ex.is_true() {
        ex = Scalar::new_hash(PerlHash::new());
    }
    let mut groups = hget(&tag_info, b"Groups");
    // fill in default groups unless already done
    if !hget(&tag_info, b"GotGroups").is_true() {
        let mut table = hget(&tag_info, b"Table");
        if !table.is_true() {
            let mut t = PerlHash::new();
            t.insert(b"GROUPS".to_vec(), Scalar::new_hash(PerlHash::new()));
            table = Scalar::new_hash(t);
        }
        if !groups.is_true() {
            groups = Scalar::new_hash(PerlHash::new());
            hset(&tag_info, b"Groups", groups.clone());
        }
        for f in [b"0", b"1", b"2"] {
            if !hget(&groups, f).is_true() {
                let g = hget(&hget(&table, b"GROUPS"), f);
                hset(&groups, f, if g.is_true() { g } else { s("") });
            }
        }
        hset(&tag_info, b"GotGroups", Scalar::Int(1));
    }
    let Some(family) = family else {
        // return($$ex{G0} || $$groups{0}) unless wantarray;
        let g0 = hget(&ex, b"G0");
        return Ok(if g0.is_true() {
            g0
        } else {
            hget(&groups, b"0")
        });
    };
    if family == 0 || family == 2 {
        let key = format!("G{family}");
        let g = hget(&ex, key.as_bytes());
        return Ok(if g.is_true() {
            g
        } else {
            hget(&groups, family.to_string().as_bytes())
        });
    }
    let g = dynamic_groups(et, tag, &groups, &ex, false)?;
    // return $groups[$family] || '' if $family > 0;
    let v = g.get(family as usize).cloned().unwrap_or_default();
    Ok(if v.is_true() { v } else { s("") })
}

/// `GetGroup($self, $tag, -1)` in list context: the tag's groups in
/// families 0 to 7.
pub fn get_group_list(et: &mut ExifTool, tag: &[u8]) -> Result<Vec<Scalar>, PerlError> {
    // (fills in the default groups, as GetGroup always does first)
    get_group(et, tag, Some(0))?;
    let tag_info = hget(&et.member(b"TAG_INFO"), tag);
    let groups = if tag_info.is_true() {
        hget(&tag_info, b"Groups")
    } else {
        let mut g = PerlHash::new();
        for f in [b"0", b"1", b"2"] {
            g.insert(f.to_vec(), s(""));
        }
        Scalar::new_hash(g)
    };
    let mut ex = hget(&et.member(b"TAG_EXTRA"), tag);
    if !ex.is_true() {
        ex = Scalar::new_hash(PerlHash::new());
    }
    let g = dynamic_groups(et, tag, &groups, &ex, true)?;
    // MIE groups (added for a true $family) don't occur on this path
    if g[1].to_bytes().starts_with(b"MIE") {
        return unsupported("MIE group names");
    }
    Ok(g)
}

/// `GetGroup($self, $tag, $family)` for a family number, or several separated
/// by colons (`0:1`), whose groups are joined by colons. Without a leading
/// colon, empty names, repeated names and a leading `Main` are left out.
pub fn get_groups(et: &mut ExifTool, tag: &[u8], family: &[u8]) -> Result<Vec<u8>, PerlError> {
    let bytes = |group: Scalar| group.to_bytes().into_owned();
    // (Perl wraps a larger number to a negative index)
    let number = |n: &[u8]| match std::str::from_utf8(n).expect("digits").parse::<i64>() {
        Ok(n) => Ok(n),
        Err(_) => unsupported("a group family past 2**63"),
    };
    if is_digits(family) {
        return get_group(et, tag, Some(number(family)?)).map(bytes);
    }
    // @families = ($family =~ /\d+/g);
    let families: Vec<&[u8]> = family
        .split(|b| !b.is_ascii_digit())
        .filter(|n| !n.is_empty())
        .collect();
    if families.is_empty() {
        return get_group(et, tag, None).map(bytes);
    }
    let simplify = !family.starts_with(b":");
    let groups = get_group_list(et, tag)?;
    // create list of group names (without identical adjacent groups if simplifying)
    let mut grps: Vec<Vec<u8>> = Vec::new();
    for n in families {
        let grp = groups.get(number(n)? as usize);
        let grp = grp.map_or_else(Vec::new, |grp| bytes(grp.clone()));
        if simplify && (grp.is_empty() || grps.last() == Some(&grp)) {
            continue;
        }
        grps.push(grp);
    }
    // remove leading "Main:" if simplifying
    if simplify && grps.len() > 1 && grps[0] == b"Main" {
        grps.remove(0);
    }
    Ok(grps.join(&b':'))
}

/// `FindValue($et, $tag, $grp)`: the value of the first `$tag` in family 1
/// group `$grp`, else undef.
pub fn find_value(et: &mut ExifTool, tag: &str, grp: &Scalar) -> Result<Scalar, PerlError> {
    for i in 0.. {
        let key = copy_key(tag, i);
        let val = hget(&et.member(b"VALUE"), &key);
        if !val.is_defined() {
            break;
        }
        if get_group(et, &key, Some(1))?.str_eq(grp) {
            return Ok(val);
        }
    }
    Ok(Scalar::Undef)
}

/// `$tag . ($i ? " ($i)" : '')`: the key of a tag's copy number `$i`.
pub(crate) fn copy_key(tag: &str, i: usize) -> Vec<u8> {
    match i {
        0 => tag.into(),
        _ => format!("{tag} ({i})").into(),
    }
}

/// The part of GetGroup that builds `@groups` once the early returns are
/// past: families 0-2 from the tag (all three for a group list, family 1
/// only for a single family), `Main`, the copy number, the dynamic names
/// and the tag ID group.
fn dynamic_groups(
    et: &ExifTool,
    tag: &[u8],
    groups: &Scalar,
    ex: &Scalar,
    all: bool,
) -> Result<Vec<Scalar>, PerlError> {
    let tag_info = hget(&et.member(b"TAG_INFO"), tag);
    let mut g: Vec<Scalar> = vec![Scalar::Undef; 8];
    if all {
        for (f, slot) in g.iter_mut().enumerate().take(3) {
            *slot = hget(groups, f.to_string().as_bytes());
        }
    } else {
        g[1] = hget(groups, b"1");
    }
    g[3] = s("Main");
    // $groups[4] = ($tag =~ /\((\d+)\)$/ and $1 ne '0') ? "Copy$1" : '';
    g[4] = match copy_number(tag) {
        Some(n) if n != b"0" => {
            let mut c = b"Copy".to_vec();
            c.extend_from_slice(n);
            Scalar::Str(c)
        }
        _ => s(""),
    };
    // handle dynamic group names
    let g0 = hget(ex, b"G0");
    if g0.is_true() {
        g[0] = g0;
    }
    let g1 = hget(ex, b"G1");
    if g1.is_true() {
        // $groups[1] = $$ex{G1} =~ /^\+(.*)/ ? "$groups[1]$1" : $$ex{G1};
        let text = g1.to_bytes();
        g[1] = match text.strip_prefix(b"+") {
            Some(rest) if !rest.contains(&b'\n') => g[1].concat(&Scalar::from(rest)),
            _ => g1.clone(),
        };
    }
    let g3 = hget(ex, b"G3");
    if g3.is_true() {
        g[3] = s("Doc").concat(&g3);
    }
    if hget(ex, b"G5").is_defined() || hget(ex, b"G6").is_defined() || hget(ex, b"G8").is_true() {
        return unsupported("family 5, 6 or 8 group names");
    }
    // generate tag ID group names
    let mut id = hget(&tag_info, b"KeysID");
    if !id.is_true() {
        id = hget(&tag_info, b"TagID");
    }
    let id = if !id.is_defined() {
        Vec::new()
    } else if is_digits(&id.to_bytes()) {
        if et.option("HexTagIDs").is_true() {
            return unsupported("HexTagIDs option");
        }
        id.to_bytes().into_owned()
    } else {
        // $id =~ s/([^-_A-Za-z0-9])/sprintf('%.2x',ord $1)/ge;
        let mut out = Vec::new();
        for &b in id.to_bytes().iter() {
            if b == b'-' || b == b'_' || b.is_ascii_alphanumeric() {
                out.push(b);
            } else {
                out.extend_from_slice(format!("{b:02x}").as_bytes());
            }
        }
        out
    };
    let mut gid = b"ID-".to_vec();
    gid.extend_from_slice(&id);
    g[7] = Scalar::Str(gid);
    for f in [5, 6] {
        if !g[f].is_defined() {
            g[f] = s("");
        }
    }
    Ok(g)
}

/// The digits of a trailing `(\d+)` in a tag key (`/\((\d+)\)$/`).
fn copy_number(tag: &[u8]) -> Option<&[u8]> {
    let body = tag
        .strip_suffix(b")")
        .or_else(|| tag.strip_suffix(b")\n"))?;
    let open = body.iter().rposition(|&b| b == b'(')?;
    let digits = &body[open + 1..];
    (!digits.is_empty() && digits.iter().all(u8::is_ascii_digit)).then_some(digits)
}

/// `/^\d+$/`
fn is_digits(s: &[u8]) -> bool {
    let body = s.strip_suffix(b"\n").unwrap_or(s);
    !body.is_empty() && body.iter().all(u8::is_ascii_digit)
}

/// `s/.*://`
fn strip_group(tag: &[u8]) -> Vec<u8> {
    tag.rsplit(|&b| b == b':').next().expect("a field").to_vec()
}

/// BuildCompositeTags: the key of tag `req` (with its groups) in each
/// document, 0 for the main one.
fn doc_tag_keys(et: &mut ExifTool, req: &[u8]) -> Result<HashMap<i64, Vec<u8>>, PerlError> {
    let name = strip_group(req);
    // build list of tag keys in order of precedence
    let raw_value = et.member(b"VALUE");
    let mut keys = Vec::new();
    let mut i = hget(&et.member(b"DUPL_TAG"), &name).to_iv();
    let mut key = name.clone();
    loop {
        if hget(&raw_value, &key).is_defined() {
            keys.push(key);
        }
        if i <= 0 {
            break;
        }
        key = [&name[..], format!(" ({i})").as_bytes()].concat();
        i -= 1;
    }
    if name.len() < req.len() {
        let group = &req[..req.len() - name.len() - 1];
        keys = group_matches_list(et, group, &keys)?;
    }
    // loop through tags in reverse order of precedence so the higher
    // priority tag will win in the case of duplicates within a doc
    let tag_extra = et.member(b"TAG_EXTRA");
    let mut doc_keys = HashMap::new();
    for key in keys.into_iter().rev() {
        let doc = hget(&hget(&tag_extra, &key), b"G3");
        if doc.to_bytes().contains(&b'-') {
            return unsupported("a nested document's number as an array index (a Perl warning)");
        }
        doc_keys.insert(doc.to_iv(), key);
    }
    Ok(doc_keys)
}

/// BuildCompositeTags: save pointers to all used tag keys.
fn save_comp_keys(comp_keys: &Scalar, tag_key: &Scalar) {
    for k in hkeys(tag_key) {
        // $$compKeys{$_} or $$compKeys{$_} = [ ];
        if !hget(comp_keys, &k).is_true() {
            hset(comp_keys, &k, Scalar::new_array(Vec::new()));
        }
        let used = hget(tag_key, &k).to_bytes().into_owned();
        let list = hget(comp_keys, &used);
        let list = if list.is_true() {
            list
        } else {
            let l = Scalar::new_array(Vec::new());
            hset(comp_keys, &used, l.clone());
            l
        };
        apush(
            &list,
            Scalar::new_array(vec![tag_key.clone(), Scalar::Str(k)]),
        );
    }
}

/// `BuildCompositeTags($self, $altOnly)`: find each Composite tag whose
/// Require'd tags exist and store it with the hash of its source tag keys.
/// Alternate files are not ported.
pub fn build_composite_tags(et: &mut ExifTool, alt_only: bool) -> Result<(), PerlError> {
    et.set_member(b"BuildingComposite", Scalar::Int(1));
    let comp_table = get_tag_table(b"Image::ExifTool::Composite")?.expect("Composite table");
    let mut tag_list = hkeys(&comp_table);
    let raw_value = et.member(b"VALUE");
    let comp_keys = et.member(b"COMP_KEYS");
    let mut cache: HashMap<Vec<u8>, HashMap<i64, Vec<u8>>> = HashMap::new();
    let mut all_built = false;
    loop {
        let mut not_built = std::collections::BTreeSet::new();
        for t in &tag_list {
            if !is_special_tag(t) {
                not_built.insert(hget(&hget(&comp_table, t), b"Name").to_bytes().into_owned());
            }
        }
        let mut deferred: Vec<Vec<u8>> = Vec::new();
        'composite: for tag in &tag_list {
            if is_special_tag(tag) {
                continue;
            }
            let Found::Info(tag_info) = get_tag_info(et, &comp_table, tag, None)? else {
                continue;
            };
            let tag_name = hget(&hget(&comp_table, tag), b"Name")
                .to_bytes()
                .into_owned();
            let sub_doc = hget(&tag_info, b"SubDoc");
            let each_doc = sub_doc.is_true() && et.member(b"DOC_COUNT").is_true();
            let require = hget(&tag_info, b"Require");
            let desire = hget(&tag_info, b"Desire");
            let inhibit = hget(&tag_info, b"Inhibit");
            // loop through sub-documents if necessary
            let mut doc_num = 0;
            loop {
                let tag_key = Scalar::new_hash(PerlHash::new());
                let mut found: Option<bool> = None;
                let mut index = 0;
                loop {
                    let key = index.to_string().into_bytes();
                    let mut req_tag = hget(&require, &key);
                    if !req_tag.is_true() {
                        req_tag = hget(&desire, &key);
                    }
                    if !req_tag.is_true() {
                        req_tag = hget(&inhibit, &key);
                    }
                    if !req_tag.is_true() {
                        // allow Composite with no Require'd or Desire'd tags
                        if index == 0 {
                            found = Some(true);
                        }
                        break;
                    }
                    let mut req = req_tag.to_bytes().into_owned();
                    if each_doc {
                        // handle SubDoc tags specially to cache tag keys for faster
                        // processing when there are a large number of sub-documents
                        // (no SubDoc tag of the slice names a document's group)
                        if req.starts_with(b"Main:") || req.starts_with(b"Doc") {
                            return unsupported("a document's group in a SubDoc Composite tag");
                        }
                        if !cache.contains_key(&req) {
                            let keys = doc_tag_keys(et, &req)?;
                            cache.insert(req.clone(), keys);
                        }
                        // (set $reqTag to a bogus key if not found)
                        req = match cache[&req].get(&doc_num) {
                            Some(key) => key.clone(),
                            None => [&strip_group(&req)[..], b" (0)"].concat(),
                        };
                    // } elsif ($reqTag =~ /^(.*):(.+)/) {
                    } else if let Some(colon) = req
                        .iter()
                        .rposition(|&b| b == b':')
                        .filter(|&c| c + 1 < req.len())
                    {
                        let req_group = req[..colon].to_vec();
                        let name = req[colon + 1..].to_vec();
                        if req_group == b"Composite" && not_built.contains(&name) {
                            // defer only until all other tags are built if
                            // we are inhibiting based on another Composite tag
                            if !(hget(&inhibit, &key).is_true() && all_built) {
                                deferred.push(tag.clone());
                                continue 'composite;
                            }
                        }
                        if req_group
                            .windows(4)
                            .any(|w| w.eq_ignore_ascii_case(b"file"))
                        {
                            return unsupported("Composite tag from an alternate file");
                        }
                        // (CAREFUL! keys may not be sequential if one was deleted)
                        let mut keys = Vec::new();
                        let mut i = hget(&et.member(b"DUPL_TAG"), &name).to_iv();
                        let mut k = name.clone();
                        loop {
                            if hget(&raw_value, &k).is_defined() {
                                keys.push(k.clone());
                            }
                            if i <= 0 {
                                break;
                            }
                            k = name.clone();
                            k.extend_from_slice(format!(" ({i})").as_bytes());
                            i -= 1;
                        }
                        // find first matching tag
                        match group_matches(et, &req_group, &keys)? {
                            Some(m) => req = m,
                            None => {
                                req = name.clone();
                                req.extend_from_slice(b" (0)");
                            }
                        }
                    } else if not_built.contains(&req) && !hget(&inhibit, &key).is_true() {
                        // calculate this tag later if it relies on another
                        // Composite tag which hasn't been calculated yet
                        deferred.push(tag.clone());
                        continue 'composite;
                    }
                    if hget(&raw_value, &req).is_defined() {
                        if hget(&inhibit, &key).is_true() {
                            found = Some(false);
                            break;
                        } else {
                            found = Some(true);
                        }
                    } else if hget(&require, &key).is_true() {
                        found = Some(false);
                        break; // don't continue since we require this tag
                    }
                    hset(&tag_key, &key, Scalar::Str(req));
                    index += 1;
                }
                // stop now if this requires alternate tags and we aren't building them
                if alt_only {
                    break;
                }
                if doc_num != 0 {
                    if found == Some(true) {
                        et.set_member(b"DOC_NUM", Scalar::Int(doc_num));
                        save_comp_keys(&comp_keys, &tag_key);
                        found_tag(et, &tag_info, tag_key, &[])?;
                        et.delete_member(b"DOC_NUM");
                    }
                    doc_num += 1;
                    if doc_num <= et.member(b"DOC_COUNT").to_iv() {
                        continue;
                    }
                    break;
                }
                match found {
                    Some(true) => {
                        not_built.remove(&tag_name); // this tag is OK to build now
                        save_comp_keys(&comp_keys, &tag_key);
                        // save reference to tag key lookup as value for Composite tag
                        found_tag(et, &tag_info, tag_key, &[])?;
                    }
                    None => {
                        not_built.remove(&tag_name); // tag can't be built anyway
                    }
                    Some(false) => {}
                }
                if !each_doc {
                    break;
                }
                // don't process sub-documents if there is no chance to build this tag
                // (can be very time-consuming if there are many docs)
                let exists = |tag: Scalar| {
                    tag.is_true() && hget(&raw_value, &strip_group(&tag.to_bytes())).is_defined()
                };
                let required = hkeys(&require);
                let chance = if !required.is_empty() {
                    required.iter().all(|k| exists(hget(&require, k)))
                } else if sub_doc.ref_type().is_some() {
                    // at least one of the specified desire tags must exist
                    aitems(&sub_doc)
                        .iter()
                        .any(|k| exists(hget(&desire, &k.to_bytes())))
                } else {
                    hkeys(&desire).iter().any(|k| exists(hget(&desire, k)))
                };
                if !chance {
                    break;
                }
                doc_num = 1; // go ahead and process the 1st sub-document
            }
        }
        if deferred.is_empty() {
            break;
        }
        if deferred.len() == tag_list.len() {
            if all_built {
                return unsupported("Circular dependency in Composite tags (a warning on stderr)");
            }
            all_built = true; // try once more, ignoring Composite Inhibit tags
        }
        tag_list = deferred;
    }
    et.delete_member(b"BuildingComposite");
    Ok(())
}

/// `GetTagName($tag)`: the tag key up to the first whitespace.
pub fn get_tag_name(tag: &[u8]) -> Vec<u8> {
    // $_[0] =~ /^(\S+)/; return $1;
    tag.iter()
        .take_while(|&&b| !perl_space(b))
        .copied()
        .collect()
}

/// `GetFileType($file)` in list context: the file types to try for a file
/// name, from its extension.
pub fn get_file_type_list(file: &[u8]) -> Vec<Vec<u8>> {
    let lookup = et_var("%fileTypeLookup");
    let file_ext = get_file_extension(file);
    let file_ext = match file_ext {
        Some(e) => e,
        // (a file name with no extension: the name itself, upper case, which
        //  ExtractInfo then looks up; " (sub)" suffixes don't occur in names
        //  passed here)
        None => file.to_ascii_uppercase(),
    };
    let mut file_type = hget(&lookup, &file_ext);
    while file_type.is_true() && file_type.ref_type().is_none() {
        file_type = hget(&lookup, &file_type.to_bytes());
    }
    if file_type.is_true() {
        // return only supported file types
        let first_type = aitems(&file_type)[0].clone();
        let module_name = et_var("my %moduleName");
        let m = hget(&module_name, &first_type.to_bytes());
        if m.is_defined() && m.to_bytes().as_ref() == b"0" && first_type.ref_type().is_none() {
            file_type = Scalar::Undef;
        }
    }
    if !file_type.is_true() {
        return Vec::new();
    }
    match &aitems(&file_type)[0] {
        Scalar::ArrayRef(types) => types
            .borrow()
            .iter()
            .map(|t| t.to_bytes().into_owned())
            .collect(),
        t => vec![t.to_bytes().into_owned()],
    }
}

/// `OrderedKeys`: the keys listed in `_ordered_keys_` when the
/// hash has that member, else all keys in string order. Unsupported where
/// Perl dies: a true `_ordered_keys_` that is not an array reference.
pub fn ordered_keys(hash: &PerlHash) -> Result<Vec<Vec<u8>>, PerlError> {
    Ok(match hash.get(b"_ordered_keys_".as_slice()) {
        Some(order) if order.is_true() => match order {
            Scalar::ArrayRef(keys) => keys
                .borrow()
                .iter()
                .map(|k| k.to_bytes().into_owned())
                .collect(),
            // Perl dies ("Can't use string as an ARRAY ref"); an XMP
            // structure field named _ordered_keys_ gets here
            other => {
                return Err(PerlError::Unsupported(format!(
                    "_ordered_keys_ that is not an array reference ({:?}): Perl dies",
                    other.ref_type()
                )))
            }
        },
        _ => hash.keys().cloned().collect(),
    })
}

/// `Init`: reset the per-file members.
pub fn init(et: &mut ExifTool) -> Result<(), PerlError> {
    et.byte_order_set = false;
    // delete all DataMember variables (lower-case names)
    let lower: Vec<Vec<u8>> = et
        .members
        .keys()
        .filter(|k| k.iter().any(u8::is_ascii_lowercase))
        .cloned()
        .collect();
    for k in lower {
        et.members.remove(&k);
    }
    et.image_data_hash = None;
    et.item_property_container = None;
    et.ee = None;
    // %static_vars (KeepUTCTime, SystemTimeRes) are read only by conversion
    // helpers, which read the options directly in this port.
    for k in [
        &b"FOUND_TAGS"[..],
        b"EXIF_DATA",
        b"EXIF_POS",
        b"FIRST_EXIF_POS",
        b"HTML_DUMP",
        b"SET_GROUP0",
        b"SET_GROUP1",
        b"DOC_NUM",
    ] {
        et.delete_member(k);
    }
    let hash = || Scalar::new_hash(PerlHash::new());
    et.set_member(b"DOC_COUNT", Scalar::Int(0));
    et.set_member(b"BASE", Scalar::Int(0));
    for k in [
        &b"FILE_ORDER"[..],
        b"VALUE",
        b"BOTH",
        b"TAG_INFO",
        b"TAG_EXTRA",
        b"PRIORITY",
        b"LIST_TAGS",
        b"PROCESSED",
        b"DIR_COUNT",
        b"DUPL_TAG",
        b"WAS_WARNED",
        b"WRITTEN",
        b"FORCE_WRITE",
        b"FOUND_DIR",
        b"COMP_KEYS",
    ] {
        et.set_member(k, hash());
    }
    et.set_member(b"PATH", Scalar::new_array(Vec::new()));
    et.set_member(b"NUM_FOUND", Scalar::Int(0));
    et.set_member(b"CHANGED", Scalar::Int(0));
    et.set_member(b"INDENT", s("  "));
    et.set_member(b"PRIORITY_DIR", s(""));
    let mut low = PerlHash::new();
    low.insert(b"PreviewIFD".to_vec(), Scalar::Int(1));
    et.set_member(b"LOW_PRIORITY_DIR", Scalar::new_hash(low));
    et.set_member(b"TIFF_TYPE", s(""));
    et.set_member(b"FMT_EXPR", Scalar::Undef);
    et.set_member(b"HAS_DOC", hash());
    et.set_member(b"Make", s(""));
    et.set_member(b"Model", s(""));
    et.set_member(b"CameraType", s(""));
    et.set_member(b"FileType", s(""));
    if options_get(et, "HtmlDump").is_true() {
        return unsupported("HtmlDump option");
    }
    // make sure our TextOut is a file reference
    if et.option("TextOut").ref_type().is_none() {
        et.set_option("TextOut", Scalar::new_scalar_ref(s("*main::STDOUT")));
    }
    Ok(())
}

/// `DoneExtract`: the work after all directories are read.
pub fn done_extract(et: &mut ExifTool) -> Result<(), PerlError> {
    let opts = et.member(b"OPTIONS");
    // generate ImageDataHash if requested
    if let Some(hash) = et.image_data_hash.take() {
        let digest = hash.finalize();
        let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        // (don't store empty digest)
        if digest != "d41d8cd98f00b204e9800998ecf8427e" {
            found_tag(et, &s("ImageDataHash"), Scalar::Str(digest.into()), &[])?;
        }
    }
    if hget(&opts, b"Validate").is_true() {
        return unsupported("Validate option");
    }
    // generate geolocation tags if requested
    if hget(&opts, b"Geolocation").is_true() {
        if hget(&opts, b"Geolocation").to_bytes().as_ref() != b"1" {
            return unsupported("Geolocation option other than 1");
        }
        if finds_geolocation(et)? {
            return unsupported("Geolocation.dat lookup (the file has a GPS position or a city)");
        }
    }
    let opts = et.member(b"OPTIONS"); // (necessary because GetInfo changes the OPTIONS hash)
    if hnonempty(&hget(&opts, b"UserParam")) {
        return unsupported("UserParam option");
    }
    let fast = hget(&opts, b"FastScan");
    if hget(&opts, b"Composite").is_true() && (!fast.is_true() || fast.num_lt(&Scalar::Int(5))) {
        // build all composite tags except those requiring tags from alternate files
        build_composite_tags(et, false)?;
    }
    if hnonempty(&et.member(b"ALT_EXIFTOOL")) {
        return unsupported("alternate files");
    }
    if et.member(b"DoAltComposite").is_true() {
        return unsupported("alternate-file Composite tags");
    }
    Ok(())
}

/// The part of DoneExtract's Geolocation block that comes before
/// Geolocation.pm, for the option value 1: whether it finds a position or a
/// city to look up (a true `$arg`), which makes ExifTool load the module and
/// open Geolocation.dat.
fn finds_geolocation(et: &mut ExifTool) -> Result<bool, PerlError> {
    // default tags to read if not specified
    let tags = "GPSLatitude GPSLongitude GPSLatitudeRef GPSLongitudeRef \
         GPSCoordinates LocationShownGPSLatitude LocationShownGPSLongitude \
         XMP:City State CountryCode Country \
         IPTC:City Province-State Country-PrimaryLocationCode Country-PrimaryLocationName \
         LocationShownCity LocationShownProvinceState LocationShownCountryCode \
         LocationShownCountryName";
    let tags = Scalar::new_array(tags.split_whitespace().map(Scalar::from).collect());
    // get information for specified tags (returns tags in proper case)
    let options = PerlHash::from_iter([
        (b"PrintConv".to_vec(), Scalar::Int(0)),
        (b"Duplicates".to_vec(), Scalar::Int(0)),
    ]);
    let info = get_info(et, Some(&[tags.clone(), Scalar::new_hash(options)]))?;
    let mut coord = [Scalar::Undef, Scalar::Undef];
    let mut city: Vec<Scalar> = Vec::new();
    let mut done_city = false;
    for tag in aitems(&tags) {
        let tag = tag.to_bytes();
        let val = hget(&info, &tag);
        if !val.is_defined() {
            continue;
        }
        let tag_has = |text: &[u8]| tag.windows(text.len()).any(|w| w == text);
        if tag_has(b"Coordinates") {
            if coord.iter().all(Scalar::is_defined) {
                continue;
            }
            // @coord = split ' ', $val;
            let mut vals = perl::split_awk(&val, 0).into_iter();
            coord = [(); 2].map(|()| vals.next().unwrap_or_default());
        } else if tag_has(b"Latitude") || tag_has(b"Longitude") {
            // (the Ref tags only change signs)
            let n = usize::from(!tag_has(b"Latitude"));
            if !tag.ends_with(b"Ref") && !coord[n].is_defined() {
                coord[n] = val;
            }
        } else if tag_has(b"City") {
            // handle city tags (save info for first city found)
            if city.is_empty() {
                city.push(val);
            } else {
                done_city = true;
            }
        } else if !city.is_empty() && !done_city {
            city.push(val);
        }
    }
    // $arg = join ',', @coord, or join ',', @city: true for any two values,
    // or for one true value. (Without either, $arg is the option value 1,
    // which ExifTool then undefines.)
    Ok(coord.iter().all(Scalar::is_defined)
        || city.len() > 1
        || city.first().is_some_and(Scalar::is_true))
}

/// `NextTagKey($self, $tag)`: the key of the next tag with the same name, or
/// `None`.
fn next_tag_key(et: &ExifTool, tag: &[u8]) -> Option<Vec<u8>> {
    // my $i = ($tag =~ s/ \((\d+)\)$//) ? $1 + 1 : 1;
    let digits = copy_number(tag).filter(|d| tag[..tag.len() - d.len() - 2].ends_with(b" "));
    let (name, i) = match digits {
        Some(d) => (
            &tag[..tag.len() - d.len() - 3],
            Scalar::from(d).add(&Scalar::Int(1)),
        ),
        None => (tag, Scalar::Int(1)),
    };
    let key = [name, b" (", &i.to_bytes(), b")"].concat();
    hget(&et.member(b"VALUE"), &key).is_defined().then_some(key)
}

/// `IsUTF8($strPt)`: 0 for ASCII, -1 for invalid UTF-8, 1 for valid UTF-8,
/// or 2 if some of its characters need 4 bytes. The `$trunc` argument is not
/// ported.
pub(crate) fn is_utf8(text: &[u8]) -> i64 {
    if text.is_ascii() {
        0
    } else if crate::xmp::fix_utf8(&mut text.to_vec(), None) {
        // (FixUTF8 changes exactly the strings that aren't valid)
        -1
    } else if text.iter().any(|&b| b >= 0xf0) {
        2
    } else {
        1
    }
}

/// `SplitFileName($file)` with File::Basename's Unix `dirname` and
/// `basename`.
pub fn split_file_name(file: &[u8]) -> (Vec<u8>, Vec<u8>) {
    // fileparse: ($dirpath, $basename) = ($fullname =~ m{^(.*/)?(.*)}s)
    fn fileparse(path: &[u8]) -> (Vec<u8>, Vec<u8>) {
        match path.iter().rposition(|&b| b == b'/') {
            Some(p) => (path[..=p].to_vec(), path[p + 1..].to_vec()),
            None => (b"./".to_vec(), path.to_vec()),
        }
    }
    // _strip_trailing_sep: $_[0] =~ s{(.)/*\z}{$1}s;
    fn strip_trailing_sep(p: &mut Vec<u8>) {
        while p.len() > 1 && p.last() == Some(&b'/') {
            p.pop();
        }
    }
    // dirname
    let (mut dir, base) = fileparse(file);
    strip_trailing_sep(&mut dir);
    if base.is_empty() {
        dir = fileparse(&dir).0;
        strip_trailing_sep(&mut dir);
    }
    // basename
    let mut path = file.to_vec();
    strip_trailing_sep(&mut path);
    let (d, mut name) = fileparse(&path);
    if name.is_empty() {
        name = d;
    }
    (dir, name)
}

/// The file that a name given to ExifTool means: on Unix, the name's bytes.
///
/// On Windows every name is Unsupported, because the answer depends on the
/// caller's Perl, which the engine can't see. `EncodeFileName` makes a UTF-8
/// name UTF-16 if Win32API::File is installed, and otherwise Perl uses the
/// name in the ANSI code page. `ExtractInfo` also needs that module to find a
/// ZoneIdentifier, and `GetFileTime` needs it and Win32::API for the file's
/// times. The script expands wildcards in names, and Perl prints CRLF at the
/// end of each line.
#[cfg(unix)]
fn os_path(file: &[u8]) -> Result<&std::path::Path, PerlError> {
    use std::os::unix::ffi::OsStrExt;
    Ok(std::path::Path::new(std::ffi::OsStr::from_bytes(file)))
}

#[cfg(windows)]
fn os_path(_file: &[u8]) -> Result<&std::path::Path, PerlError> {
    unsupported("a file name on Windows")
}

/// `Open($self, $fh, $file)` for reading: the open file, or `None` when it
/// can't be opened.
pub fn open(file: &[u8]) -> Result<Option<std::fs::File>, PerlError> {
    Ok(std::fs::File::open(os_path(file)?).ok())
}

/// `Exists($self, $file)`: `-e $file`.
pub fn exists(file: &[u8]) -> Result<bool, PerlError> {
    Ok(os_path(file)?.exists())
}

/// `IsDirectory($self, $file)`: `-d $file`.
pub fn is_directory(file: &[u8]) -> Result<bool, PerlError> {
    Ok(os_path(file)?.is_dir())
}

/// `ParseArguments($self, @args)` for a file name and a tag-list array
/// reference (the arguments ImageInfo gets from the `exiftool` script).
pub fn parse_arguments(et: &mut ExifTool, args: &[Scalar]) -> Result<(), PerlError> {
    let options = et.member(b"OPTIONS");
    et.set_member(b"REQUESTED_TAGS", Scalar::new_array(Vec::new()));
    if !et.member(b"ReqTagAlreadySet").is_true() {
        et.set_member(b"REQ_TAG_LOOKUP", Scalar::new_hash(PerlHash::new()));
    }
    et.set_member(b"EXCL_TAG_LOOKUP", Scalar::new_hash(PerlHash::new()));
    et.set_member(b"IO_TAG_LIST", Scalar::Undef);
    et.delete_member(b"EXCL_XMP_LOOKUP");
    let mut exclude: Vec<Scalar> = Vec::new();
    for arg in args {
        match arg {
            Scalar::ArrayRef(items) => {
                et.set_member(b"IO_TAG_LIST", arg.clone());
                for item in items.borrow().iter() {
                    let text = item.to_bytes();
                    if let Some(rest) = text.strip_prefix(b"-") {
                        exclude.push(Scalar::from(rest));
                    } else {
                        apush(&et.member(b"REQUESTED_TAGS"), item.clone());
                    }
                }
            }
            Scalar::HashRef(_) => {
                for opt in hkeys(arg) {
                    let opt = String::from_utf8(opt).expect("ASCII option name");
                    if opt.starts_with("Group") || opt == "Exclude" {
                        return unsupported(format!("ImageInfo option {opt}"));
                    }
                    options_set(et, &opt, hget(arg, opt.as_bytes()))?;
                }
            }
            Scalar::ScalarRef(_) | Scalar::CodeRef(_) => {
                return unsupported("ImageInfo data arguments");
            }
            _ => {
                if et.member(b"FILENAME").is_defined() {
                    let text = arg.to_bytes();
                    if let Some(rest) = text.strip_prefix(b"-") {
                        exclude.push(Scalar::from(rest));
                    } else {
                        apush(&et.member(b"REQUESTED_TAGS"), arg.clone());
                    }
                } else {
                    et.set_member(b"FILENAME", arg.clone());
                }
            }
        }
    }
    // add additional requested tags to lookup
    for tag in aitems(&hget(&options, b"RequestTags")) {
        hset(
            &et.member(b"REQ_TAG_LOOKUP"),
            &tag.to_bytes(),
            Scalar::Int(1),
        );
    }
    let requested = aitems(&et.member(b"REQUESTED_TAGS"));
    if !requested.is_empty() {
        expand_shortcuts(&et.member(b"REQUESTED_TAGS"), false)?;
        let req = et.member(b"REQ_TAG_LOOKUP");
        for tag in aitems(&et.member(b"REQUESTED_TAGS")) {
            // /^(.*:)?([-\w?*]*)#?$/ or next;
            let Some((group, name)) = split_requested_tag(&tag.to_bytes()) else {
                continue;
            };
            if !name.is_empty() {
                hset(&req, &name.to_ascii_lowercase(), Scalar::Int(1));
            }
            for key in requested_groups(group) {
                hset(&req, &key, Scalar::Int(1));
            }
        }
    }
    if !exclude.is_empty() {
        return unsupported("excluded tags in the tag list");
    }
    // generate lookup for excluded tags
    let exclude = hget(&options, b"Exclude");
    if exclude.is_true() {
        for tag in aitems(&exclude) {
            let tag = tag.to_bytes().into_owned();
            for (pattern, lookup) in [
                (r"/([-\w]+)#?$/", &b"EXCL_TAG_LOOKUP"[..]),
                (r"/(xmp-.*:[-\w]+)#?/i", b"EXCL_XMP_LOOKUP"),
            ] {
                if let Some(m) = regex::find(pattern, &tag)? {
                    let name = regex::group(&tag, &m, 1).expect("a required group");
                    let name = name.to_ascii_lowercase();
                    hset(&et.member_hash(lookup), &name, Scalar::Int(1));
                }
            }
        }
        // (nothing ported sets TAGS_FROM_FILE, which would undefine Exclude)
    }
    Ok(())
}

/// `/^(.*:)?([-\w?*]*)#?$/` on a requested tag: the group prefix (without
/// its final colon, which `split /:/` drops) and the name.
fn split_requested_tag(tag: &[u8]) -> Option<(Option<Vec<u8>>, Vec<u8>)> {
    let body = tag.strip_suffix(b"\n").unwrap_or(tag);
    let (group, rest) = match body.iter().rposition(|&b| b == b':') {
        Some(p) => (Some(body[..p].to_vec()), &body[p + 1..]),
        None => (None, body),
    };
    let name = rest.strip_suffix(b"#").unwrap_or(rest);
    let word = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'?' | b'*');
    name.iter().all(word).then(|| (group, name.to_vec()))
}

/// `lc($_).':' foreach split /:/, $1`: the lookup keys for the group prefix
/// of a requested tag.
fn requested_groups(group: Option<Vec<u8>>) -> Vec<Vec<u8>> {
    let group = group.unwrap_or_default().to_ascii_lowercase();
    let mut groups: Vec<_> = group.split(|&b| b == b':').collect();
    // (split drops trailing empty fields)
    while groups.last().is_some_and(|g| g.is_empty()) {
        groups.pop();
    }
    groups.iter().map(|g| [g, &b":"[..]].concat()).collect()
}

/// `GroupMatches($self, $group, \@keys)` in scalar context: the first key
/// whose groups match every colon-separated group name (each with an
/// optional leading family number).
pub fn group_matches(
    et: &mut ExifTool,
    group: &[u8],
    keys: &[Vec<u8>],
) -> Result<Option<Vec<u8>>, PerlError> {
    // (Perl returns at the first match; the keys after it are not looked at)
    Ok(group_matches_impl(et, group, keys, true)?
        .into_iter()
        .next())
}

/// `GroupMatches($self, $group, \@keys)` in list context: every matching key.
pub fn group_matches_list(
    et: &mut ExifTool,
    group: &[u8],
    keys: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, PerlError> {
    group_matches_impl(et, group, keys, false)
}

fn group_matches_impl(
    et: &mut ExifTool,
    group: &[u8],
    keys: &[Vec<u8>],
    first_only: bool,
) -> Result<Vec<Vec<u8>>, PerlError> {
    // check each group name individually (eg. "Author:1IPTC")
    let mut grps: Vec<Vec<u8>> = Vec::new();
    let mut fmys: Vec<Option<usize>> = Vec::new();
    // my @grps = split ':', $group;  (trailing empty fields dropped)
    let mut parts: Vec<&[u8]> = group.split(|&b| b == b':').collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    for part in parts {
        // s/^(\d*)(id-)?//i
        let digits = part.iter().take_while(|b| b.is_ascii_digit()).count();
        let rest = &part[digits..];
        if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"id-") {
            return unsupported("ID- group names");
        }
        fmys.push((digits > 0).then(|| {
            std::str::from_utf8(&part[..digits])
                .expect("digits")
                .parse()
                .expect("family")
        }));
        let mut g = rest.to_ascii_lowercase();
        if g == b"copy0" {
            g.clear(); // accept 'Copy0' for primary tag
        }
        grps.push(g);
    }
    let mut matches = Vec::new();
    for tag in keys {
        let groups = get_group_list(et, tag)?;
        let mut g = 0;
        while g < grps.len() {
            let grp = &grps[g];
            if grp == b"*" || grp == b"all" {
                g += 1;
                continue;
            }
            if let Some(f) = fmys[g] {
                let Some(have) = groups.get(f).filter(|v| v.is_defined()) else {
                    break;
                };
                if f == 7 {
                    return unsupported("family 7 group names");
                }
                if grp.as_slice() == have.to_bytes().to_ascii_lowercase().as_slice() {
                    g += 1;
                    continue;
                }
                break;
            } else {
                // last unless grep /^$grp$/i, @groups;
                if !groups
                    .iter()
                    .any(|v| v.to_bytes().eq_ignore_ascii_case(grp))
                {
                    break;
                }
                g += 1;
            }
        }
        if g == grps.len() {
            matches.push(tag.clone());
            if first_only {
                break;
            }
        }
    }
    Ok(matches)
}
/// `/\bfile(\d+):/i`: a tag requested from an alternate file.
fn contains_file_group(s: &[u8]) -> bool {
    (0..s.len()).any(|i| {
        (i == 0 || !(s[i - 1].is_ascii_alphanumeric() || s[i - 1] == b'_'))
            && s.len() >= i + 4
            && s[i..i + 4].eq_ignore_ascii_case(b"file")
            && {
                let digits = s[i + 4..].iter().take_while(|b| b.is_ascii_digit()).count();
                digits > 0 && s.get(i + 4 + digits) == Some(&b':')
            }
    })
}

/// SetFoundTags' results: the tag keys to return, the indices of tags
/// requested by value (`#`), and the indices of wildcard matches.
pub type FoundTags = (Vec<Vec<u8>>, Vec<usize>, Vec<usize>);

/// `RemoveTagsFromList(\@tags, \@list1, \@list2, \%exclude)`: remove the
/// excluded keys from a tag list, updating the two lists of indices into it.
fn remove_tags_from_list(
    tags: &mut Vec<Vec<u8>>,
    list1: &mut Vec<usize>,
    list2: &mut Vec<usize>,
    exclude: &std::collections::BTreeSet<Vec<u8>>,
) {
    for i in (0..tags.len()).rev() {
        if !exclude.contains(&tags[i]) {
            continue;
        }
        tags.remove(i);
        // map { $_ < $i ? $_ : $_ == $i ? () : $_ - 1 }
        for list in [&mut *list1, &mut *list2] {
            list.retain(|&n| n != i);
            for n in list.iter_mut().filter(|n| **n > i) {
                *n -= 1;
            }
        }
    }
}

/// SetFoundTags' pattern for a tag name with wildcards:
/// `s/\*/[-\\w]*/g; s/\?/[-\\w]/g`.
fn wildcard_pattern(tag: &[u8]) -> Vec<u8> {
    let mut pattern = Vec::new();
    for &b in tag {
        match b {
            b'*' => pattern.extend_from_slice(br"[-\w]*"),
            b'?' => pattern.extend_from_slice(br"[-\w]"),
            _ => pattern.push(b),
        }
    }
    pattern
}

/// `grep(/$pattern/i, @keys)`
fn matching_keys(pattern: &[u8], keys: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, PerlError> {
    let mut matches = Vec::new();
    for key in keys {
        if regex::is_match_at(pattern, "i", key)? {
            matches.push(key.clone());
        }
    }
    Ok(matches)
}

/// The keys in `tags` that one entry of the Exclude option matches, as
/// SetFoundTags finds them.
fn excluded_tags(
    et: &mut ExifTool,
    pat: &[u8],
    tags: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, PerlError> {
    // if ($pat =~ /^(.*):(.+)/) { ($group, $tag) = ($1, $2); ... }
    let (group, tag) = match regex::find(r"/^(.*):(.+)/", pat)? {
        Some(m) => (
            regex::group(pat, &m, 1).expect("a required group"),
            regex::group(pat, &m, 2).expect("a required group"),
        ),
        None => (&b""[..], pat),
    };
    let any_group = group == b"*" || group.eq_ignore_ascii_case(b"all");
    if !any_group && !regex::is_match(r"/^[-\w:]*$/", group)? {
        return unsupported("invalid group name (a warning)");
    }
    // (Perl compiles the name as a pattern, so other characters could have a
    // meaning there)
    if !regex::is_match(r"/^[-\w*?]*$/", tag)? {
        return unsupported("excluded tag name with characters no tag name has");
    }
    let matches: Vec<Vec<u8>> = if tag == b"*" || tag.eq_ignore_ascii_case(b"all") {
        tags.to_vec()
    } else {
        // allow wildcards in tag names: grep(/^$tag( |$)/i, @$rtnTags)
        let pattern = [b"^".as_slice(), &wildcard_pattern(tag), b"( |$)"].concat();
        matching_keys(&pattern, tags)?
    };
    // @matches = $self->GroupMatches($group, \@matches) if $group and @matches;
    if any_group || group.is_empty() || group == b"0" {
        return Ok(matches);
    }
    group_matches_list(et, group, &matches)
}

/// `SetFoundTags`: the tag keys to return, the indices of tags requested by
/// value (`#`), and the indices of wildcard matches.
pub fn set_found_tags(et: &mut ExifTool) -> Result<FoundTags, PerlError> {
    let options = et.member(b"OPTIONS");
    let req_tags = aitems(&et.member(b"REQUESTED_TAGS"));
    let duplicates = hget(&options, b"Duplicates");
    let exclude = hget(&options, b"Exclude");
    let file_order = et.member(b"FILE_ORDER");
    // ignore empty group options
    let group_options: Vec<Vec<u8>> = hkeys(&options)
        .into_iter()
        .filter(|k| k.starts_with(b"Group") && hget(&options, k).is_true())
        .collect();
    let do_dups = duplicates.is_true() || exclude.is_true() || !group_options.is_empty();
    let mut rtn_tags: Vec<Vec<u8>> = Vec::new();
    let mut wild_tags: Vec<usize> = Vec::new();
    let tag_hash = et.member(b"VALUE");
    let mut by_value_idx: Vec<usize> = Vec::new();
    if !req_tags.is_empty() {
        for req_tag in req_tags {
            let req_tag = req_tag.to_bytes().into_owned();
            let mut group: Option<Vec<u8>> = None;
            let mut all_grp = false;
            // if ($reqTag =~ /^(.*):(.+)/) -- (.*) greedy: the last colon
            // that has something after it
            let colon = req_tag
                .iter()
                .rposition(|&b| b == b':')
                .filter(|&c| c + 1 < req_tag.len());
            let mut tag = match colon {
                Some(c) => {
                    let g = req_tag[..c].to_vec();
                    if g == b"*" || g.eq_ignore_ascii_case(b"all") {
                        all_grp = true;
                    } else if contains_file_group(&req_tag) {
                        return unsupported("tags from an alternate file");
                    } else if !g
                        .iter()
                        .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
                    {
                        return unsupported("invalid group name (a warning)");
                    }
                    group = Some(g);
                    req_tag[c + 1..].to_vec()
                }
                None => req_tag.clone(),
            };
            // $byValue = 1 if $tag =~ s/#$// and $$options{PrintConv};
            let mut by_value = false;
            if tag.last() == Some(&b'#') {
                tag.pop();
                by_value = hget(&options, b"PrintConv").is_true();
            }
            let mut matches: Vec<Vec<u8>>;
            let mut all_tag = false;
            if hget(&tag_hash, &req_tag).is_defined() && !do_dups {
                matches = vec![tag.clone()];
            } else if tag == b"*" || tag.eq_ignore_ascii_case(b"all") {
                // tag name of '*' or 'all' matches all tags
                matches = if do_dups || all_grp {
                    hkeys(&tag_hash)
                        .into_iter()
                        .filter(|k| !k.contains(&b'#'))
                        .collect()
                } else {
                    hkeys(&tag_hash)
                        .into_iter()
                        .filter(|k| !k.contains(&b' '))
                        .collect()
                };
                if matches.is_empty() {
                    continue;
                }
                all_tag = true;
            } else if tag.iter().any(|&b| b == b'*' || b == b'?') {
                // allow wildcards in tag names
                // $tag =~ tr/-_A-Za-z0-9*?//dc; # sterilize
                tag.retain(|b| b.is_ascii_alphanumeric() || b"-_*?".contains(b));
                // $tag .= '( \\(.*)?' if $doDups or $allGrp;
                let mut pattern = [b"^".as_slice(), &wildcard_pattern(&tag)].concat();
                if do_dups || all_grp {
                    pattern.extend_from_slice(br"( \(.*)?");
                }
                pattern.push(b'$');
                matches = matching_keys(&pattern, &hkeys(&tag_hash))?;
                if matches.is_empty() {
                    continue; // don't want entry in list for wildcard tags
                }
                all_tag = true;
            } else if do_dups || group.is_some() {
                // $tag =~ tr/-_A-Za-z0-9//dc; # sterilize
                tag.retain(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_');
                // @matches = grep(/^$tag( \(|$)/i, keys %$tagHash);
                matches = hkeys(&tag_hash)
                    .into_iter()
                    .filter(|k| {
                        k.len() >= tag.len() && k[..tag.len()].eq_ignore_ascii_case(&tag) && {
                            let rest = &k[tag.len()..];
                            rest.is_empty() || rest == b"\n" || rest.starts_with(b" (")
                        }
                    })
                    .collect();
            } else {
                // find first matching value: grep /^$tag$/i, keys %$tagHash
                matches = hkeys(&tag_hash)
                    .into_iter()
                    .filter(|k| k.eq_ignore_ascii_case(&tag))
                    .collect();
                if matches.len() > 1 {
                    return unsupported(
                        "a tag name matching keys that differ in case (hash order)",
                    );
                }
            }
            if let Some(g) = group.as_ref().filter(|_| !all_grp) {
                // keep only specified group
                matches = group_matches_list(et, g, &matches)?;
                if matches.is_empty() && all_tag {
                    continue;
                }
            }
            if matches.len() > 1 {
                // maintain original file order for multiple tags
                matches.sort_by(|a, b| {
                    hget(&file_order, a)
                        .num_cmp(&hget(&file_order, b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                // return only the highest priority tag unless duplicates wanted
                if !(do_dups || all_tag || all_grp) {
                    let one = Scalar::Int(1);
                    // $priority || 1
                    let or_one = |p: Scalar| if p.is_true() { p } else { one.clone() };
                    let priorities = et.member_hash(b"PRIORITY");
                    let mut best = matches.remove(0);
                    let mut old_priority = or_one(hget(&priorities, &best));
                    for key in matches {
                        let mut priority = hget(&priorities, &key);
                        if !priority.is_defined() {
                            priority = one.clone();
                        }
                        if priority.num_lt(&old_priority) {
                            continue;
                        }
                        best = key;
                        old_priority = or_one(priority);
                    }
                    matches = vec![best];
                }
            } else if matches.is_empty() {
                // put entry in return list even without value (value is undef)
                let mut key = tag.clone();
                key.extend_from_slice(if by_value { b" #(0)" } else { b" (0)" });
                // bogus file order entry to avoid warning if sorting in file order
                hset(&et.member_hash(b"FILE_ORDER"), &key, Scalar::Int(999999999));
                matches = vec![key];
            }
            let range = rtn_tags.len()..rtn_tags.len() + matches.len();
            if by_value {
                by_value_idx.extend(range.clone());
            }
            if all_tag {
                wild_tags.extend(range);
            }
            rtn_tags.extend(matches);
        }
    } else {
        // no requested tags, so we want all tags
        rtn_tags = if do_dups {
            hkeys(&tag_hash)
        } else {
            hkeys(&tag_hash)
                .into_iter()
                .filter(|k| !k.contains(&b' '))
                .collect()
        };
    }
    // filter excluded tags and group options
    if !group_options.is_empty() && !rtn_tags.is_empty() {
        return unsupported("Group options");
    }
    if exclude.is_true() && !rtn_tags.is_empty() {
        let mut excluded = std::collections::BTreeSet::new();
        for pat in aitems(&exclude) {
            excluded.extend(excluded_tags(et, &pat.to_bytes(), &rtn_tags)?);
        }
        remove_tags_from_list(&mut rtn_tags, &mut by_value_idx, &mut wild_tags, &excluded);
        // last if $duplicates and not @groupOptions;
        if !duplicates.is_true() {
            // keep one tag of each name: the key without a copy number, or
            // the one with the highest
            let mut best_tag: std::collections::BTreeMap<Vec<u8>, Vec<u8>> = Default::default();
            for tag in &rtn_tags {
                let name = get_tag_name(tag);
                if let Some(best) = best_tag.get(&name) {
                    let number = |t| copy_number(t).map(|n| Scalar::from(n).to_iv());
                    if let Some(num) = number(tag) {
                        if number(best).is_none_or(|n| n > num) {
                            continue;
                        }
                    }
                }
                best_tag.insert(name, tag.clone());
            }
            let keep: std::collections::BTreeSet<_> = best_tag.into_values().collect();
            let drop = rtn_tags.iter().filter(|t| !keep.contains(*t)).cloned();
            let drop = drop.collect();
            remove_tags_from_list(&mut rtn_tags, &mut by_value_idx, &mut wild_tags, &drop);
        }
    }
    et.set_member(b"FOUND_TAGS", tag_list(&rtn_tags));
    Ok((rtn_tags, by_value_idx, wild_tags))
}

/// `Warn($self, $str, $ignorable)`: true if a warning tag was added.
pub fn warn(et: &mut ExifTool, text: &[u8], ignorable: i64) -> Result<bool, PerlError> {
    let no_warn = et.option("NoWarning");
    if no_warn.is_defined() {
        return unsupported("NoWarning option");
    }
    let mut text = text.to_vec();
    let mut no_count = false;
    let mut ignorable = ignorable;
    if ignorable != 0 {
        if ignorable & 0x04 != 0 {
            no_count = true;
            ignorable &= 0x03;
        }
        if ignorable != 0 {
            if et.option("IgnoreMinorErrors").is_true() {
                return Ok(false);
            }
            if ignorable == 3 && et.option("Validate").is_true() {
                return Ok(false);
            }
            let mut prefixed = if ignorable == 2 {
                b"[Minor] ".to_vec()
            } else {
                b"[minor] ".to_vec()
            };
            prefixed.extend_from_slice(&text);
            text = prefixed;
        }
    }
    // add each warning only once but count number of occurrences
    let was_warned = et.member_hash(b"WAS_WARNED");
    let count = hget(&was_warned, &text);
    if count.is_true() {
        if !no_count {
            hset(&was_warned, &text, count.add(&Scalar::Int(1)));
        }
    } else {
        found_tag(et, &s("Warning"), Scalar::Str(text.clone()), &[])?;
        hset(&was_warned, &text, Scalar::Int(1));
    }
    Ok(true)
}

/// `Error($self, $str, $ignorable)`: true if an error tag was added.
pub fn error(et: &mut ExifTool, text: &[u8], ignorable: bool) -> Result<bool, PerlError> {
    if et.member(b"DemoteErrors").is_true() {
        return unsupported("DemoteErrors");
    }
    let mut text = text.to_vec();
    if ignorable {
        if et.option("IgnoreMinorErrors").is_true() {
            warn(et, &text, 0)?;
            return Ok(false);
        }
        let mut prefixed = b"[minor] ".to_vec();
        prefixed.extend_from_slice(&text);
        text = prefixed;
    }
    found_tag(et, &s("Error"), Scalar::Str(text), &[])?;
    Ok(true)
}

/// `ExpandShortcuts(\@tags, $removeSuffix)`: replace shortcut names in a
/// tag list with the tags they stand for. Redirections (`<`, `>`) are not
/// ported.
pub fn expand_shortcuts(tag_list: &Scalar, remove_suffix: bool) -> Result<(), PerlError> {
    let entries = aitems(tag_list);
    if entries.is_empty() {
        return Ok(());
    }
    require_module("Image::ExifTool::Shortcuts")?;
    let shortcuts = package_var("%Image::ExifTool::Shortcuts::Main")?;
    let suffix: &[u8] = if remove_suffix { b"" } else { b"#" };
    let mut expanded: Vec<Scalar> = Vec::new();
    for entry in entries {
        // skip things like options hash references in list
        if entry.ref_type().is_some() {
            expanded.push(entry);
            continue;
        }
        let text = entry.to_bytes().into_owned();
        // remove leading '-'
        let (excl, tag): (&[u8], &[u8]) = match text.strip_prefix(b"-") {
            Some(rest) => (b"-", rest),
            None => (b"", &text[..]),
        };
        // handle redirection: /(.+?)([-+]?[<>].+)/s
        if excl.is_empty()
            && tag
                .iter()
                .skip(1)
                .position(|&b| b == b'<' || b == b'>')
                .is_some_and(|p| p + 2 < tag.len())
        {
            return unsupported("tag redirection");
        }
        // handle group names: /(.+:)(.+)/
        let (pre, mut tag) = match tag
            .iter()
            .rposition(|&b| b == b':')
            .filter(|&c| c > 0 && c + 1 < tag.len())
        {
            Some(c) => (tag[..=c].to_vec(), tag[c + 1..].to_vec()),
            None => (Vec::new(), tag.to_vec()),
        };
        // $v = ($tag =~ s/#$//) ? $suffix : '';
        let v: &[u8] = if tag.last() == Some(&b'#') {
            tag.pop();
            suffix
        } else {
            b""
        };
        // my ($match) = grep /^\Q$tag\E$/i, keys %Image::ExifTool::Shortcuts::Main;
        let matched = hkeys(&shortcuts)
            .into_iter()
            .find(|k| k.eq_ignore_ascii_case(&tag));
        let Some(matched) = matched else {
            expanded.push(Scalar::Str([excl, &pre[..], &tag[..], v].concat()));
            continue;
        };
        let list = aitems(&hget(&shortcuts, &matched));
        if !excl.is_empty() {
            for t in list {
                let t = t.to_bytes().into_owned();
                if t.starts_with(b"-") {
                    continue; // ignore excluded exclude tags
                }
                // group of expanded tag takes precedence
                let has_group = t
                    .iter()
                    .rposition(|&b| b == b':')
                    .is_some_and(|c| c > 0 && c + 1 < t.len());
                if !pre.is_empty() && has_group {
                    expanded.push(Scalar::Str([excl, &t[..]].concat()));
                } else {
                    expanded.push(Scalar::Str([excl, &pre[..], &t[..]].concat()));
                }
            }
        } else if !pre.is_empty() || !v.is_empty() {
            for t in list {
                let t = t.to_bytes().into_owned();
                // /(-?)(.+:)?(.+)/;
                let m = regex::find(r"/(-?)(.+:)?(.+)/", &t)?.expect("a tag name");
                let part = |n| regex::group(&t, &m, n).unwrap_or_default();
                if !part(2).is_empty() {
                    // group from expanded tag takes precedence
                    expanded.push(Scalar::Str([&t[..], v].concat()));
                } else {
                    expanded.push(Scalar::Str([part(1), &pre[..], part(3), v].concat()));
                }
            }
        } else {
            expanded.extend(list);
        }
    }
    let Scalar::ArrayRef(items) = tag_list else {
        unreachable!("checked")
    };
    *items.borrow_mut() = expanded;
    Ok(())
}

/// `AddCompositeTags($module)`: add a module's Composite table to the
/// global one, under IDs prefixed with the module's short name.
pub fn add_composite_tags(module: &str) -> Result<(), PerlError> {
    let prefix = format!("{}-", module.rsplit("::").next().expect("module name"));
    let add = package_var(&format!("%{module}::Composite"))?;
    if !add.is_defined() {
        // (\%$add of an undefined hash is an empty hash)
        return Ok(());
    }
    let comp_table = get_tag_table(b"Image::ExifTool::Composite")?.expect("Composite table");
    // make sure default groups are defined in families 0 and 1
    let mut default_groups = hget(&add, b"GROUPS");
    if default_groups.is_true() {
        for (f, g) in [
            (&b"0"[..], "Composite"),
            (b"1", "Composite"),
            (b"2", "Other"),
        ] {
            if !hget(&default_groups, f).is_true() {
                hset(&default_groups, f, s(g));
            }
        }
    } else {
        let mut g = PerlHash::new();
        g.insert(b"0".to_vec(), s("Composite"));
        g.insert(b"1".to_vec(), s("Composite"));
        g.insert(b"2".to_vec(), s("Other"));
        default_groups = Scalar::new_hash(g);
        hset(&add, b"GROUPS", default_groups.clone());
    }
    setup_tag_table(&add)?;
    for tag_id in hkeys(&add) {
        if is_special_tag(&tag_id) {
            continue;
        }
        let tag_info = hget(&add, &tag_id);
        let mut new_id = prefix.as_bytes().to_vec();
        new_id.extend_from_slice(&tag_id);
        if hget(&tag_info, b"Writable").is_true() {
            hset(&tag_info, b"Module", s(module));
        }
        // (no $override: the modules call AddCompositeTags without it)
        hset(&tag_info, b"IsComposite", Scalar::Int(1));
        // handle Composite tags with the same name
        let existing = PACKAGES.with(|p| p.borrow().composite_id.get(&tag_id).cloned());
        if let Some(ids) = &existing {
            // (=0 keep both, >0 override, <0 keep existing)
            let over = hget(&tag_info, b"Override")
                .to_iv()
                .wrapping_sub(hget(&hget(&comp_table, &ids[0]), b"Override").to_iv());
            if over < 0 {
                continue;
            }
            if over != 0 {
                for id in ids {
                    hdelete(&comp_table, id);
                }
                PACKAGES.with(|p| p.borrow_mut().composite_id.remove(&tag_id));
            }
        }
        // make sure new TagID is unique by adding index if necessary
        let mut n = 0;
        while hget(&comp_table, &new_id).is_true() {
            if n > 0 {
                // $new =~ s/-\d+$//
                if let Some(p) = new_id.iter().rposition(|&b| b == b'-') {
                    if p + 1 < new_id.len() && new_id[p + 1..].iter().all(u8::is_ascii_digit) {
                        new_id.truncate(p);
                    }
                }
            }
            n += 1;
            new_id.extend_from_slice(format!("-{n}").as_bytes());
        }
        // use new ID and save it so we can use it in TagLookup
        if tag_id != new_id {
            hset(&tag_info, b"NewTagID", Scalar::Str(new_id.clone()));
        }
        // add new ID to lookup of Composite tag ID's
        PACKAGES.with(|p| {
            p.borrow_mut()
                .composite_id
                .entry(tag_id.clone())
                .or_default()
                .insert(0, new_id.clone())
        });
        // convert scalar Require/Desire/Inhibit entries
        let mut hashes = Vec::new();
        let mut scalars = Vec::new();
        for t in [&b"Require"[..], b"Desire", b"Inhibit"] {
            let req = hget(&tag_info, t);
            if !req.is_true() {
                continue;
            }
            if req.ref_type() == Some("HASH") {
                hashes.push(t);
            } else {
                scalars.push(t);
            }
        }
        if !scalars.is_empty() {
            let mut used = std::collections::BTreeSet::new();
            for t in &hashes {
                for k in hkeys(&hget(&tag_info, t)) {
                    used.insert(k);
                }
            }
            let mut next = 0i64;
            for t in scalars {
                while used.contains(next.to_string().as_bytes()) {
                    next += 1;
                }
                let mut h = PerlHash::new();
                h.insert(next.to_string().into_bytes(), hget(&tag_info, t));
                next += 1;
                hset(&tag_info, t, Scalar::new_hash(h));
            }
        }
        // add this Composite tag to our main Composite table
        hset(&tag_info, b"Table", comp_table.clone());
        hset(&tag_info, b"TagID", Scalar::Str(new_id.clone()));
        hset(&comp_table, &new_id, tag_info.clone());
        // set all default groups in tag
        let mut groups = hget(&tag_info, b"Groups");
        if !groups.is_true() {
            groups = Scalar::new_hash(PerlHash::new());
            hset(&tag_info, b"Groups", groups.clone());
        }
        for k in hkeys(&default_groups) {
            if !hget(&groups, &k).is_true() {
                hset(&groups, &k, hget(&default_groups, &k));
            }
        }
        hset(&tag_info, b"GotGroups", Scalar::Int(1));
    }
    Ok(())
}

/// `ExpandFlags($tagInfo)`
pub fn expand_flags(tag_info: &Scalar) {
    let flags = hget(tag_info, b"Flags");
    match &flags {
        Scalar::ArrayRef(items) => {
            for f in items.borrow().iter() {
                hset(tag_info, &f.to_bytes(), Scalar::Int(1));
            }
        }
        Scalar::HashRef(_) => {
            for k in hkeys(&flags) {
                hset(tag_info, &k, hget(&flags, &k));
            }
        }
        f => hset(tag_info, &f.to_bytes(), Scalar::Int(1)),
    }
}

/// `SetupTagTable($table)`: fill in `Table`, `TagID`, `Name`, flags,
/// `Avoid`, `BitShift` and `Index` in each tag information hash.
pub fn setup_tag_table(table: &Scalar) -> Result<(), PerlError> {
    let avoid = hget(table, b"AVOID");
    for tag_id in tag_table_keys(table) {
        let info_array = get_tag_info_list(table, &tag_id)?;
        for tag_info in &info_array {
            hset(tag_info, b"Table", table.clone());
            hset(tag_info, b"TagID", Scalar::Str(tag_id.clone()));
            if !hget(tag_info, b"Name").is_true() {
                hset(tag_info, b"Name", Scalar::Str(make_tag_name(&tag_id)));
            }
            if hget(tag_info, b"Flags").is_true() {
                expand_flags(tag_info);
            }
            if avoid.is_defined() {
                hset(tag_info, b"Avoid", avoid.clone());
            }
            // calculate BitShift from Mask if necessary
            let mask = hget(tag_info, b"Mask");
            if mask.is_true() && !hget(tag_info, b"BitShift").is_defined() {
                let mut bit_shift = 0;
                while mask
                    .bit_and(&Scalar::Int(1).shift_left(&Scalar::Int(bit_shift)))
                    .to_iv()
                    == 0
                {
                    bit_shift += 1;
                }
                hset(tag_info, b"BitShift", Scalar::Int(bit_shift));
            }
        }
        if info_array.len() <= 1 {
            continue;
        }
        // add an "Index" member to each tagInfo in a list
        for (index, tag_info) in info_array.iter().enumerate() {
            hset(tag_info, b"Index", Scalar::Int(index as i64));
        }
    }
    Ok(())
}

/// The `IsFloat` regexes (ExifTool.pm `IsFloat`): a decimal number, and the
/// same with a comma as the decimal separator.
const IS_FLOAT: &[u8] = br"^[+-]?(?=\d|\.\d)\d*(\.\d*)?([Ee]([+-]?\d+))?$";
const IS_FLOAT_COMMA: &[u8] = br"^[+-]?(?=\d|,\d)\d*(,\d*)?([Ee]([+-]?\d+))?$";

/// ExifTool.pm `IsFloat`: whether `val` is a decimal number. A number
/// written with a comma for the decimal point counts, and `val` is changed
/// in place to use a point (`$_[0] =~ tr/,/./`).
pub fn is_float(env: &mut EvalEnv, val: &mut Scalar) -> Result<bool, PerlError> {
    let uninit = "Use of uninitialized value $_[0] in pattern match (m//)";
    if !val.is_defined() {
        perl_warn(env, uninit)?;
    }
    let text = val.to_bytes().into_owned();
    if regex::find_at(IS_FLOAT, "", &text, 0)?.is_some() {
        return Ok(true);
    }
    if !val.is_defined() {
        perl_warn(env, uninit)?;
    }
    if regex::find_at(IS_FLOAT_COMMA, "", &text, 0)?.is_none() {
        return Ok(false);
    }
    *val = Scalar::Str(
        text.iter()
            .map(|&b| if b == b',' { b'.' } else { b })
            .collect(),
    );
    Ok(true)
}

/// `IsFloat` called from table code with a copy of the caller's value: the
/// comma case changes the caller's variable, which a copy can't, so it is
/// Unsupported.
fn is_float_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = args.first().cloned().unwrap_or_default();
    let before = val.clone();
    let r = is_float(env, &mut val)?;
    if val.to_bytes() != before.to_bytes() {
        return Err(PerlError::Unsupported(
            "IsFloat changing its caller's comma-separated number".into(),
        ));
    }
    Ok(perl_bool(r))
}

/// `IsInt($val)`: `/^[+-]?\d+$/`
pub fn is_int(v: &[u8]) -> bool {
    let body = v.strip_suffix(b"\n").unwrap_or(v);
    let digits = body
        .strip_prefix(b"+")
        .or_else(|| body.strip_prefix(b"-"))
        .unwrap_or(body);
    !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}

// ---------------------------------------------------------------------------
// Binary data access (`$currentByteOrder` is ExifTool::byte_order)

/// The bytes DoUnpackStd reads with `unpack("x$pos T", $$dataPt)`: dies
/// when `pos` is past the end ("'x' outside of string in unpack"), none when
/// fewer than `n` bytes remain.
fn bytes_at(data: &[u8], pos: i64, n: usize) -> Result<Option<&[u8]>, PerlError> {
    if pos < 0 {
        return unsupported("negative data offset");
    }
    let pos = pos as usize;
    if pos > data.len() {
        return Err(PerlError::Die("'x' outside of string in unpack".into()));
    }
    Ok(data.get(pos..pos + n))
}

/// The bytes DoUnpack reads with `substr($$dataPt,$pos,$bytes)`: none when
/// fewer than `n` bytes remain, past the end included (no die).
fn bytes_substr(data: &[u8], pos: i64, n: usize) -> Result<Option<&[u8]>, PerlError> {
    if pos < 0 {
        return unsupported("negative data offset");
    }
    Ok(data.get(pos as usize..pos as usize + n))
}

fn ordered<const N: usize>(b: &[u8], order: [u8; 2]) -> [u8; N] {
    let mut a: [u8; N] = b.try_into().expect("length checked");
    if order == *b"II" {
        a.reverse();
    }
    a
}

/// `IsInt` called from table code: `$_[0] =~ /^[+-]?\d+$/` warns about an
/// undefined value.
fn is_int_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args.first().cloned().unwrap_or_default();
    if !val.is_defined() {
        perl_warn(
            env,
            "Use of uninitialized value $_[0] in pattern match (m//)",
        )?;
    }
    Ok(Scalar::from_bool(is_int(&val.to_bytes())))
}

/// IsFloat's `return 1` or `return 0`.
fn perl_bool(b: bool) -> Scalar {
    if b {
        Scalar::Int(1)
    } else {
        Scalar::Int(0)
    }
}

/// ExifTool.pm `ToFloat`: replace each defined value with the first number
/// in it (plus 0), or undef when it has none. Returns the last value.
pub fn to_float(vals: &mut [Scalar]) -> Result<Scalar, PerlError> {
    for v in vals.iter_mut() {
        if !v.is_defined() {
            continue;
        }
        let text = v.to_bytes().into_owned();
        *v = match regex::find_at(
            br"((?:[+-]?)(?=\d|\.\d)\d*(?:\.\d*)?(?:[Ee](?:[+-]?\d+))?)",
            "",
            &text,
            0,
        )? {
            Some(m) => {
                let (a, b) = m.groups[0].expect("group 1 always takes part");
                Scalar::Str(text[a..b].to_vec()).add(&Scalar::Int(0))
            }
            None => Scalar::Undef,
        };
    }
    Ok(vals.last().cloned().unwrap_or_default())
}

/// `Get8u($dataPt, $pos)`
pub fn get8u(data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_at(data, pos, 1)?.map_or(Scalar::Undef, |b| Scalar::Int(b[0] as i64)))
}

/// `Get8s($dataPt, $pos)`
pub fn get8s(data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_at(data, pos, 1)?.map_or(Scalar::Undef, |b| Scalar::Int(b[0] as i8 as i64)))
}

/// `Get16u($dataPt, $pos)` with the current byte order.
pub fn get16u(et: &ExifTool, data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_at(data, pos, 2)?.map_or(Scalar::Undef, |b| {
        Scalar::Int(u16::from_be_bytes(ordered(b, et.byte_order)) as i64)
    }))
}

/// `Get16s($dataPt, $pos)` (DoUnpack: undef, not a die, past the end)
pub fn get16s(et: &ExifTool, data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_substr(data, pos, 2)?.map_or(Scalar::Undef, |b| {
        Scalar::Int(i16::from_be_bytes(ordered(b, et.byte_order)) as i64)
    }))
}

/// `Get32u($dataPt, $pos)`
pub fn get32u(et: &ExifTool, data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_at(data, pos, 4)?.map_or(Scalar::Undef, |b| {
        Scalar::Int(u32::from_be_bytes(ordered(b, et.byte_order)) as i64)
    }))
}

/// `Get32s($dataPt, $pos)` (DoUnpack: undef, not a die, past the end)
pub fn get32s(et: &ExifTool, data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_substr(data, pos, 4)?.map_or(Scalar::Undef, |b| {
        Scalar::Int(i32::from_be_bytes(ordered(b, et.byte_order)) as i64)
    }))
}

/// `GetFloat($dataPt, $pos)` (DoUnpack: undef, not a die, past the end)
pub fn get_float(et: &ExifTool, data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_substr(data, pos, 4)?.map_or(Scalar::Undef, |b| {
        Scalar::Float(f32::from_be_bytes(ordered(b, et.byte_order)) as f64)
    }))
}

/// `GetDouble($dataPt, $pos)` (DoUnpackDbl: undef, not a die, past the end)
pub fn get_double(et: &ExifTool, data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    Ok(bytes_substr(data, pos, 8)?.map_or(Scalar::Undef, |b| {
        Scalar::Float(f64::from_be_bytes(ordered(b, et.byte_order)))
    }))
}

/// `Get16u`, `Get32u` and friends as their callers use them: an integer
/// (an offset, a count, a format code) that must be there.
pub fn get_int(et: &ExifTool, data: &[u8], pos: i64, bytes: usize) -> Result<i64, PerlError> {
    let v = match bytes {
        1 => get8u(data, pos)?,
        2 => get16u(et, data, pos)?,
        4 => get32u(et, data, pos)?,
        _ => unreachable!("integer size {bytes}"),
    };
    // (undef numifies to 0 in Perl)
    Ok(v.to_iv())
}

/// Writer.pl `Get64u` / `Get64s` (autoloaded into Image::ExifTool): the
/// high word (signed for Get64s) times 2**32 plus the low word, in Perl
/// arithmetic.
pub fn get64(et: &ExifTool, data: &[u8], pos: i64, signed: bool) -> Result<Scalar, PerlError> {
    // my $pt = GetByteOrder() eq 'MM' ? 0 : 4;    # get position of high word
    let pt = if et.byte_order == *b"MM" { 0 } else { 4 };
    let hi = if signed {
        get32s(et, data, pos + pt)?
    } else {
        get32u(et, data, pos + pt)?
    };
    let lo = get32u(et, data, pos + 4 - pt)?;
    Ok(hi.mul(&Scalar::Int(4294967296)).add(&lo))
}

/// `Set16u($val, $dataPt, $pos)`: write two bytes that are inside the data.
pub fn set16u(et: &ExifTool, val: u16, data: &mut [u8], pos: i64) {
    let bytes: [u8; 2] = ordered(&val.to_be_bytes(), et.byte_order);
    data[pos as usize..pos as usize + 2].copy_from_slice(&bytes);
}

/// `SetByteOrder($order)`: true on success.
pub fn set_byte_order(et: &mut ExifTool, order: &[u8]) -> bool {
    let order = match order {
        b"MM" => *b"MM",
        b"II" => *b"II",
        o if o.len() >= 3 && o[..3].eq_ignore_ascii_case(b"big") => *b"MM",
        o if o.len() >= 6 && o[..6].eq_ignore_ascii_case(b"little") => *b"II",
        _ => return false,
    };
    et.byte_order = order;
    et.byte_order_set = true;
    true
}

/// `ToggleByteOrder()`
pub fn toggle_byte_order(et: &mut ExifTool) {
    let other = if et.byte_order == *b"II" {
        b"MM"
    } else {
        b"II"
    };
    set_byte_order(et, other);
}

/// The value a `%readValueProc` reader gives at `pos`, and for rationals
/// the `numerator/denominator` text ReadValue saves.
fn read_one(
    et: &ExifTool,
    data: &[u8],
    pos: i64,
    format: &[u8],
) -> Result<(Scalar, Option<Vec<u8>>), PerlError> {
    let rational =
        |n: Scalar, d: Scalar, digits: i32| -> Result<(Scalar, Option<Vec<u8>>), PerlError> {
            let text = [n.to_bytes().as_ref(), b"/", d.to_bytes().as_ref()].concat();
            // $ratDenom = ... or return $ratNumer ? 'inf' : 'undef';
            if !d.is_true() {
                return Ok((s(if n.is_true() { "inf" } else { "undef" }), Some(text)));
            }
            // RoundFloat($ratNumer / $ratDenom, N)
            let q = n.div(&d)?;
            let v = perl::sprintf(format!("%.{digits}g").as_bytes(), &[q])?;
            Ok((Scalar::Str(v), Some(text)))
        };
    Ok(match format {
        b"int8s" => (get8s(data, pos)?, None),
        b"int8u" => (get8u(data, pos)?, None),
        b"int16s" => (get16s(et, data, pos)?, None),
        b"int16u" => (get16u(et, data, pos)?, None),
        b"int32s" => (get32s(et, data, pos)?, None),
        b"int32u" | b"ifd" => (get32u(et, data, pos)?, None),
        // Get16uRev/Get32uRev: the other byte order (DoUnpackRev)
        b"int16uRev" | b"int32uRev" => {
            let n = if format == b"int16uRev" { 2 } else { 4 };
            let v = bytes_at(data, pos, n)?.map_or(Scalar::Undef, |b| {
                let mut v = 0u64;
                let little = et.byte_order == *b"MM"; // reversed
                for k in 0..n {
                    let byte = if little { b[n - 1 - k] } else { b[k] };
                    v = (v << 8) | byte as u64;
                }
                Scalar::Int(v as i64)
            });
            (v, None)
        }
        b"rational32s" => rational(get16s(et, data, pos)?, get16s(et, data, pos + 2)?, 7)?,
        b"rational32u" => rational(get16u(et, data, pos)?, get16u(et, data, pos + 2)?, 7)?,
        b"rational64s" => rational(get32s(et, data, pos)?, get32s(et, data, pos + 4)?, 10)?,
        b"rational64u" => rational(get32u(et, data, pos)?, get32u(et, data, pos + 4)?, 10)?,
        b"float" => (get_float(et, data, pos)?, None),
        b"double" => (get_double(et, data, pos)?, None),
        b"int64u" => (get64(et, data, pos, false)?, None),
        b"int64s" => (get64(et, data, pos, true)?, None),
        b"fixed16s" => {
            // my $val = Get16s($dataPt, $pos) / 0x100;
            // return int($val * 1000 + ($val<0 ? -0.5 : 0.5)) / 1000;
            let val = get16s(et, data, pos)?.div(&Scalar::Int(0x100))?;
            let half = Scalar::Float(if val.num_lt(&Scalar::Int(0)) {
                -0.5
            } else {
                0.5
            });
            (
                val.mul(&Scalar::Int(1000))
                    .add(&half)
                    .int()
                    .div(&Scalar::Int(1000))?,
                None,
            )
        }
        b"fixed16u" => {
            // return int((Get16u($dataPt, $pos) / 0x100) * 1000 + 0.5) / 1000;
            let val = get16u(et, data, pos)?.div(&Scalar::Int(0x100))?;
            (
                val.mul(&Scalar::Int(1000))
                    .add(&Scalar::Float(0.5))
                    .int()
                    .div(&Scalar::Int(1000))?,
                None,
            )
        }
        b"fixed32s" => {
            // my $val = Get32s($dataPt, $pos) / 0x10000;
            // return int($val * 1e5 + ($val>0 ? 0.5 : -0.5)) / 1e5;
            let val = get32s(et, data, pos)?.div(&Scalar::Int(0x10000))?;
            let half = Scalar::Float(if val.num_gt(&Scalar::Int(0)) {
                0.5
            } else {
                -0.5
            });
            (
                val.mul(&Scalar::Float(1e5))
                    .add(&half)
                    .int()
                    .div(&Scalar::Float(1e5))?,
                None,
            )
        }
        b"fixed32u" => {
            // return int((Get32u($dataPt, $pos) / 0x10000) * 1e5 + 0.5) / 1e5;
            let val = get32u(et, data, pos)?.div(&Scalar::Int(0x10000))?;
            (
                val.mul(&Scalar::Float(1e5))
                    .add(&Scalar::Float(0.5))
                    .int()
                    .div(&Scalar::Float(1e5))?,
                None,
            )
        }
        b"fixed64s" => {
            // (Writer.pl GetFixed64s)
            // my $val = Get64s($dataPt, $pos) / 4294967296;
            // return int($val * 1e10 + ($val>0 ? 0.5 : -0.5)) / 1e10;
            let val = get64(et, data, pos, true)?.div(&Scalar::Int(4294967296))?;
            let half = Scalar::Float(if val.num_gt(&Scalar::Int(0)) {
                0.5
            } else {
                -0.5
            });
            (
                val.mul(&Scalar::Float(1e10))
                    .add(&half)
                    .int()
                    .div(&Scalar::Float(1e10))?,
                None,
            )
        }
        other => {
            return unsupported(format!(
                "ReadValue format {}",
                String::from_utf8_lossy(other)
            ))
        }
    })
}

/// `$formatSize{$format}`
pub fn format_size(format: &[u8]) -> Option<i64> {
    let v = hget(&et_var("my %formatSize"), format);
    v.is_defined().then(|| v.to_iv())
}

/// `ReadValue($dataPt, $offset, $format, $count, $size, \$rational)` in
/// scalar context: the value, the values joined by spaces, or undef; and
/// the rational text when asked for (`want_rational`) and the format is
/// rational.
pub fn read_value(
    et: &ExifTool,
    data: &[u8],
    offset: i64,
    format: &[u8],
    count: Option<i64>,
    size: Option<i64>,
    want_rational: bool,
) -> Result<(Scalar, Option<Vec<u8>>), PerlError> {
    let Some(len) = format_size(format).filter(|&l| l != 0) else {
        return unsupported(format!(
            "Unknown format {}",
            String::from_utf8_lossy(format)
        ));
    };
    let size = size.unwrap_or(data.len() as i64 - offset);
    let mut count = match count {
        Some(c) if c != 0 => c,
        Some(_) => return Ok((s(""), None)),
        None if size < len => return Ok((s(""), None)),
        None => size / len,
    };
    // make sure entry is inside data
    if len * count > size {
        count = size / len;
        if count < 1 {
            return Ok((Scalar::Undef, None));
        }
    }
    let is_proc = !matches!(
        format,
        b"undef" | b"binary" | b"string" | b"unicode" | b"complex" | b"utf8" | b"ue7"
    );
    if !is_proc {
        // handle undef/binary/string (also unsupported unicode/complex)
        let start = offset.max(0) as usize;
        let end = (start + (count * len) as usize).min(data.len());
        let mut v = if start <= data.len() {
            data[start..end].to_vec()
        } else {
            return Ok((Scalar::Undef, None));
        };
        // truncate string at null terminator if necessary
        if format == b"string" {
            truncate_at_null(&mut v);
        }
        return Ok((Scalar::Str(v), None));
    }
    let is_rational = format.starts_with(b"rational");
    let mut vals = Vec::new();
    let mut rats: Vec<Vec<u8>> = Vec::new();
    let mut offset = offset;
    loop {
        let (v, rat) = read_one(et, data, offset, format)?;
        vals.push(v);
        if let Some(r) = rat {
            rats.push(r);
        }
        count -= 1;
        if count <= 0 {
            break;
        }
        offset += len;
    }
    let rational = (is_rational && want_rational).then(|| rats.join(&b' '));
    let value = if vals.len() > 1 {
        perl::join(&s(" "), &vals)
    } else {
        vals.pop().expect("one value")
    };
    Ok((value, rational))
}

/// `Decode($self, $val, $from)`: the value in the Charset option's
/// character set, read in the current byte order. A set ExifTool doesn't
/// know leaves the value unchanged, with a warning the first time.
pub fn decode(et: &mut ExifTool, val: Scalar, from: &[u8]) -> Result<Scalar, PerlError> {
    decode_in_order(et, val, from, b"")
}

/// `Decode($self, $val, $from, $fromOrder)`: [`decode`] in the byte order
/// [`charset::decompose`] documents.
pub(crate) fn decode_in_order(
    et: &mut ExifTool,
    val: Scalar,
    from: &[u8],
    from_order: &[u8],
) -> Result<Scalar, PerlError> {
    let to = et.option("Charset").to_bytes().into_owned();
    let from = if from.is_empty() { &to[..] } else { from };
    if from == to || val.to_bytes().is_empty() {
        return Ok(val);
    }
    let cs1 = charset::cs_type(from)?;
    let cs2 = charset::cs_type(&to)?;
    if cs1.is_true() && cs2.is_true() && cs2.to_iv() & 0x002 == 0 {
        // treat as straight ASCII if no character will need remapping
        if (cs1.to_iv() | cs2.to_iv()) & 0x680 != 0 || !val.to_bytes().is_ascii() {
            let uni = charset::decompose(et, &val.to_bytes(), from, from_order)?;
            return Ok(Scalar::Str(charset::recompose(&uni, &to)?));
        }
    } else {
        let set = if cs1.is_true() { &to[..] } else { from };
        let warned = [b"DecodeWarn", set].concat();
        if !et.member(&warned).is_true() {
            warn(et, &[b"Unsupported character set (", set, b")"].concat(), 0)?;
            et.set_member(&warned, Scalar::Int(1));
        }
    }
    Ok(val)
}

/// `DecodeBits($vals, $lookup, $bits)`: the names (or numbers) of the bits
/// set in each space-separated word of `vals`. Perl's warnings go to `warn`
/// (an undefined `$vals` warns "uninitialized"); a word
/// that isn't a number is Unsupported, since Perl warns "isn't numeric"
/// only the first time a scalar is numified.
pub fn decode_bits(
    vals: &Scalar,
    lookup: &Scalar,
    bits: &Scalar,
    warn: &mut dyn FnMut(&str) -> Result<(), PerlError>,
) -> Result<Scalar, PerlError> {
    // $bits or $bits = 32;
    let bits = if bits.is_true() {
        bits.clone()
    } else {
        Scalar::Int(32)
    };
    if let Scalar::Str(b) = &bits {
        if !perl::looks_like_number(b) {
            return unsupported("DecodeBits with a non-numeric word size");
        }
    }
    let mut bit_list: Vec<Scalar> = Vec::new();
    let mut num = Scalar::Int(0);
    // foreach $val (split ' ', $vals)
    if !vals.is_defined() {
        warn("Use of uninitialized value $vals in split")?;
    }
    for val in perl::split_awk(vals, 0) {
        if let Scalar::Str(b) = &val {
            if !perl::looks_like_number(b) {
                return unsupported("DecodeBits of a non-numeric word");
            }
        }
        let mut i = Scalar::Int(0);
        // for ($i=0; $i<$bits; ++$i)
        while i.num_lt(&bits) {
            // next unless $val & (1 << $i);
            if val.bit_and(&Scalar::Int(1).shift_left(&i)).is_true() {
                let n = i.add(&num);
                if !lookup.is_true() {
                    bit_list.push(n);
                } else {
                    let name = hget(lookup, &n.to_bytes());
                    bit_list.push(if name.is_true() {
                        name
                    } else {
                        Scalar::Str([b"[", n.to_bytes().as_ref(), b"]"].concat())
                    });
                }
            }
            i = i.add(&Scalar::Int(1));
        }
        num = num.add(&bits);
    }
    if bit_list.is_empty() {
        return Ok(s("(none)"));
    }
    Ok(perl::join(
        &s(if lookup.is_true() { ", " } else { "," }),
        &bit_list,
    ))
}

/// `DecodeBits` called from table code, where Perl's warnings go to
/// ExifTool's `SetWarning`.
fn decode_bits_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    decode_bits(&arg(0), &arg(1), &arg(2), &mut |w| perl_warn(env, w))
}

/// `ValidateImage($self, \$image, $tag)`: the image reference, with a
/// wrong first byte of a Minolta preview set back to 0xff, or undef for an
/// image that is not JPEG when the tag was requested.
pub fn validate_image(et: &mut ExifTool, image: &Scalar, tag: &[u8]) -> Result<Scalar, PerlError> {
    let Scalar::ScalarRef(cell) = image else {
        return unsupported("ValidateImage of a non-reference");
    };
    let value = cell.borrow();
    let bytes = value.to_bytes();
    if *bytes == *b"none" {
        return Ok(Scalar::Undef);
    }
    let ok = if regex::is_match("/^(Binary data|\\xff\\xd8\\xff)/", &bytes)? {
        true
    } else if bytes.len() >= 4 && &bytes[1..4] == b"\xd8\xff\xdb" {
        // $$imagePt =~ s/^.(\xd8\xff\xdb)/\xff$1/s
        let mut fixed = bytes.into_owned();
        fixed[0] = 0xff;
        drop(value);
        *cell.borrow_mut() = Scalar::Str(fixed);
        true
    } else {
        options_get(et, "IgnoreMinorErrors").is_true()
    };
    if !ok {
        // issue warning only if the tag was specifically requested
        let lc = get_tag_name(tag).to_ascii_lowercase();
        if hget(&et.member(b"REQ_TAG_LOOKUP"), &lc).is_true() {
            let msg = [tag, b" is not a valid JPEG image"].concat();
            warn(et, &msg, 1)?;
            return Ok(Scalar::Undef);
        }
    }
    Ok(image.clone())
}

/// `MakeTagName($name)`
pub fn make_tag_name(name: &[u8]) -> Vec<u8> {
    // $name =~ tr/-_a-zA-Z0-9//dc;
    let mut name: Vec<u8> = name
        .iter()
        .copied()
        .filter(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        .collect();
    if let Some(f) = name.first_mut() {
        *f = f.to_ascii_uppercase();
    }
    if name.len() < 2 || matches!(name.first(), Some(b'-' | b'0'..=b'9')) {
        let mut t = b"Tag".to_vec();
        t.extend_from_slice(&name);
        name = t;
    }
    name
}

/// `MakeDescription($tag, $tagID)`: a description made from a tag name,
/// with spaces between its words.
pub fn make_description(tag: &[u8], tag_id: Option<&[u8]>) -> Result<Vec<u8>, PerlError> {
    // start with the tag name and force first letter to be upper case
    let mut desc = tag.to_vec();
    if let Some(f) = desc.first_mut() {
        *f = f.to_ascii_uppercase();
    }
    // translate underlines to spaces
    for b in desc.iter_mut() {
        if *b == b'_' {
            *b = b' ';
        }
    }
    let mut tag_id = tag_id.map(<[u8]>::to_vec);
    // remove hex TagID from name (to avoid inserting spaces in the number)
    // $desc =~ s/ (0x[\da-f]+)$//i and $tagID = $1 unless defined $tagID;
    if tag_id.is_none() {
        if let Some(m) = regex::find_at(b" (0x[\\da-f]+)$", "i", &desc, 0)? {
            tag_id = regex::group(&desc, &m, 1).map(<[u8]>::to_vec);
            desc.splice(m.start..m.end, []);
        }
    }
    // put a space between lower/UPPER case and lower/number combinations
    // (each of these is `s/(A)(B)/$1 $2/g`)
    let spaced = |s: &[u8], m: &perl::Match| -> Result<Vec<u8>, PerlError> {
        let mut out = regex::group(s, m, 1).expect("group 1").to_vec();
        out.push(b' ');
        out.extend_from_slice(regex::group(s, m, 2).expect("group 2"));
        Ok(out)
    };
    desc = regex::replace_all(b"([a-z])([A-Z\\d])", "", &desc, spaced)?.0;
    // put a space between acronyms and words
    desc = regex::replace_all(b"([A-Z])([A-Z][a-z])", "", &desc, spaced)?.0;
    // put spaces after numbers (if more than one character follows the number)
    desc = regex::replace_all(b"(\\d)([A-Z]\\S)", "", &desc, spaced)?.0;
    // add TagID to description
    if let Some(id) = tag_id {
        desc.push(b' ');
        desc.extend_from_slice(&id);
    }
    Ok(desc)
}

/// `Filter($self, $filter, \$val)`: apply the Filter option to a value, or
/// to a copy of each value in a list, structure or scalar reference.
/// `binary` is what the ported filter learns from Perl's call stack: true
/// inside the call for a scalar reference. The only expression ported is
/// [`UTF8_FILTER`]; any other is Unsupported.
pub(crate) fn filter(
    filter_text: &Scalar,
    val: &mut Scalar,
    binary: bool,
) -> Result<(), PerlError> {
    if !filter_text.is_defined() {
        return Ok(());
    }
    match val {
        // (a reference to a reference is `ref` "REF", which Filter leaves alone)
        Scalar::ScalarRef(data) if data.borrow().ref_type().is_none() => {
            let mut copy = data.borrow().clone();
            filter(filter_text, &mut copy, true)?;
            *val = Scalar::new_scalar_ref(copy);
        }
        Scalar::ArrayRef(items) => {
            let mut copy = items.borrow().clone();
            for item in &mut copy {
                filter(filter_text, item, binary)?;
            }
            *val = Scalar::new_array(copy);
        }
        Scalar::HashRef(hash) => {
            let mut copy = hash.borrow().clone();
            for item in copy.values_mut() {
                filter(filter_text, item, binary)?;
            }
            *val = Scalar::new_hash(copy);
        }
        Scalar::Undef | Scalar::ScalarRef(_) | Scalar::CodeRef(_) => {}
        _ => {
            if filter_text.to_bytes().as_ref() != UTF8_FILTER.as_bytes() {
                return unsupported("Filter option other than exiftool-vendored's UTF-8 filter");
            }
            utf8_filter(val, binary);
        }
    }
    Ok(())
}

/// Perl's `gmtime` list (sec, min, hour, mday, mon, year - 1900, wday,
/// yday, isdst = 0) for a Unix time, in the proleptic Gregorian calendar.
/// Perl floors a fractional time. Outside the range Perl accepts it warns
/// and returns an empty list, which is Unsupported here.
pub(crate) fn gmtime(time: &Scalar) -> Result<[i64; 9], PerlError> {
    let t = time.to_nv().floor();
    // TIME_UPPER_BOUND and TIME_LOWER_BOUND in pp_sys.c
    if !(-67768100567755200.0..=67767976233316800.0).contains(&t) {
        return Err(PerlError::Unsupported(format!("gmtime({t}) out of range")));
    }
    let t = t as i64;
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    // days since 1970-01-01 to a civil date (Howard Hinnant's days_from_civil, inverted)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy_mar = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy_mar + 2) / 153;
    let mday = doy_mar - (153 * mp + 2) / 5 + 1;
    let mon = if mp < 10 { mp + 2 } else { mp - 10 };
    let year = yoe + era * 400 + i64::from(mon < 2);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    const CUM: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let yday = CUM[mon as usize] + mday - 1 + i64::from(leap && mon > 1);
    let wday = (days + 4).rem_euclid(7);
    Ok([
        secs % 60,
        secs / 60 % 60,
        secs / 3600,
        mday,
        mon,
        year - 1900,
        wday,
        yday,
        0,
    ])
}

/// `Printable($self, $outStr, $maxLen)`: a string as verbose messages show
/// it, cut to `$maxLen` characters.
fn printable(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (out_str, max_len) = (arg(args, 0), arg(args, 1));
    if !out_str.is_defined() {
        return Ok(s("(undef)"));
    }
    if let Scalar::ScalarRef(data) = &out_str {
        let len = data.borrow().to_bytes().len();
        return Ok(s(&format!("(Binary data {len} bytes)")));
    }
    let mut out_str: Vec<u8> = out_str
        .to_bytes()
        .iter()
        .filter(|&&b| b != 0)
        .map(|&b| if (0x20..0x7f).contains(&b) { b } else { b'.' })
        .collect();
    if env.reader.option("Verbose").is_true() {
        return unsupported("Verbose option");
    }
    let max_len = if max_len.is_true() {
        numeric_use(env, &max_len, "$maxLen", "numeric lt (<)")?;
        usize::try_from(max_len.to_iv().max(20)).expect("positive") // minimum length is 20
    } else if max_len.is_defined() {
        out_str.len() // 0 is unlimited
    } else {
        60 // default maximum is 60
    };
    // limit length if necessary
    if out_str.len() > max_len {
        out_str.truncate(max_len - 6);
        out_str.extend_from_slice(b"[snip]");
    }
    Ok(Scalar::Str(out_str))
}

/// ExifTool.pm `ConvertDateTime`: `date` formatted with the DateFormat
/// option, after shifting it by the GlobalTimeShift option.
///
/// Ported only for neither option set, where it returns `date` unchanged.
/// A time shift needs `ShiftTime` (Shift.pl) and `GroupMatches`, and a date
/// format needs `POSIX::strftime` and the system time zone; both are
/// Unsupported.
pub fn convert_date_time(env: &mut EvalEnv, date: Scalar) -> Result<Scalar, PerlError> {
    let fmt = env.reader.option("DateFormat");
    let shift = env.reader.option("GlobalTimeShift");
    if shift.is_true() {
        return Err(PerlError::Unsupported(
            "ConvertDateTime with the GlobalTimeShift option (ShiftTime is not ported)".into(),
        ));
    }
    if fmt.is_true() {
        return Err(PerlError::Unsupported(
            "ConvertDateTime with the DateFormat option (POSIX::strftime is not ported)".into(),
        ));
    }
    Ok(date)
}

fn convert_date_time_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    convert_date_time(env, args.first().cloned().unwrap_or_default())
}

/// ExifTool.pm `GetTimeZone`: the minutes between the `localtime` list `tm`
/// and the `gmtime` list `gm` of the same time.
pub fn get_time_zone(tm: &[i64; 9], gm: &[i64; 9]) -> i64 {
    let mut gm = *gm;
    let mut min = tm[2] * 60 + tm[1] - (gm[2] * 60 + gm[1]);
    if tm[3] != gm[3] {
        // account for case where one date wraps to the first of the next month
        if (tm[3] - gm[3]).abs() != 1 {
            gm[3] = tm[3] - if tm[3] == 1 { 1 } else { -1 };
        }
        // adjust for the +/- one day difference
        min += (tm[3] - gm[3]) * 24 * 60;
    }
    // ($^O is never 'mirbsd' for this crate's targets, so the MirBSD
    // rounding to 30 minutes doesn't apply.)
    min
}

/// ExifTool.pm `TimeZoneString`: `+HH:MM` or `-HH:MM` for an offset in
/// minutes, or for a `localtime` list (an array reference) and the time it
/// came from.
pub fn time_zone_string(
    env: &mut EvalEnv,
    min: &Scalar,
    time: Option<&Scalar>,
) -> Result<Scalar, PerlError> {
    let mut min = min.clone();
    if let Scalar::ArrayRef(tm) = &min {
        let time = time.cloned().unwrap_or_default();
        if !time.is_defined() {
            return Err(PerlError::Unsupported(
                "TimeZoneString with an undefined time".into(),
            ));
        }
        numeric_use(env, &time, "", "gmtime")?;
        let gm = gmtime(&time)?;
        let mut t = [0i64; 9];
        for (i, v) in tm.borrow().iter().take(9).enumerate() {
            match v {
                Scalar::Int(n) => t[i] = *n,
                other => {
                    return Err(PerlError::Unsupported(format!(
                        "TimeZoneString with a non-integer localtime element {other:?}"
                    )))
                }
            }
        }
        min = Scalar::Int(get_time_zone(&t, &gm));
    } else if min.ref_type().is_some() {
        return Err(PerlError::Unsupported(
            "TimeZoneString with a non-array reference".into(),
        ));
    }
    let mut sign = "+";
    numeric_use(env, &min, "$min", "numeric lt (<)")?;
    if min.num_lt(&Scalar::Int(0)) {
        sign = "-";
        min = min.neg();
    }
    numeric_use(env, &min, "$min", "addition (+)")?;
    let min = min.add(&Scalar::Float(0.5)).int(); // round off to nearest minute
    let h = min.div(&Scalar::Int(60))?.int();
    let m = min.sub(&h.mul(&Scalar::Int(60)));
    Ok(Scalar::Str(sprintf(
        b"%s%.2d:%.2d",
        &[Scalar::from(sign), h, m],
    )?))
}

fn time_zone_string_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    time_zone_string(env, &args.first().cloned().unwrap_or_default(), args.get(1))
}

/// ExifTool.pm `ConvertUnixTime`: a Unix time as an EXIF date/time string,
/// in UTC, or in local time with its time zone when `to_local` is true;
/// `dec` digits of fractional seconds (negative to trim trailing zeros),
/// the SystemTimeRes setting when undef.
///
/// ExifTool reads SystemTimeRes and KeepUTCTime from `%static_vars`, which
/// `ExtractInfo` and `Options` copy from the options of the ExifTool object
/// in use; this reads them from that object's options.
pub fn convert_unix_time(
    env: &mut EvalEnv,
    time: &Scalar,
    to_local: &Scalar,
    dec: &Scalar,
) -> Result<Scalar, PerlError> {
    numeric_use(env, time, "$time", "numeric eq (==)")?;
    if time.num_eq(&Scalar::Int(0)) {
        return Ok(Scalar::from("0000:00:00 00:00:00"));
    }
    let mut dec = dec.clone();
    if !dec.is_defined() {
        let res = env.reader.option("SystemTimeRes");
        dec = if res.is_true() { res } else { Scalar::Int(0) };
    }
    numeric_use(env, &dec, "$dec", "numeric lt (<)")?;
    let mut trim = false;
    if dec.num_lt(&Scalar::Int(0)) {
        dec = dec.neg();
        trim = true;
    }
    let mut itime = time.int();
    let mut frac = time.sub(&itime);
    if frac.num_lt(&Scalar::Int(0)) {
        frac = frac.add(&Scalar::Int(1));
        itime = itime.sub(&Scalar::Int(1));
    }
    let dec_str = sprintf(b"%.*f", &[dec, frac])?;
    // remove number before decimal and increment integer time if necessary
    let mut first = Scalar::Undef;
    let (mut dec_str, n) =
        crate::expr::port::substitute(br"^(\d)", "", false, &dec_str, &mut |s, m| {
            first = group(s, m, 1);
            Ok(Vec::new())
        })?;
    if n > 0 && first.to_bytes().as_ref() == b"1" {
        itime = itime.add(&Scalar::Int(1));
    }
    if trim {
        // trim trailing zeros if specified
        dec_str = crate::expr::port::substitute(br"\.?0+$", "", false, &dec_str, &mut |_, _| {
            Ok(Vec::new())
        })?
        .0;
    }
    let (tm, tz) = if !to_local.is_true() {
        (gmtime(&itime)?, Scalar::from(""))
    } else if env.reader.option("KeepUTCTime").is_true() {
        (gmtime(&itime)?, Scalar::from("Z"))
    } else {
        let t = itime.to_nv();
        if t != t.trunc() || t.abs() > 9007199254740992.0 {
            return Err(PerlError::Unsupported(format!("localtime({t})")));
        }
        let tm = localtime(t as i64)?;
        let tm_ref = Scalar::new_array(tm.iter().map(|&v| Scalar::Int(v)).collect());
        let tz = time_zone_string(env, &tm_ref, Some(&itime))?;
        (tm, tz)
    };
    let fmt = [b"%4d:%.2d:%.2d %.2d:%.2d:%.2d".as_slice(), &dec_str, b"%s"].concat();
    let args = [tm[5] + 1900, tm[4] + 1, tm[3], tm[2], tm[1], tm[0]].map(Scalar::Int);
    let mut args = args.to_vec();
    args.push(tz);
    Ok(Scalar::Str(sprintf(&fmt, &args)?))
}

fn convert_unix_time_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    convert_unix_time(env, &arg(0), &arg(1), &arg(2))
}

/// ExifTool.pm `ConvertFileSize`: a byte count in bytes, kB/MB/GB, or
/// KiB/MiB/GiB when `with_reader` (ExifTool passes the object as the second
/// argument, as a PrintConv code reference gets it) and the ByteUnit option
/// is `Binary`.
pub fn convert_file_size(
    env: &mut EvalEnv,
    val: &Scalar,
    with_reader: bool,
) -> Result<Scalar, PerlError> {
    let binary = with_reader && {
        let unit = env.reader.option("ByteUnit");
        if !unit.is_defined() {
            return Err(PerlError::Unsupported(
                "ConvertFileSize with an undefined ByteUnit option".into(),
            ));
        }
        unit.to_bytes().as_ref() == b"Binary"
    };
    let (limits, units): ([i64; 6], [(&[u8], i64); 6]) = if binary {
        (
            [2048, 10240, 2097152, 10485760, 2147483648, 10737418240],
            [
                (b"%.1f KiB", 1024),
                (b"%.0f KiB", 1024),
                (b"%.1f MiB", 1048576),
                (b"%.0f MiB", 1048576),
                (b"%.1f GiB", 1073741824),
                (b"%.0f GiB", 1073741824),
            ],
        )
    } else {
        (
            [2000, 10000, 2000000, 10000000, 2000000000, 10000000000],
            [
                (b"%.1f kB", 1000),
                (b"%.0f kB", 1000),
                (b"%.1f MB", 1000000),
                (b"%.0f MB", 1000000),
                (b"%.1f GB", 1000000000),
                (b"%.0f GB", 1000000000),
            ],
        )
    };
    numeric_use(env, val, "$val", "numeric lt (<)")?;
    if val.num_lt(&Scalar::Int(limits[0])) {
        string_use(env, val, "$val", "concatenation (.) or string")?;
        return Ok(Scalar::Str([val.to_bytes().as_ref(), b" bytes"].concat()));
    }
    // (a value that got past the first comparison is a number, so the
    // later comparisons and the division raise no warnings)
    for (i, &(fmt, div)) in units.iter().enumerate() {
        if i + 1 == limits.len() || val.num_lt(&Scalar::Int(limits[i + 1])) {
            return Ok(Scalar::Str(sprintf(fmt, &[val.div(&Scalar::Int(div))?])?));
        }
    }
    unreachable!("the last unit always returns")
}

/// `ConvertFileSize($val)` called from table code (no ExifTool object).
fn convert_file_size_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if args.len() > 1 {
        return Err(PerlError::Unsupported(
            "ConvertFileSize with a second argument".into(),
        ));
    }
    convert_file_size(env, &args.first().cloned().unwrap_or_default(), false)
}

/// `ConvertDuration($time)`: a number of seconds in hours, minutes and
/// seconds; a value that isn't a number is returned unchanged.
fn convert_duration(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut time = arg(args, 0);
    if !is_float(env, &mut time)? {
        return Ok(time);
    }
    if time.num_eq(&Scalar::Int(0)) {
        return Ok(s("0 s"));
    }
    let mut sign = String::new();
    if !time.num_gt(&Scalar::Int(0)) {
        time = time.neg();
        sign.push('-');
    }
    if time.num_lt(&Scalar::Int(30)) {
        return Ok(Scalar::Str(sprintf(
            format!("{sign}%.2f s").as_bytes(),
            &[time],
        )?));
    }
    // to round off to nearest second
    time = time.add(&Scalar::Float(0.5));
    let mut h = time.div(&Scalar::Int(3600))?.int();
    time = time.sub(&h.mul(&Scalar::Int(3600)));
    let m = time.div(&Scalar::Int(60))?.int();
    time = time.sub(&m.mul(&Scalar::Int(60)));
    if h.num_gt(&Scalar::Int(24)) {
        let d = h.div(&Scalar::Int(24))?.int();
        h = h.sub(&d.mul(&Scalar::Int(24)));
        sign = format!("{sign}{} days ", d.to_bytes_str());
    }
    Ok(Scalar::Str(sprintf(
        format!("{sign}%d:%.2d:%.2d").as_bytes(),
        &[h, m, time.int()],
    )?))
}

/// `ConvertBitrate($bitrate)`: a bit rate with its unit; a value that isn't
/// a number is returned unchanged.
fn convert_bitrate(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut bitrate = arg(args, 0);
    if !is_float(env, &mut bitrate)? {
        return Ok(bitrate);
    }
    let mut units = "bps";
    for next in ["kbps", "Mbps", "Gbps"] {
        if bitrate.num_lt(&Scalar::Int(1000)) {
            break;
        }
        bitrate = bitrate.div(&Scalar::Int(1000))?;
        units = next;
    }
    let fmt = if bitrate.num_lt(&Scalar::Int(100)) {
        "%.3g"
    } else {
        "%.0f"
    };
    Ok(Scalar::Str(sprintf(
        format!("{fmt} {units}").as_bytes(),
        &[bitrate],
    )?))
}

/// `ConvertFileName($self, $val)`: a file name in the CharsetFileName
/// encoding (unchanged when the option is not set).
pub fn convert_file_name(et: &ExifTool, val: &[u8]) -> Result<Vec<u8>, PerlError> {
    let enc = et.option("CharsetFileName");
    if enc.is_true() {
        return unsupported("CharsetFileName option");
    }
    Ok(val.to_vec())
}

/// The trailer information that IdentifyTrailer returns and ProcessTrailers
/// updates. (Its RAF is their `data` argument.)
pub struct TrailerInfo {
    /// `DirName`: the type of the trailer to read next.
    pub dir_name: &'static str,
    /// `Offset`: how far before the end of the file that trailer ends.
    pub offset: i64,
    /// `ScanForTrailer`: whether to search from the current file position for
    /// the start of a trailer that isn't where it says.
    pub scan_for_trailer: bool,
}

/// `IdentifyTrailer($self, $raf, $offset)`: the trailer that ends
/// `offset` bytes before the end of the file, if any, for
/// [`process_trailers`]. `data` is the `$raf` that isn't `$$self{RAF}`, if
/// any (see [`the_raf`]).
pub fn identify_trailer(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    offset: i64,
) -> Result<Option<TrailerInfo>, PerlError> {
    let process_google = et.member(b"ProcessGoogleTrailer").is_true();
    let raf = the_raf(et, data);
    let pos = raf.tell() as i64;
    let mut type_ = None;
    if raf.seek(-offset, 2) {
        let mut len = raf.tell() as i64;
        if len > 0 {
            if len > 64 {
                len = 64;
            }
            let mut buff = Vec::new();
            if raf.seek(-len, 1) && raf.read(&mut buff, len) as i64 == len {
                type_ = regex::trailer_type(&buff)?;
                if type_.is_none() && process_google {
                    type_ = Some("Google");
                }
            }
        }
    }
    // restore original file position
    raf.seek(pos, 0);
    // (Perl returns no Offset, which ProcessTrailers takes for 0; only its own
    //  call has another one, and it keeps that itself)
    Ok(type_.map(|dir_name| TrailerInfo {
        dir_name,
        offset: 0,
        scan_for_trailer: false,
    }))
}

/// `$$dirInfo{RAF}` in a sub that also reads embedded data: `data`, made
/// from [`DirInfo::raf_data`], or else `$$self{RAF}`.
pub(crate) fn the_raf<'a>(
    et: &'a mut ExifTool,
    data: &'a mut Option<RandomAccess>,
) -> &'a mut RandomAccess {
    match data {
        Some(raf) => raf,
        None => et.raf.as_mut().expect("open file"),
    }
}

/// `ProcessTrailers($self, $dirInfo)`, reading: the trailer `info` names, then
/// each trailer before it. Leaves the file position and the byte order as they
/// were. `data` is the `$raf` that isn't `$$self{RAF}`, if any. Returns false
/// at a trailer whose start has to be searched for; `info` then names that
/// trailer, for another call with `scan_for_trailer`.
pub fn process_trailers(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    info: &mut TrailerInfo,
) -> Result<bool, PerlError> {
    let mut offset = info.offset;
    let pos = the_raf(et, data).tell() as i64;
    let byte_order = (et.byte_order, et.byte_order_set);
    let mut success = true;
    let path = et.member(b"PATH");
    // get position of end of file
    let raf = the_raf(et, data);
    raf.seek(0, 2);
    let file_end = raf.tell() as i64;
    et.set_member(b"FileEnd", Scalar::Int(file_end));
    loop {
        // loop through all trailers
        the_raf(et, data).seek(pos, 0);
        let dir_name = info.dir_name;
        // (a new hash for each trailer: every sub that sets DirLen also sets
        //  DataPos, the only element that Perl keeps from the one before)
        let mut dir_info = DirInfo {
            dir_name: Some(dir_name.into()),
            offset: Some(offset), // set offset from end of file
            ..DirInfo::default()
        };
        // add trailer and DirName to SubDirectory PATH
        apush(&path, s("Trailer"));
        apush(&path, s(dir_name));
        let result = match dir_name {
            "AFCP" => {
                require_module("Image::ExifTool::AFCP")?;
                let scan = info.scan_for_trailer;
                crate::afcp::process_afcp(et, data, &mut dir_info, scan)?
            }
            "CanonVRD" => {
                require_module("Image::ExifTool::CanonVRD")?;
                crate::canonvrd::process_canon_vrd(et, data, &mut dir_info)?
            }
            "FotoStation" => {
                require_module("Image::ExifTool::FotoStation")?;
                crate::fotostation::process_foto_station(et, data, &mut dir_info)?
            }
            "PhotoMechanic" => {
                require_module("Image::ExifTool::PhotoMechanic")?;
                crate::photomechanic::process_photo_mechanic(et, data, &mut dir_info)?
            }
            "NikonApp" => {
                require_module("Image::ExifTool::Nikon")?;
                crate::nikon::process_nikon_app(et, &mut dir_info)?
            }
            "Samsung" => {
                require_module("Image::ExifTool::Samsung")?;
                crate::samsung::process_samsung(et, data, &mut dir_info)?
            }
            // (Trailer.pm, which Perl loads here, has only tables that no
            //  ported sub reads)
            "Google" => crate::trailer::process_google(et)?,
            _ => return unsupported(format!("{dir_name} trailer")),
        };
        // restore PATH (pop last 2 items)
        if let Scalar::ArrayRef(items) = &path {
            items.borrow_mut().pop();
            items.borrow_mut().pop();
        }
        if result < 0 {
            // can't continue if we must scan for this trailer
            success = false;
            break;
        }
        let dir_len = dir_info.dir_len.unwrap_or(0);
        if !(result > 0 && dir_len != 0) {
            break;
        }
        if dir_len < 0 {
            // (an AFCP trailer that says it starts inside a later one, which
            //  Perl then reads again, maybe without end)
            return unsupported(format!("{dir_name} trailer that starts after its end"));
        }
        offset += dir_len;
        let data_pos = dir_info.data_pos.unwrap_or(0);
        let trailer_start = et.member(b"TrailerStart");
        if data_pos != 0 && trailer_start.is_true() && data_pos <= trailer_start.to_iv() {
            break;
        }
        // look for next trailer
        info.dir_name = match identify_trailer(et, data, offset)? {
            Some(next) => next.dir_name,
            // process Google trailer after all others if necessary and not done already
            None if et.member(b"ProcessGoogleTrailer").is_true() => "Google",
            None => break,
        };
    }
    (et.byte_order, et.byte_order_set) = byte_order; // restore original byte order
    the_raf(et, data).seek(pos, 0); // restore original file position
    info.offset = offset; // return offset from EOF to start of first trailer
    Ok(success)
}

/// `JpegMarkerName($marker)`
pub fn jpeg_marker_name(marker: i64) -> Vec<u8> {
    let names = et_var("%jpegMarker");
    let name = hget(&names, marker.to_string().as_bytes());
    if name.is_true() {
        return name.to_bytes().into_owned();
    }
    let name = hget(&names, (marker & 0xf0).to_string().as_bytes());
    let text = name.to_bytes();
    // $markerName =~ /^([A-Z]+)\d+$/
    let letters = text.iter().take_while(|b| b.is_ascii_uppercase()).count();
    let rest = &text[letters..];
    let rest = rest.strip_suffix(b"\n").unwrap_or(rest);
    if name.is_true() && letters > 0 && !rest.is_empty() && rest.iter().all(u8::is_ascii_digit) {
        let mut n = text[..letters].to_vec();
        n.extend_from_slice((marker & 0x0f).to_string().as_bytes());
        return n;
    }
    format!("marker 0x{marker:02x}").into_bytes()
}

/// `DirStart(\%dirInfo, $start, $base)`
pub fn dir_start(dir_info: &mut DirInfo, start: i64, base: Option<i64>) {
    dir_info.dir_start = Some(start);
    dir_info.dir_len = Some(dir_info.dir_len.unwrap_or(0) - start);
    if let Some(base) = base {
        dir_info.base = Some(dir_info.data_pos.unwrap_or(0) + base);
        dir_info.data_pos = Some(-base);
    }
}

/// ProcessJPEG's `%jumbfChunk`: the data of each box type by sequence number.
/// (A map, because a sequence number can be anything up to 2**32. Perl's array
/// has a slot for every number below it, so near 2**32 it needs about 32 GB,
/// and Perl dies without them; this gives the answer it gives with them.)
type JumbfChunks = HashMap<Vec<u8>, BTreeMap<i64, Vec<u8>>>;

/// ProcessJPEG's APP11 JUMBF branch: keep the segment's part of a box, and
/// read the box once all its parts are there.
fn process_jumbf_segment(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    chunks: &mut JumbfChunks,
) -> Result<(), PerlError> {
    let mut seg = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    set_byte_order(et, b"MM");
    // (sequence should start from 1, but some software incorrectly writes 0)
    let seq = get_int(et, &seg, 4, 4)?;
    let mut len = get_int(et, &seg, 8, 4)?;
    // a Microsoft bug writes $len and $type incorrectly as little-endian
    if &seg[12..16] == b"bmuj" {
        warn(et, b"Wrong byte order in C2PA APP11 JUMBF header", 0)?;
        // fix the header
        seg[8..12].reverse();
        seg[12..16].copy_from_slice(b"jumb");
        len = get_int(et, &seg, 8, 4)?;
    }
    let type_ = seg[12..16].to_vec();
    if len == 1 && seg.len() >= 24 {
        // (Get64u is given the data instead of a reference to it)
        return unsupported("JPEG APP11 JUMBF segment with a 64-bit length (Perl dies)");
    }
    let hdr_len = 8;
    let list = chunks
        .entry(type_.clone())
        .or_insert_with(|| BTreeMap::from([(0, Vec::new())]));
    if len < hdr_len {
        warn(et, b"Invalid JUMBF segment", 0)?;
        return Ok(());
    }
    if list.get(&seq).is_some_and(|chunk| !chunk.is_empty()) {
        warn(et, b"Duplicate JUMBF sequence number", 0)?;
        return Ok(());
    }
    if seq == 0 {
        let msg = b"Incorrect JUMBF sequence numbering (should start from 0, not 1)";
        warn(et, msg, 0)?;
    }
    // add to list of JUMBF chunks
    list.insert(seq, seg[8 + hdr_len as usize..].to_vec());
    // check to see if we have a complete JUMBF box
    let (last, _) = list.last_key_value().expect("chunk 0");
    let complete = list.len() as i64 == last + 1;
    let size = hdr_len + list.values().map(Vec::len).sum::<usize>() as i64;
    if complete && size == len {
        let mut buff = seg[8..8 + hdr_len as usize].to_vec();
        list.values().for_each(|chunk| buff.extend(chunk));
        dir_info.data_pt = Some(new_data_pt(buff));
        // (shows correct offsets for single-segment JUMBF)
        dir_info.data_pos = Some(dir_info.data_pos.unwrap_or(0) + 8);
        dir_info.data_len = Some(size);
        dir_info.dir_len = Some(size);
        dir_info.dir_name = Some(b"JUMBF".to_vec());
        let table = get_tag_table(b"Image::ExifTool::Jpeg2000::Main")?.expect("Jpeg2000::Main");
        process_directory(et, dir_info, &table, None)?;
        chunks.remove(&type_);
    }
    Ok(())
}

/// ProcessJPEG's `$self->FoundTag('PreviewImage', $preview); undef $preview`,
/// if there is a `$preview`.
fn found_preview(et: &mut ExifTool, preview: &mut Option<Vec<u8>>) -> Result<(), PerlError> {
    if let Some(p) = preview.take() {
        found_tag(et, &s("PreviewImage"), Scalar::Str(p), &[])?;
    }
    Ok(())
}

/// ProcessJPEG's search of the trailer, from the file position on, for the
/// preview that isn't where `$$self{PreviewImageStart}` says. It corrects
/// that position, reads a preview that ExtractBinary couldn't, and keeps the
/// file position.
fn find_trailer_preview(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
) -> Result<(), PerlError> {
    let make = et.member(b"Make").to_bytes().into_owned();
    let raf = the_raf(et, data);
    let pos = raf.tell() as i64;
    let mut buff = Vec::new();
    // most previews start right after the JPEG EOI, but the Olympus E-20
    // preview is 508 bytes into the trailer, the K-M Maxxum 7D preview is
    // 979 bytes in, and Sony previews can start up to 32 kB into the trailer.
    // (and Minolta and Sony previews can have a random first byte...)
    let scan_len = if regex::is_match("/Sony/i", &make)? {
        65536
    } else {
        1024
    };
    if raf.read(&mut buff, scan_len) == 0 {
        return Ok(());
    }
    if regex::is_match_at(b"^.{4}ftyp", "s", &buff)? {
        raf.seek(0, 2); // (a regular file and data in memory can seek)
        let len = raf.tell() as i64 - pos;
        let val = if et.option("Binary").is_true() {
            let raf = the_raf(et, data);
            raf.seek(pos, 0);
            if raf.read(&mut buff, len) as i64 == len {
                Some(buff)
            } else {
                None
            }
        } else {
            Some(format!("Binary data {len} bytes").into_bytes())
        };
        match val {
            Some(val) => {
                let val = Scalar::new_scalar_ref(Scalar::Str(val));
                found_tag(et, &s("EmbeddedVideo"), val, &[])?;
            }
            None => {
                warn(et, b"Error reading trailer", 0)?;
            }
        }
    } else {
        let mut preview = regex::find_at(br"\xff\xd8\xff.", "", &buff, 0)?;
        if preview.is_none() && regex::is_match("/(Minolta|Sony)/i", &make)? {
            preview = regex::find_at(br".\xd8\xff\xdb", "", &buff, 0)?;
        }
        if let Some(preview) = preview {
            // adjust PreviewImageStart to this location
            let actual = pos + preview.end as i64 - 4;
            // update preview image offsets
            let values = et.member_hash(b"VALUE");
            if hget(&values, b"PreviewImageStart").is_true() {
                hset(&values, b"PreviewImageStart", Scalar::Int(actual));
            }
            et.set_member(b"PreviewImageStart", Scalar::Int(actual));
            // load preview now if we tried and failed earlier
            let length = et.member(b"PreviewImageLength");
            if et.member(b"PreviewError").is_true() && length.is_true() {
                let length = as_offset(&length)?;
                let raf = the_raf(et, data);
                if raf.seek(actual, 0) && raf.read(&mut buff, length) != 0 {
                    found_tag(et, &s("PreviewImage"), Scalar::Str(buff), &[])?;
                    et.delete_member(b"PreviewError");
                }
            }
        }
    }
    the_raf(et, data).seek(pos, 0);
    Ok(())
}

/// `$$self{Make} eq 'DJI'`
fn is_dji(et: &ExifTool) -> bool {
    et.member(b"Make").to_bytes().as_ref() == b"DJI"
}

/// ProcessJPEG's three branches for DJI's thermal parameters in APP4: the
/// table that reads the segment, and where the data starts in it.
fn dji_thermal_params(
    et: &ExifTool,
    seg_data: &[u8],
) -> Result<Option<(&'static [u8], i64)>, PerlError> {
    if !is_dji(et) {
        return Ok(None);
    }
    if seg_data.starts_with(b"\xaa\x55\x12\x06") {
        return Ok(Some((b"Image::ExifTool::DJI::ThermalParams", 0)));
    }
    if let Some(m) = regex::find_at(br"^(.{32})?.{32}\x2c\x01\x20\0", "s", seg_data, 0)? {
        // DirStart(\%dirInfo, $1 ? 32 : 0, 0);
        let start = if regex::group(seg_data, &m, 1).is_some() {
            32
        } else {
            0
        };
        return Ok(Some((b"Image::ExifTool::DJI::ThermalParams2", start)));
    }
    if regex::is_match_at(br"^.{32}\xaa\x55\x38\0", "s", seg_data)? {
        return Ok(Some((b"Image::ExifTool::DJI::ThermalParams3", 32)));
    }
    Ok(None)
}

/// `$$self{HasIJPEG}`: whether an APP2 segment says that the file is an
/// InfiRay IJPEG, which decides what its APP3 to APP9 segments hold.
fn has_ijpeg(et: &ExifTool) -> bool {
    et.member(b"HasIJPEG").is_true()
}

/// ProcessJPEG's reading of a whole segment, in little-endian order, with one
/// of InfiRay.pm's tables.
fn process_infiray(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &[u8],
) -> Result<(), PerlError> {
    set_byte_order(et, b"II");
    let name = [b"Image::ExifTool::InfiRay::", table].concat();
    let table = get_tag_table(&name)?.expect("InfiRay.pm's tables");
    process_directory(et, dir_info, &table, None)?;
    Ok(())
}

/// `$$nextSegDataPt=~/^FPXR\0/`
fn is_fpxr(seg_data: Option<&[u8]>) -> bool {
    seg_data.is_some_and(|d| d.starts_with(b"FPXR\0"))
}

/// `ProcessJPEG($self, \%dirInfo)` for a JPEG (no optional tag table),
/// stopping at SOS unless the image data is hashed or the trailer has to be
/// searched for a preview or the Leica trailer: the SOF and COM
/// segments, and the APP segments whose tables are embedded. The other
/// segment types it recognizes return Unsupported.
pub fn process_jpeg(et: &mut ExifTool, dir_info: &mut DirInfo) -> Result<i64, PerlError> {
    let options = et.member(b"OPTIONS");
    let verbose = hget(&options, b"Verbose");
    if verbose.is_true() {
        return unsupported("Verbose option");
    }
    let fast = hget(&options, b"FastScan");
    let fast = if fast.is_true() { fast.to_iv() } else { 0 };
    let req = et.member(b"REQ_TAG_LOOKUP");
    if !dir_info.raf && dir_info.raf_data.is_none() {
        return unsupported("JPEG from DataPt");
    }
    let mut data = dir_info.raf_data.take().map(RandomAccess::from_data);
    // get pointer to hash object if it exists and we are the top-level JPEG or JP2
    let hash = et.image_data_hash.is_some()
        && matches!(
            et.member(b"FILE_TYPE").to_bytes().as_ref(),
            b"JPEG" | b"JP2"
        )
        && !et.member(b"DOC_NUM").is_true();
    // check to be sure this is a valid JPG (or J2C, or EXV) file
    let mut s2 = Vec::new();
    let raf = the_raf(et, &mut data);
    if !(raf.read(&mut s2, 2) == 2 && s2[0] == 0xff && matches!(s2[1], 0xd8 | 0x4f | 0x01)) {
        return Ok(0);
    }
    if s2 == b"\xff\x01" {
        return unsupported("EXV file");
    }
    if hget(&req, b"jpegimagelength").is_true()
        || hget(&options, b"RequestAll").num_gt(&Scalar::Int(2))
    {
        return unsupported("JPEGImageLength");
    }
    if !hget(&et.member(b"VALUE"), b"FileType").is_true()
        || (et.member(b"DOC_NUM").is_true() && hget(&options, b"ExtractEmbedded").is_true())
    {
        set_file_type(et, None, None, None)?;
        if fast > 2 {
            return Ok(1);
        }
        hset(
            &et.member_hash(b"LOW_PRIORITY_DIR"),
            b"IFD1",
            Scalar::Int(1),
        );
    }
    if options_get(et, "FastScan").is_true() {
        // $$raf{NoBuffer} = 1: affects only files that can't seek
    }
    let path = et.member(b"PATH");
    let pn = aitems(&path).len();
    let marker_len_bytes = et_var("my %markerLenBytes");

    let mut next_marker: Option<i64> = None;
    let mut next_seg_data: Option<Vec<u8>> = None;
    let mut next_seg_pos: i64 = 0;
    let mut success = false;
    let mut want_trailer = false;
    let mut trail_info: Option<TrailerInfo> = None;
    let mut found_sos = false;
    let mut got_size = false;
    // (@iccChunk: one slot for each value of the one-byte chunk number)
    let mut icc_chunk: Vec<Option<Vec<u8>>> = vec![None; 256];
    let mut icc_chunk_count: Option<i64> = None;
    let mut icc_chunks_total: Option<i64> = None;
    let mut flir_chunk: Vec<Option<Vec<u8>>> = vec![None; 256];
    let mut flir_count: Option<i64> = None;
    let mut flir_total: Option<i64> = None;
    // ($combinedSegData, which the APP3, APP11 and APP13 branches build on the
    //  ported path, and which stays for the next branch that reads it, APP1
    //  EXIF's included; $preview, true when set because it starts with ff d8 ff; and
    //  $scalado, empty when undefined)
    let mut combined_seg_data: Option<Vec<u8>> = None;
    let mut jumbf_chunk = JumbfChunks::new();
    let mut preview: Option<Vec<u8>> = None;
    let mut scalado: Vec<u8> = Vec::new();
    // (%extendedXMP: for each GUID, the total size and the chunks by offset)
    type Chunks = HashMap<u64, Vec<u8>>;
    let mut extended_xmp: BTreeMap<Vec<u8>, (u32, Chunks)> = BTreeMap::new();
    // (local $/ = "\xff")
    'marker: loop {
        // set marker and data pointer for current segment
        let marker = next_marker;
        if marker.is_some_and(|m| m < 0) {
            break;
        }
        let seg_data = next_seg_data.take();
        let seg_pos = next_seg_pos;
        let mut skipped: i64 = 0;
        next_marker = None;
        // read ahead to the next segment unless we have reached EOI, SOS or SOD
        // (Perl's `until` loop runs its body at most once per marker)
        let scan = want_trailer || hash;
        if !(matches!(marker, Some(0xd9 | 0x93)) || (marker == Some(0xda) && !scan)) {
            let raf = the_raf(et, &mut data);
            let mut buff = Vec::new();
            if raf.read_line(&mut buff, b"\xff") == 0 {
                break 'marker;
            }
            skipped = buff.len() as i64 - 1;
            // JPEG markers can be padded with unlimited 0xff's
            let mut ch = Vec::new();
            loop {
                if raf.read(&mut ch, 1) == 0 {
                    break 'marker;
                }
                next_marker = Some(ch[0] as i64);
                if ch[0] != 0xff {
                    break;
                }
                skipped += 1;
            }
            let nm = next_marker.expect("set above");
            // read segment data if it exists
            let len_bytes = hget(&marker_len_bytes, nm.to_string().as_bytes());
            if !len_bytes.is_defined() {
                let mut s2 = Vec::new();
                if raf.read(&mut s2, 2) != 2 {
                    break 'marker;
                }
                let len = u16::from_be_bytes([s2[0], s2[1]]) as i64;
                if len < 2 {
                    break 'marker;
                }
                next_seg_pos = raf.tell() as i64;
                let len = len - 2;
                let mut data = Vec::new();
                if raf.read(&mut data, len) as i64 != len {
                    break 'marker;
                }
                next_seg_data = Some(data);
            } else if len_bytes.to_iv() == 4 {
                // handle J2C extensions with 4-byte length word
                let mut s4 = Vec::new();
                if raf.read(&mut s4, 4) != 4 {
                    break 'marker;
                }
                let len = u32::from_be_bytes([s4[0], s4[1], s4[2], s4[3]]) as i64;
                if len < 4 {
                    break 'marker;
                }
                next_seg_pos = raf.tell() as i64;
                if !raf.seek(len - 4, 1) {
                    break 'marker;
                }
            } else if let Some(m @ (0x00 | 0xda | 0xd0..=0xd7)) = marker.filter(|_| hash) {
                // calculate hash for image data (includes leading ff d9 but not trailing ff da)
                let hash = et.image_data_hash.as_mut().expect("hash");
                hash.update([0xff, m as u8]);
                let n = skipped - (buff.len() as i64 - 1); // number of extra 0xff's
                if n == 0 {
                    buff.pop(); // remove trailing 0xff
                } else if n > 1 {
                    buff.resize(buff.len() + n as usize - 1, 0xff); // add back extra 0xff's
                }
                hash.update(&buff);
            }
            // read second segment too if this was the first
            if marker.is_none() {
                continue 'marker;
            }
        }
        let marker = marker.expect("a current marker");
        // set some useful variables for the current segment
        let marker_name = jpeg_marker_name(marker);
        {
            let Scalar::ArrayRef(items) = &path else {
                unreachable!()
            };
            let mut items = items.borrow_mut();
            set_index(&mut items, pn, Scalar::Str(marker_name.clone()));
        }
        // issue warning if we skipped some garbage
        if skipped != 0 && !found_sos && marker_name != b"SOS" {
            // (reading JPEG 2000 adds names to %jpegMarker)
            if marker_name.starts_with(b"marker 0x") {
                crate::reader::needs_known_tables("a JPEG marker without a name")?;
            }
            let mut msg = format!("Skipped unknown {skipped} bytes after JPEG ").into_bytes();
            msg.extend_from_slice(&marker_name);
            msg.extend_from_slice(b" segment");
            warn(et, &msg, 1)?;
        }
        // handle SOF markers: SOF0-SOF15, except DHT(0xc4), JPGA(0xc8) and DAC(0xcc)
        if (marker & 0xf0) == 0xc0 && (marker == 0xc0 || marker & 0x03 != 0) {
            let seg = seg_data.expect("SOF segment data");
            let length = seg.len();
            if length < 6 || got_size {
                continue;
            }
            got_size = true;
            // my ($p, $h, $w, $n) = unpack('Cn2C', $$segDataPt);
            let p = seg[0] as i64;
            let h = u16::from_be_bytes([seg[1], seg[2]]) as i64;
            let w = u16::from_be_bytes([seg[3], seg[4]]) as i64;
            let n = seg[5] as i64;
            let sof = get_tag_table(b"Image::ExifTool::JPEG::SOF")?.expect("JPEG::SOF table");
            handle_tag(
                et,
                &sof,
                b"ImageWidth",
                Some(Scalar::Int(w)),
                HandleParms::default(),
            )?;
            handle_tag(
                et,
                &sof,
                b"ImageHeight",
                Some(Scalar::Int(h)),
                HandleParms::default(),
            )?;
            handle_tag(
                et,
                &sof,
                b"EncodingProcess",
                Some(Scalar::Int(marker - 0xc0)),
                HandleParms::default(),
            )?;
            handle_tag(
                et,
                &sof,
                b"BitsPerSample",
                Some(Scalar::Int(p)),
                HandleParms::default(),
            )?;
            handle_tag(
                et,
                &sof,
                b"ColorComponents",
                Some(Scalar::Int(n)),
                HandleParms::default(),
            )?;
            if !(n == 3 && length >= 15) {
                continue;
            }
            let (mut hmin, mut hmax, mut vmin, mut vmax) = (0, 0, 0, 0);
            // loop through all components to determine sampling frequency
            for i in 0..n {
                let sf = seg[(7 + 3 * i) as usize] as i64;
                let (hf, vf) = (sf >> 4, sf & 0x0f);
                if i == 0 {
                    hmin = hf;
                    hmax = hf;
                    vmin = vf;
                    vmax = vf;
                    continue;
                }
                hmin = hmin.min(hf);
                hmax = hmax.max(hf);
                vmin = vmin.min(vf);
                vmax = vmax.max(vf);
            }
            if hmin != 0 && vmin != 0 {
                let hs = Scalar::Int(hmax).div(&Scalar::Int(hmin))?;
                let vs = Scalar::Int(vmax).div(&Scalar::Int(vmin))?;
                let v = hs.concat(&s(" ")).concat(&vs);
                handle_tag(
                    et,
                    &sof,
                    b"YCbCrSubSampling",
                    Some(v),
                    HandleParms::default(),
                )?;
            }
            continue;
        } else if marker == 0xd9 {
            // EOI
            if let Scalar::ArrayRef(items) = &path {
                items.borrow_mut().pop();
            }
            if !et.member(b"DOC_NUM").is_true() {
                let pos = the_raf(et, &mut data).tell() as i64;
                et.set_member(b"TrailerStart", Scalar::Int(pos));
            }
            if found_sos {
                success = true;
            } else {
                warn(et, b"Missing JPEG SOS", 0)?;
            }
            if hget(&req, b"trailer").is_true() {
                return unsupported("requested tag trailer");
            }
            // we are here because we are looking for trailer information
            // (a preview or the Leica trailer: SOS returns Unsupported for the
            //  files that would set $wantTrailer for another reason)
            if want_trailer {
                if et.member(b"PreviewImageStart").is_true() {
                    find_trailer_preview(et, &mut data)?;
                } else if hget(&options, b"ExtractEmbedded").is_true() {
                    return unsupported("JPEG trailer scan");
                }
            }
            // process trailer now or finish processing trailers
            // and scan for AFCP if necessary
            let mut from_end = 0;
            if let Some(mut info) = trail_info.take() {
                info.scan_for_trailer = true; // scan now if necessary
                process_trailers(et, &mut data, &mut info)?;
                // save offset from end of file to start of first trailer
                from_end = info.offset;
            }
            let trailer = et.member(b"LeicaTrailer");
            if trailer.is_true() {
                if !found_sos {
                    // (only SOS loads Panasonic.pm: Perl dies unless an
                    //  earlier file did)
                    return unsupported("Leica trailer without SOS");
                }
                let raf = the_raf(et, &mut data);
                let pos = raf.tell() as i64;
                raf.seek(0, 2);
                let len = raf.tell() as i64 - pos - from_end;
                hset(&trailer, b"TrailPos", Scalar::Int(pos));
                hset(&trailer, b"TrailLen", Scalar::Int(len));
                crate::panasonic::process_leica_trailer(et)?;
            }
            break; // all done parsing file
        } else if marker == 0xda {
            // SOS
            if let Scalar::ArrayRef(items) = &path {
                items.borrow_mut().pop();
            }
            found_sos = true;
            // process extended XMP now if it existed
            // (must do this before trailers because XMP is required to process Google trailer)
            if !extended_xmp.is_empty() {
                // GUID indicated by the last main XMP segment
                if crate::google::may_be_hdrp_text(et, b"HasExtendedXMP")
                    || depends_on_hash_order(b"HasExtendedXMP")
                {
                    return unsupported("extended XMP without a known HasExtendedXMP");
                }
                let good_guid = hget(&et.member(b"VALUE"), b"HasExtendedXMP");
                let good_guid = if good_guid.is_true() {
                    good_guid.to_bytes().into_owned()
                } else {
                    Vec::new()
                };
                // GUID of the extended XMP that we will process ('2' for all)
                let read_guid = hget(&options, b"ExtendedXMP");
                let read_guid = match read_guid.to_bytes().as_ref() {
                    b"1" => good_guid.clone(),
                    guid if read_guid.is_true() => guid.to_vec(),
                    _ => b"0".to_vec(),
                };
                let guids: Vec<Vec<u8>> = extended_xmp.keys().cloned().collect();
                for guid in guids {
                    let (size, chunks) = &extended_xmp[&guid];
                    // make sure we have all chunks, and assemble XMP all together
                    let mut buff = Vec::new();
                    while (buff.len() as u64) < u64::from(*size) {
                        let Some(chunk) = chunks.get(&(buff.len() as u64)) else {
                            break;
                        };
                        buff.extend_from_slice(chunk);
                    }
                    let about = |what: &str| {
                        [what.as_bytes(), b" extended XMP (GUID ", &guid, b")"].concat()
                    };
                    if buff.len() as u64 != u64::from(*size) {
                        warn(et, &about("Incomplete"), 0)?;
                        continue;
                    }
                    let standard = guid == good_guid;
                    if guid == read_guid || read_guid == b"2" {
                        let mut ext_info = DirInfo {
                            data_pt: Some(new_data_pt(buff)),
                            parent: Some(b"APP1".to_vec()),
                            ..DirInfo::default()
                        };
                        // (IsExtended matters only with the Validate option,
                        //  which process_xmp doesn't take)
                        let table =
                            get_tag_table(b"Image::ExifTool::XMP::Main")?.expect("XMP::Main");
                        if let Scalar::ArrayRef(items) = &path {
                            set_index(&mut items.borrow_mut(), pn, s("APP1"));
                        }
                        process_directory(et, &mut ext_info, &table, None)?;
                        if let Scalar::ArrayRef(items) = &path {
                            items.borrow_mut().pop();
                        }
                        if !standard {
                            warn(et, &about("Reading non-standard"), 0)?;
                        }
                    } else {
                        let ignored = if standard {
                            "Ignored standard"
                        } else {
                            "Ignored non-standard"
                        };
                        warn(et, &about(ignored), 0)?;
                    }
                    extended_xmp.remove(&guid);
                }
            }
            if fast == 0 {
                trail_info = identify_trailer(et, &mut data, 0)?;
                if let Some(info) = &mut trail_info {
                    // process trailers (keep trailInfo to finish processing later
                    // only if we can't finish without scanning from JPEG EOF)
                    if process_trailers(et, &mut data, info)? {
                        trail_info = None;
                    }
                }
                let start = et.member(b"PreviewImageStart");
                if want_trailer && start.is_true() {
                    // seek ahead and validate preview image
                    let start = as_offset(&start)?;
                    let raf = the_raf(et, &mut data);
                    let cur_pos = raf.tell() as i64;
                    let mut buff = Vec::new();
                    if raf.seek(start, 0)
                        && raf.read(&mut buff, 4) == 4
                        && regex::is_match_at(br"^.\xd8\xff[\xc4\xdb\xe0-\xef]", "", &buff)?
                    {
                        want_trailer = false;
                    }
                    raf.seek(cur_pos, 0);
                }
                // seek ahead and process Leica trailer
                if et.member(b"LeicaTrailer").is_true() {
                    require_module("Image::ExifTool::Panasonic")?;
                    crate::panasonic::process_leica_trailer(et)?;
                    if et.member(b"LeicaTrailer").is_true() {
                        want_trailer = true;
                    }
                } else if hget(&options, b"ExtractEmbedded").is_true()
                    || (hget(&et.member(b"VALUE"), b"HiddenDataOffset").is_true()
                        && hget(&et.member(b"VALUE"), b"HiddenDataLength").is_true()
                        && (hget(&options, b"Validate").is_true()
                            || hget(&req, b"hiddendata").is_true()))
                {
                    return unsupported("JPEG trailer scan");
                }
                if trail_info.is_some() || want_trailer {
                    continue;
                }
            }
            // must scan to EOI if Validate or JpegCompressionFactor used
            if hget(&options, b"Validate").is_true() || hget(&req, b"trailer").is_true() {
                return unsupported("scan to JPEG EOI");
            }
            if hash {
                continue;
            }
            success = true;
            break;
        } else if marker == 0x93 {
            // SOD
            if let Scalar::ArrayRef(items) = &path {
                items.borrow_mut().pop();
            }
            success = true;
            if hash && et.member(b"FILE_TYPE").to_bytes().as_ref() == b"JP2" {
                let pos = the_raf(et, &mut data).tell() as i64;
                crate::writer::image_data_hash(et, u64::MAX); // (to the end of the file)
                the_raf(et, &mut data).seek(pos, 0);
            }
            break; // all done parsing file
        } else if hget(&marker_len_bytes, marker.to_string().as_bytes()).is_defined() {
            // handle other stand-alone markers and segments we skipped over
            continue;
        } else if marker == 0xdb
            && seg_data.as_ref().is_some_and(|d| !d.is_empty())
            && (hget(&req, b"jpegdigest").is_true()
                || hget(&req, b"jpegqualityestimate").is_true()
                || hget(&options, b"RequestAll").num_gt(&Scalar::Int(2)))
        {
            return unsupported("JPEGDigest");
        }
        // handle all other markers
        let seg = seg_data.expect("segment data");
        let length = seg.len() as i64;
        // ($dumpType: '' at first, so `dump_type_set` false; `undef
        //  $dumpType` makes `dump_type_defined` false)
        let mut dump_type_set = false;
        let mut dump_type_defined = true;
        let mut use_jpeg_main = false;
        let seg_pt = new_data_pt(seg);
        let mut seg_info = DirInfo {
            parent: Some(marker_name.clone()),
            data_pt: Some(seg_pt.clone()),
            data_pos: Some(seg_pos),
            data_len: Some(length),
            dir_start: Some(0),
            dir_len: Some(length),
            base: Some(0),
            ..DirInfo::default()
        };
        let seg_bytes = seg_pt.borrow().clone();
        if marker == 0xe0 {
            // APP0 (JFIF, JFXX, CIFF, AVI1, Ocad)
            if seg_bytes.starts_with(b"JFIF\0") {
                dump_type_set = true;
                dir_start(&mut seg_info, 5, None);
                set_byte_order(et, b"MM");
                let table = get_tag_table(b"Image::ExifTool::JFIF::Main")?.expect("JFIF table");
                process_directory(et, &mut seg_info, &table, None)?;
            } else if regex::is_match_at(br"^JFXX\0(\x10|\x11|\x13)", "", &seg_bytes)? {
                dump_type_set = true;
                let table =
                    get_tag_table(b"Image::ExifTool::JFIF::Extension")?.expect("JFIF::Extension");
                let tag = seg_bytes[5].to_string();
                let Found::Info(info) = get_tag_info(et, &table, tag.as_bytes(), None)? else {
                    unreachable!("JFIF::Extension tag {tag}")
                };
                found_tag(et, &info, Scalar::Str(seg_bytes[6..].to_vec()), &[])?;
            } else if regex::is_match_at(b"^(II|MM).{4}HEAPJPGM", "s", &seg_bytes)? {
                if fast > 1 {
                    continue; // skip processing for very fast
                }
                dump_type_set = true;
                et.set_member(b"SET_GROUP1", s("CIFF"));
                apush(&path, s("CIFF"));
                require_module("Image::ExifTool::CanonRaw")?;
                crate::canonraw::process_crw(et, Some(seg_bytes.clone()))?;
                if let Scalar::ArrayRef(items) = &path {
                    items.borrow_mut().pop();
                }
                et.delete_member(b"SET_GROUP1");
            } else if regex::is_match_at(b"^(AVI1|Ocad)", "", &seg_bytes)? {
                dump_type_set = true;
                set_byte_order(et, b"MM");
                let name = [b"Image::ExifTool::JPEG::", &seg_bytes[..4]].concat();
                let table = get_tag_table(&name)?.expect("JPEG::AVI1 or JPEG::Ocad");
                dir_start(&mut seg_info, 4, None);
                process_directory(et, &mut seg_info, &table, None)?;
            }
        } else if marker == 0xe1 {
            // APP1 (EXIF, XMP, QVCI, PARROT)
            // if ($$segDataPt =~ /^(.{0,4})Exif\0./is)
            if let Some(m) = regex::find("/^(.{0,4})Exif\\0./is", &seg_bytes)? {
                let prefix_len = m.groups[0].map_or(0, |(a, b)| b - a) as i64;
                let mut hdr_len = et_var("$exifAPP1hdr").to_bytes().len() as i64;
                if prefix_len > 0 {
                    hdr_len += prefix_len;
                    warn(et, b"Unknown garbage at start of EXIF segment", 1)?;
                } else if !seg_bytes.starts_with(b"Exif\0") {
                    warn(et, b"Incorrect EXIF segment identifier", 1)?;
                }
                if combined_seg_data.is_some() {
                    // (Perl adds this segment to it. An APP3 segment left it,
                    //  so $firstSegPos is undefined and Perl warns on stderr)
                    return unsupported("EXIF after other combined segment data");
                }
                // peek ahead to see if the next segment is extended EXIF
                if next_marker == Some(marker) {
                    let next = next_seg_data.as_deref().unwrap_or_default();
                    let hdr = et_var("$exifAPP1hdr").to_bytes().into_owned();
                    let rest = next.get(hdr.len()..).unwrap_or_default();
                    if next.starts_with(&hdr)
                        && !(rest.starts_with(b"MM\0\x2a") || rest.starts_with(b"II\x2a\0"))
                    {
                        return unsupported("multi-segment EXIF");
                    }
                }
                seg_info.data_len = Some(length);
                seg_info.dir_len = Some(length);
                dir_start(&mut seg_info, hdr_len, Some(hdr_len));
                // extract the EXIF information (it is in standard TIFF format)
                if process_tiff(et, &mut seg_info, None)? == 0 {
                    warn(et, b"Malformed APP1 EXIF segment", 0)?;
                }
                // scan for Vivo HiddenData if necessary
                if et.member(b"Make").to_bytes().as_ref() == b"vivo" {
                    return unsupported("Vivo HiddenData");
                }
                // avoid looking for preview unless necessary
                let start = first(get_value(
                    et,
                    b"PreviewImageStart",
                    Some(b"ValueConv"),
                    Context::Scalar,
                )?);
                let plen = first(get_value(
                    et,
                    b"PreviewImageLength",
                    Some(b"ValueConv"),
                    Context::Scalar,
                )?);
                let (start, plen) = if !start.is_true()
                    || (!plen.is_true() && et.member(b"PreviewError").is_true())
                {
                    (
                        et.member(b"PreviewImageStart"),
                        et.member(b"PreviewImageLength"),
                    )
                } else {
                    (start, plen)
                };
                if start.is_true()
                    && plen.is_true()
                    && is_int(&start.to_bytes())
                    && is_int(&plen.to_bytes())
                    && start.add(&plen).num_gt(
                        &et.member(b"EXIF_POS")
                            .add(&perl::length(&et.member(b"EXIF_DATA"))),
                    )
                    && (hget(&req, b"previewimage").is_true()
                        || (hget(&options, b"Binary").is_true()
                            && !hget(&et.member(b"EXCL_TAG_LOOKUP"), b"previewimage").is_true()))
                {
                    et.set_member(b"PreviewImageStart", start);
                    et.set_member(b"PreviewImageLength", plen);
                    want_trailer = true;
                }
                continue;
            }
            // } elsif ($$segDataPt =~ /^$xmpExtAPP1hdr/) {
            let ext_hdr = et_var("$xmpExtAPP1hdr").to_bytes().into_owned();
            if regex::find_at(&[&b"^"[..], &ext_hdr].concat(), "", &seg_bytes, 0)?.is_some() {
                // off len -- extended XMP header (75 bytes total):
                //   0  35 bytes - signature
                //  35  32 bytes - GUID (MD5 hash of full extended XMP data in ASCII)
                //  67   4 bytes - total size of extended XMP data
                //  71   4 bytes - offset for this XMP data portion
                if length > 75 {
                    // my ($size, $off) = unpack('x67N2', $$segDataPt);
                    let int32 = |at: usize| {
                        u32::from_be_bytes(seg_bytes[at..at + 4].try_into().expect("4"))
                    };
                    let (size, off) = (int32(67), int32(71));
                    let guid = &seg_bytes[35..67];
                    if !guid.iter().all(u8::is_ascii_alphanumeric) {
                        // (technically, should be uppercase)
                        warn(et, b"Invalid extended XMP GUID", 0)?;
                    } else {
                        if extended_xmp
                            .get(guid)
                            .is_some_and(|(total, _)| *total != size)
                        {
                            warn(et, b"Inconsistent extended XMP size", 0)?;
                        }
                        let (total, chunks) = extended_xmp.entry(guid.to_vec()).or_default();
                        *total = size;
                        chunks.insert(u64::from(off), seg_bytes[75..].to_vec());
                        // (delay processing extended XMP until after reading all segments)
                    }
                } else {
                    warn(et, b"Invalid extended XMP segment", 0)?;
                }
                continue; // ($dumpType is set, so nothing below applies)
            }
            if seg_bytes.starts_with(b"QVCI\0") {
                dump_type_set = true;
                let table = get_tag_table(b"Image::ExifTool::Casio::QVCI")?.expect("Casio::QVCI");
                process_directory(et, &mut seg_info, &table, None)?;
            } else if seg_bytes.starts_with(b"FLIR\0") && length >= 8 {
                dump_type_set = true;
                // must concatenate FLIR chunks (note: handle the case where
                // some software erroneously writes zeros for the chunk counts)
                let chunk_num = usize::from(seg_bytes[6]);
                let chunks_tot = i64::from(seg_bytes[7]) + 1; // (note the "+ 1"!)
                match flir_total {
                    // abort parsing FLIR if the total chunk count is inconsistent
                    Some(total) => {
                        if chunks_tot != total {
                            flir_count = None;
                        }
                    }
                    None => {
                        flir_count = Some(0);
                        flir_total = Some(chunks_tot);
                    }
                }
                if let Some(count) = flir_count.as_mut() {
                    if let Some(chunk) = &mut flir_chunk[chunk_num] {
                        warn(et, b"Duplicate FLIR chunk number(s)", 0)?;
                        chunk.extend_from_slice(&seg_bytes[8..]);
                    } else {
                        flir_chunk[chunk_num] = Some(seg_bytes[8..].to_vec());
                    }
                    // process the FLIR information if we have all of the chunks
                    *count += 1;
                    if Some(*count) >= flir_total {
                        let flir: Vec<u8> = flir_chunk
                            .iter_mut()
                            .filter_map(Option::take)
                            .flatten()
                            .collect();
                        let table =
                            get_tag_table(b"Image::ExifTool::FLIR::FFF")?.expect("FLIR::FFF");
                        let mut flir_info = DirInfo {
                            data_pt: Some(new_data_pt(flir)),
                            parent: Some(marker_name.clone()),
                            dir_name: Some(b"FLIR".to_vec()),
                            ..DirInfo::default()
                        };
                        process_directory(et, &mut flir_info, &table, None)?;
                        flir_count = None; // prevent reprocessing
                    }
                } else {
                    warn(et, b"Invalid or extraneous FLIR chunk(s)", 0)?;
                }
            } else if regex::find_at(br"^PARROT\0(II\x2a\0|MM\0\x2a)", "", &seg_bytes, 0)?.is_some()
            {
                // (don't know if this could span multiple segments)
                let table = get_tag_table(b"Image::ExifTool::JPEG::Main")?.expect("JPEG::Main");
                let segment = Scalar::Str(seg_bytes.clone());
                handle_tag(et, &table, b"APP1", Some(segment), HandleParms::default())?;
                dump_type_set = true;
            } else {
                // Hmmm.  Could be XMP, let's see
                let mut processed = 0;
                if regex::find_at(br"^(http|XMP\0)", "", &seg_bytes, 0)?.is_some()
                    || regex::find_at(br"<(exif:|\?xpacket)", "", &seg_bytes, 0)?.is_some()
                {
                    dump_type_set = true;
                    // also try to parse XMP with a non-standard header
                    // (note: this non-standard XMP is ignored when writing)
                    let hdr = et_var("$xmpAPP1hdr").to_bytes().into_owned();
                    let start = if regex::find_at(&[&b"^"[..], &hdr].concat(), "", &seg_bytes, 0)?
                        .is_some()
                    {
                        hdr.len() as i64
                    } else {
                        0
                    };
                    let table = get_tag_table(b"Image::ExifTool::XMP::Main")?.expect("XMP::Main");
                    dir_start(&mut seg_info, start, None);
                    seg_info.dir_name = Some(if start != 0 {
                        b"XMP".to_vec()
                    } else {
                        b"XML".to_vec()
                    });
                    processed = process_directory(et, &mut seg_info, &table, None)?;
                    if processed != 0 && start == 0 {
                        warn(et, b"Non-standard header for APP1 XMP segment", 0)?;
                    }
                }
                if verbose.is_true() && processed == 0 {
                    return unsupported("Verbose option");
                }
            }
        } else if marker == 0xfe {
            // COM (JPEG comment)
            dump_type_set = true;
            // $$segDataPt =~ s/\0+$//;    # some dumb softwares add null terminators
            let comment = strip_trailing_nuls(&seg_bytes);
            found_tag(et, &s("Comment"), Scalar::Str(comment), &[])?;
        } else if marker == 0xe2 {
            // APP2 (ICC Profile, FPXR, MPF, InfiRay, URN, PreviewImage)
            if regex::is_match_at(b"^ICC_PROFILE\\0", "", &seg_bytes)? && length >= 14 {
                dump_type_set = true;
                // must concatenate profile chunks (note: handle the case where
                // some software erroneously writes zeros for the chunk counts)
                let chunk_num = usize::from(seg_bytes[12]);
                let chunks_tot = i64::from(seg_bytes[13]);
                match icc_chunks_total {
                    // abort parsing ICC_Profile if the total chunk count is inconsistent
                    Some(total) => {
                        if chunks_tot != total {
                            icc_chunk_count = None;
                        }
                    }
                    None => {
                        icc_chunk_count = Some(0);
                        icc_chunks_total = Some(chunks_tot);
                        if chunks_tot == 0 {
                            warn(et, b"ICC_Profile chunk count is zero", 0)?;
                        }
                    }
                }
                if let Some(count) = icc_chunk_count.as_mut() {
                    if let Some(chunk) = &mut icc_chunk[chunk_num] {
                        warn(et, b"Duplicate ICC_Profile chunk number(s)", 0)?;
                        chunk.extend_from_slice(&seg_bytes[14..]);
                    } else {
                        icc_chunk[chunk_num] = Some(seg_bytes[14..].to_vec());
                    }
                    // process profile if we have all of the chunks
                    *count += 1;
                    if Some(*count) >= icc_chunks_total {
                        let icc_profile: Vec<u8> = icc_chunk
                            .iter_mut()
                            .filter_map(Option::take)
                            .flatten()
                            .collect();
                        let table = get_tag_table(b"Image::ExifTool::ICC_Profile::Main")?
                            .expect("ICC_Profile::Main");
                        let len = icc_profile.len() as i64;
                        let mut icc_info = DirInfo {
                            data_pt: Some(new_data_pt(icc_profile)),
                            data_pos: Some(seg_pos + 14),
                            data_len: Some(len),
                            dir_start: Some(0),
                            dir_len: Some(len),
                            parent: Some(marker_name.clone()),
                            ..DirInfo::default()
                        };
                        process_directory(et, &mut icc_info, &table, None)?;
                        icc_chunk_count = None; // prevent reprocessing
                    }
                } else {
                    warn(et, b"Invalid or extraneous ICC_Profile chunk(s)", 0)?;
                }
            } else if regex::is_match_at(b"^FPXR\\0", "", &seg_bytes)? {
                if fast > 1 {
                    continue; // skip processing for very fast
                }
                dump_type_set = true;
                let table =
                    get_tag_table(b"Image::ExifTool::FlashPix::Main")?.expect("FlashPix::Main");
                // set flag if this is the last FPXR segment
                seg_info.last_fpxr =
                    !(next_marker == Some(marker) && is_fpxr(next_seg_data.as_deref()));
                process_directory(et, &mut seg_info, &table, None)?;
            } else if regex::is_match_at(b"^MPF\\0", "", &seg_bytes)? {
                dump_type_defined = false; // (will be dumped here)
                dir_start(&mut seg_info, 4, Some(4));
                // the MP Attribute IFD will be MPF1
                seg_info.multi = Some(Scalar::Int(1));
                // extract the MPF information (it is in standard TIFF format)
                let table = get_tag_table(b"Image::ExifTool::MPF::Main")?.expect("MPF::Main");
                process_tiff(et, &mut seg_info, Some(&table))?;
            } else if regex::is_match_at(b"^....IJPEG\\0", "s", &seg_bytes)? {
                dump_type_set = true;
                et.set_member(b"HasIJPEG", Scalar::Int(1));
                process_infiray(et, &mut seg_info, b"Version")?;
            } else if let Some(m) = regex::find_at(
                b"^(|QVGA\\0|BGTH)\\xff\\xd8\\xff[\\xdb\\xe0\\xe1]",
                "",
                &seg_bytes,
                0,
            )? {
                // Samsung/GE/GoPro="", BenQ DC C1220/Pentacon/Polaroid="QVGA\0",
                // Digilife DDC-690/Rollei="BGTH"
                dump_type_set = true;
                let prefix = regex::group(&seg_bytes, &m, 1).expect("group 1").len();
                preview = Some(seg_bytes[prefix..].to_vec());
            } else if regex::is_match_at(b"^urn:", "", &seg_bytes)? {
                // (found in Apple HDR images)
                dump_type_set = true;
                use_jpeg_main = true;
            } else if let Some(p) = preview.as_mut() {
                dump_type_set = true;
                p.extend_from_slice(&seg_bytes);
            }
            if next_marker != Some(marker) {
                found_preview(et, &mut preview)?;
            }
        } else if marker == 0xe3 {
            // APP3 (Kodak "Meta", Stim, JPS, InfiRay, DJI, PreviewImage)
            if regex::is_match_at(br"^(Meta|META|Exif)\0\0", "", &seg_bytes)? {
                dump_type_defined = false; // (will be dumped here)
                dir_start(&mut seg_info, 6, Some(6));
                let table = get_tag_table(b"Image::ExifTool::Kodak::Meta")?.expect("Kodak::Meta");
                process_tiff(et, &mut seg_info, Some(&table))?;
            } else if seg_bytes.starts_with(b"Stim\0") {
                return unsupported("JPEG APP3 Stim segment (Stim.pm is not embedded)");
            } else if seg_bytes.starts_with(b"_JPSJPS_") {
                dump_type_set = true;
                if et.member(b"FILE_TYPE").to_bytes().as_ref() == b"JPEG" {
                    override_file_type(et, b"JPS", None, None);
                }
                set_byte_order(et, b"MM");
                let table = get_tag_table(b"Image::ExifTool::JPEG::JPS")?.expect("JPEG::JPS");
                process_directory(et, &mut seg_info, &table, None)?;
            } else if has_ijpeg(et) || is_dji(et) {
                dump_type_set = true;
                // add this data to the combined data if it exists
                let mut data = seg_bytes.clone();
                if let Some(mut combined) = combined_seg_data.take() {
                    combined.extend_from_slice(&seg_bytes);
                    data = combined;
                }
                if next_marker == Some(marker) {
                    combined_seg_data = Some(data);
                } else {
                    // process InfiRay/DJI thermal data
                    let table = get_tag_table(b"Image::ExifTool::JPEG::Main")?.expect("JPEG::Main");
                    let parms = HandleParms::default();
                    handle_tag(et, &table, b"APP3", Some(Scalar::Str(data)), parms)?;
                }
            } else if seg_bytes.starts_with(b"\xff\xd8\xff\xdb") {
                dump_type_set = true; // (Samsung, HP, BenQ)
                preview = Some(seg_bytes.clone());
            }
            // this preview continues in APP4
            if next_marker != Some(0xe4) {
                found_preview(et, &mut preview)?;
            }
        } else if marker == 0xe4 {
            // APP4 ("SCALADO", Qualcomm, FPXR, DJI, InfiRay, PreviewImage)
            if seg_bytes.starts_with(b"SCALADO\0") && length >= 16 {
                dump_type_set = true;
                // my ($num, $idx, $len) = unpack('x8n2N', $$segDataPt);
                let num = i64::from(u16::from_be_bytes([seg_bytes[8], seg_bytes[9]]));
                let idx = i64::from(u16::from_be_bytes([seg_bytes[10], seg_bytes[11]]));
                let len = u32::from_be_bytes(seg_bytes[12..16].try_into().expect("4 bytes"));
                // assume that the segments are in order and just concatinate them
                scalado.extend_from_slice(&seg_bytes[16..]);
                if idx == num - 1 {
                    if len as usize != scalado.len() {
                        warn(et, b"Possibly corrupted APP4 SCALADO data", 1)?;
                    }
                    let mut scalado_info = DirInfo {
                        parent: Some(marker_name.clone()),
                        data_pt: Some(new_data_pt(std::mem::take(&mut scalado))),
                        ..DirInfo::default()
                    };
                    let table =
                        get_tag_table(b"Image::ExifTool::Scalado::Main")?.expect("Scalado::Main");
                    process_directory(et, &mut scalado_info, &table, None)?;
                }
            } else if seg_bytes.starts_with(b"Qualcomm Dual Camera Attributes") {
                dump_type_set = true;
                let table = get_tag_table(b"Image::ExifTool::Qualcomm::DualCamera")?
                    .expect("Qualcomm::DualCamera");
                dir_start(&mut seg_info, 31, None);
                seg_info.dir_name = Some(b"Qualcomm Dual Camera".to_vec());
                process_directory(et, &mut seg_info, &table, None)?;
            } else if seg_bytes.starts_with(b"FPXR\0") {
                if fast > 1 {
                    continue; // skip processing for very fast
                }
                dump_type_set = true;
                let table =
                    get_tag_table(b"Image::ExifTool::FlashPix::Main")?.expect("FlashPix::Main");
                // set flag if this is the last FPXR segment
                seg_info.last_fpxr =
                    !(next_marker == Some(marker) && is_fpxr(next_seg_data.as_deref()));
                process_directory(et, &mut seg_info, &table, None)?;
            } else if let Some((params, start)) = dji_thermal_params(et, &seg_bytes)? {
                dump_type_set = true;
                dir_start(&mut seg_info, start, Some(0));
                let table = get_tag_table(params)?.expect("DJI::ThermalParams tables");
                process_directory(et, &mut seg_info, &table, None)?;
            } else if has_ijpeg(et) && length >= 120 {
                dump_type_set = true;
                process_infiray(et, &mut seg_info, b"Factory")?;
            } else if let Some(p) = preview.as_mut() {
                // continued Samsung S1060 preview from APP3
                dump_type_set = true;
                p.extend_from_slice(&seg_bytes);
            }
            // BenQ DC E1050 continues preview in APP5
            if next_marker != Some(0xe5) {
                found_preview(et, &mut preview)?;
            }
        } else if marker == 0xe5 {
            // APP5 (Ricoh "RMETA", Samsung, DJI, InfiRay, PreviewImage)
            if seg_bytes.starts_with(b"RMETA\0") {
                dump_type_set = true;
                dir_start(&mut seg_info, 6, Some(6));
                let table = get_tag_table(b"Image::ExifTool::Ricoh::RMETA")?.expect("Ricoh::RMETA");
                process_directory(et, &mut seg_info, &table, None)?;
            } else if seg_bytes.starts_with(b"ssuniqueid\0") {
                let table = get_tag_table(b"Image::ExifTool::Samsung::APP5")?.expect("APP5");
                handle_tag(
                    et,
                    &table,
                    b"ssuniqueid",
                    Some(Scalar::Str(seg_bytes[11..].to_vec())),
                    HandleParms::default(),
                )?;
            } else if is_dji(et) {
                dump_type_set = true;
                use_jpeg_main = true;
            } else if has_ijpeg(et) && length >= 38 {
                dump_type_set = true;
                process_infiray(et, &mut seg_info, b"Picture")?;
            } else if let Some(p) = preview.as_mut() {
                dump_type_set = true;
                p.extend_from_slice(&seg_bytes);
                found_preview(et, &mut preview)?;
            }
        } else if marker == 0xe6 {
            // APP6 (Toshiba EPPIM, NITF, HP_TDHD, GoPro, DJI, InfiRay)
            if seg_bytes.starts_with(b"EPPIM\0") {
                dump_type_defined = false; // (will be dumped here)
                dir_start(&mut seg_info, 6, Some(6));
                let table = get_tag_table(b"Image::ExifTool::JPEG::EPPIM")?.expect("JPEG::EPPIM");
                process_tiff(et, &mut seg_info, Some(&table))?;
            } else if seg_bytes.starts_with(b"NITF\0") {
                dump_type_set = true;
                set_byte_order(et, b"MM");
                let table = get_tag_table(b"Image::ExifTool::JPEG::NITF")?.expect("JPEG::NITF");
                dir_start(&mut seg_info, 5, None);
                process_directory(et, &mut seg_info, &table, None)?;
            } else if seg_bytes.starts_with(b"TDHD\x01\0\0\0") && length > 12 {
                // HP Photosmart R837 APP6 "TDHD" segment
                dump_type_set = true;
                let table = get_tag_table(b"Image::ExifTool::HP::TDHD")?.expect("HP::TDHD");
                // (ignore first TDHD element because size includes 12-byte tag header)
                dir_start(&mut seg_info, 12, None);
                process_directory(et, &mut seg_info, &table, None)?;
            } else if seg_bytes.starts_with(b"GoPro\0") {
                if !et.byte_order_set {
                    return unsupported("JPEG APP6 segment in an earlier file's byte order");
                }
                dump_type_set = true;
                let table = get_tag_table(b"Image::ExifTool::GoPro::GPMF")?.expect("GoPro::GPMF");
                dir_start(&mut seg_info, 6, None);
                process_directory(et, &mut seg_info, &table, None)?;
            } else if regex::is_match_at(br"^DTAT\0\0.\{", "s", &seg_bytes)? {
                dump_type_set = true;
                use_jpeg_main = true;
            } else if has_ijpeg(et) && length >= 129 {
                dump_type_set = true;
                process_infiray(et, &mut seg_info, b"MixMode")?;
            }
        } else if marker == 0xe7 {
            // APP7 (Pentax, Huawei, DJI, Qualcomm, InfiRay)
            if let Some(m) = regex::find_at(br"^(PENTAX |RICOH)\0(II|MM)", "", &seg_bytes, 0)? {
                // found in K-3 and Ricoh GR_IV images (is this multi-segment??)
                let hdr_len = m.end;
                set_byte_order(et, &seg_bytes[hdr_len - 2..hdr_len]);
                dump_type_defined = false; // (dump this ourself)
                let table = get_tag_table(b"Image::ExifTool::Pentax::Main")?.expect("Pentax::Main");
                dir_start(&mut seg_info, hdr_len as i64, Some(0));
                seg_info.dir_name = Some(b"Pentax APP7".to_vec());
                process_directory(et, &mut seg_info, &table, None)?;
            } else if regex::is_match_at(br"^HUAWEI\0\0(II|MM)", "", &seg_bytes)? {
                set_byte_order(et, &seg_bytes[8..10]);
                dump_type_defined = false; // (dump this ourself)
                let table = get_tag_table(b"Image::ExifTool::Unknown::Main")?.expect("Unknown");
                dir_start(&mut seg_info, 16, Some(8));
                seg_info.dir_name = Some(b"Huawei APP7".to_vec());
                et.set_member(b"SET_GROUP0", s("APP7"));
                et.set_member(b"SET_GROUP1", s("Huawei"));
                process_directory(et, &mut seg_info, &table, None)?;
                et.delete_member(b"SET_GROUP0");
                et.delete_member(b"SET_GROUP1");
            } else if seg_bytes.starts_with(b"DJI-DBG\0") {
                dump_type_set = true;
                let table = get_tag_table(b"Image::ExifTool::DJI::Info")?.expect("DJI::Info");
                dir_start(&mut seg_info, 8, Some(0));
                et.set_member(b"SET_GROUP0", s("APP7"));
                process_directory(et, &mut seg_info, &table, None)?;
                et.delete_member(b"SET_GROUP0");
            } else if seg_bytes.starts_with(b"\x1aQualcomm Camera Attributes") {
                // found in HP iPAQ_VoiceMessenger
                dump_type_set = true;
                let table =
                    get_tag_table(b"Image::ExifTool::Qualcomm::Main")?.expect("Qualcomm::Main");
                dir_start(&mut seg_info, 27, None);
                seg_info.dir_name = Some(b"Qualcomm".to_vec());
                process_directory(et, &mut seg_info, &table, None)?;
            } else if has_ijpeg(et) && length >= 32 {
                dump_type_set = true;
                process_infiray(et, &mut seg_info, b"OpMode")?;
            }
        } else if marker == 0xe8 {
            // APP8 (SPIFF, InfiRay, SEAL)
            // my sample SPIFF has 32 bytes of data, but spec states 30
            if seg_bytes.starts_with(b"SPIFF\0") && length == 32 {
                if !et.byte_order_set {
                    return unsupported("JPEG APP8 segment in an earlier file's byte order");
                }
                dump_type_set = true;
                dir_start(&mut seg_info, 6, None);
                let table = get_tag_table(b"Image::ExifTool::JPEG::SPIFF")?.expect("JPEG::SPIFF");
                process_directory(et, &mut seg_info, &table, None)?;
            } else if has_ijpeg(et) && length >= 32 {
                dump_type_set = true;
                process_infiray(et, &mut seg_info, b"Isothermal")?;
            } else if seg_bytes.starts_with(b"SEAL\0") {
                return unsupported("JPEG APP8 SEAL segment");
            }
        } else if marker == 0xe9 {
            // APP9 (Media Jukebox, InfiRay, SEAL)
            if seg_bytes.starts_with(b"Media Jukebox\0") && length > 22 {
                dump_type_set = true;
                // (start parsing after the "<MJMD>")
                dir_start(&mut seg_info, 22, None);
                seg_info.dir_name = Some(b"MediaJukebox".to_vec());
                require_module("Image::ExifTool::XMP")?;
                let table = get_tag_table(b"Image::ExifTool::JPEG::MediaJukebox")?
                    .expect("JPEG::MediaJukebox");
                let process_xmp = Scalar::CodeRef("Image::ExifTool::XMP::ProcessXMP".into());
                process_directory(et, &mut seg_info, &table, Some(&process_xmp))?;
            } else if has_ijpeg(et) && length >= 768 {
                dump_type_set = true;
                process_infiray(et, &mut seg_info, b"Sensor")?;
            } else if seg_bytes.starts_with(b"SEAL\0") {
                return unsupported("JPEG APP9 SEAL segment");
            }
        } else if marker == 0xea {
            // APP10 (PhotoStudio Unicode comments, HDR gain curve)
            if seg_bytes.starts_with(b"UNICODE\0") {
                dump_type_set = true;
                let comment = Scalar::Str(seg_bytes[8..].to_vec());
                let comment = decode_in_order(et, comment, b"UTF16", b"MM")?;
                found_tag(et, &s("Comment"), comment, &[])?;
            } else if regex::is_match_at(br"^AROT\0\0.{4}", "s", &seg_bytes)? {
                if !et.byte_order_set {
                    return unsupported("JPEG APP10 segment in an earlier file's byte order");
                }
                dump_type_set = true; // (HDR gain curve? PH guess)
                use_jpeg_main = true;
            }
        } else if marker == 0xeb {
            // APP11 (JPEG-HDR, JUMBF)
            if seg_bytes.starts_with(b"HDR_RI ") {
                dump_type_set = true;
                if let Some(combined) = combined_seg_data.as_mut() {
                    match regex::find_at(br"~\0", "", &seg_bytes, 0)? {
                        Some(m) => combined.extend_from_slice(&seg_bytes[m.end..]),
                        None => {
                            warn(et, b"Invalid format for JPEG-HDR extended segment", 0)?;
                        }
                    }
                }
                let data = combined_seg_data
                    .take()
                    .unwrap_or_else(|| seg_bytes.clone());
                let next_is_hdr = next_seg_data
                    .as_ref()
                    .is_some_and(|d| d.starts_with(b"HDR_RI "));
                if next_marker == Some(marker) && next_is_hdr {
                    combined_seg_data = Some(data);
                } else {
                    let table = get_tag_table(b"Image::ExifTool::JPEG::HDR")?.expect("JPEG::HDR");
                    let mut hdr_info = DirInfo {
                        data_pt: Some(new_data_pt(data)),
                        ..DirInfo::default()
                    };
                    process_directory(et, &mut hdr_info, &table, None)?;
                }
            } else if seg_bytes.starts_with(b"JP") && length >= 16 {
                // JUMBF extension marker
                dump_type_set = true;
                process_jumbf_segment(et, &mut seg_info, &mut jumbf_chunk)?;
            }
        } else if marker == 0xec {
            // APP12 (Ducky, Picture Info)
            if seg_bytes.starts_with(b"Ducky") {
                dump_type_set = true;
                dir_start(&mut seg_info, 5, None);
                let table = get_tag_table(b"Image::ExifTool::APP12::Ducky")?.expect("APP12::Ducky");
                process_directory(et, &mut seg_info, &table, None)?;
            } else {
                let table = get_tag_table(b"Image::ExifTool::APP12::PictureInfo")?
                    .expect("APP12::PictureInfo");
                dump_type_set = process_directory(et, &mut seg_info, &table, None)? != 0;
            }
        } else if marker == 0xed {
            // APP13 (Photoshop, Adobe_CM)
            let hdr = et_var("$psAPP13hdr").to_bytes().into_owned();
            let old = et_var("$psAPP13old").to_bytes().into_owned();
            let mut is_old = false;
            if regex::is_match_at(&[b"^", hdr.as_slice()].concat(), "", &seg_bytes)?
                || (regex::is_match_at(&[b"^", old.as_slice()].concat(), "", &seg_bytes)? && {
                    is_old = true;
                    true
                })
            {
                dump_type_set = true;
                // add this data to the combined data if it exists
                let data = match combined_seg_data.as_mut() {
                    Some(combined) => {
                        combined.extend_from_slice(seg_bytes.get(hdr.len()..).unwrap_or_default());
                        combined.clone()
                    }
                    None => seg_bytes.clone(),
                };
                // peek ahead to see if the next segment is photoshop data too
                let next_is_photoshop = next_marker == Some(marker)
                    && regex::is_match_at(
                        &[b"^", hdr.as_slice()].concat(),
                        "",
                        next_seg_data.as_deref().unwrap_or_default(),
                    )?;
                if next_is_photoshop {
                    // initialize combined data if necessary
                    // (will handle the Photoshop data the next time around)
                    combined_seg_data.get_or_insert_with(|| seg_bytes.clone());
                } else {
                    let hdr_len = if is_old { 27 } else { 14 };
                    // process APP13 Photoshop record
                    let table = get_tag_table(b"Image::ExifTool::Photoshop::Main")?
                        .expect("Photoshop::Main");
                    let data_len = data.len() as i64;
                    let mut ps_info = DirInfo {
                        data_pt: Some(new_data_pt(data)),
                        data_pos: Some(seg_pos),
                        data_len: Some(data_len),
                        dir_start: Some(hdr_len), // directory starts after identifier
                        dir_len: Some(data_len - hdr_len),
                        parent: Some(marker_name.clone()),
                        ..DirInfo::default()
                    };
                    process_directory(et, &mut ps_info, &table, None)?;
                    combined_seg_data = None;
                }
            } else if regex::is_match_at(b"^Adobe_CM", "", &seg_bytes)? {
                dump_type_set = true;
                set_byte_order(et, b"MM");
                let table =
                    get_tag_table(b"Image::ExifTool::JPEG::AdobeCM")?.expect("JPEG::AdobeCM");
                dir_start(&mut seg_info, 8, None);
                process_directory(et, &mut seg_info, &table, None)?;
            }
        } else if marker == 0xee {
            // APP14 (Adobe)
            if regex::is_match_at(b"^Adobe", "", &seg_bytes)? {
                let listed = |lookup: &[u8]| hget(&et.member(lookup), b"adobe").is_true();
                // extract as a block if requested, or if copying tags from file
                if listed(b"REQ_TAG_LOOKUP")
                    // (not extracted normally, so check TAGS_FROM_FILE)
                    || (et.member(b"TAGS_FROM_FILE").is_true() && !listed(b"EXCL_TAG_LOOKUP"))
                {
                    found_tag(et, &s("Adobe"), Scalar::Str(seg_bytes.clone()), &[])?;
                }
                dump_type_set = true;
                set_byte_order(et, b"MM");
                let table = get_tag_table(b"Image::ExifTool::JPEG::Adobe")?.expect("JPEG::Adobe");
                dir_start(&mut seg_info, 5, None);
                process_directory(et, &mut seg_info, &table, None)?;
            }
        } else if marker == 0xef {
            // APP15 (GraphicConverter)
            if let Some(m) =
                regex::find_at(br"^Q\s*(\d+)", "", &seg_bytes, 0)?.filter(|_| length == 4)
            {
                dump_type_set = true;
                let table =
                    get_tag_table(b"Image::ExifTool::JPEG::GraphConv")?.expect("JPEG::GraphConv");
                let quality = regex::group(&seg_bytes, &m, 1).expect("group 1");
                let quality = Some(Scalar::from(quality));
                handle_tag(et, &table, b"Q", quality, HandleParms::default())?;
            }
        } else if marker == 0x64 {
            // CME (J2C comment and extension)
            dump_type_set = true;
            if length > 2 {
                // get registration value
                let reg = u16::from_be_bytes([seg_bytes[0], seg_bytes[1]]);
                let mut val = Scalar::Str(seg_bytes[2..].to_vec());
                if reg == 1 {
                    val = decode(et, val, b"Latin")?;
                }
                // (actually an extension for $reg==65535, but store as binary comment)
                if reg == 0 || reg == 65535 {
                    val = Scalar::new_scalar_ref(val);
                }
                found_tag(et, &s("Comment"), val, &[])?;
            }
        } else if marker == 0x51 {
            // SIZ (J2C)
            // my ($w, $h) = unpack('x2N2', $$segDataPt);
            if length < 10 {
                return unsupported("J2C SIZ segment shorter than 10 bytes");
            }
            if !got_size {
                got_size = true;
                let size = |at: usize| {
                    i64::from(u32::from_be_bytes(
                        *seg_bytes[at..].first_chunk().expect("10 bytes"),
                    ))
                };
                found_tag(et, &s("ImageWidth"), Scalar::Int(size(2)), &[])?;
                found_tag(et, &s("ImageHeight"), Scalar::Int(size(6)), &[])?;
            }
        }
        if dump_type_defined {
            if use_jpeg_main {
                let table = get_tag_table(b"Image::ExifTool::JPEG::Main")?.expect("JPEG::Main");
                handle_tag(
                    et,
                    &table,
                    &marker_name,
                    Some(Scalar::Str(seg_bytes.clone())),
                    HandleParms::default(),
                )?;
            }
            if !dump_type_set
                && (hget(&options, b"Unknown").is_true() || hget(&options, b"Validate").is_true())
            {
                return unsupported("Unknown or Validate option on an unknown JPEG segment");
            }
        }
    }
    // issue necessary warnings
    if !jumbf_chunk.is_empty() {
        warn(et, b"Invalid JUMBF size or missing JUMBF chunk", 0)?;
    }
    if icc_chunk_count.is_some() {
        warn(et, b"Incomplete ICC_Profile record", 1)?;
    }
    if flir_count.is_some() {
        warn(et, b"Incomplete FLIR record", 1)?;
    }
    if et.member(b"PreviewError").is_true() {
        warn(et, b"Error reading PreviewImage", 1)?;
    }
    if !success {
        warn(et, b"JPEG format error", 0)?;
    }
    if let Scalar::ArrayRef(items) = &path {
        let mut items = items.borrow_mut();
        if items.len() > pn {
            items.pop();
        }
    }
    Ok(1)
}

/// ProcessJPEG's `s/\0+$//` on a comment. `$` without `/m` matches at the
/// end or before a final newline, so the NULs removed are the run that ends
/// the string, or else the run just before a final newline.
fn strip_trailing_nuls(s: &[u8]) -> Vec<u8> {
    let end = if s.last() == Some(&0) {
        s.len()
    } else if s.last() == Some(&b'\n') {
        s.len() - 1
    } else {
        return s.to_vec();
    };
    let start = end - s[..end].iter().rev().take_while(|&&b| b == 0).count();
    [&s[..start], &s[end..]].concat()
}

/// `ProcessTIFF($self, \%dirInfo, $tagTablePtr)`
pub fn process_tiff(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    let exif_data = et.member(b"EXIF_DATA");
    let exif_pos = et.member(b"EXIF_POS");
    let rtn = do_process_tiff(et, dir_info, table)?;
    // restore original EXIF information (in case ProcessTIFF is nested)
    if exif_data.is_defined() {
        et.set_member(b"EXIF_DATA", exif_data);
        et.set_member(b"EXIF_POS", exif_pos);
    }
    Ok(rtn)
}

/// `DoProcessTIFF($self, \%dirInfo, $tagTablePtr)` for reading.
pub fn do_process_tiff(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    let mut file_type = dir_info.parent.clone().unwrap_or_default();
    let raf = dir_info.raf;
    let base = dir_info.base.unwrap_or(0);
    let mut table = table.cloned();

    // attempt to read TIFF header
    let mut data: Vec<u8>;
    if raf {
        let raf = et.raf.as_mut().expect("open file");
        if !raf.seek(base, 0) {
            return Ok(0);
        }
        // extract full EXIF block (for block copy) from EXIF file
        let amount = if file_type == b"EXIF" { 65536 * 8 } else { 8 };
        data = Vec::new();
        let n = raf.read(&mut data, amount) as i64;
        if n < 8 {
            return Ok(0);
        }
        if n > 8 {
            return unsupported("EXIF file");
        }
    } else if let Some(pt) = &dir_info.data_pt.clone().filter(|p| !p.borrow().is_empty()) {
        // save a copy of the EXIF data
        let pt = pt.borrow();
        let dir_start = dir_info.dir_start.unwrap_or(0);
        let mut dir_len = dir_info.dir_len.unwrap_or(0);
        if dir_len == 0 {
            dir_len = pt.len() as i64 - dir_start;
        }
        data = substr_bytes(&pt, dir_start, dir_len);
    } else {
        data = Vec::new();
    }
    et.set_member(b"EXIF_POS", Scalar::Int(base).add(&et.member(b"BASE")));
    if !et.member(b"FIRST_EXIF_POS").is_defined() {
        et.set_member(b"FIRST_EXIF_POS", et.member(b"EXIF_POS"));
    }

    // set byte ordering
    let byte_order = substr_bytes(&data, 0, 2);
    if !set_byte_order(et, &byte_order) {
        et.set_member(b"EXIF_DATA", Scalar::Str(data));
        return Ok(0);
    }
    // verify the byte ordering
    let identifier = get_int(et, &data, 2, 2)?;
    if file_type == b"APP1" && identifier != 0x2a {
        warn(et, b"Invalid magic number in EXIF TIFF header", 0)?;
    }
    // get offset to IFD0
    if data.len() < 8 {
        et.set_member(b"EXIF_DATA", Scalar::Str(data));
        return Ok(0);
    }
    let offset = get_int(et, &data, 4, 4)?;
    if offset < 8 {
        et.set_member(b"EXIF_DATA", Scalar::Str(data));
        return Ok(0);
    }
    if raf {
        // check for canon or EXIF signature
        if identifier == 0x2a && offset >= 16 {
            let mut sig = Vec::new();
            if et.raf.as_mut().expect("open file").read(&mut sig, 8) != 8 {
                et.set_member(b"EXIF_DATA", Scalar::Str(data));
                return Ok(0);
            }
            data.extend_from_slice(&sig);
            if sig == b"ExifMeta" {
                return unsupported("ExifMeta file");
            } else if sig.starts_with(b"CR\x02\0") || sig.starts_with(b"\xba\xb0\xac\xbb") {
                file_type = if sig.starts_with(b"CR") {
                    b"CR2".to_vec()
                } else {
                    b"Canon 1D RAW".to_vec()
                };
            }
        } else if identifier == 0x55
            && matches!(file_type.as_slice(), b"RAW" | b"RW2" | b"RWL" | b"TIFF")
        {
            // panasonic RAW, RW2 or RWL file
            // test for RW2/RWL magic number
            let mut magic = Vec::new();
            if offset >= 0x18
                && et.raf.as_mut().expect("open file").read(&mut magic, 16) != 0
                && magic == b"\x88\xe7\x74\xd8\xf8\x25\x1d\x4d\x94\x7a\x6e\x77\x82\x2b\x5d\x6a"
            {
                if file_type != b"RWL" {
                    file_type = b"RW2".to_vec();
                }
            } else {
                file_type = b"RAW".to_vec();
            }
            table = get_tag_table(b"Image::ExifTool::PanasonicRaw::Main")?;
        } else if file_type == b"TIFF" {
            if identifier == 0x4f52 || identifier == 0x5352 {
                // Olympus ORF image (set FileType now because base type is 'ORF')
                file_type = b"ORF".to_vec();
                set_file_type(et, Some(&file_type), None, None)?;
            } else if identifier == 0x2b
                || identifier == 0x4352
                || (byte_order == b"II" && (identifier & 0xff) == 0xbc)
            {
                return unsupported("BigTIFF, DCP or HDP file");
            }
        } else if file_type == b"ARW" {
            hset(
                &et.member_hash(b"LOW_PRIORITY_DIR"),
                b"IFD1",
                Scalar::Int(1),
            );
        }
        // we have a valid TIFF (or whatever) file
        if !file_type.is_empty() && !hget(&et.member(b"VALUE"), b"FileType").is_true() {
            let lookup_table = et_var("%fileTypeLookup");
            let mut lookup = hget(&lookup_table, &file_type);
            if lookup.is_true() && lookup.ref_type().is_none() {
                lookup = hget(&lookup_table, &lookup.to_bytes());
            }
            // use file extension to pre-determine type if extension is TIFF-based or type is RAW
            let base_type = if lookup.is_true() {
                let first = aitems(&lookup)[0].clone();
                match &first {
                    Scalar::ArrayRef(a) => a.borrow()[0].to_bytes().into_owned(),
                    t => t.to_bytes().into_owned(),
                }
            } else {
                Vec::new()
            };
            let raw = file_type.windows(3).any(|w| w == b"RAW");
            let t = (base_type == b"TIFF" || raw).then(|| file_type.clone());
            set_file_type(et, t.as_deref(), None, None)?;
        }
        // don't process file if FastScan > 2
        let fast = et.option("FastScan");
        if fast.is_true() && fast.num_gt(&Scalar::Int(2)) {
            et.set_member(b"EXIF_DATA", Scalar::Str(data));
            return Ok(1);
        }
    }
    let data_pt = new_data_pt(data);
    et.set_member(b"EXIF_DATA", Scalar::Str(data_pt.borrow().clone()));
    // (accommodate CR3 images which have a TIFF directory with ExifIFD at the top level)
    let mut ifd_name = match dir_info.dir_name.as_deref() {
        Some(n @ (b"ExifIFD" | b"GPS")) => n.to_vec(),
        _ => b"IFD0".to_vec(),
    };
    let group0 = table.as_ref().map(|t| hget(&hget(t, b"GROUPS"), b"0"));
    match &group0 {
        None => {}
        Some(g) if g.to_bytes().as_ref() == b"EXIF" => {}
        Some(g) if g.to_bytes().as_ref() == b"MakerNotes" => ifd_name = g.to_bytes().into_owned(),
        Some(_) => {
            ifd_name = hget(&hget(table.as_ref().expect("table"), b"GROUPS"), b"1")
                .to_bytes()
                .into_owned();
        }
    }
    if group0
        .as_ref()
        .is_none_or(|g| g.to_bytes().as_ref() == b"EXIF")
    {
        found_tag(
            et,
            &s("ExifByteOrder"),
            Scalar::Str(byte_order.clone()),
            &[],
        )?;
        et.set_member(b"ExifByteOrder", Scalar::Str(byte_order.clone()));
    }
    // remember where we found the TIFF data (APP1, APP3, TIFF, NEF, etc...)
    et.set_member(b"TIFF_TYPE", Scalar::Str(file_type.clone()));
    // get reference to the main EXIF table
    if table.is_none() {
        table = get_tag_table(b"Image::ExifTool::Exif::Main")?;
    }
    let table = table.expect("Exif::Main");
    let len = data_pt.borrow().len() as i64;
    let mut sub = DirInfo {
        base: Some(base),
        data_pt: Some(data_pt.clone()),
        data_len: Some(len),
        data_pos: Some(0),
        dir_start: Some(offset),
        dir_len: Some(len - offset),
        raf,
        dir_name: Some(ifd_name),
        parent: Some(file_type),
        image_data: Some(b"Main".to_vec()),
        multi: dir_info.multi.clone(),
        ..DirInfo::default()
    };
    // process the directory
    process_directory(et, &mut sub, &table, None)?;
    // process GeoTiff information if available
    if hget(&et.member(b"VALUE"), b"GeoTiffDirectory").is_true() {
        require_module("Image::ExifTool::GeoTiff")?;
        crate::geotiff::process_geo_tiff(et)?;
    }
    // process information in recognized trailers
    if raf {
        if let Some(mut info) = identify_trailer(et, &mut None, 0)? {
            // scan to find AFCP if necessary (Note: we are scanning
            // from a random file position in the TIFF)
            info.scan_for_trailer = true;
            process_trailers(et, &mut None, &mut info)?;
        }
    }
    // update FileType if necessary now that we know more about the file
    if et.member(b"DNGVersion").is_true()
        && et.member(b"FILE_TYPE").to_bytes().as_ref() == b"TIFF"
        && !matches!(et.member(b"FileType").to_bytes().as_ref(), b"DNG" | b"GPR")
    {
        // override whatever FileType we set since we now know it is DNG
        et.set_member(b"TIFF_TYPE", s("DNG"));
        override_file_type(et, b"DNG", None, None);
    }
    let tiff_type = et.member(b"TIFF_TYPE").to_bytes().into_owned();
    if tiff_type == b"TIFF" {
        if et.member(b"MultiPage").is_true() {
            let pages = et.member(b"PageCount");
            found_tag(et, &s("PageCount"), pages, &[])?;
        }
    } else if tiff_type == b"NRW" && hget(&et.member(b"VALUE"), b"NEFLinearizationTable").is_true()
    {
        // fix NEF type if misidentified as NRW
        et.set_member(b"TIFF_TYPE", s("NEF"));
        override_file_type(et, b"NEF", None, None);
    }
    let data_offset = et.member(b"A100DataOffset");
    if et.image_data_hash.is_some() && data_offset.is_true() {
        if !raf {
            return unsupported("A100 ImageDataHash of a TIFF in memory (Perl dies)");
        }
        let start = crate::sony::a100_data_offset(&data_offset)?;
        if et.raf.as_mut().expect("open file").seek(start, 0) {
            crate::writer::image_data_hash_to_end(et, &mut None);
        }
    }
    Ok(1)
}

/// `substr($s, $start, $len)` for non-negative arguments, clamped to the
/// string.
pub(crate) fn substr_bytes(data: &[u8], start: i64, len: i64) -> Vec<u8> {
    let start = (start.max(0) as usize).min(data.len());
    let end = (start + len.max(0) as usize).min(data.len());
    data[start..end].to_vec()
}

/// `$val =~ s/\0.*//s`: truncate at the first null.
pub(crate) fn truncate_at_null(val: &mut Vec<u8>) {
    if let Some(p) = val.iter().position(|&b| b == 0) {
        val.truncate(p);
    }
}

/// `TagTableKeys($table)`: the tag IDs of a table (directives skipped), in
/// `sort keys` order.
pub fn tag_table_keys(table: &Scalar) -> Vec<Vec<u8>> {
    hkeys(table)
        .into_iter()
        .filter(|k| !is_special_tag(k))
        .collect()
}

/// `GetTagTable($tableName)`: the table, set up on first use; `None` where
/// Perl returns undef without a warning.
pub fn get_tag_table(table_name: &[u8]) -> Result<Option<Scalar>, PerlError> {
    if let Some(t) = PACKAGES.with(|p| p.borrow().all_tables.get(table_name).cloned()) {
        return Ok(Some(t));
    }
    let name = std::str::from_utf8(table_name)
        .map_err(|_| PerlError::Unsupported("non-ASCII table name".into()))?
        .to_owned();
    // try to load module for this table
    // (the extracted data holds every table as Perl has it after loading
    //  the module, so a table is "there" only once its module has run,
    //  or when ExifTool.pm itself defines it)
    let module = name.rsplit_once("::").map(|(m, _)| m.to_owned());
    let defined = DEFINED_IN_EXIFTOOL_PM.contains(&name.as_str())
        || module.as_deref().is_some_and(module_loaded);
    let mut table = if defined {
        package_var(&format!("%{name}"))?
    } else {
        Scalar::Undef
    };
    if !hnonempty(&table) {
        if let Some(module) = &module {
            require_module(module)?;
            table = package_var(&format!("%{name}"))?;
        }
        if !hnonempty(&table) {
            // %$tableName or warn("Can't find table $tableName\n"), return undef;
            return unsupported(format!("Can't find table {name} (a warning on stderr)"));
        }
    }
    match hget(&table, b"INIT_TABLE") {
        Scalar::Undef => {}
        Scalar::CodeRef(sub) if &*sub == "Image::ExifTool::XMP::Init_crd" => {
            crate::xmp::init_crd(&table)?;
        }
        other => return unsupported(format!("INIT_TABLE {other:?}")),
    }
    hset(&table, b"TABLE_NAME", s(&name));
    let short = name.strip_prefix("Image::ExifTool::").unwrap_or(&name);
    hset(&table, b"SHORT_NAME", s(short));
    // set default group 0 and 1 from module name unless already specified
    let mut default_groups = hget(&table, b"GROUPS");
    if !default_groups.is_true() {
        default_groups = Scalar::new_hash(PerlHash::new());
        hset(&table, b"GROUPS", default_groups.clone());
    }
    if !(hget(&default_groups, b"0").is_true() && hget(&default_groups, b"1").is_true()) {
        // if ($tableName =~ /Image::.*?::([^:]*)/)
        let group = name.find("Image::").and_then(|i| {
            let rest = &name[i + 7..];
            let j = rest.find("::")?;
            let after = &rest[j + 2..];
            Some(after.split(':').next().unwrap_or("").to_owned())
        });
        let g = group.unwrap_or_else(|| name.clone());
        for f in [&b"0"[..], b"1"] {
            if !hget(&default_groups, f).is_true() {
                hset(&default_groups, f, s(&g));
            }
        }
    }
    if !hget(&default_groups, b"2").is_true() {
        hset(&default_groups, b"2", s("Other"));
    }
    if hget(&default_groups, b"0").to_bytes().as_ref() == b"XMP"
        || hget(&table, b"NAMESPACE").is_true()
    {
        // initialize some XMP table defaults
        require_module("Image::ExifTool::XMP")?;
        // register all table namespaces
        crate::xmp::register_namespace(&table)?;
        // set default write/check procs
        for (key, sub) in [
            (&b"WRITE_PROC"[..], "Image::ExifTool::XMP::WriteXMP"),
            (b"CHECK_PROC", "Image::ExifTool::XMP::CheckXMP"),
            (b"LANG_INFO", "Image::ExifTool::XMP::GetLangInfo"),
        ] {
            if !hget(&table, key).is_true() {
                hset(&table, key, Scalar::CodeRef(sub.into()));
            }
        }
    }
    // generate a tag prefix for unknown tags if necessary
    if !hget(&table, b"TAG_PREFIX").is_defined() {
        let prefix = tag_prefix(&name);
        hset(&table, b"TAG_PREFIX", s(&prefix));
    }
    // set up the new table
    setup_tag_table(&table)?;
    // (no UserDefined tags: no config file is loaded)
    PACKAGES.with(|p| {
        let mut p = p.borrow_mut();
        p.table_order.push(table_name.to_vec());
        p.all_tables.insert(table_name.to_vec(), table.clone());
    });
    Ok(Some(table))
}

/// `$table eq \%Package::Table`: whether a table reference is that table.
pub fn same_table(table: &Scalar, name: &[u8]) -> bool {
    let name = String::from_utf8_lossy(name);
    package_var(&format!("%{name}")).is_ok_and(|t| same_ref(table, &t))
}

/// Tables that ExifTool.pm defines, so they exist before any module loads.
const DEFINED_IN_EXIFTOOL_PM: &[&str] = &[
    "Image::ExifTool::JPEG::SOF",
    "Image::ExifTool::JFIF::Main",
    "Image::ExifTool::JFIF::Extension",
    "Image::ExifTool::Extra",
    "Image::ExifTool::UserParam",
    "Image::ExifTool::Composite",
];

/// Whether a module's body has run (`%INC`).
fn module_loaded(module: &str) -> bool {
    module == "Image::ExifTool" || PACKAGES.with(|p| p.borrow().loaded.iter().any(|m| m == module))
}

/// GetTagTable's TAG_PREFIX: `/Image::.*?::(.*)::Main/` or
/// `/Image::.*?::(.*)/`, with `::` turned into `_`; else the table name.
fn tag_prefix(name: &str) -> String {
    let captured = name.find("Image::").and_then(|i| {
        let rest = &name[i + 7..];
        let j = rest.find("::")?;
        let after = &rest[j + 2..];
        // (.*)::Main — greedy, so the last "::Main"
        Some(match after.rfind("::Main") {
            Some(k) => after[..k].to_owned(),
            None => after.to_owned(),
        })
    });
    match captured {
        Some(c) => c.replace("::", "_"),
        None => name.to_owned(),
    }
}

/// `require Module`: run a module's body until it loads without error:
/// the modules it `use`s first, then the calls its body makes
/// (AddCompositeTags).
pub fn require_module(module: &str) -> Result<(), PerlError> {
    let done = PACKAGES.with(|p| {
        let mut p = p.borrow_mut();
        if p.loaded.iter().any(|m| m == module) {
            true
        } else {
            p.loaded.push(module.to_owned());
            false
        }
    });
    if done {
        return Ok(());
    }
    // (a module whose load failed is not left marked as loaded)
    let result = load_module(module);
    if result.is_err() {
        PACKAGES.with(|p| p.borrow_mut().loaded.retain(|m| m != module));
    }
    result
}

/// The body of `require_module` after the module is marked as loaded.
fn load_module(module: &str) -> Result<(), PerlError> {
    // the `use` lines at the top of each module, in order
    let uses: &[&str] = match module {
        "Image::ExifTool" => &[],
        "Image::ExifTool::Exif" => &["Image::ExifTool::MakerNotes"],
        "Image::ExifTool::MakerNotes" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::GPS" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Unknown" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Canon" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::CanonCustom" => &["Image::ExifTool::Canon", "Image::ExifTool::Exif"],
        "Image::ExifTool::CanonRaw" => &["Image::ExifTool::Exif", "Image::ExifTool::Canon"],
        "Image::ExifTool::NikonCustom" | "Image::ExifTool::NikonSettings" => &[],
        "Image::ExifTool::Nikon" => &[
            "Image::ExifTool::NikonCustom",
            "Image::ExifTool::Exif",
            "Image::ExifTool::GPS",
            "Image::ExifTool::XMP",
        ],
        "Image::ExifTool::JPEG" | "Image::ExifTool::JFIF" | "Image::ExifTool::Shortcuts" => &[],
        "Image::ExifTool::BMP" | "Image::ExifTool::GIF" | "Image::ExifTool::PNG" => &[],
        "Image::ExifTool::XMP" => &["Image::ExifTool::Exif", "Image::ExifTool::GPS"],
        "Image::ExifTool::Photoshop" | "Image::ExifTool::IPTC" | "Image::ExifTool::ICC_Profile" => {
            &[]
        }
        "Image::ExifTool::MPF" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::PrintIM" | "Image::ExifTool::APP12" => &[],
        "Image::ExifTool::PLIST" => &["Image::ExifTool::XMP", "Image::ExifTool::GPS"],
        "Image::ExifTool::Scalado" => &["Image::ExifTool::PLIST"],
        "Image::ExifTool::PhotoMechanic" => &[
            "Image::ExifTool::Exif",
            "Image::ExifTool::IPTC",
            "Image::ExifTool::XMP",
        ],
        "Image::ExifTool::QuickTime" => &["Image::ExifTool::Exif", "Image::ExifTool::GPS"],
        "Image::ExifTool::Font" => &["Image::ExifTool::XMP"],
        "Image::ExifTool::Minolta" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::MinoltaRaw" => &["Image::ExifTool::Minolta"],
        "Image::ExifTool::Sony" => &["Image::ExifTool::Exif", "Image::ExifTool::Minolta"],
        "Image::ExifTool::Microsoft" => &["Image::ExifTool::XMP"],
        "Image::ExifTool::SonyIDC" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::NikonCapture" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Olympus" => &["Image::ExifTool::Exif", "Image::ExifTool::APP12"],
        "Image::ExifTool::FLIR" => &["Image::ExifTool::Exif", "Image::ExifTool::GPS"],
        "Image::ExifTool::FujiFilm" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Panasonic" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::PanasonicRaw" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::RIFF" => &[],
        "Image::ExifTool::ASF" => &["Image::ExifTool::Exif", "Image::ExifTool::RIFF"],
        "Image::ExifTool::FlashPix" => &[
            "Image::ExifTool::Exif",
            "Image::ExifTool::ASF",
            "Image::ExifTool::Microsoft",
        ],
        "Image::ExifTool::GE" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::HP" | "Image::ExifTool::InfiRay" => &[],
        "Image::ExifTool::AFCP" | "Image::ExifTool::FotoStation" => &[],
        "Image::ExifTool::CanonVRD" => &["Image::ExifTool::Canon"],
        "Image::ExifTool::Kodak" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::JVC" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Sanyo" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Ricoh" => &["Image::ExifTool::Exif", "Image::ExifTool::GPS"],
        "Image::ExifTool::Casio" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Sigma" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::SigmaRaw" => &["Image::ExifTool::Sigma"],
        "Image::ExifTool::Pentax" => &[
            "Image::ExifTool::Exif",
            "Image::ExifTool::GPS",
            "Image::ExifTool::HP",
        ],
        "Image::ExifTool::Apple" => &["Image::ExifTool::Exif", "Image::ExifTool::PLIST"],
        "Image::ExifTool::Motorola" => &["Image::ExifTool::Exif"],
        "Image::ExifTool::Google" => &["Image::ExifTool::XMP"],
        "Image::ExifTool::MWG" => &["Image::ExifTool::Exif", "Image::ExifTool::XMP"],
        "Image::ExifTool::Protobuf" => &[],
        "Image::ExifTool::DJI" => &[
            "Image::ExifTool::Exif",
            "Image::ExifTool::XMP",
            "Image::ExifTool::GPS",
            "Image::ExifTool::Protobuf",
        ],
        "Image::ExifTool::Charset" | "Image::ExifTool::Import" | "Image::ExifTool::Jpeg2000" => &[],
        "Image::ExifTool::GeoTiff" | "Image::ExifTool::Qualcomm" => &[],
        "Image::ExifTool::PLUS" => &["Image::ExifTool::XMP"],
        "Image::ExifTool::GoPro" => &["Image::ExifTool::QuickTime"],
        "Image::ExifTool::DNG" => &[
            "Image::ExifTool::Exif",
            "Image::ExifTool::MakerNotes",
            "Image::ExifTool::CanonRaw",
        ],
        "Image::ExifTool::APE" | "Image::ExifTool::ISO" => &[],
        "Image::ExifTool::ID3" | "Image::ExifTool::MPEG" => &[],
        "Image::ExifTool::M2TS" => &[],
        "Image::ExifTool::H264" => &["Image::ExifTool::Exif", "Image::ExifTool::GPS"],
        "Image::ExifTool::Matroska" => &[],
        "Image::ExifTool::JSON" => &["Image::ExifTool::Import"],
        "Image::ExifTool::CBOR" => &["Image::ExifTool::JSON"],
        "Image::ExifTool::Samsung" => &["Image::ExifTool::Exif", "Image::ExifTool::JSON"],
        other => return unsupported(format!("module {other}")),
    };
    for used in uses {
        require_module(used)?;
    }
    let calls = crate::tables::load_time_calls(module)
        .map_err(|e| PerlError::Unsupported(format!("package {} is not embedded", e.package)))?;
    for call in calls {
        match call.sub.as_str() {
            "Image::ExifTool::AddCompositeTags" => {
                let arg = call.args[0].to_str().expect("module name").to_owned();
                add_composite_tags(&arg)?;
            }
            other => return unsupported(format!("load-time call to {other}")),
        }
    }
    Ok(())
}

/// The sub of a PROCESS_PROC or ProcessProc, called with
/// `($self, $dirInfo, $tagTablePtr)`.
pub fn call_process_proc(
    et: &mut ExifTool,
    proc_: &str,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    match proc_ {
        "Image::ExifTool::Exif::ProcessExif" => crate::exif::process_exif(et, dir_info, table),
        "Image::ExifTool::XMP::ProcessXMP" => crate::xmp::process_xmp(et, dir_info, Some(table)),
        "Image::ExifTool::XMP::ProcessGSpherical" => {
            crate::writexmp::process_gspherical(et, dir_info, table)
        }
        "Image::ExifTool::ProcessBinaryData" => process_binary_data(et, dir_info, table),
        "Image::ExifTool::ProcessTIFF" => process_tiff(et, dir_info, Some(table)),
        "Image::ExifTool::CanonRaw::ProcessCanonRaw" => {
            crate::canonraw::process_canon_raw(et, dir_info, table)
        }
        "Image::ExifTool::CanonVRD::ProcessCanonVRD" => {
            crate::canonvrd::process_canon_vrd(et, &mut None, dir_info)
        }
        "Image::ExifTool::CanonVRD::ProcessDR4" => {
            crate::canonvrd::process_dr4(et, dir_info, Some(table))
        }
        "Image::ExifTool::CanonVRD::ProcessEditData" => {
            crate::canonvrd::process_edit_data(et, dir_info, table)
        }
        "Image::ExifTool::CanonVRD::ProcessIHL" => {
            crate::canonvrd::process_ihl(et, dir_info, table)
        }
        "Image::ExifTool::MakerNotes::ProcessCanon" => {
            crate::makernotes::process_canon(et, dir_info, table)
        }
        "Image::ExifTool::MakerNotes::ProcessUnknown" => {
            crate::makernotes::process_unknown(et, dir_info, table)
        }
        "Image::ExifTool::MakerNotes::ProcessUnknownOrPreview" => {
            crate::makernotes::process_unknown_or_preview(et, dir_info, table)
        }
        "Image::ExifTool::MakerNotes::ProcessGE2" => {
            crate::makernotes::process_ge2(et, dir_info, table)
        }
        "Image::ExifTool::MakerNotes::ProcessKodakPatch" => {
            crate::makernotes::process_kodak_patch(et, dir_info, table)
        }
        "Image::ExifTool::Kodak::ProcessKodakIFD" => {
            crate::kodak::process_kodak_ifd(et, dir_info, table)
        }
        "Image::ExifTool::Kodak::ProcessKodakText" => {
            crate::kodak::process_kodak_text(et, dir_info, table)
        }
        "Image::ExifTool::DJI::ProcessDJIInfo" => crate::dji::process_dji_info(et, dir_info, table),
        "Image::ExifTool::JVC::ProcessJVCText" => crate::jvc::process_jvc_text(et, dir_info, table),
        "Image::ExifTool::Ricoh::ProcessRicohText" => {
            crate::ricoh::process_ricoh_text(et, dir_info, table)
        }
        "Image::ExifTool::Ricoh::ProcessRicohRMETA" => {
            crate::ricoh::process_ricoh_rmeta(et, dir_info, table)
        }
        "Image::ExifTool::MakerNotes::FixLeicaBase" => {
            crate::makernotes::fix_leica_base(et, dir_info, Some(table))
        }
        "Image::ExifTool::PanasonicRaw::ProcessJpgFromRaw" => {
            crate::panasonicraw::process_jpg_from_raw(et, dir_info)
        }
        "Image::ExifTool::PanasonicRaw::ProcessDistortionInfo" => {
            crate::panasonicraw::process_distortion_info(et, dir_info, table)
        }
        "Image::ExifTool::FLIR::ProcessFLIR" => {
            crate::flir::process_flir(et, dir_info, Some(table))
        }
        "Image::ExifTool::FLIR::ProcessFLIRText" => {
            crate::flir::process_flir_text(et, dir_info, table)
        }
        "Image::ExifTool::FLIR::ProcessMeasInfo" => {
            crate::flir::process_meas_info(et, dir_info, table)
        }
        "Image::ExifTool::Qualcomm::ProcessQualcomm" => {
            crate::qualcomm::process_qualcomm(et, dir_info, table)
        }
        "Image::ExifTool::Qualcomm::ProcessDualCamera" => {
            crate::qualcomm::process_dual_camera(et, dir_info, table)
        }
        "Image::ExifTool::GoPro::ProcessGoPro" => crate::gopro::process_gopro(et, dir_info, table),
        "Image::ExifTool::DNG::ProcessOriginalRaw" => {
            crate::dng::process_original_raw(et, dir_info, table)
        }
        "Image::ExifTool::DNG::ProcessAdobeData" => {
            crate::dng::process_adobe_data(et, dir_info, table)
        }
        "Image::ExifTool::DNG::ProcessAdobeCRW" => {
            crate::dng::process_adobe_crw(et, dir_info, table)
        }
        "Image::ExifTool::DNG::ProcessAdobeMRW" => crate::dng::process_adobe_mrw(et, dir_info),
        "Image::ExifTool::DNG::ProcessAdobeRAF" => {
            crate::dng::process_adobe_raf(et, dir_info, table)
        }
        "Image::ExifTool::DNG::ProcessAdobeSR2" => {
            crate::dng::process_adobe_sr2(et, dir_info, table)
        }
        "Image::ExifTool::DNG::ProcessAdobeIFD" => {
            crate::dng::process_adobe_ifd(et, dir_info, table)
        }
        "Image::ExifTool::DNG::ProcessAdobeMakN" => {
            crate::dng::process_adobe_makn(et, dir_info, table)
        }
        "Image::ExifTool::ASF::ProcessContentDescription" => {
            crate::asf::process_content_description(et, dir_info, table)
        }
        "Image::ExifTool::ASF::ProcessContentBranding" => {
            crate::asf::process_content_branding(et, dir_info, table)
        }
        "Image::ExifTool::ASF::ProcessExtendedContentDescription" => {
            crate::asf::process_extended_content_description(et, dir_info, table)
        }
        "Image::ExifTool::ASF::ProcessMetadata" => {
            crate::asf::process_metadata(et, dir_info, table)
        }
        "Image::ExifTool::ASF::ProcessPicture" => crate::asf::process_picture(et, dir_info, table),
        "Image::ExifTool::ASF::ProcessCodecList" => {
            crate::asf::process_codec_list(et, dir_info, table)
        }
        "Image::ExifTool::FlashPix::ProcessFPXR" => {
            crate::flashpix::process_fpxr(et, dir_info, table)
        }
        "Image::ExifTool::FlashPix::ProcessProperties" => {
            crate::flashpix::process_properties(et, dir_info, table)
        }
        "Image::ExifTool::Samsung::ProcessSamsungIFD" => {
            crate::samsung::process_samsung_ifd(et, dir_info, table)
        }
        // (called with DataPt, for the `sefd` atom of a movie)
        "Image::ExifTool::Samsung::ProcessSamsung" => {
            let data_pt = dir_info.data_pt.clone().expect("DataPt");
            let mut data = Some(RandomAccess::from_data_pt(data_pt));
            crate::samsung::process_samsung(et, &mut data, dir_info)
        }
        "Image::ExifTool::FujiFilm::ProcessFaceRec" => {
            crate::fujifilm::process_face_rec(et, dir_info, table)
        }
        "Image::ExifTool::FujiFilm::ProcessFujiDir" => {
            crate::fujifilm::process_fuji_dir(et, dir_info, table)
        }
        "Image::ExifTool::HP::ProcessTDHD" => crate::hp::process_tdhd(et, dir_info, table),
        "Image::ExifTool::HP::ProcessHP" => crate::hp::process_hp(et, dir_info, table),
        "Image::ExifTool::PLIST::ProcessPLIST" => {
            crate::plist::process_plist(et, dir_info, Some(table))
        }
        "Image::ExifTool::PNG::ProcessPNG_Compressed" => {
            crate::png::process_png_compressed(et, dir_info, table)
        }
        "Image::ExifTool::PNG::ProcessPNG_eXIf" => crate::png::process_png_exif(et, dir_info),
        "Image::ExifTool::PNG::ProcessPNG_iTXt" => {
            crate::png::process_png_itxt(et, dir_info, table)
        }
        "Image::ExifTool::PNG::ProcessPNG_tEXt" => {
            crate::png::process_png_text(et, dir_info, table)
        }
        "Image::ExifTool::PNG::ProcessProfile" => crate::png::process_profile(et, dir_info, table),
        "Image::ExifTool::RIFF::ProcessChunks" => crate::riff::process_chunks(et, dir_info, table),
        "Image::ExifTool::RIFF::ProcessStreamData" => {
            crate::riff::process_stream_data(et, dir_info, table)
        }
        "Image::ExifTool::PLIST::ProcessBinaryPLIST" => {
            crate::plist::process_binary_plist(et, dir_info, Some(table))
        }
        "Image::ExifTool::CanonCustom::ProcessCanonCustom" => {
            crate::canoncustom::process_canon_custom(et, dir_info, table)
        }
        "Image::ExifTool::CanonCustom::ProcessCanonCustom2" => {
            crate::canoncustom::process_canon_custom2(et, dir_info, table)
        }
        "Image::ExifTool::Canon::ProcessCMT3" => crate::canon::process_cmt3(et, dir_info, table),
        "Image::ExifTool::Canon::ProcessExifInfo" => {
            crate::canon::process_exif_info(et, dir_info, table)
        }
        "Image::ExifTool::Canon::ProcessCTMD" => crate::canon::process_ctmd(et, dir_info, table),
        "Image::ExifTool::Canon::ProcessFilters" => {
            crate::canon::process_filters(et, dir_info, table)
        }
        "Image::ExifTool::Canon::ProcessSerialData" => {
            crate::canon::process_serial_data(et, dir_info, table)
        }
        "Image::ExifTool::Photoshop::ProcessPhotoshop" => {
            crate::photoshop::process_photoshop(et, dir_info, table)
        }
        "Image::ExifTool::IPTC::ProcessIPTC" => crate::iptc::process_iptc(et, dir_info, table),
        "Image::ExifTool::MPF::ProcessMPImageList" => {
            crate::mpf::process_mp_image_list(et, dir_info, table)
        }
        "Image::ExifTool::PrintIM::ProcessPrintIM" => {
            crate::printim::process_print_im(et, dir_info, table)
        }
        "Image::ExifTool::APP12::ProcessAPP12" => crate::app12::process_app12(et, dir_info, table),
        "Image::ExifTool::APP12::ProcessDucky" => crate::app12::process_ducky(et, dir_info, table),
        "Image::ExifTool::JPEG::ProcessOcad" => crate::jpeg::process_ocad(et, dir_info, table),
        "Image::ExifTool::JPEG::ProcessJPEG_HDR" => {
            crate::jpeg::process_jpeg_hdr(et, dir_info, table)
        }
        "Image::ExifTool::Scalado::ProcessScalado" => {
            crate::scalado::process_scalado(et, dir_info, table)
        }
        "Image::ExifTool::Nikon::ProcessNikon" => crate::nikon::process_nikon(et, dir_info, table),
        "Image::ExifTool::Nikon::ProcessNikonEncrypted" => {
            crate::nikon::process_nikon_encrypted(et, dir_info, table)
        }
        "Image::ExifTool::Nikon::ProcessNikonCaptureOffsets" => {
            crate::nikon::process_nikon_capture_offsets(et, dir_info, table)
        }
        "Image::ExifTool::NikonCapture::ProcessNikonCapture" => {
            crate::nikoncapture::process_nikon_capture(et, dir_info, table)
        }
        "Image::ExifTool::NikonSettings::ProcessNikonSettings" => {
            crate::nikonsettings::process_nikon_settings(et, dir_info, table)
        }
        "Image::ExifTool::ICC_Profile::ProcessICC_Profile" => {
            crate::icc_profile::process_icc_profile(et, dir_info, table)
        }
        "Image::ExifTool::ICC_Profile::ProcessMetadata" => {
            crate::icc_profile::process_metadata(et, dir_info, table)
        }
        "Image::ExifTool::SigmaRaw::ProcessX3FHeader" => {
            crate::sigmaraw::process_x3f_header(et, dir_info, table)
        }
        "Image::ExifTool::SigmaRaw::ProcessX3FProperties" => {
            crate::sigmaraw::process_x3f_properties(et, dir_info, table)
        }
        "Image::ExifTool::SigmaRaw::ProcessX3FDirectory" => {
            crate::sigmaraw::process_x3f_directory(et, dir_info, table)
        }
        "Image::ExifTool::Sony::ProcessEnciphered" => {
            crate::sony::process_enciphered(et, dir_info, table)
        }
        "Image::ExifTool::Sony::ProcessMoreInfo" => {
            crate::sony::process_more_info(et, dir_info, table)
        }
        "Image::ExifTool::QuickTime::ProcessMOV" => {
            crate::quicktime::process_mov(et, dir_info, Some(table))
        }
        "Image::ExifTool::QuickTime::ProcessSampleDesc" => {
            crate::quicktime::process_sample_desc(et, dir_info, table)
        }
        "Image::ExifTool::QuickTime::ProcessKeys" => {
            crate::item_list::process_keys(et, dir_info, table)
        }
        "Image::ExifTool::QuickTime::ProcessMetaKeys" => crate::quicktime::process_meta_keys(et),
        "Image::ExifTool::QuickTime::ProcessEncodingParams" => {
            crate::quicktime::process_encoding_params(et, dir_info, table)
        }
        "Image::ExifTool::QuickTime::ProcessMetaData" => {
            crate::quicktime::process_meta_data(et, dir_info, table)
        }
        "Image::ExifTool::QuickTime::ProcessHybrid" => {
            crate::quicktime::process_hybrid(et, dir_info, table)
        }
        "Image::ExifTool::Jpeg2000::ProcessJpeg2000Box" => {
            crate::jpeg2000::process_jpeg2000_box(et, dir_info, table)
        }
        "Image::ExifTool::Jpeg2000::ProcessJUMB" => {
            crate::jpeg2000::process_jumb(et, dir_info, table)
        }
        "Image::ExifTool::Jpeg2000::ProcessJUMD" => {
            crate::jpeg2000::process_jumd(et, dir_info, table)
        }
        "Image::ExifTool::CBOR::ProcessCBOR" => crate::cbor::process_cbor(et, dir_info, table),
        "Image::ExifTool::JSON::ProcessJSON" => crate::jsonpm::process_json(et, dir_info, table),
        "Image::ExifTool::MinoltaRaw::ProcessMRW" => crate::minoltaraw::process_mrw(et, dir_info),
        "Image::ExifTool::Sony::ProcessSR2" => crate::sony::process_sr2(et, dir_info, table),
        "Image::ExifTool::Sony::ProcessSonyPIC" => {
            crate::sony::process_sony_pic(et, dir_info, table)
        }
        "Image::ExifTool::Google::ProcessHDRP" => crate::google::process_hdrp(et, dir_info, table),
        other => unsupported(format!("process proc {other}")),
    }
}

/// `ProcessDirectory($self, \%dirInfo, $tagTablePtr, $proc)`
pub fn process_directory(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
    proc_: Option<&Scalar>,
) -> Result<i64, PerlError> {
    if et.dir_depth >= 99 {
        // (at the 100th call that is running, "Deep recursion on subroutine")
        return unsupported("deep recursion in directories (a Perl warning)");
    }
    // use default proc from tag table or EXIF proc as fallback if no proc specified
    let proc_ = match proc_.filter(|p| p.is_true()) {
        Some(p) => p.clone(),
        None => {
            let p = hget(table, b"PROCESS_PROC");
            if p.is_true() {
                p
            } else {
                Scalar::CodeRef("Image::ExifTool::Exif::ProcessExif".into())
            }
        }
    };
    let proc_name = match &proc_ {
        Scalar::CodeRef(name) => name.to_string(),
        Scalar::Str(name) => String::from_utf8_lossy(name).into_owned(),
        _ => return unsupported("PROCESS_PROC is not a sub or its name"),
    };
    // set directory name from default group0 name if not done already
    let dir_name = match dir_info
        .dir_name
        .clone()
        .filter(|n| !n.is_empty() && n != b"0")
    {
        Some(n) => n,
        None => {
            let groups = hget(table, b"GROUPS");
            let mut n = hget(&groups, b"0").to_bytes().into_owned();
            // $dirName = $$tagTablePtr{GROUPS}{1} if $dirName =~ /^APP\d+$/;
            if n.starts_with(b"APP") && n.len() > 3 && n[3..].iter().all(u8::is_ascii_digit) {
                n = hget(&groups, b"1").to_bytes().into_owned();
            }
            dir_info.dir_name = Some(n.clone());
            n
        }
    };
    // guard against cyclical recursion into the same directory
    if let (Some(start), Some(pos)) = (dir_info.dir_start, dir_info.data_pos) {
        if dir_info.dir_len.is_none_or(|l| l != 0) {
            let addr = start + pos + dir_info.base.unwrap_or(0) + et.member(b"BASE").to_iv();
            let processed = et.member_hash(b"PROCESSED");
            let key = addr.to_string().into_bytes();
            let prev = hget(&processed, &key);
            if prev.is_true() && !dir_info.not_dup {
                let mut msg = dir_name.clone();
                msg.extend_from_slice(b" pointer references previous ");
                msg.extend_from_slice(&prev.to_bytes());
                msg.extend_from_slice(b" directory");
                warn(et, &msg, 0)?;
                if !(dir_name == b"GPS" && prev.to_bytes().as_ref() == b"InteropIFD") {
                    return Ok(0);
                }
            }
            let vars = hget(table, b"VARS");
            if !(vars.is_true() && hget(&vars, b"ALLOW_REPROCESS").is_true()) {
                hset(&processed, &key, Scalar::Str(dir_name.clone()));
            }
        }
    }
    let old_order = (et.byte_order, et.byte_order_set);
    let save: Vec<Scalar> = [&b"INDENT"[..], b"DIR_NAME", b"Compression", b"SubfileType"]
        .iter()
        .map(|k| et.member(k))
        .collect();
    et.set_member(b"LIST_TAGS", Scalar::new_hash(PerlHash::new()));
    let indent = et.member(b"INDENT").concat(&s("| "));
    et.set_member(b"INDENT", indent);
    et.set_member(b"DIR_NAME", Scalar::Str(dir_name.clone()));
    apush(&et.member(b"PATH"), Scalar::Str(dir_name.clone()));
    hset(&et.member_hash(b"FOUND_DIR"), &dir_name, Scalar::Int(1));

    // process the directory
    et.dir_depth += 1;
    let rtn = call_process_proc(et, &proc_name, dir_info, table);
    et.dir_depth -= 1;
    let rtn = rtn?;

    if let Scalar::ArrayRef(items) = &et.member(b"PATH") {
        items.borrow_mut().pop();
    }
    for (k, v) in [&b"INDENT"[..], b"DIR_NAME", b"Compression", b"SubfileType"]
        .iter()
        .zip(save)
    {
        et.set_member(k, v);
    }
    (et.byte_order, et.byte_order_set) = old_order;
    Ok(rtn)
}

/// `MetadataPath($self)`: the directory path, joined with '-'.
pub fn metadata_path(et: &ExifTool) -> Vec<u8> {
    let parts: Vec<Vec<u8>> = aitems(&et.member(b"PATH"))
        .iter()
        .map(|p| p.to_bytes().into_owned())
        .collect();
    parts.join(&b'-')
}

/// `GetFileExtension($filename)`: the upper-case extension (`TIF` as
/// `TIFF`), or `None`.
pub fn get_file_extension(filename: &[u8]) -> Option<Vec<u8>> {
    // $filename =~ /^.*\.([^.]+)$/s
    let dot = filename.iter().rposition(|&b| b == b'.')?;
    // ([^.]+ also takes a final newline)
    let mut ext = filename[dot + 1..].to_vec();
    if ext.is_empty() {
        return None;
    }
    ext.make_ascii_uppercase();
    if ext == b"TIF" {
        ext = b"TIFF".to_vec();
    }
    Some(ext)
}

/// `GetTagInfoList($tagTablePtr, $tagID)`: the tag information hashes for
/// an ID, turning a bare name into `{ Name => $name }` in the table.
pub fn get_tag_info_list(table: &Scalar, tag_id: &[u8]) -> Result<Vec<Scalar>, PerlError> {
    let tag_info = hget(table, tag_id);
    if is_special_tag(tag_id) {
        return unsupported("tag ID conflicts with an internal ExifTool variable (warning)");
    }
    Ok(match &tag_info {
        Scalar::HashRef(_) => vec![tag_info],
        Scalar::ArrayRef(items) => items.borrow().clone(),
        v if v.is_true() => {
            let mut h = PerlHash::new();
            h.insert(b"Name".to_vec(), v.clone());
            let info = Scalar::new_hash(h);
            hset(table, tag_id, info.clone());
            vec![info]
        }
        _ => Vec::new(),
    })
}

/// What GetTagInfo returns: a tag information hash, undef, or `''` (a
/// Condition needs `$valPt` and none was given).
#[derive(Clone, Debug)]
pub enum Found {
    Info(Scalar),
    None,
    NeedValue,
}

impl Found {
    pub fn info(&self) -> Option<&Scalar> {
        match self {
            Found::Info(i) => Some(i),
            _ => None,
        }
    }
}

/// `GetTagInfo($self, $tagTablePtr, $tagID, $valPt, $format, $count)`
pub fn get_tag_info(
    et: &mut ExifTool,
    table: &Scalar,
    tag_id: &[u8],
    cond_args: Option<(Scalar, Scalar, Scalar)>,
) -> Result<Found, PerlError> {
    let info_array = get_tag_info_list(table, tag_id)?;
    let options = et.member(b"OPTIONS");
    let (val_pt, format, count) = cond_args.unwrap_or_default();
    for tag_info in &info_array {
        let condition = hget(tag_info, b"Condition");
        if condition.is_true() {
            let text = condition.to_bytes().into_owned();
            // return '' if $condition =~ /\$(valPt|format|count)\b/ and not defined $valPt;
            if mentions_value_vars(&text) && !val_pt.is_defined() {
                return Ok(Found::NeedValue);
            }
            et.eval_warning = None;
            let done = eval_string(
                et,
                EvalSite::Condition,
                &text,
                Vars::Condition {
                    val_pt: val_pt.clone(),
                    format: format.clone(),
                    count: count.clone(),
                },
            )?;
            let ok = match &done.result {
                Ok(v) => v.is_true(),
                Err(die) => {
                    et.eval_warning = Some(die.clone().into_bytes());
                    false
                }
            };
            if !ok {
                if et.eval_warning.is_some() {
                    let mut msg = b"Condition ".to_vec();
                    msg.extend_from_slice(&hget(tag_info, b"Name").to_bytes());
                    msg.extend_from_slice(b": ");
                    msg.extend_from_slice(&clean_warning(et, None).unwrap_or_default());
                    warn(et, &msg, 0)?;
                }
                continue;
            }
        }
        // don't return Unknown tags unless that option is set or we are writing
        if hget(tag_info, b"Unknown").is_true()
            && !hget(&options, b"Unknown").is_true()
            && (!et.member(b"IsWriting").is_true() || hget(tag_info, b"AddedUnknown").is_true())
            && !(hget(&options, b"Verbose").is_true()
                || et.member(b"HTML_DUMP").is_true()
                || (hget(&options, b"Validate").is_true()
                    && !hget(tag_info, b"AddedUnknown").is_true()))
        {
            return Ok(Found::None);
        }
        return Ok(Found::Info(tag_info.clone()));
    }
    // generate information for unknown tags (numerical only) if required
    if (hget(&options, b"Unknown").is_true()
        || hget(&options, b"Verbose").is_true()
        || et.member(b"HTML_DUMP").is_true())
        && is_digits(tag_id)
        && !et.member(b"NO_UNKNOWN").is_true()
    {
        return unsupported("unknown tags (Unknown option)");
    }
    Ok(Found::None)
}

/// `/\$(valPt|format|count)\b/`
fn mentions_value_vars(text: &[u8]) -> bool {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    for (i, _) in text.iter().enumerate().filter(|(_, &b)| b == b'$') {
        for name in [&b"valPt"[..], b"format", b"count"] {
            let end = i + 1 + name.len();
            if text.get(i + 1..end) == Some(name) && !word(text.get(end)) {
                return true;
            }
        }
    }
    false
}

/// `AddTagToTable($tagTablePtr, $tagID, $tagInfo, $noPrefix)`: add a tag
/// information hash to a table (never replacing an entry) and return it.
/// `tag_info` is a hash reference, or a name.
pub fn add_tag_to_table(
    table: &Scalar,
    tag_id: &[u8],
    tag_info: Scalar,
    no_prefix: bool,
) -> Result<Scalar, PerlError> {
    // generate tag info hash if necessary
    let tag_info = match tag_info {
        h @ Scalar::HashRef(_) => h,
        name if name.is_true() => {
            let mut h = PerlHash::new();
            h.insert(b"Name".to_vec(), name);
            Scalar::new_hash(h)
        }
        _ => Scalar::new_hash(PerlHash::new()),
    };
    // define necessary entries in information hash
    let table_groups = hget(table, b"GROUPS");
    let groups = hget(&tag_info, b"Groups");
    if groups.is_true() {
        // fill in default groups from table GROUPS
        for family in hkeys(&table_groups) {
            if hget(&groups, &family).is_true() {
                continue;
            }
            hset(&groups, &family, hget(&table_groups, &family));
        }
    } else {
        let copy: PerlHash = hkeys(&table_groups)
            .into_iter()
            .map(|k| {
                let v = hget(&table_groups, &k);
                (k, v)
            })
            .collect();
        hset(&tag_info, b"Groups", Scalar::new_hash(copy));
    }
    if hget(&tag_info, b"Flags").is_true() {
        expand_flags(&tag_info);
    }
    hset(&tag_info, b"GotGroups", Scalar::Int(1));
    hset(&tag_info, b"Table", table.clone());
    hset(&tag_info, b"TagID", Scalar::Str(tag_id.to_vec()));
    if !hget(&tag_info, b"Hidden").is_defined() {
        hset(&tag_info, b"Hidden", Scalar::Int(1));
    }
    if hget(table, b"AVOID").is_defined() && !hget(&tag_info, b"Avoid").is_defined() {
        hset(&tag_info, b"Avoid", hget(table, b"AVOID"));
    }

    let given_name = hget(&tag_info, b"Name");
    let name = if given_name.is_defined() {
        given_name.to_bytes().into_owned()
    } else {
        tag_id.to_vec()
    };
    // $name =~ tr/-_a-zA-Z0-9//dc;    # remove illegal characters
    let mut name: Vec<u8> = name
        .into_iter()
        .filter(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        .collect();
    // capitalize first letter
    if let Some(f) = name.first_mut() {
        *f = f.to_ascii_uppercase();
    }
    // add tag-name prefix if specified and tag name not provided
    let prefix = hget(table, b"TAG_PREFIX");
    if !(given_name.is_defined() || no_prefix || !prefix.is_true()) {
        // make description to prevent tagID from getting mangled by MakeDescription()
        let desc = make_description(&prefix.to_bytes(), Some(&name))?;
        hset(&tag_info, b"Description", Scalar::Str(desc));
        let mut prefixed = prefix.to_bytes().into_owned();
        prefixed.push(b'_');
        prefixed.extend_from_slice(&name);
        name = prefixed;
    }
    // tag names must be at least 2 characters long and prefer them to start with a letter
    if name.len() < 2 || regex::find_at(b"^[A-Z]", "i", &name, 0)?.is_none() {
        let mut t = b"Tag".to_vec();
        t.extend_from_slice(&name);
        name = t;
    }
    hset(&tag_info, b"Name", Scalar::Str(name));
    // add tag to table, but never override existing entries (could potentially happen
    // if someone thinks there isn't any tagInfo because a condition wasn't satisfied)
    if !(hget(table, tag_id).is_defined() || is_special_tag(tag_id)) {
        hset(table, tag_id, tag_info.clone());
        // ($purgeFlag is 0: only the exiftool script's undocumented -purge
        //  option, which the engine does not route natively, calls Purge)
    }
    if hget(&tag_info, b"Unknown").is_true() {
        hset(&tag_info, b"AddedUnknown", Scalar::Int(1));
    }
    Ok(tag_info)
}

/// HandleTag's `%parms`.
#[derive(Clone, Default)]
pub struct HandleParms {
    pub index: Option<i64>,
    pub data_pt: Option<DataPt>,
    pub data_pos: Option<i64>,
    pub base: Option<i64>,
    pub start: Option<i64>,
    pub size: Option<i64>,
    pub parent: Option<Vec<u8>>,
    pub tag_info: Option<Scalar>,
    pub process_proc: Option<Scalar>,
    pub raf: bool,
    pub format: Option<Vec<u8>>,
    pub count: Option<Scalar>,
    pub make_tag_info: bool,
}

/// `HandleTag($self, $tagTablePtr, $tag, $val, %parms)`: the tag key, or
/// `None` (undef).
pub fn handle_tag(
    et: &mut ExifTool,
    table: &Scalar,
    tag: &[u8],
    val: Option<Scalar>,
    parms: HandleParms,
) -> Result<Option<Vec<u8>>, PerlError> {
    let verbose = et.option("Verbose");
    if verbose.is_true() {
        return unsupported("Verbose option");
    }
    let pfmt = parms.format.clone();
    let mut val = val;
    let val_pt = val
        .as_ref()
        .map(|v| Scalar::new_scalar_ref(v.clone()))
        .unwrap_or_default();
    let mut tag_info = match &parms.tag_info {
        Some(t) if t.is_true() => Found::Info(t.clone()),
        _ => get_tag_info(
            et,
            table,
            tag,
            Some((
                val_pt,
                pfmt.clone().map_or(Scalar::Undef, Scalar::Str),
                parms.count.clone().unwrap_or_default(),
            )),
        )?,
    };
    let data_pt = parms.data_pt.clone();
    // get binary data for Condition if necessary
    if let (Found::NeedValue, Some(dp)) = (&tag_info, &data_pt) {
        let start = parms.start.unwrap_or(0);
        let len = dp.borrow().len() as i64;
        let mut size = parms.size.unwrap_or(len - start);
        if start + size > len {
            return Ok(None);
        }
        if size > 1024 {
            size = 1024;
        }
        let dat = substr_bytes(&dp.borrow(), start, size);
        tag_info = get_tag_info(
            et,
            table,
            tag,
            Some((
                Scalar::new_scalar_ref(Scalar::Str(dat)),
                pfmt.clone().map_or(Scalar::Undef, Scalar::Str),
                parms.count.clone().unwrap_or_default(),
            )),
        )?;
    }
    let tag_info = match tag_info {
        Found::Info(t) => t,
        _ if parms.make_tag_info => {
            let part = |s: &[u8], m: &perl::Match, n| {
                regex::group(s, m, n)
                    .expect("a group that always matches")
                    .to_vec()
            };
            // underline between acronyms
            let (name, _) = regex::replace_all(b"([A-Z]) ([A-Z][ A-Z])", "", tag, |s, m| {
                Ok([part(s, m, 1), b"_".to_vec(), part(s, m, 2)].concat())
            })?;
            // capitalize words
            let (mut name, _) = regex::replace_all(b"([^A-Za-z])([a-z])", "", &name, |s, m| {
                Ok([part(s, m, 1), part(s, m, 2).to_ascii_uppercase()].concat())
            })?;
            // remove illegal characters: $name =~ tr/-_a-zA-Z0-9//dc;
            name.retain(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
            if name.len() < 2 || name[0] == b'-' || name[0].is_ascii_digit() {
                name = [b"Tag", name.as_slice()].concat();
            }
            let mut info = PerlHash::new();
            info.insert(b"Name".to_vec(), perl::ucfirst(&Scalar::Str(name)));
            add_tag_to_table(table, tag, Scalar::new_hash(info), false)?
        }
        _ => return Ok(None),
    };
    let subdir = hget(&tag_info, b"SubDirectory");
    let mut rational = None;
    // read value if not done already (not necessary for subdir)
    // unless (defined $val or ($subdir and not $$tagInfo{Writable} and not $$tagInfo{RawConv}))
    let have_val = val.is_some()
        || (subdir.is_true()
            && !hget(&tag_info, b"Writable").is_true()
            && !hget(&tag_info, b"RawConv").is_true());
    if !have_val {
        let start = parms.start.unwrap_or(0);
        let d_len = data_pt.as_ref().map_or(-1, |d| d.borrow().len() as i64);
        let size = parms.size.unwrap_or(if d_len > 0 { d_len } else { 0 });
        if start >= 0 && start + size <= d_len {
            let mut format = hget(&tag_info, b"Format");
            if !format.is_true() {
                format = hget(table, b"FORMAT");
            }
            if !format.is_true() {
                if let Some(p) = &pfmt {
                    if format_size(p).is_some_and(|s| s != 0) {
                        format = Scalar::Str(p.clone());
                    }
                }
            }
            let dp = data_pt.as_ref().expect("data").borrow();
            if !format.is_true() {
                val = Some(Scalar::Str(substr_bytes(&dp, start, size)));
            } else {
                let count = hget(&tag_info, b"Count");
                let count = if count.is_defined() {
                    Some(count.to_iv())
                } else {
                    None
                };
                let byte_order = hget(&tag_info, b"ByteOrder");
                let old = (et.byte_order, et.byte_order_set);
                if byte_order.is_true() {
                    set_byte_order(et, &byte_order.to_bytes());
                }
                let (v, r) =
                    read_value(et, &dp, start, &format.to_bytes(), count, Some(size), true)?;
                (et.byte_order, et.byte_order_set) = old;
                val = Some(v);
                rational = r;
            }
            if et.option("SaveBin").is_true() {
                return unsupported("SaveBin option");
            }
        } else {
            let mut msg = b"Error extracting value for ".to_vec();
            msg.extend_from_slice(&hget(&tag_info, b"Name").to_bytes());
            warn(et, &msg, 0)?;
            return Ok(None);
        }
    }
    let mut val = val.unwrap_or_default();
    if subdir.is_true() {
        if hget(&tag_info, b"MakerNotes").is_true() && et.option("FastScan").num_gt(&Scalar::Int(1))
        {
            return Ok(None);
        }
        let mut subdir_start = parms.start;
        let mut subdir_len = parms.size;
        let mut data_pt = data_pt;
        let raw_conv = hget(&tag_info, b"RawConv");
        if raw_conv.is_true() && !hget(&tag_info, b"Writable").is_true() {
            et.eval_warning = None;
            let vars = Vars::RawConv {
                val: val.clone(),
                tag: Scalar::Str(tag.to_vec()),
                tag_info: tag_info.clone(),
                priority: Scalar::Undef,
                grps: Vec::new(),
                val_list: Vec::new(),
            };
            let done = match &raw_conv {
                Scalar::CodeRef(code) => {
                    let d = call_code(et, EvalSite::HandleTagRawConv, code, vars)?;
                    if let Err(die) = &d.result {
                        return unsupported(format!("RawConv sub died: {die}"));
                    }
                    d
                }
                text => {
                    let d = eval_string(et, EvalSite::HandleTagRawConv, &text.to_bytes(), vars)?;
                    if let Err(die) = &d.result {
                        et.eval_warning = Some(die.clone().into_bytes());
                    }
                    d
                }
            };
            val = done.result.unwrap_or_default();
            if et.eval_warning.is_some() {
                let mut msg = b"RawConv ".to_vec();
                msg.extend_from_slice(tag);
                msg.extend_from_slice(b": ");
                msg.extend_from_slice(&clean_warning(et, None).unwrap_or_default());
                warn(et, &msg, 0)?;
            }
            if !val.is_defined() {
                return Ok(None);
            }
            let bytes = match &val {
                Scalar::ScalarRef(r) => r.borrow().to_bytes().into_owned(),
                v => v.to_bytes().into_owned(),
            };
            subdir_len = Some(bytes.len() as i64);
            data_pt = Some(new_data_pt(bytes));
            subdir_start = Some(0);
        } else if data_pt.is_none() {
            let bytes = match &val {
                Scalar::ScalarRef(r) => r.borrow().to_bytes().into_owned(),
                // (a JSON object, which Perl then takes for a file)
                v if v.ref_type().is_some() => {
                    return unsupported("a structure as the data of a directory");
                }
                v => v.to_bytes().into_owned(),
            };
            data_pt = Some(new_data_pt(bytes));
        }
        let data_pt = data_pt.expect("set above");
        let start_expr = hget(&subdir, b"Start");
        if start_expr.is_true() {
            let done = eval_string(
                et,
                EvalSite::HandleTagStart,
                &start_expr.to_bytes(),
                Vars::ValuePtr {
                    value_ptr: Scalar::Int(0),
                },
            )?;
            let off = as_offset(&done.result.unwrap_or_default())?;
            subdir_start = Some(subdir_start.unwrap_or(0) + off);
            subdir_len = Some(subdir_len.unwrap_or(0) - off);
        }
        // process subdirectory information
        let dir_name = hget(&subdir, b"DirName");
        let len = data_pt.borrow().len() as i64;
        let mut dir_info = DirInfo {
            dir_name: Some(
                if dir_name.is_true() {
                    dir_name
                } else {
                    hget(&tag_info, b"Name")
                }
                .to_bytes()
                .into_owned(),
            ),
            data_pt: Some(data_pt.clone()),
            data_len: Some(len),
            data_pos: parms.data_pos,
            dir_start: subdir_start,
            dir_len: subdir_len,
            dir_id: Some(Scalar::Str(tag.to_vec())),
            parent: parms.parent.clone(),
            base: parms.base,
            multi: Some(hget(&subdir, b"Multi")).filter(Scalar::is_defined),
            tag_info: Some(tag_info.clone()),
            raf: parms.raf,
            ..DirInfo::default()
        };
        if hget(&subdir, b"IgnoreProp").is_defined() {
            return unsupported("IgnoreProp");
        }
        let old_order = (et.byte_order, et.byte_order_set);
        let byte_order = hget(&subdir, b"ByteOrder");
        if byte_order.is_true() {
            if byte_order.to_bytes().as_ref() == b"Unknown" {
                let start = subdir_start.unwrap_or(0);
                if start + 2 <= subdir_len.unwrap_or(0) {
                    let num = get_int(et, &data_pt.borrow(), start, 2)?;
                    if num & 0xff00 != 0 && (num >> 8) > (num & 0xff) {
                        toggle_byte_order(et);
                    }
                }
            } else {
                set_byte_order(et, &byte_order.to_bytes());
            }
        }
        let sub_table = match get_tag_table(&hget(&subdir, b"TagTable").to_bytes())? {
            Some(t) => t,
            None => table.clone(),
        };
        let proc_ = hget(&subdir, b"ProcessProc");
        let proc_ = if proc_.is_true() {
            Some(proc_)
        } else {
            parms.process_proc.clone()
        };
        process_directory(et, &mut dir_info, &sub_table, proc_.as_ref())?;
        (et.byte_order, et.byte_order_set) = old_order;
        // return now unless directory is writable as a block
        if !hget(&tag_info, b"Writable").is_true() {
            return Ok(None);
        }
    }
    let key = found_tag(et, &tag_info, val, &[])?;
    if let Some(key) = &key {
        if let Some(r) = rational {
            hset(
                &hhash(&et.member_hash(b"TAG_EXTRA"), key),
                b"Rational",
                Scalar::Str(r),
            );
        }
    }
    Ok(key)
}

/// `FoundTag($self, $tagInfo, $value, @grps)`: store a found tag, choosing
/// its key by priority; returns the tag key or `None` (undef). `tag_info`
/// is a tag information hash or a tag name (looked up in the Extra table).
pub fn found_tag(
    et: &mut ExifTool,
    tag_info: &Scalar,
    value: Scalar,
    grps: &[Scalar],
) -> Result<Option<Vec<u8>>, PerlError> {
    #[cfg(test)]
    crate::trace_check::found_tag(tag_info, &value);
    let options = et.member(b"OPTIONS");
    let mut value = value;
    let mut grps: Vec<Scalar> = grps.to_vec();
    let mut tag_info = tag_info.clone();
    let mut tag: Vec<u8>;
    let tbl: Scalar;
    if let Scalar::HashRef(_) = &tag_info {
        let name = hget(&tag_info, b"Name");
        if !name.is_true() {
            return unsupported("No tag name (a warning on stderr)");
        }
        tag = name.to_bytes().into_owned();
        tbl = hget(&tag_info, b"Table");
    } else {
        tag = tag_info.to_bytes().into_owned();
        // look for tag in Extra
        tbl = get_tag_table(b"Image::ExifTool::Extra")?.expect("Extra table");
        tag_info = match get_tag_info(et, &tbl, &tag, None)? {
            Found::Info(t) => t,
            _ => {
                // make temporary hash if tag doesn't exist in Extra
                let mut h = PerlHash::new();
                h.insert(b"Name".to_vec(), Scalar::Str(tag.clone()));
                h.insert(b"Groups".to_vec(), et_var("my %allGroupsExifTool"));
                Scalar::new_hash(h)
            }
        };
        if hget(&options, b"Verbose").is_true() {
            return unsupported("Verbose option");
        }
    }
    // get tag priority
    let mut priority = hget(&tag_info, b"Priority");
    if !priority.is_defined() {
        priority = hget(&tbl, b"PRIORITY");
        if !priority.is_defined() && hget(&tag_info, b"Avoid").is_true() {
            priority = Scalar::Int(0);
        }
    }
    if grps.is_empty() {
        grps.push(Scalar::Undef);
    }
    if grps.len() < 2 {
        grps.push(Scalar::Undef);
    }
    if !grps[0].is_true() {
        grps[0] = et.member(b"SET_GROUP0");
    }
    if !grps[1].is_true() {
        grps[1] = et.member(b"SET_GROUP1");
    }
    if hget(&options, b"IgnoreGroups").is_true() {
        return unsupported("IgnoreGroups option");
    }
    let value_hash = et.member(b"VALUE");

    let raw_conv = hget(&tag_info, b"RawConv");
    if raw_conv.is_true() {
        // initialize @val for use in Composite RawConv expressions
        let mut val_list: Vec<Scalar> = Vec::new();
        if matches!(value, Scalar::HashRef(_)) && hget(&tag_info, b"IsComposite").is_true() {
            for k in hkeys(&value) {
                let i = index_of(&k)?;
                set_index(
                    &mut val_list,
                    i,
                    hget(&value_hash, &hget(&value, &k).to_bytes()),
                );
            }
        }
        et.eval_warning = None;
        let vars = Vars::RawConv {
            val: value.clone(),
            tag: Scalar::Str(tag.clone()),
            tag_info: tag_info.clone(),
            priority: priority.clone(),
            grps: grps.clone(),
            val_list,
        };
        match &raw_conv {
            Scalar::CodeRef(code) => {
                let done = call_code(et, EvalSite::FoundTagRawConv, code, vars)?;
                let Ok(v) = done.result else {
                    return unsupported("RawConv sub died");
                };
                value = v;
                // $$self{grps} and @grps = @{$$self{grps}}, delete $$self{grps};
                let g = et.member(b"grps");
                if g.is_true() {
                    grps = aitems(&g);
                    et.delete_member(b"grps");
                }
            }
            text => {
                // (`my ($priority, @grps)` are the sub's own lexicals, which
                //  the eval can change)
                let done = eval_string(et, EvalSite::FoundTagRawConv, &text.to_bytes(), vars)?;
                value = match done.result {
                    Ok(v) => v,
                    Err(die) => {
                        et.eval_warning = Some(die.into_bytes());
                        Scalar::Undef
                    }
                };
                if let Vars::RawConv {
                    priority: p,
                    grps: g,
                    tag: t,
                    ..
                } = done.vars
                {
                    priority = p;
                    grps = g;
                    tag = t.to_bytes().into_owned();
                }
            }
        }
        if et.eval_warning.is_some() {
            let mut msg = b"RawConv ".to_vec();
            msg.extend_from_slice(&tag);
            msg.extend_from_slice(b": ");
            msg.extend_from_slice(&clean_warning(et, None).unwrap_or_default());
            warn(et, &msg, 0)?;
        }
        if !value.is_defined() {
            return Ok(None);
        }
    }
    // ignore specified tags (AFTER doing RawConv if necessary!)
    if hget(&options, b"IgnoreTags").is_true() {
        return unsupported("IgnoreTags option");
    }
    let mut no_list_del = false;
    // handle duplicate tag names
    if hget(&value_hash, &tag).is_defined() {
        // add to list if there is an active list for this tag
        let list_tags = et.member_hash(b"LIST_TAGS");
        let info_key = tag_info.to_bytes().into_owned();
        let list_key = hget(&list_tags, &info_key);
        if list_key.is_true() {
            tag = list_key.to_bytes().into_owned(); // use key from previous list tag
            if et.member(b"NO_LIST").is_defined() {
                // accumulate list in TAG_EXTRA "NoList" element
                let extra = hhash(&et.member_hash(b"TAG_EXTRA"), &tag);
                let no_list = hget(&extra, b"NoList");
                if no_list.is_defined() {
                    apush(&no_list, value.clone());
                } else {
                    let first = hget(&value_hash, &tag);
                    hset(
                        &extra,
                        b"NoList",
                        Scalar::new_array(vec![first, value.clone()]),
                    );
                }
                no_list_del = true; // set flag to delete this tag if re-listed
            } else {
                let existing = hget(&value_hash, &tag);
                let list = if existing.ref_type() == Some("ARRAY") {
                    existing
                } else {
                    let l = Scalar::new_array(vec![existing]);
                    hset(&value_hash, &tag, l.clone());
                    l
                };
                apush(&list, value);
                return Ok(Some(tag)); // return without creating a new entry
            }
        }
        // get next available tag key
        let dupl = et.member_hash(b"DUPL_TAG");
        let next_ind = hget(&dupl, &tag).add(&Scalar::Int(1));
        hset(&dupl, &tag, next_ind.clone());
        let mut next_tag = tag.clone();
        next_tag.extend_from_slice(format!(" ({})", next_ind.to_bytes_str()).as_bytes());
        // take tag with highest priority
        let prio = et.member_hash(b"PRIORITY");
        let tag_extra = et.member_hash(b"TAG_EXTRA");
        let mut old_priority = hget(&prio, &tag);
        if !old_priority.is_true() {
            old_priority = if et.member(b"DOC_NUM").is_true()
                || tag == b"Warning"
                || !hget(&hget(&tag_extra, &tag), b"G3").is_true()
            {
                Scalar::Int(1)
            } else {
                Scalar::Int(0) // don't promote sub-document tag over main document
            };
        }
        // set priority for this tag
        let dir_name = et.member(b"DIR_NAME");
        if priority.is_defined() {
            // increase 0-priority tags if this is the priority directory
            if !priority.is_true()
                && dir_name.is_true()
                && dir_name.str_eq(&et.member(b"PRIORITY_DIR"))
            {
                priority = Scalar::Int(1);
            }
        } else if hget(&et.member(b"LOW_PRIORITY_DIR"), b"*").is_true()
            || (dir_name.is_true()
                && hget(&et.member(b"LOW_PRIORITY_DIR"), &dir_name.to_bytes()).is_true())
        {
            priority = Scalar::Int(0); // default is 0 for a LOW_PRIORITY_DIR
        } else {
            priority = Scalar::Int(1); // the normal default
        }
        let doc_num = et.member(b"DOC_NUM");
        let g3 = hget(&hget(&tag_extra, &tag), b"G3");
        if !priority.num_lt(&old_priority)
            && (!doc_num.is_true() || (g3.is_true() && doc_num.str_eq(&g3)))
            && !no_list_del
        {
            // move existing tag out of the way since this tag is higher priority
            hset(&prio, &next_tag, hget(&prio, &tag));
            hset(&value_hash, &next_tag, hget(&value_hash, &tag));
            let file_order = et.member_hash(b"FILE_ORDER");
            hset(&file_order, &next_tag, hget(&file_order, &tag));
            let tag_infos = et.member_hash(b"TAG_INFO");
            let old_info = hget(&tag_infos, &tag);
            hset(&tag_infos, &next_tag, old_info.clone());
            hset(&tag_extra, &next_tag, hget(&tag_extra, &tag));
            hset(&tag_extra, &tag, Scalar::new_hash(PerlHash::new()));
            hdelete(&et.member_hash(b"BOTH"), &tag);
            // update tag key for list if necessary
            let old_key = old_info.to_bytes().into_owned();
            if hget(&list_tags, &old_key).is_true() {
                hset(&list_tags, &old_key, Scalar::Str(next_tag.clone()));
            }
            // update this key if used in a Composite tag
            let comp_keys = et.member_hash(b"COMP_KEYS");
            let uses = hget(&comp_keys, &tag);
            if uses.is_true() {
                for pair in aitems(&uses) {
                    let pair = aitems(&pair);
                    hset(&pair[0], &pair[1].to_bytes(), Scalar::Str(next_tag.clone()));
                }
                hset(&comp_keys, &next_tag, uses);
                hdelete(&comp_keys, &tag);
            }
        } else {
            tag = next_tag; // don't override the existing tag
        }
        hset(&prio, &tag, priority.clone());
        if no_list_del {
            hset(&hhash(&tag_extra, &tag), b"NoListDel", Scalar::Int(1));
        }
    } else if priority.is_true() {
        // set tag priority (only if exists and is non-zero)
        hset(&et.member_hash(b"PRIORITY"), &tag, priority.clone());
    }

    // save the raw value, file order, tagInfo ref, group1 name,
    // and tag key for lists if necessary
    hset(&value_hash, &tag, value);
    let num_found = et.member(b"NUM_FOUND").add(&Scalar::Int(1));
    et.set_member(b"NUM_FOUND", num_found.clone());
    hset(&et.member_hash(b"FILE_ORDER"), &tag, num_found);
    hset(&et.member_hash(b"TAG_INFO"), &tag, tag_info.clone());
    let tag_extra = et.member_hash(b"TAG_EXTRA");
    if !hget(&tag_extra, &tag).is_true() {
        hset(&tag_extra, &tag, Scalar::new_hash(PerlHash::new()));
    }
    let extra = hget(&tag_extra, &tag);
    // set dynamic groups 0, 1 and 3 if necessary
    if grps[0].is_true() {
        hset(&extra, b"G0", grps[0].clone());
    }
    if grps[1].is_true() {
        hset(&extra, b"G1", grps[1].clone());
    }
    let doc_num = et.member(b"DOC_NUM");
    if doc_num.is_true() {
        hset(&extra, b"G3", doc_num.clone());
        hset(
            &et.member_hash(b"HAS_DOC"),
            &doc_num.to_bytes(),
            Scalar::Int(1),
        );
        // keep track of maximum 1st-level sub-document number
        // (the number before the "-" of a nested document's)
        let text = doc_num.to_bytes().into_owned();
        let first = text.split(|&b| b == b'-').next().expect("one part");
        let first = Scalar::Str(first.to_vec()).int();
        if et.member(b"DOC_COUNT").num_lt(&first) {
            et.set_member(b"DOC_COUNT", first);
        }
    }
    if hget(&options, b"SavePath").is_true() {
        return unsupported("SavePath option");
    }
    // remember this tagInfo if we will be accumulating values in a list
    // (but don't override earlier list if this may be deleted by NoListDel flag)
    if hget(&tag_info, b"List").is_true() && !et.member(b"NO_LIST").is_true() && !no_list_del {
        hset(
            &et.member_hash(b"LIST_TAGS"),
            &tag_info.to_bytes(),
            Scalar::Str(tag.clone()),
        );
    }
    if hget(&options, b"Validate").is_true() {
        return unsupported("Validate option");
    }
    Ok(Some(tag))
}

/// `SetPriorityDir($self)`: the current directory, unless one is set.
pub fn set_priority_dir(et: &mut ExifTool) {
    if !et.member(b"PRIORITY_DIR").is_true() {
        let dir_name = et.member(b"DIR_NAME");
        et.set_member(b"PRIORITY_DIR", dir_name);
    }
}

/// `SetGroup($self, $tagKey, $extra, $fam)`
pub fn set_group(et: &mut ExifTool, tag_key: &[u8], extra: Scalar, family: Option<i64>) {
    let key = match family {
        Some(f) => format!("G{f}"),
        None => "G1".to_owned(),
    };
    hset(
        &hhash(&et.member_hash(b"TAG_EXTRA"), tag_key),
        key.as_bytes(),
        extra,
    );
}

/// `DeleteTag($self, $tag)`
pub fn delete_tag(et: &mut ExifTool, tag: &[u8]) {
    for m in [
        &b"VALUE"[..],
        b"FILE_ORDER",
        b"TAG_INFO",
        b"TAG_EXTRA",
        b"PRIORITY",
        b"BOTH",
    ] {
        hdelete(&et.member_hash(m), tag);
    }
}

/// `SetFileType($self, $fileType, $mimeType, $normExt)`
pub fn set_file_type(
    et: &mut ExifTool,
    file_type: Option<&[u8]>,
    mime_type: Option<&[u8]>,
    norm_ext: Option<&[u8]>,
) -> Result<(), PerlError> {
    // use only the first FileType set if called again for the main document
    if et.member(b"FileType").is_true() && !et.member(b"DOC_NUM").is_true() {
        return Ok(());
    }
    let base_type = et.member(b"FILE_TYPE").to_bytes().into_owned();
    let ext = et.member(b"FILE_EXT");
    let mut file_type = match file_type.filter(|t| !t.is_empty() && *t != b"0") {
        Some(t) => t.to_vec(),
        None => base_type.clone(),
    };
    let lookup = et_var("%fileTypeLookup");
    // handle sub-types which are identified by extension
    if ext.is_defined()
        && ext.to_bytes().as_ref() != file_type.as_slice()
        && !et.member(b"DOC_NUM").is_true()
    {
        let f = hget(&lookup, &file_type);
        let e = hget(&lookup, &ext.to_bytes());
        if let (Scalar::ArrayRef(_), Scalar::ArrayRef(_)) = (&f, &e) {
            let f0 = aitems(&f)[0].clone();
            let e0 = aitems(&e)[0].clone();
            if f0.str_eq(&e0) {
                // make sure $fileType was a root type and not another sub-type
                if f0.to_bytes().as_ref() == file_type.as_slice()
                    || !hget(&lookup, &f0.to_bytes()).is_true()
                {
                    file_type = ext.to_bytes().into_owned();
                }
            }
        }
    }
    let mime_types = et_var("%mimeType");
    let mut mime = match mime_type.filter(|m| !m.is_empty()) {
        Some(m) => Scalar::from(m),
        None => hget(&mime_types, &file_type),
    };
    // use base file type if necessary (except if 'TIFF', which is a special case)
    if !mime.is_true() && base_type != b"TIFF" {
        mime = hget(&mime_types, &base_type);
    }
    let norm_ext = match norm_ext {
        Some(e) => e.to_vec(),
        None => {
            let e = hget(&et_var("my %fileTypeExt"), &file_type);
            if e.is_defined() {
                e.to_bytes().into_owned()
            } else {
                file_type.clone()
            }
        }
    };
    if !et.member(b"DOC_NUM").is_true() {
        et.set_member(b"FileType", Scalar::Str(file_type.clone()));
    }
    found_tag(et, &s("FileType"), Scalar::Str(file_type), &[])?;
    found_tag(
        et,
        &s("FileTypeExtension"),
        Scalar::Str(norm_ext.to_ascii_uppercase()),
        &[],
    )?;
    let mime = if mime.is_true() {
        mime
    } else {
        s("application/unknown")
    };
    found_tag(et, &s("MIMEType"), mime, &[])?;
    Ok(())
}

/// `OverrideFileType($self, $fileType, $mimeType, $normExt)`: replace the
/// FileType, FileTypeExtension and MIMEType found earlier.
pub fn override_file_type(
    et: &mut ExifTool,
    file_type: &[u8],
    mime_type: Option<&[u8]>,
    norm_ext: Option<&[u8]>,
) {
    let values = et.member_hash(b"VALUE");
    let old = hget(&values, b"FileType");
    if !old.is_defined() || old.to_bytes().as_ref() == file_type {
        return;
    }
    et.set_member(b"FileType", Scalar::from(file_type));
    hset(&values, b"FileType", Scalar::from(file_type));
    let known_ext = hget(&et_var("my %fileTypeExt"), file_type);
    let norm_ext = match norm_ext {
        Some(ext) => ext.to_vec(),
        None if known_ext.is_defined() => known_ext.to_bytes().into_owned(),
        None => file_type.to_vec(),
    };
    hset(
        &values,
        b"FileTypeExtension",
        Scalar::Str(norm_ext.to_ascii_uppercase()),
    );
    let mime_type = match mime_type {
        Some(m) => Scalar::from(m),
        None => hget(&et_var("%mimeType"), file_type),
    };
    if mime_type.is_true() {
        hset(&values, b"MIMEType", mime_type);
    }
}

/// `ExtractBinary($self, $offset, $length, $tag)`: the bytes at an offset
/// in the file, `Binary data N bytes` when the value isn't wanted, or undef
/// (with a warning or PreviewError) when they can't be read.
pub fn extract_binary(
    et: &mut ExifTool,
    offset: &Scalar,
    length: &Scalar,
    tag: Option<&[u8]>,
) -> Result<Scalar, PerlError> {
    let mut is_preview = false;
    if let Some(tag) = tag.filter(|t| !t.is_empty() && *t != b"0") {
        if tag == b"PreviewImage" {
            // save PreviewImage start/length in case we want to dump trailer
            et.set_member(b"PreviewImageStart", offset.clone());
            et.set_member(b"PreviewImageLength", length.clone());
            is_preview = true;
        }
        let lc = tag.to_ascii_lowercase();
        if (!et.option("Binary").is_true() || hget(&et.member(b"EXCL_TAG_LOOKUP"), &lc).is_true())
            && !et.option("Verbose").is_true()
            && !et.option("Validate").is_true()
            && !hget(&et.member(b"REQ_TAG_LOOKUP"), &lc).is_true()
        {
            return Ok(s("Binary data ").concat(length).concat(&s(" bytes")));
        }
    }
    let (offset, length) = (as_offset(offset)?, as_offset(length)?);
    let Some(raf) = et.raf.as_mut() else {
        return unsupported("ExtractBinary without a file");
    };
    let mut buff = Vec::new();
    if !(raf.seek(offset, 0) && raf.read(&mut buff, length) as i64 == length) {
        let tag = tag
            .filter(|t| !t.is_empty() && *t != b"0")
            .unwrap_or(b"binary data");
        if is_preview && !et.member(b"BuildingComposite").is_true() {
            et.set_member(b"PreviewError", Scalar::Int(1));
        } else {
            let msg = [b"Error reading ".as_slice(), tag, b" from file"].concat();
            warn(et, &msg, i64::from(is_preview))?;
        }
        return Ok(Scalar::Undef);
    }
    Ok(Scalar::Str(buff))
}

/// `ProcessBinaryData($self, \%dirInfo, $tagTablePtr)`: read the tags of a
/// binary table at their fixed offsets.
pub fn process_binary_data(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data_len = data_pt.borrow().len() as i64;
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let max_len = data_len - dir_start;
    let mut size = match dir_info.dir_len {
        Some(l) if l <= max_len => l,
        _ => max_len,
    };
    let base = dir_info.base.unwrap_or(0);
    let verbose = et.option("Verbose");
    if verbose.is_true() {
        return unsupported("Verbose option");
    }
    let unknown = et.option("Unknown").to_iv();
    let data_pos = dir_info.data_pos.unwrap_or(0);

    // get default format ('int8u' unless specified)
    let fmt = hget(table, b"FORMAT");
    let default_format = if fmt.is_true() {
        fmt.to_bytes().into_owned()
    } else {
        b"int8u".to_vec()
    };
    let Some(increment) = format_size(&default_format).filter(|&i| i != 0) else {
        return unsupported("unknown default format (a warning on stderr)");
    };
    // prepare list of tag numbers to extract
    if unknown > 1 {
        // (unknown tags and the $nextIndex bookkeeping they need)
        return unsupported("Unknown option on binary data");
    }
    // extract known tags in numerical order
    let mut tags: Vec<Vec<u8>> = tag_table_keys(table);
    if dir_info.mixed_tags {
        // process sorted integer-ID tags only
        tags.retain(|t| is_digits(t));
    }
    let sort_key = |t: &[u8]| {
        let n = Scalar::from(t).to_nv();
        if n < 0.0 {
            n + 1e9
        } else {
            n
        }
    };
    tags.sort_by(|a, b| {
        sort_key(a)
            .partial_cmp(&sort_key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // avoid creating unknown tags for tags that fail condition if Unknown is 1
    if unknown < 2 {
        et.set_member(b"NO_UNKNOWN", Scalar::Int(1));
    }
    let vals = Scalar::new_hash(PerlHash::new()); // %val
    let mut next_index = Scalar::Int(0);
    let mut var_size: i64 = 0;
    for index in tags {
        let index_s = Scalar::Str(index.clone());
        let index_int = index_s.int().to_iv();
        let mut tag_info;
        if hget(table, &index).is_true() {
            tag_info = get_tag_info(et, table, &index, None)?;
            if tag_info.info().is_none() {
                if matches!(tag_info, Found::None) {
                    continue;
                }
                // $entry = offset of value relative to directory start (or end if negative)
                let mut entry = index_int * increment + var_size;
                if entry < 0 {
                    entry += size;
                    if entry < 0 {
                        continue;
                    }
                }
                if entry >= size {
                    continue;
                }
                let more = (size - entry).min(128);
                let v = substr_bytes(&data_pt.borrow(), entry + dir_start, more);
                tag_info = get_tag_info(
                    et,
                    table,
                    &index,
                    Some((
                        Scalar::new_scalar_ref(Scalar::Str(v)),
                        Scalar::Undef,
                        Scalar::Undef,
                    )),
                )?;
                if tag_info.info().is_none() {
                    continue;
                }
            }
            let ti = tag_info.info().expect("checked");
            let unk = hget(ti, b"Unknown");
            if unk.is_true() && (unk.num_gt(&Scalar::Int(unknown)) || index_s.num_lt(&next_index)) {
                continue;
            }
        } else {
            // don't generate unknown tags in binary tables unless Unknown > 1
            continue;
        }
        let tag_info = tag_info.info().expect("checked").clone();
        // get relative offset of this entry
        let mut entry = index_int * increment + var_size;
        if entry < 0 {
            entry += size;
            if entry < 0 {
                continue;
            }
        }
        let mut more = size - entry;
        if more <= 0 {
            break;
        }
        let mut count: i64 = 1;
        let mut val = Scalar::Undef; // (set here only by a variable-length string)
        let format_val = hget(&tag_info, b"Format");
        let mut format: Vec<u8>;
        if !format_val.is_true() {
            format = default_format.clone();
        } else {
            format = format_val.to_bytes().into_owned();
            if format == b"string" {
                // string with no specified count runs to end of block
                count = more;
            } else if format == b"pstring" {
                format = b"string".to_vec();
                count = get_int(et, &data_pt.borrow(), entry + dir_start, 1)?;
                entry += 1;
                more -= 1;
            } else if format_size(&format).is_none_or(|s| s == 0) {
                // if ($format =~ /(.*)\[(.*)\]/): both groups greedy, so the
                // last "]" and the last "[" before it
                let bracket = format.iter().rposition(|&b| b == b']').and_then(|close| {
                    format[..close]
                        .iter()
                        .rposition(|&b| b == b'[')
                        .map(|open| (open, close))
                });
                if let Some((open, close)) = bracket {
                    let count_expr = format[open + 1..close].to_vec();
                    format.truncate(open);
                    let done = eval_string(
                        et,
                        EvalSite::BinaryFormatSize,
                        &count_expr,
                        Vars::FormatSize {
                            val: vals.clone(),
                            size: Scalar::Int(size),
                            var_size: Scalar::Int(var_size),
                        },
                    )?;
                    let c = match done.result {
                        Ok(c) => c,
                        Err(_) => return unsupported("Format count died (a warning on stderr)"),
                    };
                    let numeric = match &c {
                        Scalar::Undef => false,
                        Scalar::Str(b) => perl::looks_like_number(b),
                        _ => true,
                    };
                    if !numeric {
                        return unsupported("Format count is not a number (a warning on stderr)");
                    }
                    count = as_offset(&c)?;
                    if count < 0 {
                        continue;
                    }
                    // allow a variable-length value of any format
                    // (note: the next incremental index points to data immediately after
                    //  this value, regardless of the size of this value, even if it is zero)
                    if let Some(name) = format.strip_prefix(b"var_") {
                        format = name.to_vec();
                        let unit = format_size(&format).filter(|&s| s != 0).unwrap_or(1);
                        // $varSize += $count * ($formatSize{$format} || 1) - $increment;
                        var_size = as_offset(
                            &Scalar::Int(count)
                                .mul(&Scalar::Int(unit))
                                .add(&Scalar::Int(var_size - increment)),
                        )?;
                    }
                } else if let Some(name) = format.strip_prefix(b"var_") {
                    // handle variable-length string formats
                    format = name.to_vec();
                    // (these matches search $$dataPt to its end, which can be
                    //  past the end of the directory; $count is limited below)
                    let pos = entry + dir_start;
                    let mut var_count = None;
                    match format.as_slice() {
                        b"ustring" => {
                            let end = regex::find_at(
                                br"\G(..)*?\0\0",
                                "s",
                                &data_pt.borrow(),
                                pos as usize,
                            )?;
                            var_count = end.map(|m| m.end as i64 - pos);
                            var_size -= 2; // ($count includes base size of 2 bytes)
                        }
                        b"pstring" => {
                            var_count = Some(get_int(et, &data_pt.borrow(), pos, 1)?);
                            entry += 1;
                            more -= 1;
                        }
                        b"pstr32" | b"ustr32" => {
                            if more < 4 {
                                break;
                            }
                            let chars = get_int(et, &data_pt.borrow(), pos, 4)?;
                            var_count = Some(if format == b"ustr32" {
                                chars * 2
                            } else {
                                chars
                            });
                            entry += 4;
                            more -= 4;
                            // (increment next index for int32u)
                            next_index =
                                next_index.add(&Scalar::Int(4).div(&Scalar::Int(increment))?);
                        }
                        b"int16u" => {
                            // int16u size of binary data to follow
                            if more < 2 {
                                break;
                            }
                            var_count = Some(get_int(et, &data_pt.borrow(), pos, 2)? + 2);
                            var_size -= 2; // ($count includes size word)
                            format = b"undef".to_vec();
                        }
                        b"ue7" => {
                            let Some((v, c)) = crate::bpg::get_ue7(&data_pt.borrow(), pos) else {
                                break;
                            };
                            val = Scalar::Int(v);
                            var_count = Some(c);
                            var_size -= 1; // ($count includes base size of 1 byte)
                        }
                        _ => {
                            // $$dataPt =~ /\0/g
                            let null = data_pt.borrow()[pos as usize..]
                                .iter()
                                .position(|&b| b == 0);
                            if let Some(p) = null {
                                var_count = Some(p as i64 + 1);
                                var_size -= 1; // ($count includes base size of 1 byte)
                            }
                        }
                    }
                    count = var_count.map_or(more, |c| c.min(more));
                    var_size += count; // shift subsequent indices
                    if !val.is_defined() {
                        let mut bytes = substr_bytes(&data_pt.borrow(), entry + dir_start, count);
                        if format == b"ustring" || format == b"ustr32" {
                            let text = decode(et, Scalar::Str(bytes), b"UTF16")?;
                            bytes = text.to_bytes().into_owned();
                        }
                        if format != b"undef" {
                            truncate_at_null(&mut bytes);
                        }
                        val = Scalar::Str(bytes);
                    }
                    if et.option("SaveBin").is_true() {
                        return unsupported("SaveBin option");
                    }
                }
            }
        }
        // hook to allow format, etc to be set dynamically
        let hook = hget(&tag_info, b"Hook");
        if hook.is_defined() {
            let done = eval_string(
                et,
                EvalSite::BinaryHook,
                &hook.to_bytes(),
                Vars::Hook {
                    format: Scalar::Str(format.clone()),
                    var_size: Scalar::Int(var_size),
                    size: Scalar::Int(size),
                    data_pt: Scalar::new_scalar_ref(Scalar::Str(data_pt.borrow().clone())),
                    pos: Scalar::Int(entry + dir_start),
                },
            )?;
            if let Vars::Hook {
                format: f,
                var_size: v,
                size: sz,
                ..
            } = done.vars
            {
                format = f.to_bytes().into_owned();
                var_size = as_offset(&v)?;
                size = as_offset(&sz)?;
            }
        }
        // allow large tags to be excluded from extraction
        if hget(&tag_info, b"LargeTag").is_true()
            && hget(
                &et.member(b"EXCL_TAG_LOOKUP"),
                &hget(&tag_info, b"Name").to_bytes().to_ascii_lowercase(),
            )
            .is_true()
        {
            continue;
        }
        // read value now if necessary
        let subdir = hget(&tag_info, b"SubDirectory");
        let mut rational = None;
        if !val.is_defined() || subdir.is_true() {
            (val, rational) = read_value(
                et,
                &data_pt.borrow(),
                entry + dir_start,
                &format,
                Some(count),
                Some(more),
                true,
            )?;
            if !val.is_defined() {
                continue;
            }
            let mask = hget(&tag_info, b"Mask");
            if mask.is_true() {
                val = val
                    .bit_and(&mask)
                    .shift_right(&hget(&tag_info, b"BitShift"));
            }
        }
        // parse nested BinaryData directories
        if subdir.is_true() {
            let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?;
            let Some(sub_table) = sub_table else {
                return unsupported("missing SubDirectory table");
            };
            // use specified subdirectory length if given
            let len;
            if format_val.is_true() && format_size(&format).is_some_and(|s| s != 0) {
                len = (count * format_size(&format).expect("checked")).min(more);
            } else {
                len = more;
                let pp = hget(&sub_table, b"PROCESS_PROC");
                if matches!(&pp, Scalar::CodeRef(p) if p.as_ref() == "Image::ExifTool::ProcessBinaryData")
                {
                    // the rest of the data will be printed in the subdirectory
                    next_index = Scalar::Int(size).div(&Scalar::Int(increment))?;
                }
            }
            let mut subdir_base = base;
            let base_expr = hget(&subdir, b"Base");
            if base_expr.is_defined() {
                let start = entry + dir_start + data_pos;
                let done = eval_string(
                    et,
                    EvalSite::BinaryBase,
                    &base_expr.to_bytes(),
                    Vars::Base {
                        start: Scalar::Int(start),
                        base: Scalar::Int(base),
                    },
                )?;
                subdir_base = as_offset(&done.result.unwrap_or_default())? + base;
            }
            let start_v = hget(&subdir, b"Start");
            let mut start = if start_v.is_true() {
                start_v.clone()
            } else {
                Scalar::Int(0)
            };
            let mut not_dup = false;
            let mut len = len;
            if start.to_bytes().contains(&b'$') {
                // ignore directories with a zero offset (ie. missing Nikon ShotInfo entries)
                if !val.is_true() {
                    continue;
                }
                let done = eval_string(
                    et,
                    EvalSite::BinaryStart,
                    &start.to_bytes(),
                    Vars::BinaryStart {
                        val: val.clone(),
                        dir_start: Scalar::Int(dir_start),
                    },
                )?;
                start = done.result.unwrap_or_default();
                let st = as_offset(&start)?;
                if st < dir_start || st > data_len {
                    continue;
                }
                let dl = hget(&subdir, b"DirLen");
                len = if dl.is_true() && dl.to_iv() <= data_len - st {
                    dl.to_iv()
                } else {
                    data_len - st
                };
            } else {
                start = Scalar::Int(as_offset(&start)? + dir_start + entry);
                not_dup = true;
            }
            let mut sub_info = DirInfo {
                data_pt: Some(data_pt.clone()),
                data_pos: Some(data_pos),
                data_len: Some(data_len),
                dir_start: Some(as_offset(&start)?),
                dir_len: Some(len),
                base: Some(subdir_base),
                not_dup,
                ..DirInfo::default()
            };
            et.delete_member(b"NO_UNKNOWN");
            let pp = hget(&subdir, b"ProcessProc");
            process_directory(et, &mut sub_info, &sub_table, Some(&pp))?;
            if unknown < 2 {
                et.set_member(b"NO_UNKNOWN", Scalar::Int(1));
            }
            continue;
        }
        let is_offset = hget(&tag_info, b"IsOffset");
        if is_offset.is_true() && is_offset.to_bytes().as_ref() != b"3" {
            let done = eval_string(
                et,
                EvalSite::BinaryIsOffset,
                &is_offset.to_bytes(),
                Vars::IsOffset { val: val.clone() },
            )?;
            if done.result.unwrap_or_default().is_true() {
                val = val.add(&Scalar::Int(base)).add(&et.member(b"BASE"));
            }
        }
        hset(&vals, &index, val.clone());
        let mut old_base = None;
        if hget(&tag_info, b"SetBase").is_true() {
            old_base = Some(et.member(b"BASE"));
            let b = et.member(b"BASE").add(&Scalar::Int(base));
            et.set_member(b"BASE", b);
        }
        let key = found_tag(et, &tag_info, val, &[])?;
        if let Some(b) = old_base {
            et.set_member(b"BASE", b);
        }
        if let Some(key) = key.filter(|k| Scalar::Str(k.clone()).is_true()) {
            if let Some(r) = rational {
                hset(
                    &hhash(&et.member_hash(b"TAG_EXTRA"), &key),
                    b"Rational",
                    Scalar::Str(r),
                );
            }
        }
    }
    et.delete_member(b"NO_UNKNOWN");
    Ok(1)
}

// ---------------------------------------------------------------------------
// Perl builtins the ExifTool.pm ports call

/// The earliest time Perl hands to the C library's `localtime_r`:
/// Configure's `sLOCALTIME_min` for perl 5.40 on 64-bit Linux
/// (0000-01-01T00:00:00Z, `perl -V:sLOCALTIME_min`). Perl's own time64
/// code (`Perl_localtime64_r`) converts earlier times.
#[cfg(not(target_os = "macos"))]
const SYSTEM_LOCALTIME_MIN: i64 = -62_167_219_200;
/// On macOS, whose Perl uses its own code at the start of the year 0 too, the
/// year 1 (0001-01-01T00:00:00Z).
#[cfg(target_os = "macos")]
const SYSTEM_LOCALTIME_MIN: i64 = -62_135_596_800;
/// pp_gmtime's `TIME_UPPER_BOUND`: above it Perl warns "localtime(...) too
/// large" and returns an empty list. Configure's `sLOCALTIME_max`
/// (67768036191676799) is higher, so every time up to this bound goes to
/// the C library and no separate upper limit applies.
const TIME_UPPER_BOUND: i64 = 67_767_976_233_316_800;

/// C's `struct tm` (glibc, musl and the BSDs add `tm_gmtoff` and `tm_zone`;
/// MSVC's has the nine `int`s only).
#[repr(C)]
struct Tm {
    tm_sec: std::ffi::c_int,
    tm_min: std::ffi::c_int,
    tm_hour: std::ffi::c_int,
    tm_mday: std::ffi::c_int,
    tm_mon: std::ffi::c_int,
    tm_year: std::ffi::c_int,
    tm_wday: std::ffi::c_int,
    tm_yday: std::ffi::c_int,
    tm_isdst: std::ffi::c_int,
    #[cfg(unix)]
    tm_gmtoff: std::ffi::c_long,
    #[cfg(unix)]
    tm_zone: *const std::ffi::c_char,
}

// `localtime_r` below takes a 64-bit `time_t`, which 32-bit Unix targets
// don't all have.
#[cfg(all(unix, not(target_pointer_width = "64")))]
compile_error!("crate::exiftool::localtime declares time_t as 64 bits");

#[cfg(unix)]
extern "C" {
    fn tzset();
    fn localtime_r(time: *const i64, result: *mut Tm) -> *mut Tm;
}

#[cfg(windows)]
extern "C" {
    fn _tzset();
    fn _localtime64_s(result: *mut Tm, time: *const i64) -> std::ffi::c_int;
}

/// Perl's `localtime` in list context (pp_gmtime): `(sec, min, hour, mday,
/// mon, year - 1900, wday, yday, isdst)` for a Unix time in the system's
/// time zone. Perl calls `tzset` and then the C library's `localtime_r`,
/// so this does the same (`localtime_s` on Windows, as `_localtime64_s`),
/// and `TZ` and the system tz database decide the answer.
///
/// Times Perl doesn't give the C library return
/// [`PerlError::Unsupported`]: before [`SYSTEM_LOCALTIME_MIN`] Perl uses
/// its own calendar code, and after [`TIME_UPPER_BOUND`] it warns and
/// returns an empty list.
pub fn localtime(time: i64) -> Result<[i64; 9], PerlError> {
    if !(SYSTEM_LOCALTIME_MIN..=TIME_UPPER_BOUND).contains(&time) {
        return unsupported(format!(
            "localtime({time}): outside the range perl passes to the C library"
        ));
    }
    // SAFETY: an all-zero `struct tm` is valid (integers and a null pointer).
    let mut tm: Tm = unsafe { std::mem::zeroed() };
    // SAFETY: `tm` is a valid, writable `struct tm` and `time` a valid
    // 64-bit `time_t`; the C library writes only `tm`.
    #[cfg(unix)]
    let ok = unsafe {
        tzset();
        !localtime_r(&time, &mut tm).is_null()
    };
    // SAFETY: as above.
    #[cfg(windows)]
    let ok = unsafe {
        _tzset();
        _localtime64_s(&mut tm, &time) == 0
    };
    if !ok {
        // (Windows' _localtime64_s refuses times before 1970 and after the
        //  year 3000)
        return unsupported(format!("localtime({time}) failed in the C library"));
    }
    Ok([
        tm.tm_sec,
        tm.tm_min,
        tm.tm_hour,
        tm.tm_mday,
        tm.tm_mon,
        tm.tm_year,
        tm.tm_wday,
        tm.tm_yday,
        tm.tm_isdst,
    ]
    .map(i64::from))
}

/// `DoUnpackStd($format, $dataPt, $pos)` as table code reaches it, through
/// `Get8u` (`C`), `Get16u` (`S`) and `Get32u` (`L`): the unsigned integer at
/// `pos` in `$$data_pt`, in the current byte order (`%unpackStd` follows
/// `GetByteOrder`), or undef when too few bytes remain there.
pub(crate) fn do_unpack_std(
    env: &mut EvalEnv,
    format: u8,
    data_pt: &Scalar,
    pos: &Scalar,
) -> Result<Scalar, PerlError> {
    let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
    let letter = match (format, order.to_bytes().as_ref()) {
        (b'S', b"MM") => 'n',
        (b'S', _) => 'v',
        (b'L', b"MM") => 'N',
        (b'L', _) => 'V',
        _ => char::from(format),
    };
    let Scalar::ScalarRef(data) = data_pt else {
        return unsupported(format!(
            "DoUnpackStd data pointer is not a scalar reference: {data_pt:?}"
        ));
    };
    let template = if pos.is_true() {
        [b"x", &pos.to_bytes()[..], format!(" {letter}").as_bytes()].concat()
    } else {
        letter.to_string().into_bytes()
    };
    let data = data.borrow();
    perl::unpack_scalar(&template, &data.to_bytes())
}

/// `Get16u($dataPt, $pos)`, called by table code.
fn get16u_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    do_unpack_std(env, b'S', &arg(args, 0), &arg(args, 1))
}

/// The ExifTool.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[
    Helper {
        name: "Image::ExifTool::Get16u",
        port: get16u_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::IsFloat",
        port: is_float_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::IsInt",
        port: is_int_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::DecodeBits",
        port: decode_bits_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Printable",
        port: printable,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::ConvertDateTime",
        port: convert_date_time_helper,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::TimeZoneString",
        port: time_zone_string_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::ConvertUnixTime",
        port: convert_unix_time_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::ConvertFileSize",
        port: convert_file_size_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::ConvertDuration",
        port: convert_duration,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::ConvertBitrate",
        port: convert_bitrate,
        takes_reader: false,
        one_value: true,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A module whose load failed stays unloaded: requiring it again fails
    /// again instead of finding it already loaded and skipping its body.
    #[test]
    fn failed_require_fails_again() {
        for _ in 0..2 {
            assert!(matches!(
                require_module("Image::ExifTool::NoSuchModule"),
                Err(PerlError::Unsupported(why)) if why == "module Image::ExifTool::NoSuchModule"
            ));
        }
    }
}
