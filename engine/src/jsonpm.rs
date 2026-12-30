//! Ports of subs from `lib/Image/ExifTool/JSON.pm`, in source order (`json`
//! is the `exiftool` script's `-j` output). JSON files aren't ported.

use crate::exiftool::{
    add_tag_to_table, found_tag, handle_tag, is_special_tag, make_description, make_tag_name,
    options_get, ordered_keys, same_table, substr_bytes, tag_table_keys, HandleParms,
};
use crate::expr::port::{group, substitute};
use crate::import::read_json;
use crate::perl::{ucfirst, PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{aitems, hdelete, hget, needs_known_tables, DirInfo, ExifTool};
use crate::regex;

/// The tagInfo flags ProcessTag passes on (`%flags`), each 1 when set.
#[derive(Clone, Copy, Default)]
pub(crate) struct TagFlags {
    struct_: bool,
    list: bool,
    flat: bool,
}

/// `FoundTag($et, $tagTablePtr, $tag, $val, %flags)`: store a value, adding
/// its tag to the table if it isn't there.
fn found_json_tag(
    et: &mut ExifTool,
    table: &Scalar,
    tag: &[u8],
    val: Scalar,
    flags: TagFlags,
) -> Result<(), PerlError> {
    // special case to reformat ON1 tag names
    // (the file type stays: only a JSON file's changes)
    let on1 = br"^settings\w{8}-\w{4}-\w{4}-\w{4}-\w{12}(Data|Metadata.+)$";
    let (mut tag, _) = substitute(on1, "", false, tag, &mut |s, m| {
        Ok([b"ON1_Settings", &group(s, m, 1).to_bytes()[..]].concat())
    })?;

    // avoid conflict with special table entries
    if is_special_tag(&tag) {
        tag.push(b'!');
    }

    if !hget(table, &tag).is_true() {
        // (the first value of a tag decides its flags, and only ProcessJSON
        // removes the tags that earlier files added)
        if same_table(table, b"Image::ExifTool::CBOR::Main") {
            needs_known_tables("a CBOR tag that isn't in the table")?;
        }
        // use underlines in place of colons in tag name
        let name: Vec<u8> = tag
            .iter()
            .map(|&b| if b == b':' { b'_' } else { b })
            .collect();
        // hack to fix "C2PA" case
        let (name, _) = substitute(b"^c2pa", "i", false, &name, &mut |_, _| Ok(b"C2PA".into()))?;
        let name = make_tag_name(&name);
        let desc = make_description(&name, None)?;
        // hack to get "C2PA" correct
        let (desc, _) = substitute(b"^C2 PA", "", false, &desc, &mut |_, _| Ok(b"C2PA".into()))?;
        let mut info = PerlHash::new();
        info.insert(b"Name".to_vec(), Scalar::Str(name));
        info.insert(b"Description".to_vec(), Scalar::Str(desc));
        for (flag, set) in [
            (&b"Struct"[..], flags.struct_),
            (b"List", flags.list),
            (b"Flat", flags.flat),
            (b"Temporary", true),
        ] {
            if set {
                info.insert(flag.to_vec(), Scalar::Int(1));
            }
        }
        add_tag_to_table(table, &tag, Scalar::new_hash(info), false)?;
    }
    handle_tag(et, table, &tag, Some(val), HandleParms::default())?;
    Ok(())
}

/// `ProcessTag($et, $tagTablePtr, $tag, $val, %flags)`: store a value,
/// expanding structures into flattened tags as required.
///
/// (It never gets as deep as the reader of the value did, so Perl's "Deep
/// recursion" warning comes from there first.)
pub(crate) fn process_tag(
    et: &mut ExifTool,
    table: &Scalar,
    tag: &[u8],
    val: &Scalar,
    flags: TagFlags,
) -> Result<(), PerlError> {
    match val {
        Scalar::HashRef(hash) => {
            let struct_opt = options_get(et, "Struct");
            if struct_opt.is_true() {
                let flags = TagFlags {
                    struct_: true,
                    ..flags
                };
                found_json_tag(et, table, tag, val.clone(), flags)?;
                if !struct_opt.num_gt(&Scalar::Int(1)) {
                    return Ok(());
                }
            }
            // support hashes with ordered keys
            let keys = ordered_keys(&hash.borrow())?;
            for key in keys {
                let mut tg = tag.to_vec();
                if key.first().is_some_and(u8::is_ascii_digit)
                    && regex::is_match_at(br"\d$", "", tag)?
                {
                    tg.push(b'_');
                }
                tg.extend_from_slice(&ucfirst(&Scalar::Str(key.clone())).to_bytes());
                let (tg, _) = substitute(b"([^a-zA-Z])([a-z])", "", true, &tg, &mut |s, m| {
                    let upper = group(s, m, 2).to_bytes().to_ascii_uppercase();
                    Ok([&group(s, m, 1).to_bytes()[..], &upper].concat())
                })?;
                let flags = TagFlags {
                    flat: true,
                    ..flags
                };
                process_tag(et, table, &tg, &hget(val, &key), flags)?;
            }
        }
        Scalar::ArrayRef(_) => {
            let flags = TagFlags {
                list: true,
                ..flags
            };
            for item in aitems(val) {
                process_tag(et, table, tag, &item, flags)?;
            }
        }
        Scalar::Undef => {}
        _ => found_json_tag(et, table, tag, val.clone(), flags)?,
    }
    Ok(())
}

/// `ProcessJSON($et, $dirInfo, $tagTablePtr)` on JSON in DataPt: 1 on
/// success, 0 if it isn't recognized.
pub(crate) fn process_json(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let Some(data_pt) = &dir_info.data_pt else {
        return Err(PerlError::Unsupported("reading a JSON file".into()));
    };
    let mut data = data_pt.borrow().clone();
    let start = dir_info.dir_start.unwrap_or(0);
    let len = dir_info.dir_len.unwrap_or(0);
    if start != 0 || (len != 0 && len != data.len() as i64) {
        data = substr_bytes(&data, start, len);
    }
    // extract as a block if requested
    let block_info = dir_info.block_info.clone().unwrap_or_default();
    if block_info.is_true() {
        let block_name = hget(&block_info, b"Name").to_bytes().to_ascii_lowercase();
        let block_extract = options_get(et, "BlockExtract");
        if block_extract.is_true()
            || hget(&et.member(b"REQ_TAG_LOOKUP"), &block_name).is_true()
            || (et.member(b"TAGS_FROM_FILE").is_true()
                && !hget(&et.member(b"EXCL_TAG_LOOKUP"), &block_name).is_true())
        {
            found_tag(et, &block_info, Scalar::Str(data.clone()), &[])?;
            if block_extract.num_gt(&Scalar::Int(1)) {
                return Ok(1);
            }
        }
    }

    // read information from JSON file into database structure
    let Some(database) = read_json(et, RandomAccess::from_data(data))? else {
        return Ok(0);
    };

    // remove any old tag definitions in case they change flags
    for key in tag_table_keys(table) {
        if hget(&hget(table, &key), b"Temporary").is_true() {
            hdelete(table, &key);
        }
    }

    // extract tags from JSON database
    for info in database.values() {
        let Scalar::HashRef(hash) = info else {
            unreachable!("ReadJSON keeps only hashes");
        };
        let keys = ordered_keys(&hash.borrow())?;
        for tag in keys {
            let val = hget(info, &tag);
            // (ignore SourceFile if generated automatically by ReadJSON)
            if tag == b"SourceFile" && val.to_bytes().as_ref() == b"*" {
                continue;
            }
            process_tag(et, table, &tag, &val, TagFlags::default())?;
        }
    }
    Ok(1)
}
