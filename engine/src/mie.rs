//! Ports of subs from `lib/Image/ExifTool/MIE.pm`, reading, in source order.

use crate::exiftool::{
    add_tag_to_table, decode, found_tag, get32u, get64, get_tag_info, get_tag_table, options_get,
    process_directory, read_value, set_byte_order, set_file_type, the_raf, truncate_at_null, warn,
};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{
    hexists, hget, hhash, hset, needs_known_tables, new_data_pt, package_var, DirInfo, ExifTool,
};
use crate::regex;
use crate::writer;
use crate::xmp::pack_c0u;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// GetGroup's names for a tag whose family 1 group is a MIE group: for MIE-Doc,
/// also MIE1, MIE1-Doc, MIE-Doc1 and MIE1-Doc1, and for MIE2-Doc3, also MIE2,
/// MIE-Doc3, MIE2-Doc and MIE-Doc. None for another group.
pub(crate) fn group_names(group1: &[u8]) -> Result<Vec<Scalar>, PerlError> {
    let Some(m) = regex::find_at(br"^MIE(\d*)-(.+?)(\d*)$", "", group1, 0)? else {
        return Ok(Vec::new());
    };
    let part = |n| regex::group(group1, &m, n).expect("every group matches");
    let (main, name, sub) = (part(1), part(2), part(3));
    let true_ = |n: &[u8]| Scalar::from(n).is_true();
    let one = |n: &[u8]| {
        if true_(n) {
            b"".to_vec()
        } else {
            b"1".to_vec()
        }
    };
    let first = if true_(main) { main } else { b"1" };
    Ok([
        [b"MIE", first].concat(),
        [b"MIE", &one(main)[..], b"-", name, sub].concat(),
        [b"MIE", main, b"-", name, &one(sub)].concat(),
        [b"MIE", &one(main)[..], b"-", name, &one(sub)].concat(),
    ]
    .map(Scalar::Str)
    .to_vec())
}

/// `GetLangInfo($tagInfo, $langCode)`: the tag information for one language
/// of a tag, or `None` (undef) for a wrong code or a tag that isn't a string.
fn get_lang_info(tag_info: &Scalar, lang_code: &[u8]) -> Result<Option<Scalar>, PerlError> {
    // check for properly formatted language code
    if !regex::is_match_at(b"^[a-z]{2}([-_])[A-Z]{2}$", "", lang_code)? {
        return Ok(None);
    }
    // use '_' as a separator, but recognize '_' or '-'
    let lang_code: Vec<u8> = lang_code
        .iter()
        .map(|&b| if b == b'-' { b'_' } else { b })
        .collect();
    // can only set locale on string types
    let writable = hget(tag_info, b"Writable");
    if writable.is_true() && *writable.to_bytes() != *b"string" {
        return Ok(None);
    }
    writer::get_lang_info(tag_info, &lang_code).map(Some)
}

/// `ReadMIEValue($dataPt, $offset, $format, $count, $size, $ratPt)` for all of
/// `data` (offset 0, no count): ReadValue with the UTF formats, whose values
/// become UTF-8. Also returns the text of rational values.
fn read_mie_value(
    et: &ExifTool,
    data: &[u8],
    format: &[u8],
) -> Result<(Scalar, Option<Vec<u8>>), PerlError> {
    let Some(m) = regex::find_at(b"^(utf(8|16|32)|string)", "", format, 0)? else {
        // read 'free' as 'undef'
        let format = if format == b"free" { b"undef" } else { format };
        return read_value(et, data, 0, format, None, Some(data.len() as i64), true);
    };
    let mut val = match regex::group(format, &m, 1).expect("group 1") {
        // read the 8-bit string
        b"utf8" | b"string" => data.to_vec(),
        // convert to UTF8: pack('C0U*', unpack("x$offset$fmt$size", $$dataPt))
        utf => {
            let big = et.byte_order == *b"MM";
            let mut text = Vec::new();
            for char in data.chunks_exact(if utf == b"utf16" { 2 } else { 4 }) {
                let add = |code: i64, &byte: &u8| code << 8 | i64::from(byte);
                let code = if big {
                    char.iter().fold(0, add)
                } else {
                    char.iter().rev().fold(0, add)
                };
                text.extend(pack_c0u(&Scalar::Int(code))?);
            }
            text
        }
    };
    // truncate at null unless this is a list
    // (strings shouldn't have a null, but just in case)
    if !format.ends_with(b"_list") {
        truncate_at_null(&mut val);
    }
    Ok((Scalar::Str(val), None))
}

/// ProcessMIEGroup's tag information for an element that isn't free space. One
/// for an unknown tag is added to the table. `None` for an invalid name.
fn element_tag_info(
    et: &mut ExifTool,
    table: &Scalar,
    tag: &[u8],
) -> Result<Option<Scalar>, PerlError> {
    if let Some(info) = get_tag_info(et, table, tag, None)?.info() {
        return Ok(Some(info.clone()));
    }
    // extract tags with locale code
    if regex::is_match_at(br"\W", "", tag)? {
        let Some(m) = regex::find_at(br"^(\w+)-([a-z]{2}_[A-Z]{2})$", "", tag, 0)? else {
            warn(et, b"Invalid MIE tag name", 0)?;
            return Ok(None);
        };
        let base_tag = regex::group(tag, &m, 1).expect("group 1");
        let lang_code = regex::group(tag, &m, 2).expect("group 2");
        let base = get_tag_info(et, table, base_tag, None)?.info().cloned();
        // (an unknown tag's name in a language depends on whether the tag itself
        //  was added first; AddTagToTable sets Hidden)
        if base.as_ref().is_none_or(|b| hexists(b, b"Hidden")) {
            needs_known_tables("an unknown MIE tag with a language")?;
        }
        if let Some(base) = base {
            let lang_info = get_lang_info(&base, lang_code)?;
            if lang_info.is_some() {
                return Ok(lang_info);
            }
        }
    }
    // extract unknown tags if specified
    let info = PerlHash::from([
        (b"Name".to_vec(), Scalar::from(tag)),
        (b"Writable".to_vec(), Scalar::Int(0)),
        (
            b"PrintConv".to_vec(),
            Scalar::CodeRef("Image::ExifTool::LimitLongValues".into()),
        ),
    ]);
    add_tag_to_table(table, tag, Scalar::new_hash(info), false).map(Some)
}

/// `ProcessMIEGroup($et, $dirInfo, $tagTablePtr)`: the elements of a group, up
/// to its terminator, from the current position on. Returns the message for a
/// group that ends in another way. `data` is the `$raf` that isn't
/// `$$self{RAF}`, if any, and `depth` counts the calls that are running.
/// (Nothing here was compressed: that is Unsupported.)
fn process_mie_group(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_name: &[u8],
    parent: Option<&[u8]>,
    table: &Scalar,
    depth: usize,
) -> Result<Option<Vec<u8>>, PerlError> {
    if depth >= 100 {
        return unsupported("deep recursion in MIE groups (a Perl warning)");
    }
    let not_utf8 = *et.option("Charset").to_bytes() != *b"UTF8";
    let mut msg = None;
    let mut buff = Vec::new();
    let mut ok = false;
    let mut mime = Scalar::Undef;
    let mut last_tag = Vec::new();

    // get group 1 names: $grp doesn't have numbers (eg. 'MIE-Doc'),
    // and $grp1 does (eg. 'MIE1-Doc1')
    let cnt = et.member_hash(b"MIE_COUNT");
    let increment = |name: &str| {
        let n = hget(&cnt, name.as_bytes()).to_iv() + 1;
        hset(&cnt, name.as_bytes(), Scalar::Int(n));
        n
    };
    let grp = hget(&hget(table, b"GROUPS"), b"1");
    let grp = String::from_utf8_lossy(&grp.to_bytes()).into_owned();
    let numbered = |n: i64| match n {
        2.. => grp.replacen("MIE-", &format!("MIE{n}-"), 1),
        _ => grp.clone(),
    };
    let grp1 = if grp == "MIE-Main" {
        numbered(increment(&grp))
    } else {
        let grp1 = numbered(hget(&cnt, b"MIE-Main").to_iv());
        match increment(&grp1) {
            n @ 2.. => format!("{grp1}{n}"),
            _ => grp1,
        }
    };
    // set group1 name for all tags extracted from this group
    let grp1 = Scalar::from(&grp1[..]);
    et.set_member(b"SET_GROUP1", grp1.clone());

    // process all MIE elements
    loop {
        let raf = the_raf(et, data);
        if raf.read(&mut buff, 4) != 4 {
            break;
        }
        let (sync, format, tag_len) = (buff[0], buff[1], i64::from(buff[2]));
        let mut val_len = i64::from(buff[3]);
        if sync != b'~' {
            msg = Some(b"Invalid sync byte".to_vec());
            break;
        }

        // read tag name
        let mut tag = Vec::new();
        let mut units = None;
        if tag_len != 0 {
            if raf.read(&mut tag, tag_len) as i64 != tag_len {
                break;
            }
            if tag < last_tag {
                warn(
                    et,
                    &[b"MIE tag '", &tag[..], b"' out of sequence"].concat(),
                    0,
                )?;
            }
            last_tag = tag.clone();
            // separate units from tag name if they exist
            if let Some(m) = regex::find_at(br"\((.*)\)$", "", &tag, 0)? {
                units = regex::group(&tag, &m, 1).map(<[u8]>::to_vec);
                tag.drain(m.start..m.end);
            }
        }

        // get multi-byte value length if necessary
        if val_len > 252 {
            let n = 1 << (256 - val_len);
            if the_raf(et, data).read(&mut buff, n) as i64 != n {
                break;
            }
            let fmt = format!("int{}u", n * 8);
            let (len, _) = read_value(et, &buff, 0, fmt.as_bytes(), Some(1), Some(n), false)?;
            if len.num_gt(&Scalar::Int(0x7fff_ffff)) {
                let too_long = b" (DataLength > 2GB not yet supported)";
                msg = Some([b"Can't read ", &tag[..], too_long].concat());
                break;
            }
            val_len = len.to_iv();
        }

        // all done if we reached the group terminator
        if tag_len == 0 {
            // skip over terminator data block
            ok = val_len == 0 || the_raf(et, data).seek(val_len, 1);
            break;
        }

        // get tag information hash unless this is free space
        let tag_info = if format == 0x80 {
            None
        } else {
            element_tag_info(et, table, &tag)?
        };

        // read value and uncompress if necessary
        let format_code = (format & 0xfb).to_string();
        let format_str = package_var("my %Image::ExifTool::MIE::mieFormat")?;
        let format_str = hget(&format_str, format_code.as_bytes());
        let format_str = if format_str.is_true() {
            format_str.to_bytes().into_owned()
        } else {
            b"undef".to_vec()
        };
        let compressed = format & 0x04 != 0;
        let mut value = Vec::new();
        if tag_info.is_some() || (format_str == b"MIE" && compressed) {
            if the_raf(et, data).read(&mut value, val_len) as i64 != val_len {
                break;
            }
            if compressed {
                return unsupported("compressed MIE element");
            }
        }

        // process this tag
        if format_str == b"MIE" {
            // process MIE directory
            if tag_info.is_none() && val_len != 0 {
                return unsupported("data in a MIE group with an invalid name (Perl warns)");
            }
            let subdir = tag_info.map_or(Scalar::Undef, |info| hget(&info, b"SubDirectory"));
            let mut sub_name = Scalar::Undef;
            let sub_table = if subdir.is_true() {
                sub_name = hget(&subdir, b"DirName");
                let name = hget(&subdir, b"TagTable").to_bytes().into_owned();
                let sub_table = get_tag_table(&name)?.expect("the SubDirectory's table");
                // (an element for EXIF, IPTC, ... that has the format of a group)
                let proc_ = hget(&sub_table, b"PROCESS_PROC");
                if !matches!(&proc_, Scalar::CodeRef(p) if **p == *"Image::ExifTool::MIE::ProcessMIE")
                {
                    let name = String::from_utf8_lossy(&name).into_owned();
                    return unsupported(format!("MIE group with the table {name}"));
                }
                sub_table
            } else {
                get_tag_table(b"Image::ExifTool::MIE::Unknown")?.expect("MIE::Unknown")
            };
            let sub_name = if sub_name.is_true() {
                sub_name.to_bytes().into_owned()
            } else {
                tag
            };
            // read from uncompressed data instead if necessary
            let mut sub_data = (val_len != 0).then(|| RandomAccess::from_data(value));
            let sub_raf = if sub_data.is_some() {
                &mut sub_data
            } else {
                &mut *data
            };

            let old_order = et.byte_order;
            set_byte_order(et, if format & 0x08 != 0 { b"II" } else { b"MM" });
            let parent = Some(dir_name);
            msg = process_mie_group(et, sub_raf, &sub_name, parent, &sub_table, depth + 1)?;
            set_byte_order(et, &old_order);
            et.set_member(b"SET_GROUP1", grp1.clone()); // restore this group1 name
            if msg.is_some() {
                break;
            }
        } else if let Some(tag_info) = tag_info {
            // process MIE data format types
            // extract tag value
            let (mut val, rational) = read_mie_value(et, &value, &format_str)?;
            if !val.is_defined() {
                warn(et, &[b"Error reading ", &tag[..], b" value"].concat(), 0)?;
                val = Scalar::from("<err>");
            }
            // save type or mime type
            if tag == b"0Type" || tag == b"2MIME" {
                mime = val.clone();
            }
            let subdir = hget(&tag_info, b"SubDirectory");
            if subdir.is_true() {
                let sub_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?
                    .expect("the SubDirectory's table");
                let mut subdir_info = DirInfo {
                    dir_name: Some(hget(&tag_info, b"Name").to_bytes().into_owned()),
                    data_pt: Some(new_data_pt(value)),
                    data_len: Some(val_len),
                    dir_start: Some(0),
                    dir_len: Some(val_len),
                    parent: Some(dir_name.to_vec()),
                    data_pos: Some(0), // (relative to Base)
                    base: Some(the_raf(et, data).tell() as i64 - val_len),
                    ..DirInfo::default()
                };
                // reset PROCESSED lookup for each MIE directory
                // (there is no possibility of double-processing a MIE directory)
                et.set_member(b"PROCESSED", Scalar::new_hash(PerlHash::new()));
                let process_proc = hget(&subdir, b"ProcessProc");
                et.delete_member(b"SET_GROUP1");
                et.delete_member(b"NO_LIST");
                process_directory(et, &mut subdir_info, &sub_table, Some(&process_proc))?;
                et.set_member(b"SET_GROUP1", grp1.clone());
                et.set_member(b"NO_LIST", Scalar::Int(1));
            } else {
                // convert to specified character set if necessary
                if not_utf8 && (format_str.starts_with(b"utf") || format_str.starts_with(b"string"))
                {
                    val = decode(et, val, b"UTF8")?;
                }
                let mut list = None;
                if format_str.ends_with(b"_list") {
                    // (MIE.pm writes no list for another tag, whose conversions,
                    //  Composite tags or output can warn or print an address)
                    if units.is_none() && !hget(&tag_info, b"List").is_true() {
                        return unsupported("a list in a MIE tag that isn't a List");
                    }
                    // split list value into separate strings
                    list = Some(regex::split(br"\0", "", &val, 0)?);
                }
                val = match (list, units) {
                    (list, Some(units)) => {
                        // convert string list to number list
                        let val = list.map_or(val, |vals| perl::join(&Scalar::from(" "), &vals));
                        // add units to value if specified
                        Scalar::Str([&val.to_bytes()[..], b"(", &units, b")"].concat())
                    }
                    (Some(vals), None) => Scalar::new_array(vals),
                    (None, None) => val,
                };
                let key = found_tag(et, &tag_info, val, &[])?;
                if let (Some(key), Some(rational)) = (key, rational) {
                    let extra = hhash(&et.member_hash(b"TAG_EXTRA"), &key);
                    hset(&extra, b"Rational", Scalar::Str(rational));
                }
            }
        } else {
            // skip over unknown information or free bytes
            if !the_raf(et, data).seek(val_len, 1) {
                msg = Some(b"Seek error".to_vec());
                break;
            }
        }
    }
    // modify MIME type if necessary
    let has_parent = parent.is_some_and(|p| Scalar::from(p).is_true());
    if mime.is_true() && !has_parent {
        modify_mime_type(et, &mime)?;
    }
    if !ok && msg.is_none() {
        msg = Some(b"Unexpected end of file".to_vec());
    }
    Ok(msg)
}

/// ExifTool.pm `ModifyMimeType($self, $mime)`, which only MIE.pm calls: the
/// MIME type of the file with that of the file inside it, given by its MIME
/// type or its file type.
fn modify_mime_type(et: &mut ExifTool, mime: &Scalar) -> Result<(), PerlError> {
    let mut mime = mime.to_bytes().into_owned();
    if !mime.contains(&b'/') {
        let known = hget(&package_var("%Image::ExifTool::mimeType")?, &mime);
        if !known.is_true() {
            return Ok(());
        }
        mime = known.to_bytes().into_owned();
    }
    let values = et.member_hash(b"VALUE");
    let old = hget(&values, b"MIMEType");
    if !old.is_defined() {
        found_tag(et, &Scalar::from("MIMEType"), Scalar::Str(mime), &[])?;
        return Ok(());
    }
    // my ($a, $b) = split '/', $old;  my ($c, $d) = split '/', $mime;
    let old = old.to_bytes().into_owned();
    let Some(b) = old.split(|&b| b == b'/').nth(1) else {
        // (from an unknown tag of this name)
        return unsupported("a MIMEType without a '/' (Perl warns)");
    };
    let mut parts = mime.split(|&b| b == b'/');
    let c = parts.next().expect("one part");
    let d = parts.next().expect("a MIME type");
    let d = d.strip_prefix(b"x-").unwrap_or(d);
    let new = Scalar::Str([c, b"/", b, b"-", d].concat());
    hset(&values, b"MIMEType", new);
    Ok(())
}

/// ProcessMIE's search for a trailer that ends `$$dirInfo{Offset}` bytes before
/// the end of the file. Goes to the start of its first group, and sets DataPos
/// and DirLen. False if there is none.
fn find_trailer(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
) -> Result<bool, PerlError> {
    let mut buff = Vec::new();
    let mut found = None;
    let offset = dir_info.offset.unwrap_or(0); // offset from end of file
    if !the_raf(et, data).seek(-10 - offset, 2) {
        return Ok(false);
    }
    loop {
        // read and validate last 10 bytes
        if the_raf(et, data).read(&mut buff, 10) != 10 {
            break;
        }
        let end4 = regex::find_at(br"~\0\0\x06.{4}(\x10|\x18)(\x04)$", "s", &buff, 0)?;
        let end = match end4 {
            Some(m) => Some(m),
            None => regex::find_at(br"(\x10|\x18)(\x08)$", "s", &buff, 0)?,
        };
        let Some(m) = end else {
            break;
        };
        let big = regex::group(&buff, &m, 1) == Some(b"\x10");
        let long = regex::group(&buff, &m, 2) == Some(b"\x08");
        set_byte_order(et, if big { b"MM" } else { b"II" });
        let len = if long {
            get64(et, &buff, 0, false)?
        } else {
            get32u(et, &buff, 4)?
        };
        let raf = the_raf(et, data);
        let cur_pos = raf.tell() as i64;
        if len.num_lt(&Scalar::Int(12)) || len.num_gt(&Scalar::Int(cur_pos)) {
            break;
        }
        let len = len.to_iv();
        // validate element header if 8-byte offset was used
        if long
            && !(len >= 14
                && raf.seek(cur_pos - 14, 0)
                && raf.read(&mut buff, 4) == 4
                && buff == b"~\0\0\x0a")
        {
            break;
        }
        // looks like a good group, so remember start position
        let pos = cur_pos - len;
        let end = found.map_or(cur_pos, |(_, end)| end);
        found = Some((pos, end));
        // seek to 10 bytes from end of previous group
        if !raf.seek(pos - 10, 0) {
            break;
        }
    }
    // seek to start of first MIE group
    let Some((pos, end)) = found else {
        return Ok(false);
    };
    the_raf(et, data).seek(pos, 0);
    // update DataPos and DirLen for ProcessTrailers()
    dir_info.data_pos = Some(pos);
    dir_info.dir_len = Some(end - pos);
    Ok(true)
}

/// `ProcessMIE($et, $dirInfo)`, reading: a MIE file, or with `trailer`
/// (`$$dirInfo{Trailer}`) the MIE groups at the end of another one. Returns 1,
/// or 0 if this isn't valid MIE data. `data` is the `$raf` that isn't
/// `$$self{RAF}`, if any.
pub(crate) fn process_mie(
    et: &mut ExifTool,
    data: &mut Option<RandomAccess>,
    dir_info: &mut DirInfo,
    trailer: bool,
) -> Result<i64, PerlError> {
    for option in ["Verbose", "SaveBin", "SaveFormat"] {
        if options_get(et, option).is_true() {
            return unsupported(format!("{option} option on MIE data"));
        }
    }
    if et.member(b"HTML_DUMP").is_true() {
        return unsupported("DumpTrailer");
    }
    let mut buff = Vec::new();
    let mut num_docs = 0;
    // process as a trailer (from end of file) if specified
    if trailer && !find_trailer(et, data, dir_info)? {
        return Ok(0);
    }
    // loop through all documents in MIE file
    loop {
        // look for "0MIE" group element
        let raf = the_raf(et, data);
        let num = raf.read(&mut buff, 8);
        let mut msg = None;
        if num == 8 {
            // verify file identifier
            if let Some(m) = regex::find_at(br"^~(\x10|\x18)\x04(.)0MIE", "s", &buff, 0)? {
                let big = regex::group(&buff, &m, 1) == Some(b"\x10");
                let len = buff[3];
                // skip extended DataLength if it exists
                if len > 252 {
                    raf.seek(1 << (256 - i64::from(len)), 1);
                }
                set_byte_order(et, if big { b"MM" } else { b"II" });
            } else if num_docs == 0 {
                return Ok(0); // not a MIE file
            } else if buff[0] == b'~' {
                msg = Some("Non-standard file-level MIE element");
            } else {
                msg = Some("Invalid MIE file-level data");
            }
        } else if num_docs != 0 {
            if num == 0 {
                break; // OK, all done with file
            }
            msg = Some("Truncated MIE element header");
        } else {
            return Ok(0);
        }
        if let Some(msg) = msg {
            // (allow other trailers after MIE)
            if !trailer {
                warn(et, msg.as_bytes(), 0)?;
            }
            break;
        }
        // this is a new MIE document -- increment document count
        if num_docs == 0 {
            // this is a valid MIE file (unless a trailer on another file)
            set_file_type(et, None, None, None)?;
            et.set_member(b"NO_LIST", Scalar::Int(1)); // handle lists ourself
            et.set_member(b"MIE_COUNT", Scalar::new_hash(PerlHash::new()));
        }
        num_docs += 1;

        // process the MIE groups recursively, beginning with the main MIE group
        let table = get_tag_table(b"Image::ExifTool::MIE::Main")?.expect("MIE::Main");
        if let Some(msg) = process_mie_group(et, data, b"MIE", None, &table, 1)? {
            warn(et, &msg, 0)?;
            break;
        }
    }
    et.delete_member(b"NO_LIST");
    et.delete_member(b"MIE_COUNT");
    et.delete_member(b"SET_GROUP1");
    Ok(1)
}
