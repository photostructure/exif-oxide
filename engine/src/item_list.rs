//! QuickTime.pm's reading of the ItemList table: ProcessKeys, and the parts
//! of ProcessMOV for `data` atoms and iTunesInfo triplets.

use crate::exiftool::{
    add_tag_to_table, decode, found_tag, get_tag_info, get_tag_table, read_value, truncate_at_null,
};
use crate::perl::{Match, PerlError, PerlHash, Scalar};
use crate::quicktime::{get_lang_code, get_lang_info_qt, hget2, qt_var, s};
use crate::reader::{
    aitems, apush, hdelete, hget, hkeys, hset, needs_known_tables, same_ref, DirInfo, ExifTool,
    PACKAGES,
};
use crate::regex;

/// `QuickTimeFormat($flags, $len)`: the format of a `data` atom's value.
fn quicktime_format(flags: u32, len: usize) -> Option<&'static str> {
    match (flags, len) {
        (0x15, 1) => Some("int8s"),
        (0x15, 2) => Some("int16s"),
        (0x15, 4) => Some("int32s"),
        (0x15, 8) => Some("int64s"),
        (0x16, 1) => Some("int8u"),
        (0x16, 2) => Some("int16u"),
        (0x16, 4) => Some("int32u"),
        (0x16, 8) => Some("int64u"),
        (0x17, _) => Some("float"),
        (0x18, _) => Some("double"),
        (0, 1) => Some("int8u"),
        (0, 2) => Some("int16u"),
        _ => None,
    }
}

/// `ProcessKeys($et, $dirInfo, $tagTablePtr)`: put the tags that a list of
/// key names stands for in the ItemList table, under the count of this list
/// and the index of the name. They stay there for the files read later,
/// whose lists replace them.
pub(crate) fn process_keys(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.as_ref().expect("DataPt").borrow();
    let dir_len = data.len();
    let mut pos = 8;
    let mut index = 1;
    // increment key count for this directory
    let keys_count = et.member(b"KeysCount").add(&Scalar::Int(1));
    et.set_member(b"KeysCount", keys_count.clone());
    let lists = |name: &[u8]| get_tag_table(name).map(|t| t.expect("table in QuickTime.pm"));
    let item_list = lists(b"Image::ExifTool::QuickTime::ItemList")?;
    let user_data = lists(b"Image::ExifTool::QuickTime::UserData")?;
    while pos + 4 < dir_len {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().expect("4 bytes")) as usize;
        if len < 8 || pos + len > dir_len {
            break;
        }
        hdelete(table, index.to_string().as_bytes());
        let ns = &data[pos + 4..pos + 8];
        let mut tag = data[pos + 8..pos + len].to_vec();
        truncate_at_null(&mut tag);
        let full = tag.clone();
        if ns == b"mdta" {
            // remove apple quicktime domain
            if let Some(m) = regex::find_at(br"^com\.(apple\.quicktime\.)?", "", &tag, 0)? {
                tag.drain(..m.end);
            }
        }
        if !Scalar::Str(tag.clone()).is_true() {
            tag = [b"Tag_", ns].concat();
        }
        let short = tag.clone();
        let mut find = |list: &Scalar, tag: &[u8]| -> Result<Option<Scalar>, PerlError> {
            let info = get_tag_info(et, list, tag, None)?.info().cloned();
            // IDs that reading adds to ItemList and UserData: `1.2` for a key,
            // `(c)abc` for an unknown atom, `(c)nam-fra`, and `Track1name`
            let added = br"^(\d+\.\d|\xa9...$|....-|Track\d+....)";
            if info.is_none() && !same_ref(list, table) && regex::is_match_at(added, "s", tag)? {
                needs_known_tables("a key named like a tag added while reading")?;
            }
            Ok(info)
        };
        let tag_info = 'found: loop {
            // also try ItemList and UserData tables
            for table in [table, &item_list, &user_data] {
                if let Some(info) = find(table, &tag)? {
                    break 'found Some(info);
                }
            }
            // (I have some samples where the tag is a reversed ItemList or UserData tag ID)
            if regex::is_match_at(br"^\w{3}\xa9$", "", &tag)? {
                tag = vec![tag[3], tag[2], tag[1], tag[0]];
                break match find(&item_list, &tag)? {
                    Some(info) => Some(info),
                    None => find(&user_data, &tag)?,
                };
            }
            if tag == full {
                tag = short;
                break None;
            }
            tag.clone_from(&full);
        };
        let new_info = match tag_info {
            Some(info) => Some(keys_tag_info(&info, table)),
            None => unknown_key_info(&tag)?,
        };
        // substitute this tag in the ItemList table with the given index
        let id = [&keys_count.to_bytes()[..], format!(".{index}").as_bytes()].concat();
        let old_info = hget(&item_list, &id);
        if matches!(old_info, Scalar::HashRef(_)) {
            // delete other languages too if they exist
            let others = hget(&old_info, b"OtherLang");
            if others.is_true() {
                for other in aitems(&others) {
                    hdelete(&item_list, &other.to_bytes());
                }
            }
            hdelete(&item_list, &id);
        }
        if let Some(info) = new_info {
            hset(&info, b"KeysID", Scalar::Str(tag)); // save original ID for use in family 7 group name
            add_tag_to_table(&item_list, &id, info, false)?;
        }
        pos += len;
        index += 1;
    }
    Ok(1)
}

/// Remove the tags of earlier files' keys from the ItemList table: ExifTool
/// may have replaced them for a file that the engine didn't answer.
pub(crate) fn forget_keys() {
    let name = b"Image::ExifTool::QuickTime::ItemList";
    let Some(item_list) = PACKAGES.with(|p| p.borrow().all_tables.get(&name[..]).cloned()) else {
        return;
    };
    for id in hkeys(&item_list) {
        if regex::is_match_at(br"^\d+\.\d", "", &id).expect("a valid pattern") {
            hdelete(&item_list, &id);
        }
    }
}

/// ProcessKeys' copy of a tag's information for a new Keys tag.
fn keys_tag_info(info: &Scalar, table: &Scalar) -> Scalar {
    let new_info = Scalar::new_hash(PerlHash::new());
    for key in [
        &b"Name"[..],
        b"Format",
        b"ValueConv",
        b"ValueConvInv",
        b"PrintConv",
        b"PrintConvInv",
        b"Writable",
        b"SubDirectory",
    ] {
        hset(&new_info, key, hget(info, key));
    }
    if !hget(info, b"Writable").is_defined() {
        hset(&new_info, b"Writable", Scalar::Int(1));
    }
    let groups = Scalar::new_hash(PerlHash::new());
    let old_groups = hget(info, b"Groups");
    if old_groups.is_true() {
        for key in hkeys(&old_groups) {
            hset(&groups, &key, hget(&old_groups, &key));
        }
    }
    for family in [b"0", b"1", b"2"] {
        if !hget(&groups, family).is_true() {
            hset(&groups, family, hget2(table, b"GROUPS", family));
        }
    }
    // set Keys group.  This is necessary for logic when reading the associated ItemList entry,
    // but note that the group name will be overridden by TAG_EXTRA G1 for tags in a track
    hset(&groups, b"1", s("Keys"));
    hset(&new_info, b"Groups", groups);
    new_info
}

/// ProcessKeys' information for a key that isn't in the tables, if its name
/// is reasonable.
fn unknown_key_info(tag: &[u8]) -> Result<Option<Scalar>, PerlError> {
    if !regex::is_match_at(br"^[-\w. ]+$", "", tag)? && !regex::is_match_at(br"\w{4}", "", tag)? {
        return Ok(None);
    }
    let mut name = tag.to_vec();
    name[..1].make_ascii_uppercase();
    name.retain(|b| b.is_ascii_alphanumeric() || b"-_. ".contains(b));
    fn group<'a>(text: &'a [u8], m: &Match, n: usize) -> &'a [u8] {
        regex::group(text, m, n).unwrap_or_default()
    }
    name = regex::replace_all(br"[. ]+(.?)", "", &name, &mut |text: &[u8], m: &Match| {
        Ok(group(text, m, 1).to_ascii_uppercase())
    })?
    .0;
    name = regex::replace_all(br"_([a-z])", "", &name, &mut |text: &[u8], m: &Match| {
        Ok([b"_", &group(text, m, 1).to_ascii_uppercase()[..]].concat())
    })?
    .0;
    name = regex::replace_all(
        br"([a-z])_([A-Z])",
        "",
        &name,
        &mut |text: &[u8], m: &Match| Ok([group(text, m, 1), group(text, m, 2)].concat()),
    )?
    .0;
    if name.len() < 2 {
        name = [b"Tag_", &name[..]].concat();
    }
    let info = Scalar::new_hash(PerlHash::new());
    let groups = Scalar::new_hash(PerlHash::new());
    hset(&groups, b"1", s("Keys"));
    hset(&info, b"Name", Scalar::Str(name));
    hset(&info, b"Groups", groups);
    Ok(Some(info))
}

/// ProcessMOV's branch for atoms containing `data` atoms: the keys of their
/// tags.
pub(crate) fn data_atoms(
    et: &mut ExifTool,
    info: &Scalar,
    val: &[u8],
) -> Result<Vec<Option<Vec<u8>>>, PerlError> {
    let int32u = |pos: usize| u32::from_be_bytes(val[pos..pos + 4].try_into().expect("4 bytes"));
    let int16u = |pos: usize| u16::from_be_bytes([val[pos], val[pos + 1]]);
    let mut found = Vec::new();
    // (currently ignore contained atoms: 'itif', 'name', etc.)
    let mut pos = 0;
    while pos + 16 <= val.len() {
        let mut len = int32u(pos) as usize;
        let type_ = &val[pos + 4..pos + 8];
        let flags = int32u(pos + 8);
        let (ctry, lang) = (int16u(pos + 12), int16u(pos + 14));
        if pos + len > val.len() || len == 0 {
            break;
        }
        let mut value = Scalar::Undef;
        if type_ == b"data" && len >= 16 {
            pos += 16;
            len -= 16;
            value = data_value(et, info, &val[pos..pos + len], flags)?;
        }
        let mut lang_info = info.clone();
        if let Some(code) = get_lang_code(lang, ctry) {
            // get tagInfo for other language
            lang_info = get_lang_info_qt(et, info, &code)?;
            // save other language tag ID's so we can delete later if necessary
            if !hget(info, b"OtherLang").is_true() {
                hset(info, b"OtherLang", Scalar::new_array(Vec::new()));
            }
            apush(&hget(info, b"OtherLang"), hget(&lang_info, b"TagID"));
        }
        if value.is_defined() {
            // use "Keys" in path instead of ItemList if this was defined by a Keys tag
            // (the only reason for this is to have "Keys" in the family 5 group name)
            // Note that the Keys group is specifically set by the ProcessKeys routine,
            // even though this tag would be in the ItemList table
            let is_keys = hget2(info, b"Groups", b"1").to_bytes().as_ref() == b"Keys";
            let path = et.member(b"PATH");
            let old_dir = is_keys.then(|| set_last(&path, s("Keys")));
            found.push(found_tag(et, &lang_info, value, &[])?);
            if let Some(old_dir) = old_dir {
                set_last(&path, old_dir);
            }
        }
        pos += len;
    }
    Ok(found)
}

/// `$$et{PATH}[-1] = $value`: the element it replaces.
fn set_last(path: &Scalar, value: Scalar) -> Scalar {
    let Scalar::ArrayRef(items) = path else {
        panic!("not an array reference: {path:?}")
    };
    std::mem::replace(
        items.borrow_mut().last_mut().expect("in a directory"),
        value,
    )
}

/// The value of a `data` atom, whose flags are its format (ref 12):
/// 0x0=binary, 0x1=UTF-8, 0x2=UTF-16, 0x3=ShiftJIS, 0x4=UTF-8, 0x5=UTF-16,
/// 0xd=JPEG, 0xe=PNG, 0x15=signed int, 0x16=unsigned int, 0x17=float,
/// 0x18=double, 0x1b=BMP, 0x1c='meta' atom.
fn data_value(
    et: &mut ExifTool,
    info: &Scalar,
    data: &[u8],
    flags: u32,
) -> Result<Scalar, PerlError> {
    let value = Scalar::Str(data.to_vec());
    let encoding = hget(&qt_var("%stringEncoding")?, flags.to_string().as_bytes());
    if encoding.is_true() {
        // handle all string formats
        let value = decode(et, value, &encoding.to_bytes())?;
        let mut value = value.to_bytes().into_owned();
        // (shouldn't be null terminated, but some software writes it anyway)
        if !hget(info, b"Binary").is_true() {
            if let Some(m) = regex::find_at(br"\0$", "", &value, 0)? {
                value.drain(m.start..m.end);
            }
        }
        return Ok(Scalar::Str(value));
    }
    let mut format = hget(info, b"Format");
    if !format.is_true() {
        format = quicktime_format(flags, data.len()).map_or(Scalar::Undef, s);
    } else if regex::is_match_at(br"^int\d+[us]$", "", &format.to_bytes())? {
        let sign = if format.to_bytes().ends_with(b"s") {
            "s"
        } else {
            "u"
        };
        // adjust integer to available length (but not int64)
        let fmt = match data.len() {
            1 => Some("int8"),
            2 => Some("int16"),
            4 => Some("int32"),
            _ => None,
        };
        if let Some(fmt) = fmt {
            format = s(&format!("{fmt}{sign}"));
        }
    }
    if format.is_true() {
        let count = Some(hget(info, b"Count")).filter(Scalar::is_defined);
        let count = count.map(|n| n.to_iv());
        let len = Some(data.len() as i64);
        return Ok(read_value(et, data, 0, &format.to_bytes(), count, len, false)?.0);
    }
    // make binary data a scalar reference unless a ValueConv exists
    Ok(if hget(info, b"ValueConv").is_true() {
        value
    } else {
        Scalar::new_scalar_ref(value)
    })
}

/// ProcessMOV's handling of the `data` of an iTunesInfo triplet: the ID, tag
/// information and value of the tag that its mean and name stand for.
pub(crate) fn triplet_tag(
    et: &mut ExifTool,
    table: &Scalar,
    mean: &Scalar,
    triplet_name: &Scalar,
    val: &Scalar,
) -> Result<(Vec<u8>, Scalar, Scalar), PerlError> {
    let triplet_name = triplet_name.to_bytes();
    let mut tag = triplet_name.to_vec();
    // add 'mean' to name unless it is 'com.apple.iTunes'
    let mean = mean.to_bytes();
    if *mean != *b"com.apple.iTunes" {
        tag = [&mean[..], b"/", &tag].concat();
    }
    let val_pt = Scalar::new_scalar_ref(val.clone());
    let args = Some((val_pt, Scalar::Undef, Scalar::Undef));
    let info = match get_tag_info(et, table, &tag, args)?.info() {
        Some(info) => info.clone(),
        None => {
            // (`a/b` is also the ID of a tag `a/b` whose mean is com.apple.iTunes)
            if tag.contains(&b'/') {
                needs_known_tables("an iTunesInfo tag with a slash in its ID")?;
            }
            let mut name = triplet_name.to_vec();
            name.retain(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
            let desc = triplet_name
                .iter()
                .map(|&b| if b == b'_' { b' ' } else { b });
            let info = Scalar::new_hash(PerlHash::new());
            hset(&info, b"Name", Scalar::Str(name));
            hset(&info, b"Description", Scalar::Str(desc.collect()));
            add_tag_to_table(table, &tag, info, false)?
        }
    };
    // ignore 8-byte header
    let val = val.to_bytes();
    let val = val.get(8..).unwrap_or(&val).to_vec();
    // extract as binary if it contains any non-ASCII or control characters
    let binary = !hget(&info, b"Format").is_true()
        && !hget(&info, b"SubDirectory").is_true()
        && !val.iter().all(|b| (0x20..=0x7e).contains(b));
    let val = Scalar::Str(val);
    let val = if binary {
        Scalar::new_scalar_ref(val)
    } else {
        val
    };
    hset(&info, b"List", Scalar::Int(1)); // (allow any of these tags to have multiple data elements)
    Ok((tag, info, val))
}
