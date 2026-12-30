//! Ports of subs from `lib/Image/ExifTool/PLIST.pm`, in source order.

use crate::asf::get_guid;
use crate::exiftool::{
    add_tag_to_table, convert_unix_time, decode, error, get16u, get32u, get64, get8u, get_double,
    get_float, get_tag_info, get_tag_table, handle_tag, is_special_tag, options_get,
    override_file_type, require_module, set_byte_order, set_file_type, substr_bytes, warn,
    HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::expr::{EvalEnv, Vars};
use crate::jsonpm::process_json;
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{
    aitems, as_offset, hdelete, hget, hhash, hset, needs_known_tables, package_var, DirInfo,
    ExifTool,
};
use crate::regex;
use crate::xmp::{convert_xmp_date, decode_base64, process_xmp, unescape_xml};

/// `{ FoundProc => \&Image::ExifTool::PLIST::FoundTag }`: the XMPParseOpts for
/// a property list.
pub(crate) fn xmp_parse_opts() -> Scalar {
    let opts = Scalar::new_hash(PerlHash::new());
    let found_tag = Scalar::CodeRef("Image::ExifTool::PLIST::FoundTag".into());
    hset(&opts, b"FoundProc", found_tag);
    opts
}

/// `FoundTag($et, $tagTablePtr, $props, $val, $attrs)`: a property that
/// ParseXMPElement found in an XML property list; whether it was a valid tag.
pub(crate) fn found_tag(
    et: &mut ExifTool,
    table: &Scalar,
    props: &[Vec<u8>],
    val: Vec<u8>,
    _attrs: Option<&PerlHash>,
) -> Result<bool, PerlError> {
    let Some(prop) = props.last() else {
        return Ok(false);
    };
    let mut keys = aitems(&et.member(b"PListKeys"));
    // un-escape XML character entities
    let val = unescape_xml(&val)?;

    // handle the various PLIST properties
    let val = match &prop[..] {
        b"data" => {
            let hex = regex::is_match_at(b"^[0-9a-f]+$", "", &val)? && val.len() % 2 == 0;
            let data = if hex {
                // MODD files use ASCII-hex encoded "data"...
                perl::pack(b"H*", &[Scalar::Str(val)])?
            } else {
                // ...but the PLIST DTD specifies Base64 encoding
                decode_base64(&val)?
            };
            Scalar::new_scalar_ref(Scalar::Str(data))
        }
        b"date" => convert_xmp_date(&Scalar::Str(val), false)?.0,
        b"true" | b"false" => perl::ucfirst(&Scalar::Str(prop.clone())),
        _ => {
            // convert from UTF8 to ExifTool Charset
            let val = decode(et, Scalar::Str(val), b"UTF8")?;
            if prop == b"key" {
                if props.len() <= 3 {
                    // top-level key should be plist/dict/key
                    keys = vec![val];
                } else {
                    // save key names to be used in tag name
                    keys.resize(props.len() - 3, Scalar::from(""));
                    keys.push(val);
                }
                et.set_member(b"PListKeys", Scalar::new_array(keys));
                return Ok(false);
            }
            val
        }
    };

    if keys.is_empty() {
        return Ok(false); // can't store value if no associated key
    }

    // generate tag ID from 'key' values
    let keys: Vec<_> = keys.iter().map(|key| key.to_bytes()).collect();
    let tag = keys.join(&b'/');
    if is_special_tag(&tag) {
        return Err(PerlError::Unsupported(
            "a property list key that is a setting of the tag table".into(),
        ));
    }
    let mut tag_info = hget(table, &tag);
    if !tag_info.is_true() {
        needs_known_tables("an unknown property list tag")?;
        // generate tag name from ID
        let mut nothing = |_: &[u8], _: &perl::Match| Ok(Vec::new());
        // shorten long MODD metadata tag names
        let (name, _) = substitute(b"^MetaDataList//", "", false, &tag, &mut nothing)?;
        // remove unnecessary MODD "name" property
        let (name, _) = substitute(b"//name$", "", false, &name, &mut nothing)?;
        let info = new_tag_info(tag_name(&name)?, prop == b"date");
        tag_info = add_tag_to_table(table, &tag, info, false)?;
    }
    start_tag(et, &tag_info);
    // override file type if applicable
    let types = package_var("my %Image::ExifTool::PLIST::plistType")?;
    let file_type = hget(&types, &tag);
    if file_type.is_true() && et.member(b"FILE_TYPE").to_bytes().as_ref() == b"XMP" {
        override_file_type(et, &file_type.to_bytes(), None, None);
    }
    // handle compressed PLIST/JSON data
    if hget(&tag_info, b"CompressedPLIST").is_true() {
        if let Scalar::ScalarRef(data) = &val {
            let data = data.borrow();
            if !data.to_bytes().starts_with(b"bplist00") && !is_never_deflated(&data.to_bytes()) {
                return Err(PerlError::Unsupported(
                    "compressed property list data (IO::Uncompress::RawInflate)".into(),
                ));
            }
        }
    }
    // save the tag
    handle_tag(et, table, &tag, Some(val), HandleParms::default())?;
    Ok(true)
}

/// Whether the header of the first block shows that this isn't deflated data:
/// the reserved block type, or a stored block whose length doesn't match its
/// complement. `rawinflate` gives such data, and none at all, back unchanged.
/// (The other block types would have to be unpacked to tell.)
fn is_never_deflated(data: &[u8]) -> bool {
    match data {
        [] => true,
        [head, l0, l1, n0, n1, ..] if head & 6 == 0 => [*l0, *l1] != [!n0, !n1],
        [head, ..] => head & 6 == 6,
    }
}

/// Allow list-behaviour only for consecutive tags with the same ID, in
/// FoundTag and ExtractObject.
fn start_tag(et: &mut ExifTool, tag_info: &Scalar) {
    let last = et.member(b"LastPListTag");
    if last.is_true() && !last.str_eq(tag_info) {
        hdelete(&et.member_hash(b"LIST_TAGS"), &last.to_bytes());
    }
    et.set_member(b"LastPListTag", tag_info.clone());
}

/// The start of a new tag's name, from its ID, in FoundTag and ExtractObject.
fn tag_name(tag: &[u8]) -> Result<Vec<u8>, PerlError> {
    // capitalize words
    let (name, _) = substitute(b"([^A-Za-z])([a-z])", "", true, tag, &mut |s, m| {
        let word = perl::ucfirst(&group(s, m, 2));
        Ok(group(s, m, 1).concat(&word).to_bytes().into_owned())
    })?;
    // remove illegal characters
    Ok(name
        .into_iter()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .collect())
}

/// The information FoundTag and ExtractObject make for a tag that the table
/// lacks.
fn new_tag_info(name: Vec<u8>, is_date: bool) -> Scalar {
    let tag_info = Scalar::new_hash(PerlHash::new());
    hset(&tag_info, b"Name", perl::ucfirst(&Scalar::Str(name)));
    hset(&tag_info, b"List", Scalar::Int(1));
    if is_date {
        hset(&hhash(&tag_info, b"Groups"), b"2", Scalar::from("Time"));
        let print_conv = Scalar::from("$self->ConvertDateTime($val)");
        hset(&tag_info, b"PrintConv", print_conv);
    }
    tag_info
}

/// `$readProc{$size}`: the name of the sub that reads an integer of this
/// size, or a real for a size with 0x100 added.
fn read_proc(size: i64) -> Result<Option<String>, PerlError> {
    let procs = package_var("my %Image::ExifTool::PLIST::readProc")?;
    Ok(match hget(&procs, size.to_string().as_bytes()) {
        Scalar::CodeRef(name) => Some(name.to_string()),
        _ => None,
    })
}

/// `&$proc($dataPt, $pos)` for a sub of `%readProc`.
fn call_read_proc(et: &ExifTool, proc_: &str, data: &[u8], pos: i64) -> Result<Scalar, PerlError> {
    match proc_ {
        "Image::ExifTool::Get8u" => get8u(data, pos),
        "Image::ExifTool::Get16u" => get16u(et, data, pos),
        "Image::ExifTool::PLIST::Get24u" => get24u(data, pos),
        "Image::ExifTool::Get32u" => get32u(et, data, pos),
        "Image::ExifTool::Get64u" => get64(et, data, pos, false),
        "Image::ExifTool::GetFloat" => get_float(et, data, pos),
        "Image::ExifTool::GetDouble" => get_double(et, data, pos),
        other => unreachable!("%readProc sub {other}"),
    }
}

/// `Get24u($dataPt, $off)`: a big-endian 24-bit integer.
fn get24u(data: &[u8], off: i64) -> Result<Scalar, PerlError> {
    perl::unpack_scalar(b"N", &[b"\0", &substr_bytes(data, off, 3)[..]].concat())
}

/// ProcessBinaryPLIST's `%plistInfo`.
struct PlistInfo<'a> {
    raf: &'a mut RandomAccess,
    ref_size: i64,
    ref_proc: String,
    table: Vec<Scalar>,
    tag_table: Option<Scalar>,
    date_format: bool,
    /// How many ExtractObject calls are running. Perl warns on stderr at the
    /// 100th ("Deep recursion on subroutine"), which a list that holds itself
    /// always reaches.
    depth: usize,
}

/// `ExtractObject($et, $plistInfo, $parent)`: the object at the current file
/// position, or undef on error. With a tag table, the entries of a dictionary
/// are handled as tags; `parent` is the ID of the tag that holds it.
fn extract_object(
    et: &mut ExifTool,
    info: &mut PlistInfo,
    parent: Option<&[u8]>,
) -> Result<Scalar, PerlError> {
    info.depth += 1;
    if info.depth >= 100 {
        return Err(PerlError::Unsupported(
            "deep recursion in a property list (a Perl warning)".into(),
        ));
    }
    let val = read_object(et, info, parent);
    info.depth -= 1;
    val
}

/// ExtractObject's body.
fn read_object(
    et: &mut ExifTool,
    info: &mut PlistInfo,
    parent: Option<&[u8]>,
) -> Result<Scalar, PerlError> {
    let mut buff = Vec::new();
    if info.raf.read(&mut buff, 1) != 1 {
        return Ok(Scalar::Undef);
    }
    let type_ = buff[0] >> 4;
    let size = i64::from(buff[0] & 0x0f);
    if type_ == 0 {
        // null/bool/fill
        return Ok(match size {
            0x00 => Scalar::from("<null>"),
            0x08 => Scalar::from("True"),
            0x09 => Scalar::from("False"),
            0x0f => Scalar::from("<fill>"),
            _ => Scalar::Undef,
        });
    }
    if matches!(type_, 1..=3) {
        // int, float or date
        let size = 1 << size;
        let Some(proc_) = read_proc(if type_ == 1 { size } else { size + 0x100 })? else {
            return Ok(Scalar::Undef);
        };
        if info.raf.read(&mut buff, size) as i64 != size {
            return Ok(Scalar::Undef);
        }
        let mut val = call_read_proc(et, &proc_, &buff, 0)?;
        if type_ == 3 {
            // date: dates are referenced to Jan 1, 2001 (11323 days from Unix time zero)
            let time = val.add(&Scalar::Int(11323 * 24 * 3600));
            // (ConvertUnixTime takes its reader from an evaluation's environment)
            let vars = Vars::ValuePtr {
                value_ptr: Scalar::Undef,
            };
            let mut env = EvalEnv { reader: et, vars };
            val = convert_unix_time(&mut env, &time, &Scalar::Int(1), &Scalar::Undef)?;
            info.date_format = true;
        }
        return Ok(val);
    }
    if type_ == 8 {
        // UID
        let size = size + 1;
        if info.raf.read(&mut buff, size) as i64 != size {
            return Ok(Scalar::Undef);
        }
        return match read_proc(size)? {
            Some(proc_) => call_read_proc(et, &proc_, &buff, 0),
            None if size == 16 => {
                require_module("Image::ExifTool::ASF")?;
                Ok(get_guid(&buff))
            }
            None => {
                let hex = perl::unpack_scalar(b"H*", &buff)?;
                Ok(Scalar::from("0x").concat(&hex))
            }
        };
    }
    // $size is the size of the remaining types
    let mut size = Scalar::Int(size);
    if size.num_eq(&Scalar::Int(0x0f)) {
        // size is stored in extra integer object
        size = extract_object(et, info, None)?;
        if !size.is_defined() || !regex::is_match_at(br"^\d+$", "", &size.to_bytes())? {
            return Ok(Scalar::Undef);
        }
    }
    match type_ {
        4 => {
            // data
            if size.num_lt(&Scalar::Int(1_000_000)) || options_get(et, "Binary").is_true() {
                let size = as_offset(&size)?;
                if info.raf.read(&mut buff, size) as i64 != size {
                    return Ok(Scalar::Undef);
                }
            } else {
                buff = [b"Binary data ", &size.to_bytes()[..], b" bytes"].concat();
            }
            // (return reference for binary data)
            Ok(Scalar::new_scalar_ref(Scalar::Str(buff)))
        }
        5 => {
            // ASCII string
            let size = as_offset(&size)?;
            if info.raf.read(&mut buff, size) as i64 != size {
                return Ok(Scalar::Undef);
            }
            Ok(Scalar::Str(buff))
        }
        6 => {
            // UCS-2BE string
            let size = as_offset(&size)? * 2;
            if info.raf.read(&mut buff, size) as i64 != size {
                return Ok(Scalar::Undef);
            }
            // (might as well support surrogates too)
            decode(et, Scalar::Str(buff), b"UTF16")
        }
        10 | 12 | 13 => {
            // array, set or dict: the remaining types store a list of references
            let size = as_offset(&size)?;
            let num = if type_ == 13 { size * 2 } else { size };
            let len = num * info.ref_size;
            if info.raf.read(&mut buff, len) as i64 != len {
                return Ok(Scalar::Undef);
            }
            let mut refs = Vec::new();
            for i in 0..num {
                let ref_ = call_read_proc(et, &info.ref_proc, &buff, i * info.ref_size)?;
                if !ref_.num_lt(&Scalar::Int(info.table.len() as i64)) {
                    return Ok(Scalar::Int(0));
                }
                refs.push(ref_.to_iv() as usize);
            }
            if type_ == 13 {
                return extract_dict(et, info, parent, &refs);
            }
            // extract the referenced objects
            let mut array = Vec::new();
            for ref_ in refs {
                // seek to this object
                if !info.raf.seek(as_offset(&info.table[ref_])?, 0) {
                    return Ok(Scalar::Undef);
                }
                let val = extract_object(et, info, parent)?;
                if val.is_defined() && val.ref_type() != Some("HASH") {
                    array.push(val);
                }
            }
            Ok(Scalar::new_array(array))
        }
        _ => Ok(Scalar::Undef),
    }
}

/// ExtractObject's dictionary branch: `refs` holds the references to the keys,
/// then those to the values.
fn extract_dict(
    et: &mut ExifTool,
    info: &mut PlistInfo,
    parent: Option<&[u8]>,
    refs: &[usize],
) -> Result<Scalar, PerlError> {
    // prevent infinite recursion
    if parent.is_some_and(|p| p.len() > 1000) {
        warn(et, b"Possible deep recursion while parsing PLIST", 0)?;
        return Ok(Scalar::Undef);
    }
    let size = refs.len() / 2;
    // initialize return dictionary (will stay empty if tags are saved)
    let val = Scalar::new_hash(PerlHash::new());
    for i in 0..size {
        // get the entry key
        if !info.raf.seek(as_offset(&info.table[refs[i]])?, 0) {
            return Ok(Scalar::Undef);
        }
        let key = extract_object(et, info, None)?;
        if key.ref_type().is_some() {
            return Err(PerlError::Unsupported(
                "a property list key that is a Perl reference".into(),
            ));
        }
        let key = key.to_bytes().into_owned();
        if key.is_empty() {
            continue; // silently ignore bad dict entries
        }
        // get the entry value
        if !info.raf.seek(as_offset(&info.table[refs[i + size]])?, 0) {
            return Ok(Scalar::Undef);
        }
        // generate an ID for this tag
        let tag = match parent {
            Some(parent) => [parent, b"/", &key].concat(),
            None => key.clone(),
        };
        info.date_format = false;
        let obj = extract_object(et, info, Some(&tag))?;
        if !obj.is_defined() {
            continue;
        }
        let Some(table) = info.tag_table.clone() else {
            // make sure this is a valid structure field name
            let key = if !regex::is_match_at(b"^[-_a-zA-Z0-9]+$", "", &key)? {
                // (generate fake tag name if it had illegal characters)
                format!("Tag{i}").into_bytes()
            } else if !regex::is_match_at(b"^[_a-zA-Z]", "", &key)? {
                // (must begin with alpha or underline)
                [b"_", &key[..]].concat()
            } else {
                key
            };
            hset(&val, &key, obj);
            continue;
        };
        if obj.ref_type() == Some("HASH") {
            continue;
        }
        let tag_info = match get_tag_info(et, &table, &tag, None)?.info() {
            Some(tag_info) => tag_info.clone(),
            None => {
                // (an XML property list gives some IDs another name, and the
                // first value decides whether the tag is a date)
                needs_known_tables("an unknown property list tag")?;
                let mut name = tag_name(&tag)?;
                if name.len() < 2 || regex::is_match_at(b"^[-0-9]", "", &name)? {
                    name = [b"Tag", &perl::ucfirst(&Scalar::Str(name)).to_bytes()[..]].concat();
                }
                let tag_info = new_tag_info(name, info.date_format);
                add_tag_to_table(&table, &tag, tag_info, false)?
            }
        };
        start_tag(et, &tag_info);
        handle_tag(et, &table, &tag, Some(obj), HandleParms::default())?;
    }
    Ok(val)
}

/// `ProcessBinaryPLIST($et, $dirInfo, $tagTablePtr)`: 1 on success, with the
/// top object in Value.
pub(crate) fn process_binary_plist(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    set_byte_order(et, b"MM");

    if let Some(data_pt) = &dir_info.data_pt {
        let mut data = data_pt.borrow().clone();
        let start = dir_info.dir_start.unwrap_or(0);
        let dir_len = dir_info.dir_len.unwrap_or(0);
        if start != 0 || (dir_len != 0 && dir_len != data.len() as i64) {
            data = substr_bytes(&data, start, dir_len);
        }
        let mut raf = RandomAccess::from_data(data);
        return read_binary_plist(et, &mut raf, dir_info, table);
    }
    if !dir_info.raf {
        return Ok(0);
    }
    let mut raf = et.raf.take().expect("open file");
    let result = read_binary_plist(et, &mut raf, dir_info, table);
    et.raf = Some(raf);
    result
}

/// ProcessBinaryPLIST's reading of `$raf`.
fn read_binary_plist(
    et: &mut ExifTool,
    raf: &mut RandomAccess,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    // read and parse the trailer
    let mut buff = Vec::new();
    if !(raf.seek(-32, 2) && raf.read(&mut buff, 32) == 32) {
        return Ok(0);
    }
    let int_size = get8u(&buff, 6)?.to_iv();
    let ref_size = get8u(&buff, 7)?.to_iv();
    let num_obj = get64(et, &buff, 8, false)?;
    let top_obj = get64(et, &buff, 16, false)?;
    let table_off = get64(et, &buff, 24, false)?;

    if !top_obj.num_lt(&num_obj) {
        return Ok(0);
    }
    let (Some(int_proc), Some(ref_proc)) = (read_proc(int_size)?, read_proc(ref_size)?) else {
        return Ok(0);
    };

    // read and parse the offset table
    let num_obj = as_offset(&num_obj)?;
    let table_size = int_size * num_obj;
    if !(raf.seek(as_offset(&table_off)?, 0)
        && raf.read(&mut buff, table_size) as i64 == table_size)
    {
        return Ok(0);
    }
    let table_items = (0..num_obj)
        .map(|i| call_read_proc(et, &int_proc, &buff, i * int_size))
        .collect::<Result<Vec<_>, _>>()?;
    let mut info = PlistInfo {
        raf,
        ref_size,
        ref_proc,
        table: table_items,
        tag_table: table.cloned(),
        date_format: false,
        depth: 0,
    };
    // position file pointer at the top object, and extract it
    let top = as_offset(&info.table[as_offset(&top_obj)? as usize])?;
    if !info.raf.seek(top, 0) {
        return Ok(0);
    }
    let value = extract_object(et, &mut info, None)?;
    let found = value.is_defined();
    dir_info.value = Some(value);
    Ok(i64::from(found))
}

/// `ProcessPLIST($et, $dirInfo, $tagTablePtr)`: read a property list (binary,
/// XML or JSON) from DataPt, or a binary or XML one from RAF; 1 on success, 0
/// if it isn't one.
pub(crate) fn process_plist(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    let start = dir_info.dir_start.unwrap_or(0) as usize;
    let starts_with = |data: &[u8], text| data.get(start..).is_some_and(|d| d.starts_with(text));
    let data = dir_info.data_pt.as_ref().map(|data| data.borrow().clone());
    if data.as_ref().is_none_or(|data| starts_with(data, b"<")) {
        // process XML PLIST data using the XMP module
        dir_info.xmp_parse_opts = Some(xmp_parse_opts());
        let result = process_xmp(et, dir_info, table)?;
        dir_info.xmp_parse_opts = None;
        if result != 0 {
            return Ok(result);
        }
    }
    let data = if dir_info.raf {
        let raf = et.raf.as_mut().expect("open file");
        let mut buff = Vec::new();
        if !raf.seek(0, 0) || raf.read(&mut buff, 64) == 0 {
            return Ok(0);
        }
        buff
    } else {
        match data {
            Some(data) => data,
            None => return Ok(0),
        }
    };
    if starts_with(&data, b"bplist0") {
        // binary PLIST file
        let table = get_tag_table(b"Image::ExifTool::PLIST::Main")?;
        set_file_type(et, Some(b"PLIST"), Some(b"application/x-plist"), None)?;
        et.set_member(b"SET_GROUP1", Scalar::from("PLIST"));
        if process_binary_plist(et, dir_info, table.as_ref())? == 0 {
            error(et, b"Error reading binary PLIST file", false)?;
        }
        et.delete_member(b"SET_GROUP1");
        return Ok(1);
    }
    if data.starts_with(b"{\"") {
        // JSON PLIST
        require_module("Image::ExifTool::JSON")?;
        let table = get_tag_table(b"Image::ExifTool::JSON::Main")?.expect("JSON::Main");
        return process_json(et, dir_info, &table);
    }
    if et.member(b"FILE_EXT").to_bytes().as_ref() == b"PLIST" && data.starts_with(b"\xfe\xff\0") {
        // (have seen very old PLIST files encoded as UCS-2BE with leading BOM)
        error(et, b"Old PLIST format currently not supported", false)?;
        return Ok(1);
    }
    Ok(0)
}
