//! Ports of subs from `lib/Image/ExifTool/Matroska.pm`, in source order.

use std::collections::HashMap;

use crate::exiftool::{
    add_tag_to_table, convert_unix_time, decode, get_double, get_float, get_tag_info,
    get_tag_table, handle_tag, hash_copy, is_special_tag, options_get, override_file_type,
    set_byte_order, set_file_type, warn, HandleParms,
};
use crate::expr::{EvalEnv, Vars};
use crate::perl::{lc, ucfirst, PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{
    aitems, apush, as_offset, hget, hset, needs_known_tables, new_data_pt, same_ref, DataPt,
    ExifTool,
};
use crate::regex;
use crate::writer::get_lang_info;

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

fn raf(et: &mut ExifTool) -> &mut RandomAccess {
    et.raf.as_mut().expect("open file")
}

/// `HandleStruct($et, $struct, $pid, $pname, $lang, $ctry)`: the tags of a
/// SimpleTag element, a hash of its contained elements by name. `depth` counts
/// the calls that are running: Perl warns on stderr at the 100th ("Deep
/// recursion on subroutine").
///
/// A name with a slash or a hyphen can be the ID that this sub or GetLangInfo
/// made for a nested tag or a tag with a language, with another tag
/// information. So where an entry is missing here, one that ExifTool added
/// for an earlier file could change the answer (see [`needs_known_tables`]).
fn handle_struct(
    et: &mut ExifTool,
    struct_: &Scalar,
    pid: &Scalar,
    pname: &Scalar,
    lang: &Scalar,
    ctry: &Scalar,
    depth: usize,
) -> Result<(), PerlError> {
    if depth >= 100 {
        return unsupported("deep recursion in Matroska tags (a Perl warning)");
    }
    let table = get_tag_table(b"Image::ExifTool::Matroska::StdTag")?.expect("Matroska::StdTag");
    let tag = hget(struct_, b"TagName");
    if !tag.is_defined() {
        return unsupported("a Matroska SimpleTag without a TagName (Perl warns)");
    }
    let tag_id = tag.to_bytes().into_owned();
    if is_special_tag(&tag_id) {
        return unsupported("a Matroska tag named like a table setting (Perl warns)");
    }
    let mut tag_info = hget(&table, &tag_id);
    // create tag if necessary
    if tag_info.ref_type() != Some("HASH") {
        if tag_id.contains(&b'/') || tag_id.contains(&b'-') {
            needs_known_tables("an unknown Matroska tag with a slash or hyphen in its name")?;
        }
        let mut name = ucfirst(&lc(&tag)).to_bytes().into_owned();
        name.retain(|b| b.is_ascii_alphanumeric() || *b == b'_');
        let (mut name, _) = regex::replace_all(b"_([a-z])", "", &name, |s, m| {
            Ok(regex::group(s, m, 1).expect("group 1").to_ascii_uppercase())
        })?;
        if name.len() < 2 {
            name = [b"Tag_", &name[..]].concat();
        }
        let mut info = PerlHash::new();
        info.insert(b"Name".to_vec(), Scalar::Str(name));
        tag_info = add_tag_to_table(&table, &tag_id, Scalar::new_hash(info), false)?;
    }
    let name = hget(&tag_info, b"Name");
    let (mut id, mut nm) = (tag.clone(), name.clone());
    if pid.is_true() {
        let slash = Scalar::from("/");
        id = pid.concat(&slash).concat(&tag);
        nm = pname.concat(&slash).concat(&name);
        if !hget(&table, &id.to_bytes()).is_true() {
            needs_known_tables("a nested Matroska tag that isn't in the table")?;
            let copy = hash_copy(&tag_info);
            hset(&copy, b"Name", nm.clone());
            tag_info = add_tag_to_table(&table, &id.to_bytes(), copy, false)?;
        }
    }
    let mut lang = lang.clone();
    let mut ctry = ctry.clone();
    // (ProcessMKV leaves TagBinary, which has no Format, undefined)
    let val = hget(struct_, b"TagString");
    if val.is_defined() {
        for name in [&b"TagLanguage"[..], b"TagLanguageBCP47"] {
            let language = hget(struct_, name);
            if language.is_true() {
                lang = language;
            }
        }
        let mut code = lang.clone();
        if ctry.is_true() {
            // ('eng' is default lang)
            let lang = if lang.is_true() {
                lang.clone()
            } else {
                Scalar::from("eng")
            };
            code = lang.concat(&Scalar::from("-")).concat(&ctry);
        }
        let mut handle_id = id.to_bytes().into_owned();
        if code.is_true() {
            let base_id = hget(&tag_info, b"TagID").to_bytes().into_owned();
            let lang_id = [&base_id[..], b"-", &code.to_bytes()].concat();
            if !hget(&table, &lang_id).is_true() {
                needs_known_tables("a Matroska tag's language that isn't in the table")?;
            }
            tag_info = get_lang_info(&tag_info, &code.to_bytes())?;
            handle_id = hget(&tag_info, b"TagID").to_bytes().into_owned();
        }
        let parms = HandleParms::default();
        handle_tag(et, &table, &handle_id, Some(val.clone()), parms)?;
        // COUNTRY is handled as an attribute for contained tags
        if tag_id == b"COUNTRY" {
            ctry = val;
            (id, nm) = (pid.clone(), pname.clone());
        }
    }
    // step into each contained structure
    for contained in aitems(&hget(struct_, b"struct")) {
        handle_struct(et, &contained, &id, &nm, &lang, &ctry, depth + 1)?;
    }
    Ok(())
}

/// `GetVInt($buff, $pos)`: a variable-length Matroska integer at a position,
/// which moves past it; -1 for an unknown or reserved value, or `None` (undef)
/// if there is no data left. (Perl leaves the position where the data ended,
/// but no caller uses it then.)
fn get_vint(buff: &[u8], pos: &mut usize) -> Option<Scalar> {
    let mut val = *buff.get(*pos)?;
    *pos += 1;
    let mut num = 0;
    if val == 0 {
        val = *buff.get(*pos)?;
        *pos += 1;
        if val == 0 {
            return None; // can't be this large!
        }
        num += 7; // 7 more bytes to read (we just read one)
    }
    let mut mask = 0x7f;
    while val == val & mask {
        mask >>= 1;
        num += 1;
    }
    let val = val & mask;
    let bytes = buff.get(*pos..*pos + num)?;
    *pos += num;
    if val == mask && bytes.iter().all(|&b| b == 0xff) {
        return Some(Scalar::Int(-1));
    }
    Some(unsigned(i64::from(val), bytes))
}

/// `$val = $val * 256 + $_ foreach @bytes`
fn unsigned(val: i64, bytes: &[u8]) -> Scalar {
    bytes.iter().fold(Scalar::Int(val), |val, &b| {
        val.mul(&Scalar::Int(256)).add(&Scalar::Int(i64::from(b)))
    })
}

/// The value of an element with this Format, or undef for a float of a size
/// that isn't valid.
fn element_value(et: &mut ExifTool, format: &[u8], data: &[u8]) -> Result<Scalar, PerlError> {
    match format {
        b"string" | b"utf8" => {
            // ($val = substr($buff, $pos, $size)) =~ s/\0.*//s;
            let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
            let val = Scalar::from(&data[..end]);
            if format == b"utf8" {
                return decode(et, val, b"UTF8");
            }
            Ok(val)
        }
        b"float" => match data.len() {
            4 => get_float(et, data, 0),
            8 => get_double(et, data, 0),
            size => {
                warn(et, format!("Illegal float size ({size})").as_bytes(), 0)?;
                Ok(Scalar::Undef)
            }
        },
        b"signed" | b"date" => {
            let Some(first) = data.first() else {
                return unsupported("a signed Matroska integer without data (Perl warns)");
            };
            let mut val = unsigned(0, data);
            // interpret negative numbers
            if first & 0x80 != 0 {
                let byte = Scalar::Int(256);
                let over = data.iter().fold(Scalar::Int(1), |over, _| over.mul(&byte));
                val = val.sub(&over);
            }
            // convert dates (nanoseconds since 2001:01:01)
            if format == b"date" {
                let time = val.div(&Scalar::Float(1e9))?;
                // (8 leap days between 1970 and 2001)
                let time = time.add(&Scalar::Int(((2001 - 1970) * 365 + 8) * 24 * 3600));
                // (ConvertUnixTime takes its reader from an evaluation's environment)
                let vars = Vars::ValuePtr {
                    value_ptr: Scalar::Undef,
                };
                let mut env = EvalEnv { reader: et, vars };
                val = convert_unix_time(&mut env, &time, &Scalar::Undef, &Scalar::Int(-9))?
                    .concat(&Scalar::from("Z"));
            }
            Ok(val)
        }
        _ => Ok(unsigned(0, data)), // must be unsigned
    }
}

/// An entry of ProcessMKV's `@dirEnd`: a master element that is being read.
struct Dir {
    /// Where it ends in the file. (Its size can be any number.)
    end: Scalar,
    name: Vec<u8>,
    /// The SimpleTag structure that was being read when it started.
    struct_: Option<Scalar>,
}

/// `substr($indent, 0, -2)`
fn outdent(indent: &Scalar) -> Scalar {
    let indent = indent.to_bytes();
    Scalar::from(&indent[..indent.len().saturating_sub(2)])
}

/// `ProcessMKV($et, $dirInfo)`: 1 on success, 0 if this wasn't a valid Matroska
/// file. (`$processAll` is always 0: the options that set it are Unsupported.)
pub(crate) fn process_mkv(et: &mut ExifTool) -> Result<i64, PerlError> {
    let mut start = Vec::new();
    if raf(et).read(&mut start, 4) != 4 || start != b"\x1a\x45\xdf\xa3" {
        return Ok(0);
    }
    // read in 64kB blocks (already read 4 bytes)
    if raf(et).read(&mut start, 65532) == 0 {
        return Ok(0);
    }
    let mut buff = new_data_pt(start);
    let mut data_len = buff.borrow().len();
    let mut pos = 0;
    let mut data_pos = Scalar::Int(4);

    // verify header length
    let Some(hlen) = get_vint(&buff.borrow(), &mut pos).filter(|h| h.num_gt(&Scalar::Int(0)))
    else {
        return Ok(0);
    };
    let at = |pos: usize| Scalar::Int(pos as i64);
    if at(pos).add(&hlen).num_gt(&at(data_len)) {
        warn(et, b"Truncated Matroska header", 0)?;
        return Ok(1);
    }
    set_file_type(et, None, None, None)?;
    set_byte_order(et, b"MM");
    let table = get_tag_table(b"Image::ExifTool::Matroska::Main")?.expect("Matroska::Main");
    for option in ["Verbose", "Unknown", "ExtractEmbedded"] {
        if options_get(et, option).is_true() {
            return unsupported(&format!("{option} option for a Matroska file"));
        }
    }

    let track_types = Scalar::new_hash(PerlHash::new());
    et.set_member(b"TrackTypes", track_types.clone()); // store Track types reference
    et.set_member(b"SeekHeadOffset", Scalar::Int(0));
    let old_indent = et.member(b"INDENT");
    let path = et.member(b"PATH");
    let mut chapter_num = 0;
    let mut dir_end: Vec<Dir> = Vec::new();
    let mut struct_: Option<Scalar> = None;
    let mut track_indent = Scalar::Undef;
    let mut track_num: HashMap<Vec<u8>, Scalar> = HashMap::new();
    // `$seekInfo{ID}`, `$seekInfo{Position}` and `$seek{Tags}`
    let mut seek_id: Option<Scalar> = None;
    let mut seek_position: Option<Scalar> = None;
    let mut seek_tags = Scalar::Undef;
    let set_buff = |buff: &mut DataPt, data_len: &mut usize, data: Vec<u8>| {
        *data_len = data.len();
        *buff = new_data_pt(data);
    };

    // loop over all Matroska elements
    loop {
        while let Some(dir) = dir_end.last() {
            if at(pos).add(&data_pos).num_lt(&dir.end) {
                break;
            }
            if dir.name == b"Seek" {
                // save seek info
                if let (Some(id), Some(position)) = (seek_id.take(), seek_position.take()) {
                    let seek_tag = hget(&table, &id.to_bytes());
                    if seek_tag.ref_type() == Some("HASH")
                        && hget(&seek_tag, b"Name").to_bytes().as_ref() == b"Tags"
                    {
                        seek_tags = position.add(&et.member(b"SeekHeadOffset"));
                    }
                }
            }
            dir_end.pop();
            if let Some(done) = struct_.take() {
                match dir_end.last().and_then(|dir| dir.struct_.clone()) {
                    Some(outer) => {
                        if same_ref(&outer, &done) {
                            return unsupported("a Matroska SimpleTag that contains itself");
                        }
                        // save this nested structure
                        if !hget(&outer, b"struct").is_defined() {
                            hset(&outer, b"struct", Scalar::new_array(Vec::new()));
                        }
                        apush(&hget(&outer, b"struct"), done);
                        struct_ = Some(outer);
                    }
                    // handle completed structures now
                    None => {
                        let none = &Scalar::Undef;
                        handle_struct(et, &done, none, none, none, none, 1)?;
                    }
                }
            }
            // use INDENT to decide whether or not we are done this Track element
            let indent = et.member(b"INDENT");
            if track_indent.is_true() && track_indent.str_eq(&indent) {
                et.delete_member(b"SET_GROUP1");
            }
            et.set_member(b"INDENT", outdent(&indent));
            if let Scalar::ArrayRef(path) = &path {
                path.borrow_mut().pop();
            }
        }
        // read more if we are getting close to the end of our buffer
        // (24 more bytes should be enough to read this element header)
        let mut buf2 = Vec::new();
        if pos + 24 > data_len && raf(et).read(&mut buf2, 65536) > 0 {
            let data = [&buff.borrow()[pos..], &buf2].concat();
            set_buff(&mut buff, &mut data_len, data);
            data_pos = data_pos.add(&at(pos));
            pos = 0;
        }
        let Some(tag) =
            get_vint(&buff.borrow(), &mut pos).filter(|tag| !tag.num_lt(&Scalar::Int(0)))
        else {
            break;
        };
        if tag.num_eq(&Scalar::Int(0x14d9b74)) {
            et.set_member(b"SeekHeadOffset", at(pos)); // save offset of seek head
        }
        let Some(mut size) = get_vint(&buff.borrow(), &mut pos) else {
            break;
        };
        let unknown_size = size.num_lt(&Scalar::Int(0));
        if unknown_size {
            size = Scalar::Float(1e20);
        }
        let end = at(pos).add(&data_pos).add(&size);
        if let Some(dir) = dir_end.last().filter(|dir| end.num_gt(&dir.end)) {
            let what = [&b"Invalid or corrupted "[..], &dir.name, b" master element"];
            let new_pos = dir.end.sub(&data_pos);
            warn(et, &what.concat(), 0)?;
            if new_pos.num_lt(&Scalar::Int(0)) || new_pos.num_gt(&at(data_len)) {
                set_buff(&mut buff, &mut data_len, Vec::new());
                data_pos = data_pos.add(&new_pos);
                pos = 0;
                if !raf(et).seek(data_pos.to_iv(), 0) {
                    break;
                }
            } else {
                pos = new_pos.to_iv() as usize;
            }
            continue;
        }
        let tag_id = tag.to_bytes().into_owned();
        // (the tags with SeekInfo are Unknown, so GetTagInfo never returns them
        //  and they are never handled as tags)
        let mut tag_info = get_tag_info(et, &table, &tag_id, None)?.info().cloned();
        if tag_info.is_none() {
            tag_info = Some(hget(&table, &tag_id)).filter(|info| {
                info.ref_type() == Some("HASH") && hget(info, b"SeekInfo").is_true()
            });
        }
        let tag_name = tag_info.as_ref().map(|info| hget(info, b"Name"));
        let tag_name = tag_name.map_or(Vec::new(), |name| name.to_bytes().into_owned());
        let holds_elements = |info: &Scalar| {
            hget(info, b"SubDirectory").is_true() && !hget(info, b"NotEBML").is_true()
        };
        if tag_info.as_ref().is_some_and(holds_elements) {
            // stop processing at first cluster unless there are Tags after this
            if tag_name == b"Cluster" {
                // jump to Tags if possible
                if seek_tags.is_true()
                    && seek_tags.num_gt(&at(pos).add(&data_pos))
                    && raf(et).seek(seek_tags.to_iv(), 0)
                {
                    set_buff(&mut buff, &mut data_len, Vec::new());
                    data_pos = seek_tags.clone();
                    pos = 0;
                    continue;
                }
                break;
            }
            // just fall through into the contained EBML elements
            let indent = et.member(b"INDENT").concat(&Scalar::from("| "));
            et.set_member(b"INDENT", indent.clone());
            apush(&path, Scalar::from(&tag_name[..]));
            dir_end.push(Dir {
                end,
                name: tag_name.clone(),
                struct_: struct_.clone(),
            });
            // keep track of SimpleTag elements
            if tag_name == b"SimpleTag" {
                struct_ = Some(Scalar::new_hash(PerlHash::new()));
            }
            // set Chapter# and Info family 1 group names
            if tag_name == b"ChapterAtom" {
                chapter_num += 1;
                let group = format!("Chapter{chapter_num}");
                et.set_member(b"SET_GROUP1", Scalar::from(&group[..]));
                track_indent = indent;
            } else if tag_name == b"Info" && !et.member(b"SET_GROUP1").is_true() {
                et.set_member(b"SET_GROUP1", Scalar::from("Info"));
                track_indent = indent;
            }
            continue;
        }
        if unknown_size {
            break;
        }
        // how much more do we need to read?
        let more = at(pos).add(&size).sub(&at(data_len));
        if more.num_gt(&Scalar::Int(0)) {
            // just skip unknown and large data blocks
            // (LargeFileSupport is 1, its default, for a block above 2 GB)
            if tag_info.is_none() || more.num_gt(&Scalar::Int(10_000_000)) {
                if !raf(et).seek(more.to_iv(), 1) {
                    break;
                }
                data_pos = data_pos.add(&at(data_len).add(&more));
                set_buff(&mut buff, &mut data_len, Vec::new());
                pos = 0;
                continue;
            }
            // read data in multiples of 64kB
            let more = (more.to_iv() / 65536 + 1) * 65536;
            if raf(et).read(&mut buf2, more) > 0 {
                let data = [&buff.borrow()[pos..], &buf2].concat();
                set_buff(&mut buff, &mut data_len, data);
                data_pos = data_pos.add(&at(pos));
                pos = 0;
            }
            if at(pos).add(&size).num_gt(&at(data_len)) {
                break;
            }
        }
        // (the element is inside the buffer now)
        let size = size.to_iv() as usize;
        let Some(tag_info) = tag_info else {
            // ignore the element
            pos += size;
            continue;
        };
        let mut val = Scalar::Undef;
        let format = hget(&tag_info, b"Format");
        if format.is_true() {
            val = element_value(et, &format.to_bytes(), &buff.borrow()[pos..pos + size])?;
            if tag_name == b"TrackNumber" {
                // set Track# family 1 group name for tags directly in the track
                et.set_member(b"SET_GROUP1", Scalar::from("Track").concat(&val));
                track_indent = et.member(b"INDENT");
            } else if tag_name == b"TrackUID" && et.member(b"SET_GROUP1").is_true() {
                // save the Track# group associated with this TrackUID
                track_num.insert(val.to_bytes().into_owned(), et.member(b"SET_GROUP1"));
            } else if tag_name == b"TagTrackUID" {
                if let Some(group) = track_num.get(val.to_bytes().as_ref()) {
                    // set Track# group for associated SimpleTags tags
                    et.set_member(b"SET_GROUP1", group.clone());
                    // we're already one deeper than the level where we want to
                    // reset the group name, so trigger at one indent level higher
                    track_indent = outdent(&et.member(b"INDENT"));
                }
            }
        }
        let seek_info = hget(&tag_info, b"SeekInfo");
        if hget(&tag_info, b"NoSave").is_true() || struct_.is_some() {
            if let Some(struct_) = &struct_ {
                hset(struct_, &tag_name, val);
            }
        } else if seek_info.is_true() {
            let mut p = pos;
            let val = if val.is_defined() {
                Some(val)
            } else {
                get_vint(&buff.borrow(), &mut p)
            };
            match seek_info.to_bytes().as_ref() {
                b"ID" => seek_id = val,
                _ => seek_position = val,
            }
        } else {
            let parms = HandleParms {
                data_pt: Some(buff.clone()),
                data_pos: Some(as_offset(&data_pos)?),
                start: Some(pos as i64),
                size: Some(size as i64),
                ..HandleParms::default()
            };
            let val = Some(val).filter(Scalar::is_defined);
            handle_tag(et, &table, &tag_id, val, parms)?;
        }
        pos += size; // step to next element
    }
    et.set_member(b"INDENT", old_indent);
    et.delete_member(b"SET_GROUP1");
    // override file type if necessary based on existing track types
    let has = |track_type: &[u8]| hget(&track_types, track_type).is_true();
    // (video or complex?)
    if !(has(b"1") || has(b"3")) {
        if has(b"2") {
            override_file_type(et, b"MKA", None, None); // audio
        } else if has(b"17") {
            override_file_type(et, b"MKS", None, None); // subtitle
        }
    }
    Ok(1)
}
