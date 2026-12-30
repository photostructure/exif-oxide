//! Ports of subs from `lib/Image/ExifTool/IPTC.pm`, in source order: the
//! read subs. `PrintCodedCharset` is a PrintConv helper (the expression
//! stream's); the write subs are out of scope.

use crate::exiftool::{
    add_tag_to_table, decode, format_size, found_tag, get_tag_info, get_tag_table, metadata_path,
    same_table, substr_bytes, warn, Found,
};
use crate::expr::port::{group, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{pack, unpack, PerlError, Scalar};
use crate::reader::{hdelete, hget, hset, new_data_pt, package_var, DirInfo, ExifTool};
use crate::regex;
use md5::{Digest, Md5};

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `$Image::ExifTool::MWG::strict`: undef until MWG::Load sets it. Loading
/// MWG.pm for its XMP tables doesn't call that sub, and the requests that do
/// (`-use MWG`, an MWG tag) are Unsupported, so it is never true here.
const MWG_STRICT: bool = false;

/// `$iptcCharset{$val}` (IPTC.pm's package hash `%iptcCharset`).
fn iptc_charset(val: &[u8]) -> Result<Scalar, PerlError> {
    let charsets = package_var("%Image::ExifTool::IPTC::iptcCharset")?;
    Ok(hget(&charsets, val))
}

/// IPTC.pm `PrintCodedCharset`: the name of an IPTC coded character set
/// from `%iptcCharset`, else its bytes separated by spaces with each escape
/// shown as `ESC`.
pub fn print_coded_charset(env: &mut EvalEnv, val: &Scalar) -> Result<Scalar, PerlError> {
    string_use(env, val, "$val", "hash element")?;
    let name = iptc_charset(&val.to_bytes())?;
    if name.is_true() {
        return Ok(name);
    }
    let mut val = val.clone();
    type Rewrite = fn(&[u8], &crate::perl::Match) -> Vec<u8>;
    let substitutions: [(&[u8], bool, Rewrite); 3] = [
        (b"(.)", true, |s, m| {
            [b" ".as_slice(), &group(s, m, 1).to_bytes()].concat()
        }),
        (b" \x1b", true, |_, _| b", ESC".to_vec()),
        (b"^,? ", false, |_, _| Vec::new()),
    ];
    for (pattern, global, replace) in substitutions {
        string_use(env, &val, "$val", "substitution (s///)")?;
        let (out, n) =
            crate::expr::port::substitute(pattern, "", global, &val.to_bytes(), &mut |s, m| {
                Ok(replace(s, m))
            })?;
        if n > 0 {
            val = Scalar::Str(out);
        }
    }
    Ok(val)
}

/// IPTC.pm `HandleCodedCharset`: the character set to translate IPTC
/// strings from after a CodedCharacterSet tag, or undef for none.
pub fn handle_coded_charset(et: &mut ExifTool, val: &[u8]) -> Result<Scalar, PerlError> {
    let mut xlat = iptc_charset(val)?;
    if !xlat.is_true() {
        if regex::is_match_at(b"^\\x1b\\x25", "", val)? {
            // some unknown character set invoked
            xlat = Scalar::from("bad"); // flag unsupported coding
        } else {
            xlat = et.option("CharsetIPTC");
        }
    }
    // no need to translate if Charset is the same
    if xlat.to_bytes() == et.option("Charset").to_bytes() {
        xlat = Scalar::Undef;
    }
    Ok(xlat)
}

/// IPTC.pm `TranslateCodedString`: translate `val` from character set
/// `xlat`, in place (`$read` is true on the read path).
pub fn translate_coded_string(
    et: &mut ExifTool,
    val: &mut Scalar,
    xlat: &mut Scalar,
    read: bool,
) -> Result<(), PerlError> {
    if xlat.to_bytes().as_ref() == b"bad" {
        warn(
            et,
            b"Some IPTC characters not converted (unsupported CodedCharacterSet)",
            0,
        )?;
        *xlat = Scalar::Undef;
    } else if !read {
        // $$valPtr = $et->Decode($$valPtr, undef, undef, $$xlatPtr);
        return unsupported("Decode to an IPTC character set (the write path)");
    } else if !regex::is_match_at(b"[\\x14\\x15\\x1b]", "", &val.to_bytes())? {
        *val = decode(et, val.clone(), &xlat.to_bytes())?;
    } else {
        // don't yet support reading ISO 2022 shifted character sets
        warn(
            et,
            b"Some IPTC characters not converted (ISO 2022 shifting not supported)",
            0,
        )?;
    }
    Ok(())
}

/// IPTC.pm `IsStandardIPTC`: whether IPTC at metadata path `path` is in a
/// standard location: `Some(true)` (1), `Some(false)` (0, a known file type
/// with a standard location elsewhere), or `None` (undef, non-standard).
pub fn is_standard_iptc(path: &[u8]) -> Result<Option<bool>, PerlError> {
    let standard = package_var("my %Image::ExifTool::IPTC::isStandardIPTC")?;
    if hget(&standard, path).is_true() {
        return Ok(Some(true));
    }
    let Some(m) = regex::find_at(b"^(\\w+)", "", path, 0)? else {
        return Ok(Some(false));
    };
    let word = regex::group(path, &m, 1).expect("group 1 takes part in every match");
    if !hget(&standard, word).is_defined() {
        return Ok(Some(false));
    }
    Ok(None) // non-standard
}

/// IPTC.pm `ProcessIPTC`: read IPTC datasets. Returns 1 on success.
pub fn process_iptc(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let mut data_pt = dir_info.data_pt.clone().expect("DataPt");
    let mut pos = dir_info.dir_start.unwrap_or(0);
    let dir_len = dir_info.dir_len.unwrap_or(0);
    let mut dir_end = pos + dir_len;
    let verbose = et.option("Verbose");
    let validate = et.option("Validate").is_true();
    let mut success = 0;
    let mut last_rec: Option<i64> = None;
    let mut record_ptr = Scalar::Undef;
    // ($recordName, the record name for the verbose output, is read only by
    //  VPrint and VerboseInfo, and Verbose is Unsupported below)
    let mut seen: Vec<Scalar> = Vec::new();

    if verbose.is_true() {
        return unsupported("Verbose option (VerboseDir)");
    }

    if same_table(table, b"Image::ExifTool::IPTC::Main") {
        let path = metadata_path(et);
        let is_std = is_standard_iptc(&path)?;
        let dir_count = et.member_hash(b"DIR_COUNT");
        if is_std.is_some() && !hget(&dir_count, b"STD_IPTC").is_true() {
            // set flag to ensure we only have one family 1 "IPTC" group
            hset(&dir_count, b"STD_IPTC", Scalar::Int(1));
            // calculate MD5 if Digest::MD5 is available (truly standard IPTC only)
            // (Digest::MD5 is a core module, so the "\0" x 16 fallback for a
            //  perl without it is not ported)
            if is_std == Some(true) {
                let block = {
                    let data = data_pt.borrow();
                    if pos != 0 || dir_len != data.len() as i64 {
                        substr_bytes(&data, pos, dir_len)
                    } else {
                        data.clone()
                    }
                };
                let md5 = Md5::digest(&block).to_vec();
                found_tag(
                    et,
                    &Scalar::from("CurrentIPTCDigest"),
                    Scalar::Str(md5),
                    &[],
                )?;
            }
        } else {
            if (MWG_STRICT || validate)
                && regex::is_match_at(
                    b"^(JPEG|TIFF|PSD)$",
                    "",
                    &et.member(b"FILE_TYPE").to_bytes(),
                )?
            {
                if MWG_STRICT {
                    // ignore non-standard IPTC while in strict MWG compatibility mode
                    let mut msg = b"Ignored non-standard IPTC at ".to_vec();
                    msg.extend_from_slice(&path);
                    warn(et, &msg, 0)?;
                    return Ok(1);
                } else {
                    let mut msg = b"Non-standard IPTC at ".to_vec();
                    msg.extend_from_slice(&path);
                    warn(et, &msg, 1)?;
                }
            }
            // extract non-standard IPTC
            let count = hget(&dir_count, b"IPTC").to_iv() + 1; // count non-standard IPTC
            hset(&dir_count, b"IPTC", Scalar::Int(count));
            // lower priority of non-standard IPTC
            hset(
                &et.member_hash(b"LOW_PRIORITY_DIR"),
                b"IPTC",
                Scalar::Int(1),
            );
            // add number to family 1 group name
            et.set_member(
                b"SET_GROUP1",
                Scalar::from(format!("+{}", count + 1).as_str()),
            );
        }
    }
    // begin by assuming default IPTC encoding
    let mut xlat = et.option("CharsetIPTC");
    if xlat.to_bytes() == et.option("Charset").to_bytes() {
        xlat = Scalar::Undef;
    }

    // quick check for improperly byte-swapped IPTC
    {
        let data = data_pt.borrow().clone();
        if dir_len >= 4
            && substr_bytes(&data, pos, 1) != b"\x1c"
            && substr_bytes(&data, pos + 3, 1) == b"\x1c"
        {
            warn(et, b"IPTC data was improperly byte-swapped", 0)?;
            let mut swapped = substr_bytes(&data, pos, dir_len);
            swapped.extend_from_slice(b"\0\0\0");
            let new_data = pack(b"N*", &unpack(b"V*", &swapped)?)?;
            data_pt = new_data_pt(new_data);
            pos = 0;
            dir_end = pos + dir_len;
            // NOTE: MUST NOT access $dirInfo DataPt, DirStart or DataLen after this!
        }
    }
    let data = data_pt.borrow().clone();
    // extract IPTC as a block if specified
    if hget(&et.member_hash(b"REQ_TAG_LOOKUP"), b"iptc").is_true()
        || (et.member(b"TAGS_FROM_FILE").is_true()
            && !hget(&et.member_hash(b"EXCL_TAG_LOOKUP"), b"iptc").is_true())
    {
        let block = if pos != 0 || dir_len != data.len() as i64 {
            substr_bytes(&data, pos, dir_len)
        } else {
            data.clone()
        };
        found_tag(et, &Scalar::from("IPTC"), Scalar::Str(block), &[])?;
    }
    while pos + 5 <= dir_end {
        let buff = substr_bytes(&data, pos, 5);
        let fields = unpack(b"CCCn", &buff)?;
        let field = |i: usize| fields.get(i).cloned().unwrap_or_default();
        let (id, rec, tag) = (field(0).to_iv(), field(1).to_iv(), field(2).to_iv());
        let len = field(3).to_iv();
        if id != 0x1c {
            if id == 0 {
                // scan the rest of the data an give warning unless all zeros
                // (iMatch pads the IPTC block with nulls for some reason)
                let remaining = substr_bytes(&data, pos, dir_end - pos);
                if !regex::is_match_at(b"[^\\0]", "", &remaining)? {
                    break;
                }
            }
            warn(
                et,
                format!("Bad IPTC data tag (marker 0x{id:x})").as_bytes(),
                0,
            )?;
            break;
        }
        pos += 5; // step to after field header

        // handle extended IPTC entry if necessary
        // (the length is a Perl number: eight bytes can pass the largest
        //  integer, and then the sum below is a double)
        let mut len_value = Scalar::Int(len);
        if len & 0x8000 != 0 {
            let mut n = len & 0x7fff; // get num bytes in length field
            if pos + n > dir_end || n > 8 {
                // ($et->VPrint, a no-op without Verbose)
                success = 0;
                break;
            }
            // determine length (a big-endian, variable sized int)
            len_value = Scalar::Int(0);
            while n != 0 {
                let byte = substr_bytes(&data, pos, 1).first().copied().unwrap_or(0);
                len_value = len_value
                    .mul(&Scalar::Int(256))
                    .add(&Scalar::Int(i64::from(byte)));
                pos += 1;
                n -= 1;
            }
        }
        if Scalar::Int(pos)
            .add(&len_value)
            .num_gt(&Scalar::Int(dir_end))
        {
            // ($et->VPrint, a no-op without Verbose)
            success = 0;
            break;
        }
        // (now pos + len <= dir_end, so the length is an exact integer)
        let len = len_value.to_iv();
        if last_rec != Some(rec) {
            if validate && last_rec.is_some_and(|last| rec < last) {
                warn(
                    et,
                    b"IPTC doesn't conform to spec: Records out of sequence",
                    1,
                )?;
            }
            let table_info = hget(table, rec.to_string().as_bytes());
            if !table_info.is_true() {
                warn(
                    et,
                    format!("Unrecognized IPTC record {rec} (ignored)").as_bytes(),
                    0,
                )?;
                pos += len;
                continue; // ignore this entry
            }
            let table_name = hget(&hget(&table_info, b"SubDirectory"), b"TagTable");
            if !table_name.is_true() {
                warn(et, format!("No table for IPTC record {rec}!").as_bytes(), 0)?;
                break; // this shouldn't happen
            }
            record_ptr = get_tag_table(&table_name.to_bytes())?
                .expect("IPTC record tables are IPTC.pm tables");
            // ($et->VPrint, a no-op without Verbose)
            last_rec = Some(rec);
        }
        let mut val = Scalar::Str(substr_bytes(&data, pos, len));
        let tag_key = tag.to_string().into_bytes();

        // add tagInfo for all unknown tags:
        if !hget(&record_ptr, &tag_key).is_true() {
            // - no Format so format is auto-detected
            // - no Name so name is generated automatically with decimal tag number
            let mut unknown = crate::perl::PerlHash::new();
            unknown.insert(b"Unknown".to_vec(), Scalar::Int(1));
            add_tag_to_table(&record_ptr, &tag_key, Scalar::new_hash(unknown), false)?;
        }
        let mut tag_info = match get_tag_info(et, &record_ptr, &tag_key, None)? {
            Found::Info(info) => info,
            Found::None => Scalar::Undef,
            Found::NeedValue => Scalar::no(),
        };
        if validate {
            // (`$$tagInfo{List}` autovivifies an undef $tagInfo into a hash)
            if !tag_info.is_defined() {
                tag_info = Scalar::new_hash(crate::perl::PerlHash::new());
            }
            if !hget(&tag_info, b"List").is_true() && !hget(&tag_info, b"Unknown").is_true() {
                if seen.iter().any(|s| crate::reader::same_ref(s, &tag_info)) {
                    let mut msg = b"Multiple IPTC ".to_vec();
                    msg.extend_from_slice(&hget(&tag_info, b"Name").to_bytes());
                    msg.extend_from_slice(b" tags");
                    warn(et, &msg, 0)?;
                }
                seen.push(tag_info.clone());
            }
        }
        // (could use $$recordPtr{FORMAT} if no Format below, but don't do this to
        //  be backward compatible with improperly written PhotoMechanic tags)
        let mut format = if tag_info.is_true() {
            hget(&tag_info, b"Format")
        } else {
            Scalar::Undef
        };
        if !format.is_true() {
            // guess at "int" format if not specified
            if len <= 4 && len != 3 && regex::is_match_at(b"[\\0-\\x08]", "", &val.to_bytes())? {
                format = Scalar::from("int");
            }
        } else if validate {
            let format_text = format.to_bytes().into_owned();
            let (fmt, mut min, mut max);
            if let Some(m) = regex::find_at(b"(.*)\\[(\\d+)(,(\\d+))?\\]", "", &format_text, 0)? {
                let group = |n: usize| regex::group(&format_text, &m, n).map(<[u8]>::to_vec);
                fmt = group(1).expect("group 1");
                min = Scalar::Str(group(2).expect("group 2")).to_iv();
                // $max = $4 || $2
                max = match group(4) {
                    Some(g) if Scalar::Str(g.clone()).is_true() => Scalar::Str(g).to_iv(),
                    _ => min,
                };
            } else {
                fmt = format_text.clone();
                min = 1;
                max = 1;
            }
            let siz = format_size(&fmt).filter(|&s| s != 0).unwrap_or(1);
            min *= siz;
            max *= siz;
            if len < min || len > max {
                let should = if min == max {
                    min.to_string()
                } else if len < min {
                    format!("{min} min")
                } else {
                    format!("{max} max")
                };
                let what = if len < siz * min { "short" } else { "long" };
                let mut msg = b"IPTC ".to_vec();
                msg.extend_from_slice(&hget(&tag_info, b"Name").to_bytes());
                msg.extend_from_slice(
                    format!(" too {what} ({len} bytes; should be {should})").as_bytes(),
                );
                warn(et, &msg, 1)?;
            }
        }
        if format.is_true() {
            let format_text = format.to_bytes().into_owned();
            if regex::is_match_at(b"^int", "", &format_text)? {
                if len <= 8 {
                    // limit integer conversion to 8 bytes long
                    val = Scalar::Int(0);
                    for i in 0..len {
                        let byte = substr_bytes(&data, pos + i, 1)
                            .first()
                            .copied()
                            .unwrap_or(0);
                        val = val.mul(&Scalar::Int(256)).add(&Scalar::Int(byte as i64));
                    }
                }
            } else if regex::is_match_at(b"^string", "", &format_text)? {
                // some braindead softwares add null terminators
                if strip_trailing_nulls(&mut val)? && validate {
                    improperly_terminated(et, &tag_info)?;
                }
                if rec == 1 {
                    // handle CodedCharacterSet tag
                    if tag == 90 {
                        xlat = handle_coded_charset(et, &val.to_bytes())?;
                    }
                // translate characters if necessary and special characters exist
                } else if xlat.is_true()
                    && rec < 7
                    && regex::is_match_at(b"[\\x80-\\xff]", "", &val.to_bytes())?
                {
                    // translate to specified character set
                    translate_coded_string(et, &mut val, &mut xlat, true)?;
                }
            } else if regex::is_match_at(b"^digits", "", &format_text)? {
                if strip_trailing_nulls(&mut val)? && validate {
                    improperly_terminated(et, &tag_info)?;
                }
            } else if !regex::is_match_at(b"^undef", "", &format_text)? {
                // warn("Invalid IPTC format: $format"), a Perl warning on stderr
                // (this would be a programming error)
                return unsupported(format!(
                    "Invalid IPTC format: {}",
                    String::from_utf8_lossy(&format_text)
                ));
            }
        }
        // ($verbose and $et->VerboseInfo(...): Verbose is Unsupported above)
        if tag_info.is_true() {
            found_tag(et, &tag_info, val, &[])?;
        }
        success = 1;

        pos += len; // increment to next field
    }
    et.delete_member(b"SET_GROUP1");
    hdelete(&et.member_hash(b"LOW_PRIORITY_DIR"), b"IPTC");
    Ok(success)
}

/// ProcessIPTC's `$val =~ s/\0+$//`: whether anything was removed.
fn strip_trailing_nulls(val: &mut Scalar) -> Result<bool, PerlError> {
    let bytes = val.to_bytes().into_owned();
    match regex::find_at(b"\\0+$", "", &bytes, 0)? {
        Some(m) => {
            let mut stripped = bytes[..m.start].to_vec();
            stripped.extend_from_slice(&bytes[m.end..]);
            *val = Scalar::Str(stripped);
            Ok(true)
        }
        None => Ok(false),
    }
}

/// ProcessIPTC's `$et->Warn("IPTC $$tagInfo{Name} improperly terminated", 1)`.
fn improperly_terminated(et: &mut ExifTool, tag_info: &Scalar) -> Result<(), PerlError> {
    let mut msg = b"IPTC ".to_vec();
    msg.extend_from_slice(&hget(tag_info, b"Name").to_bytes());
    msg.extend_from_slice(b" improperly terminated");
    warn(et, &msg, 1)?;
    Ok(())
}

fn print_coded_charset_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    print_coded_charset(env, &args.first().cloned().unwrap_or_default())
}

/// The IPTC.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::IPTC::PrintCodedCharset",
    port: print_coded_charset_helper,
    takes_reader: false,
    one_value: true,
}];
