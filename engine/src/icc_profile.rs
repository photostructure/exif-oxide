//! Ports of subs from `lib/Image/ExifTool/ICC_Profile.pm`, in source order.

use crate::exiftool::{
    add_tag_to_table, decode, found_tag, get16u, get32u, get_int, get_tag_info, get_tag_table,
    handle_tag, process_directory, read_value, set_byte_order, substr_bytes, truncate_at_null,
    warn, Found, HandleParms,
};
use crate::expr::port::{numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::{EvalEnv, EvalSite, Vars};
use crate::perl::{self, split_awk, sprintf, PerlError, PerlHash, Scalar};
use crate::reader::{
    eval_string, hget, hset, needs_known_profiles, package_var, DirInfo, ExifTool,
};
use crate::regex;
use crate::writer::get_lang_info;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// ICC_Profile.pm `HexID`: the space-separated byte values of a profile ID
/// as a hex string, or 0 when every value starts with `0` (no MD5 was done).
pub fn hex_id(env: &mut EvalEnv, val: &Scalar) -> Result<Scalar, PerlError> {
    string_use(env, val, "$val", "split")?;
    let vals = split_awk(val, 0);
    let mut any = false;
    for v in &vals {
        if regex::find_at(b"^0", "", &v.to_bytes(), 0)?.is_none() {
            any = true;
        }
    }
    if !any {
        return Ok(Scalar::Int(0));
    }
    let mut out = Vec::new();
    for v in &vals {
        numeric_use(env, v, "$_", "sprintf")?;
        out.extend(sprintf(b"%.2x", std::slice::from_ref(v))?);
    }
    Ok(Scalar::Str(out))
}

fn hex_id_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    hex_id(env, &args.first().cloned().unwrap_or_default())
}

/// ICC_Profile.pm `FormatICCTag($dataPt, $offset, $size)`: the formatted
/// value of a tag, whose type is the first four bytes of its data, or undef
/// for a type ExifTool doesn't format. The tag must lie inside the data.
pub fn format_icc_tag(
    et: &ExifTool,
    data: &[u8],
    offset: i64,
    size: i64,
) -> Result<Scalar, PerlError> {
    // get data type from start of tag data
    let type_ = if size >= 8 {
        substr_bytes(data, offset, 4)
    } else {
        b"err".to_vec()
    };
    let text = |start: i64, len: i64| Scalar::Str(substr_bytes(data, offset + start, len));
    // ReadValue($dataPt,$offset+8,$format,($size-8)/$unit,$size-8), where a
    // fractional count reads one more value, from the bytes after the tag
    let array = |format: &[u8], unit: i64| {
        let mut count = (size - 8 + unit - 1) / unit;
        if offset + 8 + count * unit > data.len() as i64 {
            if format != b"int32u" {
                return unsupported("ICC tag value past the end of the data (a warning on stderr)");
            }
            // (Get32u gives ReadValue's list no value for bytes that aren't there)
            count -= 1;
            if count == 0 {
                return Ok(Scalar::Undef);
            }
        }
        let len = Some(count * unit);
        Ok(read_value(et, data, offset + 8, format, Some(count), len, false)?.0)
    };
    match type_.as_slice() {
        // colorantOrderType
        b"clro" if size >= 12 => {
            let num = get_int(et, data, offset + 8, 4)?;
            if size >= num + 12 {
                let order: Vec<Scalar> = substr_bytes(data, offset + 12, num)
                    .into_iter()
                    .map(|b| Scalar::Int(i64::from(b as i8)))
                    .collect();
                return Ok(perl::join(&Scalar::from(" "), &order));
            }
        }
        // dataType
        b"data" if size >= 12 => {
            // format 0 is UTF-8 data
            if get_int(et, data, offset + 8, 4)? == 0 {
                return Ok(text(12, size - 12));
            }
            // binary data and other data types treat as binary (ie. don't format)
        }
        // dateTimeType
        b"dtim" if size >= 20 => {
            let parts = (0..6)
                .map(|i| get16u(et, data, offset + 8 + 2 * i))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Scalar::Str(sprintf(
                b"%.4d:%.2d:%.2d %.2d:%.2d:%.2d",
                &parts,
            )?));
        }
        // s15Fixed16ArrayType
        b"sf32" => return array(b"fixed32s", 4),
        // signatureType
        b"sig " if size >= 12 => return Ok(text(8, 4)),
        // textType
        b"text" => return Ok(text(8, size - 8)),
        // textDescriptionType (ref 2, replaced by multiLocalizedUnicodeType)
        b"desc" if size >= 12 => {
            let len = get_int(et, data, offset + 8, 4)?;
            if size >= len + 12 {
                let mut str_ = substr_bytes(data, offset + 12, len);
                truncate_at_null(&mut str_);
                return Ok(Scalar::Str(str_));
            }
        }
        // u16Fixed16ArrayType
        b"uf32" => return array(b"fixed32u", 4),
        // uInt32ArrayType
        b"ui32" => return array(b"int32u", 4),
        // uInt64ArrayType
        b"ui64" => return array(b"int64u", 8),
        // uInt8ArrayType
        b"ui08" => return array(b"int8u", 1),
        // XYZType
        b"XYZ " => {
            let mut triples: Vec<Vec<u8>> = Vec::new();
            let mut pos = 8;
            while pos + 12 <= size {
                let at = offset + pos;
                let (xyz, _) =
                    read_value(et, data, at, b"fixed32s", Some(3), Some(size - pos), false)?;
                triples.push(xyz.to_bytes().into_owned());
                pos += 12;
            }
            return Ok(Scalar::Str(triples.join(b", ".as_slice())));
        }
        _ => {}
    }
    Ok(Scalar::Undef) // data type is not supported
}

/// ICC_Profile.pm `ProcessMetadata`: the UTF-16 names and values of a `dict`
/// tag. A name the table lacks is added to it. Returns 1 on success.
pub fn process_metadata(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data = dir_info.data_pt.clone().expect("DataPt").borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = dir_info.dir_len.unwrap_or(0);
    let dir_end = dir_start + dir_len;

    if dir_len < 16 || substr_bytes(&data, dir_start, 4) != b"dict" {
        warn(et, b"Invalid ICC meta dictionary", 0)?;
        return Ok(0);
    }
    let num = get_int(et, &data, dir_start + 8, 4)?;
    if et.option("Verbose").is_true() {
        return unsupported("Verbose option (VerboseDir)");
    }
    let size = get_int(et, &data, dir_start + 12, 4)?;
    if size < 16 {
        warn(et, b"Invalid ICC meta record size", 0)?;
        return Ok(0);
    }
    // NOTE: In the example the minimum offset is 20,
    // but this doesn't jive with the table (both in ref 5)
    // (compared only with 32-bit offsets, so saturating changes no result)
    let min_ptr = size.saturating_mul(num).saturating_add(16);
    for index in 0..num {
        let entry = dir_start + 16 + size * index;
        if entry + size > dir_end {
            warn(et, b"Truncated ICC meta dictionary", 0)?;
            break;
        }
        let name_ptr = get_int(et, &data, entry, 4)?;
        let name_len = get_int(et, &data, entry + 4, 4)?;
        let value_ptr = get_int(et, &data, entry + 8, 4)?;
        let value_len = get_int(et, &data, entry + 12, 4)?;
        if name_ptr == 0 || value_ptr == 0 {
            continue; // ignore if offsets are zero
        }
        if name_ptr < min_ptr
            || name_ptr + name_len > dir_len
            || value_ptr < min_ptr
            || value_ptr + value_len > dir_len
        {
            warn(et, b"Corrupted ICC meta dictionary", 0)?;
            break;
        }
        let tag = Scalar::Str(substr_bytes(&data, dir_start + name_ptr, name_len));
        let val = Scalar::Str(substr_bytes(&data, dir_start + value_ptr, value_len));
        // (Perl names the byte order, MM, which ProcessICC_Profile has set, and
        //  UTF8 for $tag. `decode` writes the Charset option's set, and is
        //  Unsupported when that isn't UTF-8.)
        let tag = decode(et, tag, b"UTF16")?.to_bytes().into_owned();
        let val = decode(et, val, b"UTF16")?;
        // generate tagInfo if it doesn't exist
        if !hget(table, &tag).is_true() {
            let name = perl::ucfirst(&Scalar::from(tag.as_slice()));
            // $name =~ s/\s+(.)/\u$1/g;
            let (mut name, _) = regex::replace_all(br"\s+(.)", "", &name.to_bytes(), |s, m| {
                let next = regex::group(s, m, 1).expect("group 1 always takes part");
                Ok(next.to_ascii_uppercase())
            })?;
            // $name =~ tr/-_a-zA-Z0-9//dc;
            name.retain(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
            if name.is_empty() {
                continue;
            }
            let mut info = PerlHash::new();
            info.insert(b"Name".to_vec(), Scalar::Str(name));
            add_tag_to_table(table, &tag, Scalar::new_hash(info), false)?;
        }
        handle_tag(et, table, &tag, Some(val), HandleParms::default())?;
    }
    Ok(1)
}

/// ICC_Profile.pm `ValidateICC`: the error in ICC data, or `None`. (Its
/// callers, ProcessICC for standalone profile files and the write checks,
/// are not ported.)
pub fn validate_icc(val: &[u8]) -> Result<Option<String>, PerlError> {
    let mut err = None;
    if val.len() < 24 {
        return Ok(Some("Invalid ICC profile".into()));
    }
    let profile_class = package_var("my %Image::ExifTool::ICC_Profile::profileClass")?;
    if !hget(&profile_class, &val[12..16]).is_true() {
        err = Some("profile class");
    }
    let col = &val[16..20]; // ColorSpaceData
    let con = &val[20..24]; // ConnectionSpace
    let match_ =
        br"(XYZ |Lab |Luv |YCbr|Yxy |RGB |GRAY|HSV |HLS |CMYK|CMY |[2-9A-F]CLR|nc..|\0{4})";
    if !regex::is_match_at(match_, "", col)? {
        err = Some("color space");
    }
    if !regex::is_match_at(match_, "", con)? {
        err = Some("connection space");
    }
    Ok(err.map(|err| format!("Invalid ICC profile (bad {err})")))
}

/// One value that ProcessICC_Profile can't format makes every later value of
/// its tag binary data, for the rest of the session.
fn known_value_conv(tag_info: &Scalar) -> Result<(), PerlError> {
    if hget(tag_info, b"ValueConv").is_defined() {
        return Ok(());
    }
    needs_known_profiles("a formatted ICC_Profile value")
}

/// ICC_Profile.pm `ProcessICC_Profile`: the header and tags of a profile.
/// Returns 1 on success.
pub fn process_icc_profile(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let dir_start = dir_info.dir_start.unwrap_or(0);
    let dir_len = dir_info.dir_len.unwrap_or(0);
    let verbose = et.option("Verbose");

    if dir_len < 4 {
        return Ok(0);
    }

    // extract binary ICC_Profile data block if binary mode or requested
    let listed = |et: &ExifTool, lookup: &[u8]| hget(&et.member(lookup), b"icc_profile").is_true();
    if ((et.member(b"TAGS_FROM_FILE").is_true() && !listed(et, b"EXCL_TAG_LOOKUP"))
        || listed(et, b"REQ_TAG_LOOKUP"))
        // (don't extract from AsShotICCProfile or CurrentICCProfile)
        && dir_info
            .name
            .as_deref()
            .is_none_or(|name| matches!(name, b"" | b"0" | b"ICC_Profile"))
    {
        let block = Scalar::Str(substr_bytes(&data, dir_start, dir_len));
        found_tag(et, &Scalar::from("ICC_Profile"), block, &[])?;
    }

    set_byte_order(et, b"MM"); // ICC_Profile is always big-endian

    // check length of table
    let len = get_int(et, &data, dir_start, 4)?;
    if len != dir_len || len < 128 {
        let msg = format!("Bad length ICC_Profile (length {len})");
        warn(et, msg.as_bytes(), 0)?;
        if len < 128 || dir_len < len {
            return Ok(0);
        }
    }
    let mut pos = dir_start + 128; // position at start of table
    let num_entries = get32u(et, &data, pos)?;
    if !num_entries.is_defined() {
        return unsupported("ICC_Profile without a tag count (a warning on stderr)");
    }
    let num_entries = num_entries.to_iv();
    if !(1..0x100).contains(&num_entries) || num_entries * 12 + 132 > dir_len {
        let msg = format!("Bad ICC_Profile table ({num_entries} entries)");
        warn(et, msg.as_bytes(), 0)?;
        return Ok(0);
    }

    if verbose.is_true() {
        return unsupported("Verbose option (VerboseDir)");
    }
    // increment ICC dir count
    let counts = et.member_hash(b"DIR_COUNT");
    let dir_count = hget(&counts, b"ICC").to_iv() + 1;
    hset(&counts, b"ICC", Scalar::Int(dir_count));
    if dir_count > 1 {
        et.set_member(
            b"SET_GROUP1",
            Scalar::from(format!("+{dir_count}").as_str()),
        );
    }
    // process the header block
    let mut subdir_info = DirInfo {
        name: Some(b"ProfileHeader".to_vec()),
        data_pt: Some(data_pt.clone()),
        data_len: dir_info.data_len,
        dir_start: Some(dir_start),
        dir_len: Some(128),
        parent: dir_info.dir_name.clone(),
        dir_name: Some(b"Header".to_vec()),
        ..DirInfo::default()
    };
    let header = get_tag_table(b"Image::ExifTool::ICC_Profile::Header")?
        .expect("Header is an ICC_Profile.pm table");
    process_directory(et, &mut subdir_info, &header, None)?;

    pos += 4; // skip item count
    for _ in 0..num_entries {
        let tag_id = substr_bytes(&data, pos, 4);
        let offset = get_int(et, &data, pos + 4, 4)?;
        let size = get_int(et, &data, pos + 8, 4)?;
        pos += 12;
        let tag_info = match get_tag_info(et, table, &tag_id, None)? {
            Found::Info(info) => info,
            Found::NeedValue => return unsupported("ICC_Profile tag with a Condition"),
            // unknown tags aren't generated automatically by GetTagInfo()
            // if the tagID's aren't numeric, so we must do this manually:
            Found::None if et.option("Unknown").is_true() => {
                let mut info = PerlHash::new();
                info.insert(b"Unknown".to_vec(), Scalar::Int(1));
                add_tag_to_table(table, &tag_id, Scalar::new_hash(info), false)?
            }
            Found::None => continue,
        };

        if offset + size > dir_len {
            warn(et, b"Bad ICC_Profile table (truncated)", 0)?;
            break;
        }
        let value_ptr = dir_start + offset;

        let subdir = hget(&tag_info, b"SubDirectory");
        // format the value unless this is a subdirectory
        let mut fmt = b"err ".to_vec();
        if size > 4 {
            fmt = substr_bytes(&data, value_ptr, 4);
            // handle multiLocalizedUnicodeType
            if fmt == b"mluc" && !subdir.is_true() {
                known_value_conv(&tag_info)?;
                process_mluc(et, table, &tag_id, &tag_info, &data, value_ptr, size)?;
                continue;
            }
        }
        if subdir.is_true() {
            let name = hget(&tag_info, b"Name").to_bytes().into_owned();
            let new_table = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())?
                .expect("ICC_Profile.pm's SubDirectory tables are in ICC_Profile.pm");
            let mut subdir_info = DirInfo {
                name: Some(name.clone()),
                data_pt: Some(data_pt.clone()),
                data_pos: dir_info.data_pos,
                data_len: dir_info.data_len,
                dir_start: Some(value_ptr),
                dir_len: Some(size),
                dir_name: Some(name.clone()),
                parent: dir_info.dir_name.clone(),
                ..DirInfo::default()
            };
            let validate = hget(&subdir, b"Validate");
            let valid = !validate.is_defined() || {
                let type_ = Scalar::Str(fmt);
                let done = eval_string(
                    et,
                    EvalSite::IccValidate,
                    &validate.to_bytes(),
                    Vars::IccValidate { type_ },
                )?;
                done.result.unwrap_or_default().is_true()
            };
            if valid {
                let proc_ = hget(&subdir, b"ProcessProc");
                process_directory(et, &mut subdir_info, &new_table, Some(&proc_))?;
            } else {
                let msg = [b"Invalid ICC ".as_slice(), &name, b" data"].concat();
                warn(et, &msg, 0)?;
            }
            continue;
        }
        let mut value = format_icc_tag(et, &data, value_ptr, size)?;
        if value.is_defined() {
            known_value_conv(&tag_info)?;
        } else {
            value = Scalar::Str(substr_bytes(&data, value_ptr, size));
            // treat unsupported formats as binary data
            // (for every later value of the tag, in this file or another)
            if !hget(&tag_info, b"ValueConv").is_defined() {
                hset(&tag_info, b"ValueConv", Scalar::from(r"\$val"));
            }
        }
        found_tag(et, &tag_info, value, &[])?;
    }
    et.delete_member(b"SET_GROUP1");
    Ok(1)
}

/// ProcessICC_Profile's multiLocalizedUnicodeType branch: one tag for each
/// language record.
fn process_mluc(
    et: &mut ExifTool,
    table: &Scalar,
    tag_id: &[u8],
    tag_info: &Scalar,
    data: &[u8],
    value_ptr: i64,
    size: i64,
) -> Result<(), PerlError> {
    if size < 28 {
        return Ok(());
    }
    let count = get_int(et, data, value_ptr + 8, 4)?;
    let rec_len = get_int(et, data, value_ptr + 12, 4)?;
    if rec_len < 12 {
        return Ok(());
    }
    let mut i = 0;
    while i < count {
        let rec_pos = value_ptr + 16 + i * rec_len;
        if rec_pos + rec_len > value_ptr + size {
            break;
        }
        let mut lang = substr_bytes(data, rec_pos, 4);
        let mut lang_info = None;
        // validate language code and change to standard case (just in case)
        // $lang =~ s/^([a-z]{2})([A-Z]{2})$/\L$1-\U$2/i and $lang ne 'en-US'
        if lang.iter().all(u8::is_ascii_alphabetic) {
            lang = [
                lang[..2].to_ascii_lowercase().as_slice(),
                b"-",
                &lang[2..].to_ascii_uppercase(),
            ]
            .concat();
            if lang != b"en-US" {
                lang_info = Some(get_lang_info(tag_info, &lang)?);
            }
        }
        let str_len = get_int(et, data, rec_pos + 4, 4)?;
        let str_pos = get_int(et, data, rec_pos + 8, 4)?;
        if str_pos + str_len > size {
            break;
        }
        let str_ = Scalar::Str(substr_bytes(data, value_ptr + str_pos, str_len));
        let str_ = decode(et, str_, b"UTF16")?;
        // (HandleTag's other parameters are read only for the verbose output)
        let parms = HandleParms {
            tag_info: Some(lang_info.unwrap_or_else(|| tag_info.clone())),
            ..HandleParms::default()
        };
        handle_tag(et, table, tag_id, Some(str_), parms)?;
        i += 1;
    }
    if i < count {
        let name = hget(tag_info, b"Name").to_bytes().into_owned();
        warn(et, &[b"Corrupted ".as_slice(), &name, b" data"].concat(), 0)?;
    }
    Ok(())
}

/// The ICC_Profile.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::ICC_Profile::HexID",
    port: hex_id_helper,
    takes_reader: false,
    one_value: true,
}];
