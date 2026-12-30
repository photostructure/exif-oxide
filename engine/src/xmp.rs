//! Ports of subs from `lib/Image/ExifTool/XMP.pm`, in source order.
//!
//! The ports match regexes through [`crate::regex`]. `fix_utf8` (from T2)
//! scans bytes by hand instead.

use crate::exiftool::{
    add_tag_to_table, decode, found_tag, get_tag_info, get_tag_table, handle_tag,
    override_file_type, process_directory, require_module, set_byte_order, set_file_type,
    set_group, tag_table_keys, warn, Found, HandleParms,
};
use crate::expr::port::{arg, numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, Match, PerlError, PerlHash, Scalar};
use crate::perl::{join, split_awk};
use crate::reader::{
    aitems, field_is_added, hdelete, hexists, hget, hhash, hkeys, hnonempty, hset,
    needs_known_field, needs_known_tables, new_data_pt, package_var, same_ref, DirInfo, ExifTool,
};
use crate::regex;
use crate::tables::{self, PerlData};
use crate::writer::get_lang_info as writer_get_lang_info;
use crate::writexmp::{save_blank_info, BlankInfo};
use crate::xmpstruct::restore_struct;

/// XMP.pm `UnescapeXML`, as the read path calls it: with one argument, so
/// `$conv` is `%charNum` and there is no `$enc`. (HTML.pm passes its own
/// entity table and encoding; it is not ported.)
pub fn unescape_xml(s: &[u8]) -> Result<Vec<u8>, PerlError> {
    // $str =~ s/&(#?\w+);/UnescapeChar($1,$conv,$enc)/sge;
    let (out, _) = regex::replace_all(br"&(#?\w+);", "s", s, |s, m| {
        unescape_char(regex::group(s, m, 1).expect("group 1 always takes part"))
    })?;
    Ok(out)
}

/// XMP.pm `UnescapeChar` with `$conv` = `%charNum` and no `$enc` (see
/// [`unescape_xml`]): an entity name or numeric reference, without its `&`
/// and `;`, as UTF-8 bytes; the reference unchanged (`&ch;`) when it is
/// neither.
pub fn unescape_char(ch: &[u8]) -> Result<Vec<u8>, PerlError> {
    let char_num = tables::package_var("my %Image::ExifTool::XMP::charNum")
        .expect("XMP.pm data is embedded")
        .and_then(PerlData::as_hash)
        .expect("%charNum is a hash");
    let val = match char_num.get(ch) {
        Some(n) => Scalar::Int(n.as_int().expect("%charNum values are integers")),
        None => {
            if let Some(m) = regex::find_at(b"^#x([0-9a-fA-F]+)$", "", ch, 0)? {
                perl::hex(&Scalar::from(regex::group(ch, &m, 1).expect("group 1")))
            } else if let Some(m) = regex::find_at(br"^#(\d+)$", "", ch, 0)? {
                Scalar::from(regex::group(ch, &m, 1).expect("group 1"))
            } else {
                return Ok([b"&", ch, b";"].concat()); // should issue a warning here? [no]
            }
        }
    };
    if val.num_lt(&Scalar::Int(0x80)) {
        return Ok(perl::chr(&val)?.to_bytes().into_owned()); // simple ASCII
    }
    // $val = pack('C0U', $val): the character's UTF-8 bytes, as a byte string
    pack_c0u(&val)
}

/// `pack('C0U', $code)`: the bytes of Perl's UTF-8 encoding of one code
/// point (surrogates and code points above U+10FFFF included, as Perl
/// encodes them). Code points of 2**31 and above, which Perl writes in its
/// own extended form, are Unsupported, as is a code that is not an integer.
pub(crate) fn pack_c0u(code: &Scalar) -> Result<Vec<u8>, PerlError> {
    let cp = match code.num() {
        perl::Num::IV(i) if i >= 0 => i as u64,
        perl::Num::UV(u) => u,
        other => return Err(PerlError::Unsupported(format!("pack('C0U') of {other:?}"))),
    };
    let (lead, n): (u8, usize) = match cp {
        0..=0x7f => return Ok(vec![cp as u8]),
        0x80..=0x7ff => (0xc0, 1),
        0x800..=0xffff => (0xe0, 2),
        0x1_0000..=0x1f_ffff => (0xf0, 3),
        0x20_0000..=0x3ff_ffff => (0xf8, 4),
        0x400_0000..=0x7fff_ffff => (0xfc, 5),
        _ => {
            return Err(PerlError::Unsupported(format!(
                "pack('C0U', {cp}) uses Perl's extended UTF-8"
            )))
        }
    };
    let mut out = vec![lead | (cp >> (6 * n)) as u8];
    for i in (0..n).rev() {
        out.push(0x80 | ((cp >> (6 * i)) & 0x3f) as u8);
    }
    Ok(out)
}

/// XMP.pm `FixUTF8`: replace each byte that doesn't start or continue a
/// valid UTF-8 sequence with `bad` (`?` when `None`). Rejects overlong
/// sequences, surrogates, U+FFFE/U+FFFF and code points above U+10FFFF, as
/// `Image::ExifTool::IsUTF8` does. Returns true when anything was replaced.
pub fn fix_utf8(s: &mut Vec<u8>, bad: Option<&[u8]>) -> bool {
    let bad = bad.unwrap_or(b"?");
    let mut fixed = false;
    let mut pos = 0;
    // last unless $$strPt =~ /([\x80-\xff])/g;
    while let Some(found) = s[pos..].iter().position(|&b| b >= 0x80) {
        let ch = s[pos + found];
        pos += found + 1;
        if (0xc2..0xf8).contains(&ch) {
            let n = if ch < 0xe0 {
                1
            } else if ch < 0xf0 {
                2
            } else {
                3
            };
            // if ($$strPt =~ /\G([\x80-\xbf]{$n})/g)
            let continuation = s
                .get(pos..pos + n)
                .filter(|c| c.iter().all(|&b| (0x80..=0xbf).contains(&b)));
            if let Some(cont) = continuation {
                let (c1, c2) = (cont[0], cont.get(1).copied().unwrap_or(0));
                let valid = match n {
                    1 => true,
                    2 => {
                        !((ch == 0xe0 && (c1 & 0xe0) == 0x80)
                            || (ch == 0xed && (c1 & 0xe0) == 0xa0)
                            || (ch == 0xef && c1 == 0xbf && (c2 & 0xfe) == 0xbe))
                    }
                    _ => {
                        !((ch == 0xf0 && (c1 & 0xf0) == 0x80)
                            || (ch == 0xf4 && c1 > 0x8f)
                            || ch > 0xf4)
                    }
                };
                if valid {
                    pos += n;
                    continue;
                }
            }
        }
        // replace bad character
        s.splice(pos - 1..pos, bad.iter().copied());
        pos = pos - 1 + bad.len();
        fixed = true;
    }
    fixed
}

/// XMP.pm `DecodeBase64`: the decoded bytes (Perl returns a reference to
/// them).
pub fn decode_base64(s: &[u8]) -> Result<Vec<u8>, PerlError> {
    // truncate at first unrecognized character (base 64 data
    // may only contain A-Z, a-z, 0-9, +, /, =, or white space)
    // $str =~ s/[^A-Za-z0-9+\/= \t\n\r\f].*//s;
    let mut s = match regex::find_at(br"[^A-Za-z0-9+\/= \t\n\r\f].*", "s", s, 0)? {
        Some(m) => [&s[..m.start], &s[m.end..]].concat(),
        None => s.to_vec(),
    };
    // translate to uucoded and remove padding and white space
    // $str =~ tr/A-Za-z0-9+\/= \t\n\r\f/ -_/d;
    s = s
        .iter()
        .filter_map(|&b| match b {
            b'A'..=b'Z' => Some(b - b'A' + 0x20),
            b'a'..=b'z' => Some(b - b'a' + 0x3a),
            b'0'..=b'9' => Some(b - b'0' + 0x54),
            b'+' => Some(0x5e),
            b'/' => Some(0x5f),
            b'=' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => None,
            other => Some(other),
        })
        .collect();

    // convert the data to binary in chunks
    let chunk_size: i64 = 60;
    let uu_len = |n: i64| -> Result<Vec<u8>, PerlError> {
        // pack('c', 32 + $n * 3 / 4)
        let len = Scalar::Int(32).add(&Scalar::Int(n).mul(&Scalar::Int(3)).div(&Scalar::Int(4))?);
        perl::pack(b"c", &[len])
    };
    let decode = |uu_len: &[u8], chunk: &[u8]| -> Result<Vec<u8>, PerlError> {
        let line = [uu_len, chunk].concat();
        Ok(perl::unpack_scalar(b"u", &line)?.to_bytes().into_owned())
    };
    let mut dat = Vec::new();
    let mut i: i64 = 0;
    // loop through the whole chunks
    let mut len = s.len() as i64 - chunk_size;
    let whole = uu_len(chunk_size)?;
    while i <= len {
        dat.extend(decode(&whole, &s[i as usize..(i + chunk_size) as usize])?);
        i += chunk_size;
    }
    len += chunk_size;
    // handle last partial chunk if necessary
    if i < len {
        dat.extend(decode(&uu_len(len - i)?, &s[i as usize..len as usize])?);
    }
    Ok(dat)
}

/// XMP.pm `GetXMPTagID`: the tag ID for a property path and the outermost
/// namespace that contributes to it (`''` when none), in list context.
/// `struct_props`, when given, receives one `[name, list indices...]` per
/// path element that contributes to the name; `ns_list`, when given with
/// it, receives each such element's namespace.
pub fn get_xmp_tag_id(
    props: &[Vec<u8>],
    mut struct_props: Option<&mut Vec<Vec<Vec<u8>>>>,
    mut ns_list: Option<&mut Vec<Vec<u8>>>,
) -> Result<(Option<Vec<u8>>, Vec<u8>), PerlError> {
    let ignore_namespace = xmp_var("my %Image::ExifTool::XMP::ignoreNamespace");
    let ignore_et_prop = xmp_var("my %Image::ExifTool::XMP::ignoreEtProp");
    let std_xlat_ns = xmp_var("%Image::ExifTool::XMP::stdXlatNS");
    let xmp_main = xmp_var("%Image::ExifTool::XMP::Main");
    let mut tag: Option<Vec<u8>> = None;
    let mut namespace: Option<Vec<u8>> = None;
    for prop in props {
        // split name into namespace and property name
        // (Note: namespace can be '' for property qualifiers)
        let (ns, mut nm) = match rx(b"(.*?):(.*)", "", prop, 0)? {
            Some(m) => (grp(prop, &m, 1).to_vec(), grp(prop, &m, 2).to_vec()),
            None => (Vec::new(), prop.clone()),
        };
        // (%ignoreProp is always empty: only an XML subdirectory sets it)
        if hget(&ignore_namespace, &ns).is_true() || hget(&ignore_et_prop, prop).is_true() {
            // special case: don't ignore rdf numbered items
            // (not technically allowed in XMP, but used in RDF/XML)
            let Some(m) = rx(br"^rdf:(_\d+)$", "", prop, 0)? else {
                // save list index if necessary for structures
                if let Some(sp) = struct_props.as_deref_mut() {
                    if !sp.is_empty() {
                        if let Some(m) = rx(br"^rdf:li (\d+)$", "", prop, 0)? {
                            sp.last_mut()
                                .expect("non-empty")
                                .push(grp(prop, &m, 1).to_vec());
                        }
                    }
                }
                continue;
            };
            if let Some(t) = tag.as_mut() {
                t.extend_from_slice(grp(prop, &m, 1));
            }
        } else {
            // remove nodeID if it exists
            if let Some(m) = rx(b" .*", "", &nm, 0)? {
                nm.drain(m.start..m.end);
            }
            // all uppercase is ugly, so convert it
            if rx(b"[a-z]", "", &nm, 0)?.is_none() {
                let xlat = hget(&std_xlat_ns, &ns);
                let xlat = if xlat.is_true() {
                    xlat.to_bytes().into_owned()
                } else {
                    ns.clone()
                };
                let info = hget(&xmp_main, &xlat);
                let mut table = Scalar::Undef;
                if info.ref_type() == Some("HASH") && hget(&info, b"SubDirectory").is_true() {
                    let name = hget(&hget(&info, b"SubDirectory"), b"TagTable");
                    table = get_tag_table(&name.to_bytes())?.unwrap_or_default();
                }
                if !(table.is_true() && hget(&table, &nm).is_true()) {
                    nm = perl::lc(&Scalar::from(nm.as_slice()))
                        .to_bytes()
                        .into_owned();
                    // $nm =~ s/_([a-z])/\u$1/g;
                    nm =
                        regex::replace_all(b"_([a-z])", "", &nm, |s, m| Ok(ucfirst(grp(s, m, 1))))?
                            .0;
                }
            }
            match tag.as_mut() {
                Some(t) => t.extend(ucfirst(&nm)), // add to tag name
                None => tag = Some(nm.clone()),
            }
            // save structure information if necessary
            if let Some(sp) = struct_props.as_deref_mut() {
                sp.push(vec![nm]);
                if let Some(nl) = ns_list.as_deref_mut() {
                    nl.push(ns.clone());
                }
            }
        }
        // save namespace of first property to contribute to tag name
        if !namespace.as_deref().is_some_and(truthy) {
            namespace = Some(ns);
        }
    }
    Ok((tag, namespace.filter(|n| truthy(n)).unwrap_or_default()))
}

/// XMP.pm `RegisterNamespace($table)`: the table's namespace prefix. A
/// NAMESPACE given as a list (prefix and URI) or a hash (prefix to URI) is
/// added to the namespace lookups and replaced by the prefix.
pub fn register_namespace(table: &Scalar) -> Result<Scalar, PerlError> {
    let ns_ref = hget(table, b"NAMESPACE");
    if ns_ref.ref_type().is_none() {
        return Ok(ns_ref);
    }
    let ns_uri = xmp_var("%Image::ExifTool::XMP::nsURI");
    let uri2ns = xmp_var("my %Image::ExifTool::XMP::uri2ns");
    // recognize as either a list or hash
    let mut ns = Scalar::Undef;
    if ns_ref.ref_type() == Some("ARRAY") {
        let items = aitems(&ns_ref);
        ns = items[0].clone();
        hset(&ns_uri, &ns.to_bytes(), items[1].clone());
        hset(&uri2ns, &items[1].to_bytes(), ns.clone());
    } else {
        // must be a hash
        // (allow multiple namespace definitions)
        for prefix in hkeys(&ns_ref).into_iter().rev() {
            let uri = hget(&ns_ref, &prefix);
            let registered = hget(&ns_uri, &prefix);
            if registered.is_true() && !registered.str_eq(&uri) {
                return unsupported(format!(
                    "User-defined namespace prefix '{}' conflicts with existing namespace \
                     (a warning on stderr)",
                    String::from_utf8_lossy(&prefix)
                ));
            }
            hset(&ns_uri, &prefix, uri.clone());
            ns = Scalar::Str(prefix);
            hset(&uri2ns, &uri.to_bytes(), ns.clone());
        }
    }
    hset(table, b"NAMESPACE", ns.clone());
    Ok(ns)
}

/// Whether how ParseXMPElement reads an unknown namespace depends on the
/// session's earlier files: GetTagTable registers a table's namespace when a
/// file first needs the table, and these two aren't in `%nsURI`. `slash` is
/// `uri` with its last slash added or removed, and `pattern` matches `uri` with
/// any version number.
fn depends_on_late_namespace(
    prefix: &[u8],
    uri: &[u8],
    slash: &[u8],
    pattern: &[u8],
) -> Result<bool, PerlError> {
    for table in [
        "%Image::ExifTool::Google::Device",
        "%Image::ExifTool::PhotoMechanic::XMP",
    ] {
        let namespace = hget(&package_var(table)?, b"NAMESPACE");
        if namespace.ref_type() != Some("HASH") {
            continue; // (registered: GetTagTable replaces the hash)
        }
        for late in hkeys(&namespace) {
            let late_uri = hget(&namespace, &late).to_bytes().into_owned();
            let known =
                late_uri == uri || late_uri == slash || rx(pattern, "", &late_uri, 0)?.is_some();
            let same = late == prefix && late_uri == uri;
            if (known || late == prefix) && !same {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// XMP.pm `AddFlattenedTags($tagTablePtr, $tagID, $noSubStruct, $hidden)`:
/// add the flattened tags of a structure tag (or of every structure tag in
/// the table when `tag_id` is `None`); the number of tags added.
pub fn add_flattened_tags(
    table: &Scalar,
    tag_id: Option<&[u8]>,
    no_sub_struct: bool,
    hidden: bool,
) -> Result<i64, PerlError> {
    let special_struct = xmp_var("%Image::ExifTool::XMP::specialStruct");
    let mut count = 0;
    let tag_ids: Vec<Vec<u8>> = match tag_id {
        Some(id) => vec![id.to_vec()],
        None => tag_table_keys(table)
            .into_iter()
            .filter(|id| {
                let info = hget(table, id);
                info.ref_type() == Some("HASH") && hget(&info, b"Struct").is_true()
            })
            .collect(),
    };
    // loop through specified tags
    for tag_id in tag_ids {
        let tag_info = hget(table, &tag_id);
        if hget(&tag_info, b"Flattened").is_true() {
            continue; // only generate flattened tags once
        }
        hset(&tag_info, b"Flattened", Scalar::Int(1));
        let str_table = hget(&tag_info, b"Struct");
        if str_table.ref_type().is_none() {
            // (allow a structure name for backward compatibility only)
            return unsupported("XMP structure given by name (UserDefined::xmpStruct)");
        }
        // get prefix for flattened tag names
        let flat_name = hget(&tag_info, b"FlatName");
        let flat = if flat_name.is_defined() {
            flat_name
        } else {
            hget(&tag_info, b"Name")
        };
        let flat = flat.to_bytes().into_owned();
        // get family 2 group name for this structure tag
        let groups = hget(&tag_info, b"Groups");
        let mut tag_g2 = if groups.is_true() {
            hget(&groups, b"2")
        } else {
            Scalar::Undef
        };
        if !tag_g2.is_true() {
            tag_g2 = hget(&hget(table, b"GROUPS"), b"2");
        }
        // (Perl visits the fields in hash order; the result does not depend
        //  on the order)
        for field in hkeys(&str_table) {
            if hget(&special_struct, &field).is_true() {
                continue;
            }
            let field_info = hget(&str_table, &field);
            if hget(&field_info, b"LangCode").is_true() {
                continue; // don't flatten lang-alt tags
            }
            if hget(&field_info, b"Struct").is_true() && no_sub_struct {
                continue; // don't expand sub-structures if specified
            }
            // build a tag ID for the corresponding flattened tag
            let field_name = ucfirst(&field);
            let ffn = hget(&field_info, b"FlatName");
            let flat_field = if ffn.is_true() {
                ffn.to_bytes().into_owned()
            } else {
                field_name.clone()
            };
            let flat_id = [tag_id.as_slice(), &field_name].concat();
            let mut flat_info = hget(table, &flat_id);
            if flat_info.is_true() {
                if flat_info.ref_type() != Some("HASH") {
                    return unsupported("flattened tag entry is not a hash (a Perl warning)");
                }
                // pre-defined flattened tags should have Flat flag set
                if !hget(&flat_info, b"Flat").is_defined() && hget(&flat_info, b"NotFlat").is_true()
                {
                    continue;
                }
                hset(&flat_info, b"Flat", Scalar::Int(0));
                // copy all missing entries from field information
                for key in hkeys(&field_info) {
                    // must not copy PropertyPath (but can't delete it afterwards
                    // because the flat tag may already have this set)
                    if key == b"PropertyPath" || hget(&flat_info, &key).is_defined() {
                        continue;
                    }
                    // copy the property (making a copy of the Groups hash)
                    let v = hget(&field_info, &key);
                    let v = if key == b"Groups" { hash_copy(&v) } else { v };
                    hset(&flat_info, &key, v);
                }
                // (NOTE: Can NOT delete Groups because we need them if GotGroups was done)
                // re-generate List flag unless it is set to 0
                if hget(&flat_info, b"List").is_true() {
                    hdelete(&flat_info, b"List");
                }
            } else {
                // generate new flattened tag information based on structure field
                let flat_name = [flat.as_slice(), &flat_field].concat();
                flat_info = hash_copy(&field_info);
                hset(&flat_info, b"Name", Scalar::from(flat_name.as_slice()));
                hset(&flat_info, b"Flat", Scalar::Int(0));
                if !hidden {
                    hset(&flat_info, b"Hidden", Scalar::Int(0));
                }
                if hget(&field_info, b"FlatName").is_true() {
                    hset(&flat_info, b"FlatName", Scalar::from(flat_name.as_slice()));
                }
                // make a copy of the Groups hash if necessary
                let fg = hget(&field_info, b"Groups");
                if fg.is_true() {
                    hset(&flat_info, b"Groups", hash_copy(&fg));
                }
                // add new flattened tag to table
                add_tag_to_table(table, &flat_id, flat_info.clone(), false)?;
                count += 1;
            }
            // propagate List flag (unless set to 0 in pre-defined flattened tag)
            if !hget(&flat_info, b"List").is_defined() {
                let field_list = hget(&field_info, b"List");
                if field_list.is_true() || hget(&tag_info, b"List").is_true() {
                    let v = if field_list.is_true() {
                        field_list
                    } else {
                        Scalar::Int(1)
                    };
                    hset(&flat_info, b"List", v);
                }
            }
            // set group 2 name from the first existing family 2 group in the:
            // 1) structure field Groups, 2) structure table GROUPS, 3) structure tag Groups
            let fg = hget(&field_info, b"Groups");
            let sg = hget(&str_table, b"GROUPS");
            let g2 = if fg.is_true() && hget(&fg, b"2").is_true() {
                hget(&fg, b"2")
            } else if sg.is_true() && hget(&sg, b"2").is_true() {
                hget(&sg, b"2")
            } else {
                tag_g2.clone()
            };
            hset(&hhash(&flat_info, b"Groups"), b"2", g2);
            // save reference to top-level and parent structures
            let root = hget(&tag_info, b"RootTagInfo");
            hset(
                &flat_info,
                b"RootTagInfo",
                if root.is_true() {
                    root
                } else {
                    tag_info.clone()
                },
            );
            hset(&flat_info, b"ParentTagInfo", tag_info.clone());
            field_is_added(table, &flat_id);
            // recursively generate flattened tags for sub-structures
            if !hget(&flat_info, b"Struct").is_true() {
                continue;
            }
            if flat_id.len() > 250 {
                return unsupported("Possible deep recursion (a Perl warning)");
            }
            // reset flattened tag just in case we flattened hierarchy in the wrong order
            hdelete(&flat_info, b"Flattened");
            let nss = hget(&flat_info, b"NoSubStruct").is_true();
            count += add_flattened_tags(table, Some(&flat_id), nss, false)?;
        }
    }
    Ok(count)
}

/// XMP.pm `GetLangInfo`: the tag information for one language of a
/// lang-alt tag, or `None` (undef) when the tag is not lang-alt.
pub fn get_lang_info(tag_info: &Scalar, lang_code: &[u8]) -> Result<Option<Scalar>, PerlError> {
    // only allow alternate language tags in lang-alt lists
    let writable = hget(tag_info, b"Writable");
    if !(writable.is_true() && writable.to_bytes().as_ref() == b"lang-alt") {
        return Ok(None);
    }
    // $langCode =~ tr/_/-/;   # RFC 3066 specifies '-' as a separator
    let lang_code: Vec<u8> = lang_code
        .iter()
        .map(|&b| if b == b'_' { b'-' } else { b })
        .collect();
    // (a property can be named `title-fr`)
    let id = [&hget(tag_info, b"TagID").to_bytes()[..], b"-", &lang_code].concat();
    if !hget(&hget(tag_info, b"Table"), &id).is_true() {
        needs_known_tables("a language that isn't in the XMP tables")?;
    }
    Ok(Some(writer_get_lang_info(tag_info, &lang_code)?))
}

/// XMP.pm `StandardLangCase`: a language code in standard case (the
/// second subtag upper case only when it has two letters).
pub fn standard_lang_case(lang: &[u8]) -> Result<Vec<u8>, PerlError> {
    // make 2nd subtag uppercase only if it is 2 letters
    if let Some(m) = regex::find_at(br"^([a-z]{2,3}|[xi])(-[a-z]{2})\b(.*)", "i", lang, 0)? {
        let part =
            |n| Scalar::from(regex::group(lang, &m, n).expect("groups 1-3 always take part"));
        return Ok([perl::lc(&part(1)), perl::uc(&part(2)), perl::lc(&part(3))]
            .iter()
            .flat_map(|p| p.to_bytes().into_owned())
            .collect());
    }
    Ok(perl::lc(&Scalar::from(lang)).to_bytes().into_owned())
}

/// XMP.pm `PrintLensID($et, $id, $make, $info, $focalLength, $lensModel,
/// $maxAv)`: the lens name for an XMP-aux:LensID, from the lens names in the
/// maker's module.
fn print_lens_id(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut id = arg(args, 0);
    let make = arg(args, 1).to_bytes().into_owned();
    let (info, focal_length) = (arg(args, 2), arg(args, 3));
    let (lens_model, max_av) = (arg(args, 4), arg(args, 5));
    let made_by = |maker: &str| -> Result<bool, PerlError> {
        Ok(regex::find_at(maker.as_bytes(), "i", &make, 0)?.is_some())
    };
    // missing: Olympus (no XMP:LensID written by Adobe)
    for mk in [
        "Canon", "Nikon", "Pentax", "Sony", "Sigma", "Samsung", "Leica",
    ] {
        // (Pentax changed its name to Ricoh)
        if !(made_by(mk)? || mk == "Pentax" && made_by("Ricoh")?) {
            continue;
        }
        // get name of module containing the lens lookup (default "Make.pm")
        let module = match mk {
            "Sigma" => "SigmaRaw",
            "Leica" => "Panasonic",
            _ => mk,
        };
        require_module(&format!("Image::ExifTool::{module}"))?;
        // get the name of the lens name lookup (default "makeLensTypes")
        let lookup = match mk {
            "Nikon" => "nikonLensIDs".into(),
            _ => mk.to_lowercase() + "LensTypes",
        };
        let mut print_conv = package_var(&format!("%Image::ExifTool::{module}::{lookup}"))?;
        if !hnonempty(&print_conv) {
            break;
        }
        // short focal, long focal, max aperture at short focal and at long focal
        let mut lens = Vec::new();
        if info.is_true() {
            lens = split_awk(&info, 0);
        }
        lens.resize(4, Scalar::Undef);
        for v in &mut lens {
            if v.to_bytes().as_ref() == b"undef" {
                *v = Scalar::Undef;
            }
        }
        // for Sony and ambiguous LensID, $info data may be incorrect:
        // use only if it agrees with $focalLength and $maxAv (ref JR)
        if mk == "Sony"
            && (outside(env, &focal_length, &lens[0], &lens[1], 0.5)?
                || outside(env, &max_av, &lens[2], &lens[3], 0.15)?)
        {
            lens.fill(Scalar::Undef);
        } else if max_av.is_true() {
            // (using the short-focal-length max aperture in place of MaxAperture
            // is a bad approximation, so don't do this if MaxApertureValue exists)
            lens[2] = Scalar::Undef;
        }
        if mk == "Pentax" && regex::find_at(br"^\d+$", "", &id.to_bytes(), 0)?.is_some() {
            // for Pentax, CS4 stores an int16u, but we use 2 x int8u
            let n = id.to_iv() as u16;
            id = Scalar::Str(format!("{} {}", n >> 8, n & 0xff).into());
        }
        // Nikon is a special case because Adobe doesn't store the full LensID
        // (Apple Photos does, but we have to convert back to hex)
        if mk == "Nikon" {
            numeric_use(env, &id, "$id", "sprintf")?;
            let mut hex = perl::sprintf(b"%X", &[id])?;
            if hex.len() % 2 == 1 {
                hex.insert(0, b'0'); // pad with leading 0 if necessary
            }
            hex = hex.chunks(2).collect::<Vec<_>>().join(&b' '); // put spaces between bytes
            let mut lenses: Vec<Scalar> = Vec::new();
            for key in hkeys(&print_conv).iter().filter(|k| k.starts_with(&hex)) {
                let name = hget(&print_conv, key);
                if !lenses.iter().any(|l| l.str_eq(&name)) {
                    lenses.push(name); // avoid duplicates
                }
            }
            // (Perl numbers the lenses in hash order, which changes from run to run)
            if lenses.len() > 1 {
                return unsupported("PrintLensID of several Nikon lenses, in Perl's hash order");
            }
            print_conv = Scalar::new_hash(PerlHash::new());
            for name in lenses {
                hset(&print_conv, &hex, name);
            }
            id = Scalar::Str(hex);
        }
        let mut name = hget(&print_conv, &id.to_bytes());
        if !name.is_true() {
            name = unknown_lens(&id);
        }
        let [sf, lf, sa, _] = <[Scalar; 4]>::try_from(lens).expect("four values");
        let args = [
            name,
            print_conv,
            Scalar::Undef,
            id,
            focal_length,
            sa,
            max_av,
            sf,
            lf,
            lens_model,
        ];
        return crate::exif::print_lens_id(env, &args);
    }
    Ok(unknown_lens(&id))
}

/// `$v and (($low and $v < $low - $by) or ($high and $v > $high + $by))`
fn outside(
    env: &mut EvalEnv,
    v: &Scalar,
    low: &Scalar,
    high: &Scalar,
    by: f64,
) -> Result<bool, PerlError> {
    let by = Scalar::Float(by);
    if !v.is_true() {
        return Ok(false);
    }
    if low.is_true() {
        numeric_use(env, low, "", "subtraction (-)")?;
        numeric_use(env, v, "", "numeric lt (<)")?;
        if v.num_lt(&low.sub(&by)) {
            return Ok(true);
        }
    }
    if high.is_true() {
        numeric_use(env, high, "", "addition (+)")?;
        numeric_use(env, v, "", "numeric gt (>)")?;
        return Ok(v.num_gt(&high.add(&by)));
    }
    Ok(false)
}

/// `"Unknown ($id)"`
fn unknown_lens(id: &Scalar) -> Scalar {
    Scalar::Str([b"Unknown (", id.to_bytes().as_ref(), b")"].concat())
}

/// XMP.pm `ConvertXMPDate($val, $unsure)`: the value with an XMP date
/// converted to EXIF format, and whether it was a full date and time (the
/// `1` Perl returns as a second value in list context). The value comes
/// back unchanged, as the same scalar, when it is not a date.
pub fn convert_xmp_date(val: &Scalar, unsure: bool) -> Result<(Scalar, bool), PerlError> {
    let text = val.to_bytes();
    if let Some(m) = regex::find_at(
        br"^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}:\d{2})(:\d{2})?\s*(\S*)$",
        "",
        &text,
        0,
    )? {
        let g = |n| regex::group(&text, &m, n);
        let s = g(5).unwrap_or(b""); // seconds may be missing
        let one = |n| g(n).expect("groups 1-4 and 6 always take part");
        // "$1:$2:$3 $4$s$6": convert back to EXIF time format
        let converted = [one(1), b":", one(2), b":", one(3), b" ", one(4), s, one(6)].concat();
        return Ok((Scalar::Str(converted), true));
    } else if !unsure && regex::find_at(br"^(\d{4})(-\d{2}){0,2}", "", &text, 0)?.is_some() {
        // $val =~ tr/-/:/;
        let converted = text
            .iter()
            .map(|&b| if b == b'-' { b':' } else { b })
            .collect();
        return Ok((Scalar::Str(converted), false));
    }
    Ok((val.clone(), false))
}

/// XMP.pm `ConvertRational`: when `val` is a rational string (`-?\d+/-?\d+`),
/// replaces it with the quotient (or the string `inf` or `undef` for a zero
/// denominator) and returns true; otherwise leaves it and returns false
/// (Perl's undef).
pub fn convert_rational(val: &mut Scalar) -> Result<bool, PerlError> {
    let text = val.to_bytes().into_owned();
    let Some(m) = regex::find_at(br"^(-?\d+)/(-?\d+)$", "", &text, 0)? else {
        return Ok(false);
    };
    let num = Scalar::from(regex::group(&text, &m, 1).expect("group 1"));
    let den = Scalar::from(regex::group(&text, &m, 2).expect("group 2"));
    *val = if !den.num_eq(&Scalar::Int(0)) {
        num.div(&den)? // calculate quotient
    } else if num.is_true() {
        Scalar::from("inf")
    } else {
        Scalar::from("undef")
    };
    Ok(true)
}

/// XMP.pm `ConvertRationalList`: a list of four space-separated rationals
/// (LensInfo) as decimal numbers; any other value unchanged.
pub fn convert_rational_list(env: &mut EvalEnv, val: &Scalar) -> Result<Scalar, PerlError> {
    string_use(env, val, "$val", "split")?;
    let mut vals = split_awk(val, 0);
    if vals.len() != 4 {
        return Ok(val.clone());
    }
    for v in vals.iter_mut() {
        if !convert_rational(v)? {
            return Ok(val.clone());
        }
    }
    Ok(join(&Scalar::from(" "), &vals))
}

/// The cause for a property that the tables don't define.
const UNKNOWN_PROPERTY: &str = "an XMP property that isn't in the tables";

/// XMP.pm `FoundXMP($et, $tagTablePtr, $props, $val, $attrs)`: store one
/// XMP property value under its tag, adding a tag table entry for a
/// property the tables don't define; true when a tag was stored.
pub fn found_xmp(
    et: &mut ExifTool,
    table: &Scalar,
    props: &[Vec<u8>],
    val: Vec<u8>,
    attrs: Option<&PerlHash>,
) -> Result<bool, PerlError> {
    let mut struct_props: Vec<Vec<Vec<u8>>> = Vec::new();
    let want_struct = et.option("Struct").is_true();
    let (tag, ns) = get_xmp_tag_id(props, want_struct.then_some(&mut struct_props), None)?;
    // ignore things that aren't valid tags
    let Some(mut tag) = tag.filter(|t| truthy(t)) else {
        return Ok(false);
    };
    let std_xlat_ns = xmp_var("%Image::ExifTool::XMP::stdXlatNS");
    let xmp_ns = xmp_var("my %Image::ExifTool::XMP::xmpNS");

    // translate namespace if necessary
    let mut ns = ns;
    let x = hget(&std_xlat_ns, &ns);
    if x.is_true() {
        ns = x.to_bytes().into_owned();
    }
    let info = hget(table, &ns);
    let mut table_name: Option<Vec<u8>> = None;
    let mut xns: Option<Vec<u8>> = None;
    if info.is_true() {
        let tt = hget(&hget(&info, b"SubDirectory"), b"TagTable");
        if !tt.is_true() {
            return unsupported("Missing TagTable (a Perl warning)");
        }
        table_name = Some(tt.to_bytes().into_owned());
    } else if props[0] == b"svg:svg" {
        if !truthy(&ns) {
            // disambiguate MetadataID by adding back the 'metadata' we ignored
            if tag == b"id" && props[1] == b"svg:metadata" {
                tag = b"metadataId".to_vec();
            }
            // use SVG namespace in SVG files if nothing better to use
            table_name = Some(b"Image::ExifTool::XMP::SVG".to_vec());
        } else if !props.iter().any(|p| p.starts_with(b"rdf:")) {
            // only other SVG information if not inside RDF (call it XMP if in RDF)
            table_name = Some(b"Image::ExifTool::XMP::otherSVG".to_vec());
        }
    }

    let mut table = table.clone();
    let mut xml_groups = false;
    let grp0 = hget(&hget(&table, b"GROUPS"), b"0").to_bytes().into_owned();
    let mut tag_id: Vec<u8>;
    if !truthy(&ns) && grp0 != b"XMP" {
        tag_id = tag.clone();
    } else if grp0 == b"XML" && table_name.is_none() {
        // this is an XML table (no namespace lookup)
        tag_id = [ns.as_slice(), b":", &tag].concat();
    } else {
        xml_groups = grp0 == b"XML";
        // look up this tag in the appropriate table
        let name = table_name.unwrap_or_else(|| b"Image::ExifTool::XMP::other".to_vec());
        table = get_tag_table(&name)?.expect("XMP namespace tables exist");
        if hget(&table, b"NAMESPACE").is_true() {
            tag_id = tag.clone();
        } else {
            let mut x = hget(&xmp_ns, &ns);
            if !x.is_defined() {
                x = Scalar::from(ns.as_slice());
                // validate namespace prefix
                let valid =
                    rx(br"^[A-Z_a-z\x80-\xff][-.0-9A-Z_a-z\x80-\xff]*$", "", &ns, 0)?.is_some();
                if !(valid || ns.is_empty()) {
                    warn(
                        et,
                        &[b"Invalid XMP namespace prefix '", &ns[..], b"'"].concat(),
                        0,
                    )?;
                    // clean up prefix for use as an ExifTool group name
                    // $ns =~ tr/-.0-9A-Z_a-z\x80-\xff//dc;
                    ns.retain(|&b| {
                        b == b'-'
                            || b == b'.'
                            || b.is_ascii_alphanumeric()
                            || b == b'_'
                            || b >= 0x80
                    });
                    if rx(br"^[A-Z_a-z\x80-\xff]", "", &ns, 0)?.is_none() {
                        ns = [b"ns_", ns.as_slice()].concat();
                    }
                    hset(&std_xlat_ns, &x.to_bytes(), Scalar::from(ns.as_slice()));
                    hset(&xmp_ns, &ns, x.clone());
                }
            }
            let x = x.to_bytes().into_owned();
            // add XMP namespace prefix to avoid collisions in variable-namespace tables
            tag_id = [x.as_slice(), b":", &tag].concat();
            // add namespace to top-level structure property
            if let Some(first) = struct_props.first_mut() {
                first[0] = [x.as_slice(), b":", &first[0]].concat();
            }
            xns = Some(x);
        }
    }
    let mut tag_info = match get_tag_info(et, &table, &tag_id, None)? {
        Found::Info(info) => info,
        Found::None => Scalar::Undef,
        Found::NeedValue => return unsupported("XMP tag whose Condition needs the value"),
    };

    let lang = attrs.and_then(|a| a.get(b"xml:lang".as_slice()).cloned());

    // must add a new tag table entry if this tag isn't pre-defined
    // (or initialize from structure field if this is a pre-defined flattened tag)
    let mut added: Option<Vec<Vec<Vec<u8>>>> = None;
    'no_loop: {
        if tag_info.is_true() && !hget(&tag_info, b"Flat").is_true() {
            // (a long value makes it binary data from then on)
            if hget(&tag_info, b"IsDefault").is_true() {
                needs_known_tables(UNKNOWN_PROPERTY)?;
            }
            break 'no_loop;
        }
        let mut tag_list: Vec<Vec<Vec<u8>>> = Vec::new();
        let mut ns_list: Vec<Vec<u8>> = Vec::new();
        get_xmp_tag_id(props, Some(&mut tag_list), Some(&mut ns_list))?;
        let mut t: Vec<u8> = Vec::new();
        let mut added_flat: Option<i64> = None;
        // build tag ID strings for each level in the property path
        for ta in tag_list.iter_mut() {
            // insert tag ID in index 1 of tagList list
            t = if truthy(&t) {
                [t.as_slice(), &ucfirst(&ta[0])].concat()
            } else {
                ta[0].clone()
            };
            if ta.len() > 1 {
                ta[1] = t.clone();
            } else {
                ta.push(t.clone());
            }
            // generate flattened tags for top-level structure if necessary
            if added_flat.is_some() {
                continue;
            }
            let ti = hget(&table, &t);
            if !ti.is_true() || ti.ref_type() != Some("HASH") || !hget(&ti, b"Struct").is_true() {
                continue;
            }
            let n = add_flattened_tags(&table, Some(&t), false, false)?;
            added_flat = Some(n);
            // all done if we generated the tag we are looking for
            if n != 0 {
                tag_info = hget(&table, &tag_id);
                if tag_info.is_true() {
                    break 'no_loop;
                }
            }
        }
        // (the first property with this ID decides what the tag is)
        needs_known_tables(UNKNOWN_PROPERTY)?;
        let mut name = ucfirst(&tag);

        // search for the innermost containing structure
        // (in case tag is an unknown field in a known structure)
        // (only necessary if we found a structure above)
        if added_flat.is_some() {
            let mut t2: Vec<u8> = Vec::new();
            for i in (0..tag_list.len().saturating_sub(1)).rev() {
                let t = tag_list[i][1].clone();
                t2 = [tag_list[i + 1][0].as_slice(), &ucfirst(&t2)].concat(); // build relative tag id
                let ti = hget(&table, &t);
                if !ti.is_true() || ti.ref_type() != Some("HASH") {
                    continue;
                }
                let str_table = hget(&ti, b"Struct");
                if !str_table.is_true() {
                    continue;
                }
                let flat_name = hget(&ti, b"FlatName");
                let flat = if flat_name.is_defined() {
                    flat_name
                } else {
                    hget(&ti, b"Name")
                };
                name = [flat.to_bytes().as_ref(), &ucfirst(&t2)].concat();
                // don't continue if structure is known but field is not
                if hget(&str_table, b"NAMESPACE").is_true() || !hexists(&str_table, b"NAMESPACE") {
                    break;
                }
                // this is a variable-namespace structure, so we must:
                // 1) get tagInfo from corresponding top-level XMP tag if it exists
                // 2) add new entry in this tag table, but with namespace prefix on tag ID
                let mut n = ns_list[i + 1].clone(); // namespace of structure field
                let x = hget(&std_xlat_ns, &n);
                if x.is_true() {
                    // translate to standard ExifTool namespace
                    n = x.to_bytes().into_owned();
                }
                let x = hget(&xmp_ns, &n);
                // standard XMP namespace
                let xn = if x.is_true() {
                    x.to_bytes().into_owned()
                } else {
                    n.clone()
                };
                // no need to continue with variable-namespace logic if
                // we are in our own namespace (right?)
                let own = hget(&table, b"NAMESPACE");
                if own.is_true() && own.to_bytes().as_ref() == xn || !own.is_true() && xn.is_empty()
                {
                    break;
                }
                // add namespace to avoid collisions
                tag_id = [xn.as_slice(), b":", &tag].concat();
                // change structure properties to add the standard XMP namespace
                // prefix for this field (needed for variable-namespace fields)
                if !struct_props.is_empty() {
                    let field = &mut struct_props[i + 1][0];
                    *field = [xn.as_slice(), b":", field].concat();
                }
                // copy tagInfo entries from the existing top-level XMP tag
                let tg = hget(&xmp_var("%Image::ExifTool::XMP::Main"), &n);
                if tg.ref_type() != Some("HASH") || !hget(&tg, b"SubDirectory").is_true() {
                    break;
                }
                let tbl = hget(&hget(&tg, b"SubDirectory"), b"TagTable");
                let Some(tbl) = get_tag_table(&tbl.to_bytes())? else {
                    break;
                };
                let mut sti = match get_tag_info(et, &tbl, &t2, None)? {
                    Found::Info(info) => info,
                    Found::None => Scalar::Undef,
                    Found::NeedValue => {
                        return unsupported("XMP tag whose Condition needs the value")
                    }
                };
                if !sti.is_true() || hget(&sti, b"Flat").is_true() {
                    // again, we must initialize flattened tags if necessary
                    // (but don't bother to recursively apply full logic to
                    //  allow nested variable-namespace strucures until someone
                    //  actually wants to do such a silly thing)
                    let mut t3: Vec<u8> = Vec::new();
                    for ta in &tag_list[i + 1..] {
                        t3 = [ta[0].as_slice(), &ucfirst(&t3)].concat();
                        let ti3 = hget(&tbl, &t3);
                        if ti3.ref_type() != Some("HASH") || !hget(&ti3, b"Struct").is_true() {
                            continue;
                        }
                        if add_flattened_tags(&tbl, Some(&t3), false, false)? != 0 {
                            sti = hget(&tbl, &t2);
                        }
                        break;
                    }
                    if !sti.is_true() {
                        break;
                    }
                }
                // use existing definition if we already added this tag
                tag_info = hget(&table, &tag_id);
                if !tag_info.is_true() {
                    // generate new tagInfo hash based on existing top-level tag
                    let Scalar::HashRef(h) = &sti else {
                        return unsupported("XMP tag info that isn't a hash");
                    };
                    let mut h = h.borrow().clone();
                    let sti_name = hget(&sti, b"Name").to_bytes().into_owned();
                    h.insert(
                        b"Name".to_vec(),
                        Scalar::from([flat.to_bytes().as_ref(), &sti_name].concat()),
                    );
                    tag_info = Scalar::new_hash(h);
                    // be careful not to copy elements we shouldn't...
                    // Description will be different
                    hdelete(&tag_info, b"Description");
                    // can't copy group hash because group 1 will be different and
                    // we need to check this when writing tag to a specific group
                    hdelete(&tag_info, b"Groups");
                    let groups = hget(&sti, b"Groups");
                    if groups.is_true() {
                        hset(&hhash(&tag_info, b"Groups"), b"2", hget(&groups, b"2"));
                    }
                }
                break;
            }
        }
        // generate a default tagInfo hash if necessary
        if !tag_info.is_true() {
            // shorten tag name if necessary
            if et.member(b"ShortenXmpTags").is_true() {
                return unsupported("ShortenXmpTags (LIF and ZISRAW files)");
            }
            let mut h = PerlHash::new();
            h.insert(b"Name".to_vec(), Scalar::from(name.as_slice()));
            h.insert(b"IsDefault".to_vec(), Scalar::Int(1));
            h.insert(b"Priority".to_vec(), Scalar::Int(0));
            tag_info = Scalar::new_hash(h);
        }
        // add tag Namespace entry for tags in variable-namespace tables
        if let Some(x) = xns.as_ref().filter(|x| truthy(x)) {
            hset(&tag_info, b"Namespace", Scalar::from(x.as_slice()));
        }
        let uri = hget(&et.member(b"curURI"), &ns);
        if uri.is_true() {
            let uri = uri.to_bytes().into_owned();
            if let Some(m) = rx(br"^http://ns.exiftool.(?:ca|org)/(.*?)/(.*?)/", "", &uri, 0)? {
                let mut g0 = grp(&uri, &m, 1).to_vec();
                let mut g1 = grp(&uri, &m, 2).to_vec();
                // apply a little magic to recover original group names
                // from this exiftool-written RDF/XML file
                if g1 == b"System" {
                    g1 = b"XML-System".to_vec();
                    g0 = b"XML".to_vec();
                } else if rx(br"^\d", "", &g1, 0)?.is_some() {
                    // URI's with only family 0 are internal tags from the source file,
                    // so change the group name to avoid confusion with tags from this file
                    g1 = [b"XML-", g0.as_slice()].concat();
                    g0 = b"XML".to_vec();
                }
                let mut grps = PerlHash::new();
                grps.insert(b"0".to_vec(), Scalar::from(g0));
                grps.insert(b"1".to_vec(), Scalar::from(g1));
                hset(&tag_info, b"Groups", Scalar::new_hash(grps));
                // flag to avoid setting group 1 later
                hset(&tag_info, b"StaticGroup1", Scalar::Int(1));
            }
        }
        // construct tag information for this unknown tag
        // -> make this a List or lang-alt tag if necessary
        if props.len() > 2 && rx(br"^rdf:li \d+$", "", &props[props.len() - 1], 0)?.is_some() {
            let p2 = &props[props.len() - 2];
            if let Some(m) = rx(b"^rdf:(Bag|Seq|Alt)$", "", p2, 0)? {
                let kind = grp(p2, &m, 1);
                if lang.as_ref().is_some_and(Scalar::is_true) && kind == b"Alt" {
                    hset(&tag_info, b"Writable", Scalar::from("lang-alt"));
                } else {
                    hset(&tag_info, b"List", Scalar::from(kind));
                }
            }
        }
        let existing = hget(&table, &tag_id);
        if !(existing.is_true() && same_ref(&existing, &tag_info)) {
            // save property list for verbose "adding" message unless this tag already exists
            if !existing.is_true() {
                added = Some(tag_list);
            }
            // if this is an empty structure, we must add a Struct field
            let parse_type = attrs.and_then(|a| a.get(b"rdf:parseType".as_slice()).cloned());
            if val.is_empty()
                && parse_type.as_ref().is_some_and(Scalar::is_true)
                && parse_type
                    .as_ref()
                    .is_some_and(|p| p.to_bytes().as_ref() == b"Resource")
                && !hget(&tag_info, b"Struct").is_true()
            {
                let mut s = PerlHash::new();
                s.insert(b"STRUCT_NAME".to_vec(), Scalar::from("XMP Unknown"));
                hset(&tag_info, b"Struct", Scalar::new_hash(s));
            }
            hset(&tag_info, b"Hidden", Scalar::Int(2)); // (don't show in -list outputs)
            add_tag_to_table(&table, &tag_id, tag_info.clone(), false)?;
        }
    }
    // (a property named like a structure's field takes its place in the table)
    if hget(&tag_info, b"ParentTagInfo").is_true() {
        needs_known_field(&table, &tag_id, "a field of an XMP structure")?;
    }
    let mut val = val;
    // decode value if necessary (et:encoding was used before exiftool 7.71)
    if let Some(attrs) = attrs {
        let enc = attrs
            .get(b"rdf:datatype".as_slice())
            .filter(|e| e.is_true())
            .or_else(|| attrs.get(b"et:encoding".as_slice()))
            .cloned()
            .unwrap_or_default();
        if enc.is_true() && rx(b"base64", "", &enc.to_bytes(), 0)?.is_some() {
            let data = decode_base64(&val)?; // (now a value ref)
            if data.len() > 100 || rx(br"[\0-\x08\x0b\0x0c\x0e-\x1f]", "", &data, 0)?.is_some() {
                return unsupported("binary base64 XMP value (kept as a reference)");
            }
            val = data;
        }
    }
    if let Some(lang) = lang.filter(Scalar::is_defined) {
        if perl::lc(&lang).to_bytes().as_ref() != b"x-default" {
            let lang = standard_lang_case(&lang.to_bytes())?;
            if let Some(lang_info) = get_lang_info(&tag_info, &lang)? {
                tag_info = lang_info;
            }
        }
    }
    // un-escape XML character entities (handling CDATA)
    let cdata = br"<!\[CDATA\[(.*?)\]\]>";
    let mut val = if let Some(m) = rx(cdata, "s", &val, 0)? {
        let mut p = m.end;
        // unescape everything up to the start of the CDATA section
        // (the length of "<[[CDATA[]]>" is 12 characters)
        let c = grp(&val, &m, 1);
        let mut v = [unescape_xml(&val[..p - c.len() - 12])?, c.to_vec()].concat();
        while let Some(m) = rx(cdata, "s", &val, p)? {
            let p1 = m.end;
            let c = grp(&val, &m, 1);
            v.extend(unescape_xml(&val[p..p1 - c.len() - 12])?);
            v.extend_from_slice(c);
            p = p1;
        }
        v.extend(unescape_xml(&val[p..])?);
        Scalar::Str(v)
    } else {
        Scalar::Str(unescape_xml(&val)?)
    };
    // decode from UTF8
    val = decode(et, val, b"UTF8")?;
    // convert rational and date values to a more sensible format
    let fmt = hget(&tag_info, b"Writable");
    let new = hget(&tag_info, b"IsDefault").is_true() && et.option("XMPAutoConv").is_true();
    let mut rational = None;
    if fmt.is_true() || new {
        let raw_val = val.clone(); // save raw value for verbose output
        let fmt = fmt.to_bytes().into_owned();
        if (new || fmt == b"rational") && convert_rational(&mut val)? {
            rational = Some(raw_val);
        } else if new || fmt == b"date" {
            let (converted, std_date) = convert_xmp_date(&val, new)?;
            val = converted;
            if std_date && added.is_some() {
                hset(&hhash(&tag_info, b"Groups"), b"2", Scalar::from("Time"));
                hset(
                    &tag_info,
                    b"PrintConv",
                    Scalar::from("$self->ConvertDateTime($val)"),
                );
            }
        }
        // ($$et{XmpValidate} is never set: the Validate option is Unsupported)
        // protect against large binary data in unknown tags
        if new && val.to_bytes().len() > 65536 {
            hset(&tag_info, b"Binary", Scalar::Int(1));
        }
    }
    // store the value for this tag
    let Some(key) = found_tag(et, &tag_info, val, &[])? else {
        return Ok(false);
    };
    let tag_extra = hhash(&et.member_hash(b"TAG_EXTRA"), &key);
    // save original components of rational numbers (used when copying)
    if let Some(r) = rational {
        hset(&tag_extra, b"Rational", r);
    }
    // save structure/list information if necessary
    if !struct_props.is_empty()
        && (struct_props.len() > 1 || struct_props[0].len() > 1)
        && !et.member(b"NO_STRUCT").is_true()
    {
        let props = struct_props
            .into_iter()
            .map(|p| Scalar::new_array(p.into_iter().map(Scalar::Str).collect()))
            .collect();
        hset(&tag_extra, b"Struct", Scalar::new_array(props));
        et.set_member(b"IsStruct", Scalar::Int(1));
    }
    if xml_groups {
        set_group(et, &key, Scalar::from("XML"), Some(0));
        set_group(
            et,
            &key,
            Scalar::from([b"XML-", ns.as_slice()].concat()),
            Some(1),
        );
    } else if truthy(&ns) && !hget(&tag_info, b"StaticGroup1").is_true() {
        // set group1 dynamically according to the namespace
        let g0 = hget(&hget(&table, b"GROUPS"), b"0").to_bytes().into_owned();
        set_group(
            et,
            &key,
            Scalar::from([g0.as_slice(), b"-", &ns].concat()),
            None,
        );
    }
    // allow read-only subdirectories (eg. embedded base64 XMP/IPTC in NKSC files)
    let subdir = hget(&tag_info, b"SubDirectory");
    if subdir.is_true() && !et.member(b"IsWriting").is_true() {
        // (the other tables need NoStruct, IgnoreProp, or a reader that isn't ported)
        let sub_table = hget(&subdir, b"TagTable").to_bytes().into_owned();
        if sub_table != b"Image::ExifTool::Jpeg2000::Main"
            && !crate::google::HDRP_TABLES.contains(&sub_table.as_slice())
        {
            return unsupported(format!(
                "XMP tag with a SubDirectory of {}",
                String::from_utf8_lossy(&sub_table)
            ));
        }
        let data = match hget(&et.member(b"VALUE"), &key) {
            Scalar::ScalarRef(data) => data.borrow().to_bytes().into_owned(),
            data => data.to_bytes().into_owned(),
        };
        // process subdirectory information
        let mut dir_info = DirInfo {
            dir_name: Some(hget(&tag_info, b"Name").to_bytes().into_owned()),
            dir_len: Some(data.len() as i64),
            data_pt: Some(new_data_pt(data)),
            tag_info: Some(tag_info.clone()),
            no_block_save: true, // (don't save as a block because we already did this)
            ..DirInfo::default()
        };
        let old_order = (et.byte_order, et.byte_order_set);
        let byte_order = hget(&subdir, b"ByteOrder");
        if byte_order.is_true() {
            set_byte_order(et, &byte_order.to_bytes());
        }
        let sub_table = get_tag_table(&sub_table)?.expect("a table of this list");
        process_directory(et, &mut dir_info, &sub_table, None)?;
        (et.byte_order, et.byte_order_set) = old_order;
    }
    Ok(true)
}

/// XMP.pm `ParseXMPElement($et, $tagTablePtr, $dataPt, $start, $end,
/// $propList, $blankInfo)`: parse the XMP elements between `start` and `end`
/// (0 for the end of the data), calling FoundXMP for each property value; the
/// number of elements found at this level.
///
/// `XMPParseOpts` can name PLIST.pm's FoundTag instead of FoundXMP. The read
/// path never writes (`XMP_CAPTURE`).
pub(crate) fn parse_xmp_element(
    et: &mut ExifTool,
    table: &Scalar,
    data: &[u8],
    start: usize,
    end: usize,
    prop_list: &mut Vec<Vec<u8>>,
    blank_info: Option<&mut BlankInfo>,
) -> Result<i64, PerlError> {
    let mut count: i64 = 0;
    let mut n_items: usize = 0;
    if et.member(b"XMP_CAPTURE").is_true() {
        return unsupported("writing XMP");
    }
    let is_svg = et.member(b"XMP_IS_SVG").is_true();
    let mut save_ns: Option<Scalar> = None; // save xlatNS lookup if changed for the scope of this element
    let mut err: Option<Vec<u8>> = None;

    // get our parse procs
    // (AttrProc comes only from modules that aren't ported)
    let parse_opts = et.member(b"XMPParseOpts");
    let found_proc = match hget(&parse_opts, b"FoundProc") {
        Scalar::CodeRef(name) if &name[..] == "Image::ExifTool::PLIST::FoundTag" => {
            crate::plist::found_tag
        }
        Scalar::Undef => found_xmp,
        _ => return unsupported("XMP parsed for a module that isn't ported"),
    };
    let end = if end == 0 { data.len() } else { end };

    // create empty blank node information hash if necessary
    let process_blank_info = blank_info.is_none();
    let mut new_blank_info = BlankInfo::default();
    let blank_info = blank_info.unwrap_or(&mut new_blank_info);
    blank_info.depth += 1;
    if blank_info.depth >= 100 {
        return unsupported("deep recursion in XMP (a Perl warning)");
    }
    // keep track of current nodeID at this nesting level
    let old_node_id = blank_info.node_id.clone();
    let mut pos = start; // pos($$dataPt)

    // lookup for translating namespace prefixes
    let mut xlat_ns = et.member(b"xlatNS");
    let options = et.member(b"OPTIONS");
    let uri2ns = xmp_var("my %Image::ExifTool::XMP::uri2ns");
    let ns_uri = xmp_var("%Image::ExifTool::XMP::nsURI");
    let std_xlat_ns = xmp_var("%Image::ExifTool::XMP::stdXlatNS");
    let ignore_namespace = xmp_var("my %Image::ExifTool::XMP::ignoreNamespace");
    let ignore_et_prop = xmp_var("my %Image::ExifTool::XMP::ignoreEtProp");
    let recognized_attrs = xmp_var("my %Image::ExifTool::XMP::recognizedAttrs");

    'element: loop {
        // all done if there isn't enough data for another element
        // (the smallest possible element is 4 bytes, eg. "<a/>")
        if pos as i64 > end as i64 - 4 {
            break;
        }
        // reset nodeID before processing each element
        blank_info.node_id = old_node_id.clone();
        // find start of next element, skipping over "<![CDATA[xxx]]>" sections
        let Some(m) = rx(
            br"<([?/]?)([-\w:.\x80-\xff]+|!--)([^>]*)>|(<!\[CDATA\[)",
            "s",
            data,
            pos,
        )?
        else {
            break;
        };
        pos = m.end;
        if pos > end {
            break;
        }
        // (the only reason we match '<[?/]' is to keep from scanning past the
        //  "<?xpacket end..." terminator or other closing token, so
        if regex::group(data, &m, 1).is_some_and(truthy) {
            continue;
        }
        if regex::group(data, &m, 4).is_some() {
            // skip CDATA
            match rx(br"\]\]>", "s", data, pos)? {
                Some(c) if c.end <= end => {
                    pos = c.end;
                    continue;
                }
                _ => {
                    err = Some(b"Missing CDATA terminator".to_vec());
                    break 'element;
                }
            }
        }
        let mut prop = grp(data, &m, 2).to_vec();
        let mut attrs = grp(data, &m, 3).to_vec();
        // skip comments
        if prop == b"!--" {
            if rx(b"--$", "", &attrs, 0)?.is_some() {
                continue;
            }
            if let Some(c) = rx(b"-->", "s", data, pos)? {
                pos = c.end;
                continue;
            }
            break;
        }
        let val_start = pos;
        let val_end;
        let mut was_comment = false;
        // only look for closing token if this is not an empty element
        // (empty elements end with '/', eg. <a:b/>)
        if let Some(slash) = rx(br"\/$", "", &attrs, 0)? {
            attrs.drain(slash.start..slash.end);
            val_end = val_start;
        } else {
            let mut nesting = 1;
            // find next matching closing token, or the next opening token
            // of a nested same-named element
            let close = [
                &br"<(?:(/?)"[..],
                &regex::quotemeta(&prop),
                br"([-\w:.\x80-\xff]*)(.*?(/?))>|(!\[CDATA\[|!--))",
            ]
            .concat();
            loop {
                let c = match rx(&close, "s", data, pos)? {
                    Some(c) if c.end <= end => c,
                    _ => {
                        err = Some(
                            [b"XMP format error (no closing tag for ", &prop[..], b")"].concat(),
                        );
                        break 'element;
                    }
                };
                pos = c.end;
                if let Some(g5) = regex::group(data, &c, 5) {
                    // find end of CDATA or comment section
                    if g5 == b"![CDATA[" {
                        match rx(br"\]\]>", "s", data, pos)? {
                            Some(e) if e.end <= end => {
                                pos = e.end;
                                continue;
                            }
                            _ => {
                                err = Some(b"Missing CDATA terminator".to_vec());
                                break 'element;
                            }
                        }
                    }
                    match rx(b"-->", "s", data, pos)? {
                        Some(e) if e.end <= end => {
                            pos = e.end;
                            was_comment = true;
                            continue;
                        }
                        _ => {
                            err = Some(b"Missing comment terminator".to_vec());
                            break 'element;
                        }
                    }
                }
                if truthy(grp(data, &c, 2)) {
                    continue; // ignore opening properties with different names
                }
                if truthy(grp(data, &c, 1)) {
                    nesting -= 1;
                    if nesting != 0 {
                        continue;
                    }
                    val_end = pos - prop.len() - grp(data, &c, 3).len() - 3;
                    break; // this element is complete
                }
                // this is a nested opening token (or empty element)
                if !truthy(grp(data, &c, 4)) {
                    nesting += 1;
                }
            }
        }
        let next_start = pos; // start from here the next time around

        // ignore specified XMP namespaces/properties
        let excl = et.member(b"EXCL_XMP_LOOKUP");
        if excl.is_true() {
            if let Some(p) = rx(b"^(.+):(.*)", "", &prop, 0)? {
                let pfx = grp(&prop, &p, 1);
                let x = hget(&std_xlat_ns, pfx);
                let ns = perl::lc(&if x.is_true() { x } else { Scalar::from(pfx) })
                    .to_bytes()
                    .into_owned();
                let nm = perl::lc(&Scalar::from(grp(&prop, &p, 2)))
                    .to_bytes()
                    .into_owned();
                let key = |a: &[u8], b: &[u8]| [b"xmp-", a, b":", b].concat();
                if hget(&excl, &key(&ns, b"all")).is_true()
                    || hget(&excl, &key(&ns, &nm)).is_true()
                    || hget(&excl, &key(b"all", &nm)).is_true()
                {
                    count += 1; // (pretend we found something so we don't store as a tag value)
                    continue;
                }
            }
        }

        // extract property attributes
        let mut parse_resource = false;
        let mut attr_list: Vec<Vec<u8>> = Vec::new(); // @attrs
        let mut attr_map = PerlHash::new(); // %attrs
        let mut apos = 0; // pos($attrs)
        loop {
            let (mut attr, quote);
            if attrs.len() < 2000 {
                // (do it the easy way if attributes aren't stupid long)
                let Some(a) = rx(br#"(\S+?)\s*=\s*(['"])"#, "", &attrs, apos)? else {
                    break;
                };
                apos = a.end;
                attr = grp(&attrs, &a, 1).to_vec();
                quote = grp(&attrs, &a, 2).to_vec();
            } else {
                // 13.23 patch to avoid capturing tons of garbage if XMP is corrupted
                let Some(a) = rx(br#"=\s*(['"])"#, "", &attrs, apos)? else {
                    break;
                };
                apos = a.end;
                quote = grp(&attrs, &a, 1).to_vec();
                let p = apos.saturating_sub(1000); // ($p = pos > 1000 ? pos - 1000 : 0)
                let tmp = &attrs[p..apos];
                let pattern = [&br"(\S+)\s*=\s*"[..], &quote, b"$"].concat();
                let Some(t) = rx(&pattern, "", tmp, 0)? else {
                    break;
                };
                attr = grp(tmp, &t, 1).to_vec();
            }
            let p0 = apos;
            let Some(q) = rx(&quote, "", &attrs, apos)? else {
                break;
            };
            apos = q.end;
            let mut val = attrs[p0..apos - 1].to_vec();
            // handle namespace prefixes (defined by xmlns:PREFIX, or used with PREFIX:tag)
            if let Some(a) = rx(b"(.*?):", "", &attr, 0)? {
                let pfx = grp(&attr, &a, 1).to_vec();
                if pfx == b"xmlns" {
                    let ns = attr.get(6..).unwrap_or_default().to_vec();
                    let mut std_ns = hget(&uri2ns, &val);
                    // keep track of namespace prefixes defined in this scope (for Validate)
                    let defined = et.member_hash(b"definedNS");
                    if !hget(&defined, &ns).is_true() {
                        hset(&defined, &ns, Scalar::Int(1));
                    }
                    if !std_ns.is_true() {
                        let mut try_ = val.clone();
                        // patch for Nikon NX2 URI bug for Microsoft PhotoInfo namespace
                        match rx(b"/$", "", &try_, 0)? {
                            Some(s) => {
                                try_.drain(s.start..s.end);
                            }
                            None => try_.push(b'/'),
                        }
                        std_ns = hget(&uri2ns, &try_);
                        if std_ns.is_true() {
                            val = try_;
                            warn(
                                et,
                                &[b"Fixed incorrect URI for xmlns:", &ns[..]].concat(),
                                1,
                            )?;
                        } else if rx(b"^http://ns.nikon.com/BASIC_PARAM", "", &val, 0)?.is_some() {
                            override_file_type(et, b"NXD", Some(b"application/x-nikon-nxd"), None);
                        } else {
                            // look for same namespace with different version number
                            let slash = try_;
                            let q = regex::quotemeta(&val); // (note: escapes slashes too)
                            let try_ = match rx(br"\\/\d+\\\.\d+(\\/|$)", "", &q, 0)? {
                                Some(v) => {
                                    [&q[..v.start], br"\/\d+\.\d+", grp(&q, &v, 1), &q[v.end..]]
                                        .concat()
                                }
                                None => q,
                            };
                            let pattern = [&b"^"[..], &try_, b"$"].concat();
                            let mut good = Vec::new();
                            for uri in hkeys(&uri2ns) {
                                if rx(&pattern, "", &uri, 0)?.is_some() {
                                    good.push(uri);
                                }
                            }
                            if good.len() > 1 {
                                // Perl takes the first in hash order
                                return unsupported(
                                    "namespace URI matching several known versions",
                                );
                            }
                            if let Some(good) = good.first() {
                                std_ns = hget(&uri2ns, good);
                                // (VPrint: the Verbose option is Unsupported)
                            }
                            if depends_on_late_namespace(&ns, &val, &slash, &pattern)? {
                                needs_known_tables("a namespace that ExifTool registers late")?;
                            }
                        }
                    }
                    // tame wild namespace prefixes (patches Microsoft stupidity)
                    let mut new_ns: Option<Vec<u8>> = None;
                    if std_ns.is_true() {
                        let std_ns = std_ns.to_bytes().into_owned();
                        // use standard namespace prefix if pre-defined
                        if std_ns != ns {
                            new_ns = Some(std_ns);
                        } else if hget(&xlat_ns, &ns).is_true() {
                            // this prefix is re-defined to the standard prefix in this scope
                            new_ns = Some(Vec::new());
                        }
                    } else if hget(&et.member(b"curNS"), &val).is_true() {
                        // use a consistent prefix over the entire XMP for a given namespace URI
                        let cur = hget(&et.member(b"curNS"), &val).to_bytes().into_owned();
                        if cur != ns {
                            new_ns = Some(cur);
                        }
                    } else {
                        let cur_uri = et.member(b"curURI");
                        let cur_ns = et.member(b"curNS");
                        let mut used = ns.clone();
                        // use unique prefixes for all namespaces across the entire XMP
                        if hget(&cur_uri, &ns).is_true() || hget(&ns_uri, &ns).is_true() {
                            // generate a temporary namespace prefix to resolve any conflict
                            let mut i = 0;
                            while hget(&cur_uri, format!("tmp{i}").as_bytes()).is_true() {
                                i += 1;
                            }
                            used = format!("tmp{i}").into_bytes();
                            new_ns = Some(used.clone());
                        }
                        // keep track of the namespace prefixes and URI's used in this XMP
                        hset(&cur_ns, &val, Scalar::from(used.as_slice()));
                        hset(&cur_uri, &used, Scalar::from(val.as_slice()));
                    }
                    if let Some(new_ns) = new_ns {
                        // save translation used in containing scope if necessary
                        // create new namespace translation for the scope of this element
                        if save_ns.is_none() {
                            save_ns = Some(xlat_ns.clone());
                            xlat_ns = hash_copy(&xlat_ns);
                            et.set_member(b"xlatNS", xlat_ns.clone());
                        }
                        if !new_ns.is_empty() {
                            // use the new namespace prefix
                            hset(&xlat_ns, &ns, Scalar::from(new_ns.as_slice()));
                            attr = [b"xmlns:", new_ns.as_slice()].concat();
                            // must go through previous attributes and change prefixes if necessary
                            for a in attr_list.iter_mut() {
                                let Some(p) = rx(b"(.*?):", "", a, 0)? else {
                                    continue;
                                };
                                let p1 = grp(a, &p, 1);
                                if p1 != ns.as_slice() || p1 == new_ns.as_slice() {
                                    continue;
                                }
                                let new_attr = [new_ns.as_slice(), &a[ns.len()..]].concat();
                                let v = attr_map.get(a.as_slice()).cloned().unwrap_or_default();
                                attr_map.insert(new_attr.clone(), v);
                                attr_map.remove(a.as_slice());
                                *a = new_attr;
                            }
                        } else {
                            hdelete(&xlat_ns, &ns);
                        }
                    }
                } else {
                    let x = hget(&xlat_ns, &pfx);
                    if x.is_true() {
                        attr = [x.to_bytes().as_ref(), &attr[pfx.len()..]].concat();
                    }
                }
            }
            attr_list.push(attr.clone()); // preserve order
            attr_map.insert(attr, Scalar::Str(val));
        }
        if let Some(p) = rx(b"(.*?):", "", &prop, 0)? {
            let pfx = grp(&prop, &p, 1).to_vec();
            // tame wild namespace prefixes (patch for Microsoft stupidity)
            let x = hget(&xlat_ns, &pfx);
            if x.is_true() {
                prop = [x.to_bytes().as_ref(), &prop[pfx.len()..]].concat();
            }
        }

        if prop == b"rdf:li" {
            // impose a reasonable maximum on the number of items in a list
            if n_items == 1000 {
                let (tg, ns) = get_xmp_tag_id(prop_list, None, None)?;
                if !hget(&options, b"IgnoreMinorErrors").is_true() {
                    let text = [
                        &b"Extracted only 1000 "[..],
                        &ns,
                        b":",
                        &tg.unwrap_or_default(),
                        b" items. Ignore minor errors to extract all",
                    ]
                    .concat();
                    warn(et, &text, 2)?;
                    break;
                }
            }
            // add index to list items so we can keep them in order
            // Note: the list index is prefixed by the number of digits so sorting
            // alphabetically gives the correct order
            let n = n_items.to_string();
            prop.extend(format!(" {}{n}", n.len()).into_bytes());
            // reset LIST_TAGS at the start of the outtermost list
            // (avoids accumulating incorrectly-written elements in a correctly-written list)
            if n_items == 0 {
                let mut in_list = false;
                for p in prop_list.iter() {
                    if rx(b"^rdf:li ", "", p, 0)?.is_some() {
                        in_list = true;
                    }
                }
                if !in_list {
                    et.set_member(b"LIST_TAGS", Scalar::new_hash(PerlHash::new()));
                }
            }
            n_items += 1;
        } else if prop == b"rdf:Description" {
            // remove unnecessary rdf:Description elements since parseType='Resource'
            // is more efficient (also necessary to make property path consistent)
            let mut nested = false;
            for p in prop_list.iter() {
                if rx(b"^rdf:Description$", "", p, 0)?.is_some() {
                    nested = true;
                }
            }
            if nested {
                parse_resource = true;
                // set parseType so we know this is a structure
                attr_map.insert(b"rdf:parseType".to_vec(), Scalar::from("Resource"));
            }
        } else if prop == b"xmp:xmpmeta" {
            // patch MicrosoftPhoto unconformity
            prop = b"x:xmpmeta".to_vec();
            // ($$et{XmpValidate} is never set: the Validate option is Unsupported)
        }

        // add nodeID to property path (with leading ' #') if it exists
        if let Some(id) = attr_map.remove(b"rdf:nodeID".as_slice()) {
            let id = id.to_bytes().into_owned();
            prop.extend([b" #", &id[..]].concat());
            blank_info.node_id = Some(id);
            parse_resource = false; // can't ignore if this is a node
        }
        let node_id = blank_info.node_id.clone();

        // push this property name onto our hierarchy list
        if !parse_resource {
            prop_list.push(prop.clone());
        }

        if is_svg {
            // ignore everything but top level SVG tags and metadata unless Unknown set
            // (the Verbose option is Unsupported)
            if !hget(&options, b"Unknown").num_gt(&Scalar::Int(1))
                && prop_list.len() > 1
                && rx(br"\b(metadata|desc|title)$", "", &prop_list[1], 0)?.is_none()
            {
                prop_list.pop();
                continue;
            }
            if prop == b"svg" || prop == b"metadata" {
                // add svg namespace prefix if missing to ignore these entries in the tag name
                *prop_list.last_mut().expect("just pushed") = [b"svg:", &prop[..]].concat();
            }
        } else if et.member(b"XmpIgnoreProps").is_true() {
            return unsupported("XmpIgnoreProps (LIF and ZISRAW files)");
        }

        // handle properties inside element attributes (RDF shorthand format):
        // (attributes take the form a:b='c' or a:b="c")
        let mut shorthand = false;
        for short_name in attr_list.clone() {
            let Some(short_val) = attr_map
                .get(&short_name)
                .filter(|v| v.is_defined())
                .cloned()
            else {
                continue;
            };
            let mut prop_name = short_name.clone();
            let ns;
            if let Some(p) = rx(b"(.*?):(.*)", "", &prop_name, 0)? {
                ns = grp(&prop_name, &p, 1).to_vec(); // specified namespace
            } else if let Some(p) = rx(br"(\S*?):", "", &prop, 0)? {
                ns = grp(&prop, &p, 1).to_vec(); // assume same namespace as parent
                prop_name = [ns.as_slice(), b":", &short_name].concat(); // generate full property name
            } else {
                // a property qualifier is the only property name that may not
                // have a namespace, and a qualifier shouldn't have attributes,
                // but what the heck, let's allow this anyway
                ns = Vec::new();
            }
            if prop_name == b"rdf:about" {
                let about = et.member(b"XmpAbout");
                if !about.is_true() {
                    et.set_member(b"XmpAbout", short_val.clone());
                }
                // (a different rdf:about warns only with XmpValidate, which is never set)
            }
            // Note: $prop is the containing property in this loop (not the shorthand property)
            // so $ignoreProp ignores all attributes of the ignored property
            // (%ignoreProp is always empty: only an XML subdirectory sets it)
            if hget(&ignore_namespace, &ns).is_true() || hget(&ignore_et_prop, &prop_name).is_true()
            {
                // handle special attributes (extract as tags only once if not empty)
                let recognized = hget(&recognized_attrs, &prop_name);
                if recognized.ref_type().is_some() && short_val.is_true() {
                    let [tbl, id, name] =
                        <[Scalar; 3]>::try_from(aitems(&recognized)).expect("[table, id, name]");
                    let tval = unescape_xml(&short_val.to_bytes())?;
                    let current = hget(&et.member(b"VALUE"), &name.to_bytes());
                    if !(current.is_defined() && current.to_bytes().as_ref() == tval.as_slice()) {
                        let table =
                            get_tag_table(&tbl.to_bytes())?.expect("recognized attribute table");
                        handle_tag(
                            et,
                            &table,
                            &id.to_bytes(),
                            Some(Scalar::Str(tval)),
                            HandleParms::default(),
                        )?;
                    }
                }
                continue;
            }
            attr_map.remove(&short_name); // don't re-use this attribute
            prop_list.push(prop_name);
            // save this shorthand XMP property
            let short_val = short_val.to_bytes();
            if node_id.is_some() {
                save_blank_info(blank_info, prop_list, &short_val)?;
            } else {
                found_proc(et, table, prop_list, short_val.into_owned(), None)?;
            }
            prop_list.pop();
            shorthand = true;
        }
        // look for additional elements contained within this one
        let blank = Some(&mut *blank_info);
        if val_start == val_end
            || parse_xmp_element(et, table, data, val_start, val_end, prop_list, blank)? == 0
        {
            let mut was_empty = false;
            let mut val = data[val_start..val_end].to_vec();
            // remove comments and whitespace from rdf:Description only
            if prop == b"rdf:Description" && truthy(&val) {
                val = regex::replace_all(b"<!--.*?-->", "", &val, |_, _| Ok(Vec::new()))?.0;
                if let Some(w) = rx(br"^\s+", "", &val, 0)? {
                    val.drain(w.start..w.end);
                }
                if let Some(w) = rx(br"\s+$", "", &val, 0)? {
                    val.drain(w.start..w.end);
                }
            } else if was_comment && truthy(&val) {
                val = regex::replace_all(b"<!--.*?-->", "", &val, |_, _| Ok(Vec::new()))?.0;
            }
            // if element value is empty, take value from RDF 'value' or 'resource' attribute
            // (preferentially) or 'about' attribute (if no 'value' or 'resource')
            if val.is_empty() {
                let found = match rx(br#"\brdf:(?:value|resource)=(['"])(.*?)\1"#, "", &attrs, 0)? {
                    Some(r) => Some(r),
                    None => rx(br#"\brdf:about=(['"])(.*?)\1"#, "", &attrs, 0)?,
                };
                if let Some(r) = found {
                    val = grp(&attrs, &r, 2).to_vec();
                    was_empty = true;
                }
            }
            // there are no contained elements, so this must be a simple property value
            // (unless we already extracted shorthand values from this element)
            if !val.is_empty() || !shorthand {
                let last_prop = prop_list.last().cloned().unwrap_or_default();
                let et_prop = rx(b"^et:(desc|prt|val)$", "", &last_prop, 0)?;
                if node_id.is_some() {
                    save_blank_info(blank_info, prop_list, &val)?;
                } else if last_prop == b"rdf:type" && was_empty {
                    // do not extract empty structure types (for now)
                } else if et_prop
                    .as_ref()
                    .is_some_and(|e| count != 0 || grp(&last_prop, e, 1) == b"desc")
                {
                    // ignore et:desc, and et:val if preceded by et:prt
                    count -= 1;
                } else {
                    found_proc(et, table, prop_list, val, Some(&attr_map))?;
                }
            }
        }
        if !parse_resource {
            prop_list.pop();
        }
        count += 1;
        // (namespace validation, with %usedNS and %definedNS, runs only with
        //  XmpValidate, which is never set)

        if next_start >= end {
            break;
        }
        pos = next_start;
        if let Some(w) = rx(br"\G\s+", "", data, pos)? {
            pos = w.end; // skip white space after closing token
        }
    }
    // handle any error which aborted processing
    if let Some(err) = err {
        warn(et, &err, 0)?;
    }
    // process resources referenced by blank nodeID's
    if process_blank_info {
        crate::writexmp::process_blank_info(et, table, blank_info)?;
    }
    // restore namespace lookup from the containing scope
    if let Some(saved) = save_ns {
        et.set_member(b"xlatNS", saved);
    }
    blank_info.depth -= 1;
    Ok(count) // return the number of elements found at this level
}

/// What [`read_xmp_file`] gives ProcessXMP, under the names of its variables.
struct XmpFile {
    data: Vec<u8>,
    fmt: Option<&'static [u8]>,
    double: Option<Vec<u8>>,
    bom: i64,
    is_xml: bool,
    is_rdf: bool,
    is_svg: bool,
    /// `$tagTablePtr`, when the file decides it.
    table: Option<Scalar>,
}

/// ProcessXMP's branch for a file (`$$dirInfo{RAF}`, no DataPt): check that it
/// is XMP, XML or SVG, set the file type and read the data. The inner `Err` is
/// what ProcessXMP returns without going on.
fn read_xmp_file(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
) -> Result<Result<XmpFile, i64>, PerlError> {
    if !dir_info.raf {
        return Ok(Err(0));
    }
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    if raf.read(&mut buff, 256) == 0 {
        return Ok(Err(0));
    }
    let without_nulls = |b: &[u8]| b.iter().copied().filter(|&b| b != 0).collect::<Vec<u8>>();
    // cheap conversion to UTF-8
    let mut buf2 = without_nulls(&buff);
    // remove leading comments if they exist (eg. ImageIngester)
    while rx(br"^\s*<!--", "", &buf2, 0)?.is_some() {
        // remove the comment if it is complete
        if let Some(m) = rx(br"^\s*<!--.*?-->\s+", "s", &buf2, 0)? {
            buf2.drain(..m.end);
            // continue with parsing if we have more than 128 bytes remaining
            if buf2.len() > 128 {
                continue;
            }
        } else if buf2.len() > 10000 {
            // don't read more than 10k when looking for the end of comment
            return Ok(Err(0));
        }
        // read more data if available
        let mut buf3 = Vec::new();
        if raf.read(&mut buf3, 256) == 0 {
            break;
        }
        buff.extend(&buf3);
        buf2.extend(without_nulls(&buf3));
    }
    // check to see if this is XMP format
    // (CS2 writes .XMP files without the "xpacket begin")
    let mut has_xmp = false;
    let mut file = XmpFile {
        data: Vec::new(),
        fmt: None,
        double: None,
        bom: 0,
        is_xml: false,
        is_rdf: false,
        is_svg: false,
        table: None,
    };
    let mut type_: Option<Vec<u8>> = None;
    let mut mime: Option<&[u8]> = None;
    if rx(br"^\s*(<\?xpacket begin=|<x(mp)?:x[ma]pmeta)", "", &buf2, 0)?.is_some() {
        has_xmp = true;
    } else {
        // also recognize XML files and .XMP files with BOM and without x:xmpmeta
        let start = if let Some(m) = rx(
            br"^(\xfe\xff)(<\?xml|<rdf:RDF|<x(mp)?:x[ma]pmeta)",
            "",
            &buf2,
            0,
        )? {
            file.fmt = Some(b"n"); // UTF-16 or 32 MM with BOM
            m
        } else if let Some(m) = rx(
            br"^(\xff\xfe)(<\?xml|<rdf:RDF|<x(mp)?:x[ma]pmeta)",
            "",
            &buf2,
            0,
        )? {
            file.fmt = Some(b"v"); // UTF-16 or 32 II with BOM
            m
        } else if let Some(m) = rx(
            br"^(\xef\xbb\xbf)?(<\?xml|<rdf:RDF|<x(mp)?:x[ma]pmeta|<svg\b)",
            "",
            &buf2,
            0,
        )? {
            m // UTF-8 with BOM or unknown encoding without BOM
        } else if let Some(m) = rx(
            br"^(\xfe\xff|\xff\xfe|\xef\xbb\xbf)(<\?xpacket begin=)",
            "",
            &buf2,
            0,
        )? {
            file.double = Some(grp(&buf2, &m, 1).to_vec()); // double-encoded UTF
            m
        } else {
            return Ok(Err(0)); // not recognized XMP or XML
        };
        if regex::group(&buf2, &start, 1).is_some() {
            file.bom = 1;
        }
        match grp(&buf2, &start, 2) {
            b"<?xml" => {
                if file.fmt.is_none() && rx(br"^[^\n\r]*[\n\r]+<\?aid ", "s", &buf2, 0)?.is_some() {
                    type_ = Some(b"INX".to_vec());
                } else if rx(b"<x(mp)?:x[ma]pmeta", "", &buf2, 0)?.is_some() {
                    has_xmp = true;
                } else if let Some(m) = rx(br"<!DOCTYPE\s+(\w+)", "", &buf2, 0)? {
                    // identify SVG images and PLIST files by DOCTYPE if available
                    match grp(&buf2, &m, 1) {
                        b"svg" => file.is_svg = true,
                        b"plist" => type_ = Some(b"PLIST".to_vec()),
                        b"REDXIF" => {
                            type_ = Some(b"RMD".to_vec());
                            mime = Some(b"application/xml");
                        }
                        b"fcpxml" => {} // Final Cut Pro XML
                        _ => return Ok(Err(0)),
                    }
                } else if rx(br"<svg[\s>]", "", &buf2, 0)?.is_some() {
                    file.is_svg = true;
                } else if rx(b"<rdf:RDF", "", &buf2, 0)?.is_some() {
                    file.is_rdf = true;
                } else if rx(br"<plist[\s>]", "", &buf2, 0)?.is_some() {
                    type_ = Some(b"PLIST".to_vec());
                }
                file.is_xml = true;
            }
            b"<rdf:RDF" => file.is_rdf = true, // recognize XMP without x:xmpmeta element
            b"<svg" => (file.is_svg, file.is_xml) = (true, true),
            _ => {}
        }
        if rx(br"^\0\0", "", &buff, 0)?.is_some() {
            file.fmt = Some(b"N"); // UTF-32 MM with or without BOM
        } else if rx(br"^..\0\0", "s", &buff, 0)?.is_some() {
            file.fmt = Some(b"V"); // UTF-32 II with or without BOM
        } else if file.fmt.is_none() {
            if rx(br"^\0", "", &buff, 0)?.is_some() {
                file.fmt = Some(b"n"); // UTF-16 MM without BOM
            } else if rx(br"^.\0", "s", &buff, 0)?.is_some() {
                file.fmt = Some(b"v"); // UTF-16 II without BOM
            }
        }
    }
    if type_.as_deref() == Some(b"PLIST") {
        if et.member(b"FILE_EXT").to_bytes().as_ref() == b"MODD" {
            type_ = Some(b"MODD".to_vec());
        }
        require_module("Image::ExifTool::PLIST")?;
        file.table = get_tag_table(b"Image::ExifTool::PLIST::Main")?;
        dir_info.xmp_parse_opts = Some(crate::plist::xmp_parse_opts());
    } else if type_.is_none() {
        if file.is_svg {
            type_ = Some(b"SVG".to_vec());
        } else if file.is_xml && !has_xmp && !file.is_rdf {
            // recognize COS by extension
            let ext = et.member(b"FILE_EXT").to_bytes().into_owned();
            type_ = Some(if ext == b"COS" { ext } else { b"XML".to_vec() });
        }
    }
    set_file_type(et, type_.as_deref(), mime, None)?;
    // (FastScan 3 is Unsupported)

    let raf = et.raf.as_mut().expect("open file");
    if type_.as_deref() == Some(b"INX") {
        // brute force search for first XMP packet in INX file
        // start: '<![CDATA[<?xpacket begin' (24 bytes)
        // end:   '<?xpacket end="r"?>]]>'   (22 bytes)
        if !raf.seek(0, 0) {
            return Ok(Err(0));
        }
        if raf.read(&mut buff, 65536) == 0 {
            return Ok(Err(1));
        }
        let start = loop {
            if let Some(m) = rx(br"<!\[CDATA\[<\?xpacket begin", "", &buff, 0)? {
                break m.end - 15; // (discard '<![CDATA[' and before)
            }
            if raf.read(&mut buf2, 65536) == 0 {
                return Ok(Err(1));
            }
            buff.drain(..buff.len().saturating_sub(24));
            buff.extend(&buf2);
        };
        buff.drain(..start);
        let mut pos = 0;
        let size = loop {
            if let Some(m) = rx(br#"<\?xpacket end="[rw]"\?>\]\]>"#, "", &buff, pos)? {
                break m.end - 3; // (discard ']]>' and after)
            }
            let n = buff.len();
            if raf.read(&mut buf2, 65536) == 0 {
                warn(et, b"Missing xpacket end", 0)?;
                return Ok(Err(1));
            }
            buff.extend(&buf2);
            // don't miss end pattern if it was split
            // (Perl counts a negative position from the end of the string)
            pos = match n.checked_sub(22) {
                Some(pos) => pos,
                None => buff.len().saturating_sub(22 - n),
            };
        };
        buff.truncate(size);
    } else {
        // read the entire file
        if !raf.seek(0, 2) {
            return Ok(Err(0));
        }
        let size = raf.tell() as i64;
        if size == 0 || !raf.seek(0, 0) || raf.read(&mut buff, size) as i64 != size {
            return Ok(Err(0));
        }
    }
    file.data = buff;
    Ok(Ok(file))
}

/// ProcessXMP's test of text after the byte order mark `double` for characters
/// that have been encoded twice: the text with one layer decoded, or `None`
/// where Perl gets a warning because they haven't.
fn decode_double_utf(double: &[u8], text: &[u8]) -> Result<Option<Vec<u8>>, PerlError> {
    if double == b"\xef\xbb\xbf" {
        // pack('C*', @{Decompose(undef, $buff, 'UTF8')}), which warns about
        // malformed UTF-8 and about characters above U+00FF
        let mut decoded = Vec::with_capacity(text.len());
        let mut bytes = text.iter();
        while let Some(&b) = bytes.next() {
            decoded.push(match b {
                0..=0x7f => b,
                0xc2 | 0xc3 => match bytes.next() {
                    Some(&next @ 0x80..=0xbf) => b << 6 | next & 0x3f,
                    _ => return Ok(None),
                },
                _ => return Ok(None),
            });
        }
        return Ok(Some(decoded));
    }
    let fmt: &[u8] = match double {
        b"\xfe\xff" => b"n*",
        b"\xff\xfe" => b"v*",
        b"\0\0\xfe\xff" => b"N*",
        _ => b"V*",
    };
    // (pack('C*') warns about a character above 255)
    let codes = perl::unpack(fmt, text)?;
    Ok(codes
        .iter()
        .map(|code| u8::try_from(code.to_iv()).ok())
        .collect())
}

/// XMP.pm `ProcessXMP($et, $dirInfo, $tagTablePtr)`: read XMP from
/// `$$dirInfo{DataPt}`, or an XMP, XML or SVG file from `$$dirInfo{RAF}`; 1 on
/// success.
///
/// The Validate and Verbose options are Unsupported.
pub fn process_xmp(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: Option<&Scalar>,
) -> Result<i64, PerlError> {
    let options = et.member(b"OPTIONS");
    let mut rtn_val = 0;

    // namespaces and prefixes currently in effect while parsing the file,
    // and lookup to translate brain-dead-Microsoft-Photo-software prefixes
    for m in [&b"curURI"[..], b"curNS", b"xlatNS", b"definedNS"] {
        et.set_member(m, Scalar::new_hash(PerlHash::new()));
    }
    et.delete_member(b"XmpAbout");
    et.delete_member(b"XmpValidate"); // don't validate by default
    et.delete_member(b"XmpValidateLangAlt");

    // ignore non-standard XMP while in strict MWG compatibility mode
    // ($Image::ExifTool::MWG::strict is undef: only MWG::Load sets it, which
    // loading MWG.pm for its XMP tables doesn't call)
    if hget(&options, b"Validate").is_true()
        && !(et.member(b"XMP_CAPTURE").is_true() || et.member(b"DOC_NUM").is_true())
        && (dir_info.dir_name.as_deref() == Some(b"XMP".as_slice())
            || et.member(b"FILE_TYPE").to_bytes().as_ref() == b"XMP")
    {
        return unsupported("Validate option on XMP");
    }
    let mut data: Vec<u8>;
    let mut dir_start = 0;
    let mut dir_len;
    let mut fmt: Option<&[u8]> = None; // (`$fmt`: None for undef and for 0)
    let mut double: Option<Vec<u8>> = None;
    let mut bom = 0;
    let (mut is_xml, mut is_rdf, mut is_svg) = (false, false, false);
    let mut file_table = None;
    if let Some(data_pt) = dir_info.data_pt.clone() {
        data = data_pt.borrow().clone();
        dir_start = dir_info.dir_start.filter(|&s| s != 0).unwrap_or(0) as usize;
        dir_len = match dir_info.dir_len.filter(|&l| l != 0) {
            Some(l) => l as usize,
            None => data.len() - dir_start,
        };
        // check leading BOM (may indicate double-encoded UTF)
        if let Some(m) = rx(
            br"\G((\0\0)?\xfe\xff|\xff\xfe(\0\0)?|\xef\xbb\xbf)\0*<\0*\?\0*x\0*p\0*a\0*c\0*k\0*e\0*t",
            "",
            &data,
            dir_start,
        )? {
            double = Some(grp(&data, &m, 1).to_vec());
        } else if let Some(m) = rx(
            br"\G((\0\0)?\xfe\xff|\xff\xfe(\0\0)?|\xef\xbb\xbf)\0*<\0*\?\0*x\0*m\0*l\0* ",
            "",
            &data,
            dir_start,
        )? {
            // handle UTF-16/32 XML
            let tmp = grp(&data, &m, 1).to_vec();
            let big = rx(br"\xfe\xff", "", &tmp, 0)?.is_some();
            let wide = rx(br"\0\0", "", &tmp, 0)?.is_some();
            fmt = Some(match (big, wide) {
                (true, false) => b"n",
                (false, false) => b"v",
                (true, true) => b"N",
                (false, true) => b"V",
            });
            is_xml = true;
        }
    } else {
        // read information from XMP file
        let file = match read_xmp_file(et, dir_info)? {
            Ok(file) => file,
            Err(rtn_val) => return Ok(rtn_val),
        };
        data = file.data;
        dir_len = data.len();
        (fmt, double, bom) = (file.fmt, file.double, file.bom);
        (is_xml, is_rdf, is_svg) = (file.is_xml, file.is_rdf, file.is_svg);
        file_table = file.table;
    }
    let table = file_table.as_ref().or(table);

    // decode the first layer of double-encoded UTF text (if necessary)
    if let Some(double) = double {
        data.drain(..dir_start + double.len()); // remove leading BOM
        if let Some(decoded) = decode_double_utf(&double, &data)? {
            warn(et, b"XMP is double UTF-encoded", 0)?;
            data = decoded; // use the decoded XMP
        } else if !dir_info.raf {
            warn(et, b"Superfluous BOM at start of XMP", 0)?;
        }
        dir_start = 0;
        dir_len = data.len();
    }

    // extract XMP/XML as a block if specified
    let block_info = dir_info.block_info.clone();
    let block_name = match &block_info {
        Some(info) => hget(info, b"Name").to_bytes().into_owned(),
        None => b"XMP".to_vec(),
    };
    let block_extract = hget(&options, b"BlockExtract");
    let req = et.member(b"REQ_TAG_LOOKUP");
    let lc_block = block_name.to_ascii_lowercase();
    if (hget(&req, &lc_block).is_true()
        || (et.member(b"TAGS_FROM_FILE").is_true()
            && !hget(&et.member(b"EXCL_TAG_LOOKUP"), &lc_block).is_true())
        || block_extract.is_true())
        && ((et.member(b"FileType").to_bytes().as_ref() == b"XMP" && block_name == b"XMP")
            || dir_info
                .dir_name
                .as_deref()
                .is_some_and(|d| truthy(d) && d == block_name))
    {
        let block = Scalar::Str(data[dir_start..dir_start + dir_len].to_vec());
        let tag = block_info.clone().unwrap_or_else(|| Scalar::from("XMP"));
        found_tag(et, &tag, block, &[])?;
        if block_extract.is_true() && block_extract.num_gt(&Scalar::Int(1)) {
            return Ok(1);
        }
    }

    let table = match table {
        Some(t) => t.clone(),
        None => get_tag_table(b"Image::ExifTool::XMP::Main")?.expect("XMP::Main"),
    };
    if hget(&options, b"Verbose").is_true() && !et.member(b"XMP_CAPTURE").is_true() {
        return unsupported("Verbose option");
    }
    //
    // convert UTF-16 or UTF-32 encoded XMP to UTF-8 if necessary
    //
    let begin = b"<?xpacket begin=";
    let mut dir_end = dir_start + dir_len;
    let pos = dir_start;
    et.delete_member(b"XMP_IS_XML");
    et.delete_member(b"XMP_IS_SVG");
    let begin_at_pos = [&b"\\G"[..], &regex::quotemeta(begin)].concat();
    if is_xml || is_rdf {
        et.set_member(b"XMP_IS_XML", Scalar::from_bool(is_xml));
        et.set_member(b"XMP_IS_SVG", Scalar::from_bool(is_svg));
        et.set_member(b"XMP_NO_XPACKET", Scalar::Int(1 + bom));
    } else if rx(&begin_at_pos, "", &data, pos)?.is_some() {
        et.delete_member(b"XMP_NO_XPACKET");
    } else if rx(b"<x(mp)?:x[ma]pmeta", "", &data, pos)?
        // (a failed //gc match leaves pos() at $dirStart)
        .is_some_and(|m| m.end > dir_start && m.end < dir_end)
    {
        et.set_member(b"XMP_NO_XPACKET", Scalar::Int(1 + bom));
    } else {
        et.delete_member(b"XMP_NO_XPACKET");
        // check for UTF-16 encoding (insert one \0 between characters)
        let begin16: Vec<u8> = begin
            .iter()
            .enumerate()
            .flat_map(|(i, &b)| if i == 0 { vec![b] } else { vec![0, b] })
            .collect();
        let mut bad_enc = false;
        if let Some(m) = rx(
            &[&br"\G(\0)?"[..], &regex::quotemeta(&begin16), br"\0."].concat(),
            "s",
            &data,
            dir_start,
        )? {
            // validate byte ordering by checking for U+FEFF character
            if regex::group(&data, &m, 1).is_some_and(truthy) {
                // should be big-endian since we had a leading \0
                fmt = Some(b"n");
                bad_enc = rx(br"\G\xfe\xff", "", &data, m.end)?.is_none();
            } else {
                fmt = Some(b"v");
                bad_enc = rx(br"\G\0\xff\xfe", "", &data, m.end)?.is_none();
            }
        } else {
            // check for UTF-32 encoding (with three \0's between characters)
            let begin32: Vec<u8> = begin16
                .iter()
                .flat_map(|&b| if b == 0 { vec![0, 0, 0] } else { vec![b] })
                .collect();
            match rx(
                &[
                    &br"\G(\0\0\0)?"[..],
                    &regex::quotemeta(&begin32),
                    br"\0\0\0.",
                ]
                .concat(),
                "s",
                &data,
                dir_start,
            )? {
                None => fmt = None, // set format to zero as indication we didn't find encoded XMP
                Some(m) if regex::group(&data, &m, 1).is_some_and(truthy) => {
                    // should be big-endian
                    fmt = Some(b"N");
                    bad_enc = rx(br"\G\0\0\xfe\xff", "", &data, m.end)?.is_none();
                }
                Some(m) => {
                    fmt = Some(b"V");
                    bad_enc = rx(br"\G\0\0\0\xff\xfe\0\0", "", &data, m.end)?.is_none();
                }
            }
        }
        if bad_enc {
            warn(et, b"Invalid XMP encoding marker", 0)?;
        }
    }
    // (the missing-xpacket warning needs the Validate option, which is Unsupported)
    if let Some(fmt) = fmt {
        // trim if necessary to avoid converting non-UTF data
        if dir_start != 0 || dir_end != data.len() {
            data = data[dir_start..dir_start + dir_len].to_vec();
        }
        // convert into UTF-8: pack('C0U*', unpack("$fmt*", $$dataPt))
        let mut utf8 = Vec::with_capacity(data.len());
        for code in perl::unpack(&[fmt, b"*"].concat(), &data)? {
            utf8.extend(pack_c0u(&code)?);
        }
        data = utf8;
        dir_start = 0;
        dir_len = data.len();
        dir_end = dir_start + dir_len;
    }
    // avoid scanning for XMP later in case ScanForXMP is set
    if same_ref(&table, &xmp_var("%Image::ExifTool::XMP::Main")) {
        et.set_member(b"FoundXMP", Scalar::Int(1));
    }
    // set XMP parsing options
    let parse_opts = dir_info.xmp_parse_opts.clone().unwrap_or_default();
    et.set_member(b"XMPParseOpts", parse_opts);
    // (no IgnoreProp on the ported read path, so %ignoreProp stays empty)

    // need to preserve list indices to be able to handle multi-dimensional lists
    let mut keep_flat = false;
    let struct_opt = hget(&options, b"Struct");
    if struct_opt.is_true() {
        if struct_opt.to_bytes().as_ref() == b"2" {
            keep_flat = true; // preserve flattened tags
            et.set_member(b"NO_LIST", Scalar::Int(0));
        } else {
            et.set_member(b"NO_LIST", Scalar::Int(1));
        }
    }
    // don't generate structures if this isn't real XMP
    // ($$dirInfo{NoStruct} is set only by FoundXMP's SubDirectory branch, which
    //  is Unsupported, and by unported modules)
    if block_info.is_some() {
        et.set_member(b"NO_STRUCT", Scalar::Int(1));
    }

    // parse the XMP
    let mut prop_list = Vec::new();
    if parse_xmp_element(et, &table, &data, dir_start, dir_end, &mut prop_list, None)? != 0 {
        rtn_val = 1;
    } else if dir_info.dir_name.as_deref() == Some(b"XMP".as_slice()) {
        // if DirName was 'XMP' we expect well-formed XMP, so set Warning since it wasn't
        // (but allow empty XMP as written by some PhaseOne cameras)
        let xmp = &data[dir_start..dir_start + dir_len];
        if rx(br"^ *\0*$", "", xmp, 0)?.is_some() {
            warn(et, b"Invalid XMP", 0)?;
        } else {
            warn(et, b"Empty XMP", 1)?;
            rtn_val = 1;
        }
    }
    et.delete_member(b"NO_STRUCT");

    // restore structures if necessary
    if et.member(b"IsStruct").is_true() {
        restore_struct(et, keep_flat)?; // (no NoStruct: see above)
        et.delete_member(b"IsStruct");
    }
    // reset NO_LIST flag (must do this _after_ RestoreStruct() above)
    for m in [
        &b"NO_LIST"[..],
        b"XMPParseOpts",
        b"curURI",
        b"curNS",
        b"xlatNS",
        b"definedNS",
    ] {
        et.delete_member(m);
    }
    Ok(rtn_val)
}

// ---- reader-dependent helpers (draft) ----

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// A variable of XMP.pm by its full id, as the reader's mutable copy.
fn xmp_var(id: &str) -> Scalar {
    package_var(id).expect("XMP.pm data is embedded")
}

/// Perl's truth of a string.
fn truthy(s: &[u8]) -> bool {
    !(s.is_empty() || s == b"0")
}

/// `ucfirst` on a byte string.
fn ucfirst(s: &[u8]) -> Vec<u8> {
    perl::ucfirst(&Scalar::from(s)).to_bytes().into_owned()
}

fn rx(pattern: &[u8], flags: &str, subject: &[u8], pos: usize) -> Result<Option<Match>, PerlError> {
    regex::find_at(pattern, flags, subject, pos)
}

/// The bytes of a group that always takes part when the pattern matches.
fn grp<'a>(subject: &'a [u8], m: &Match, n: usize) -> &'a [u8] {
    regex::group(subject, m, n).expect("group takes part in every match")
}

/// A hash copy (`{ %$h }`): a new hash with the same values.
fn hash_copy(h: &Scalar) -> Scalar {
    match h {
        Scalar::HashRef(map) => Scalar::new_hash(map.borrow().clone()),
        other => panic!("not a hash reference: {other:?}"),
    }
}

/// XMP2.pl `Init_crd($tagTablePtr)`: the crs tags, in the crd table's groups.
pub fn init_crd(table: &Scalar) -> Result<(), PerlError> {
    let crs = get_tag_table(b"Image::ExifTool::XMP::crs")?.expect("a table");
    for tag in tag_table_keys(&crs) {
        let crs_info = hget(&crs, &tag);
        let tag_info = hash_copy(&crs_info);
        let groups = hget(&crs_info, b"Groups");
        if groups.is_true() {
            let mut crd = PerlHash::new();
            crd.insert(b"0".to_vec(), Scalar::from("XMP"));
            crd.insert(b"1".to_vec(), Scalar::from("XMP-crd"));
            crd.insert(b"2".to_vec(), hget(&groups, b"2"));
            hset(&tag_info, b"Groups", Scalar::new_hash(crd));
        }
        hset(table, &tag, tag_info);
    }
    Ok(())
}

fn convert_rational_list_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    convert_rational_list(env, &args.first().cloned().unwrap_or_default())
}

/// `DecodeBase64($val)` called from table code (it turns warnings off).
fn decode_base64_helper(_: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let data = decode_base64(&arg(args, 0).to_bytes())?;
    Ok(Scalar::new_scalar_ref(Scalar::Str(data)))
}

/// The XMP.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[
    Helper {
        name: "Image::ExifTool::XMP::DecodeBase64",
        port: decode_base64_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::XMP::ConvertRationalList",
        port: convert_rational_list_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::XMP::PrintLensID",
        port: print_lens_id,
        takes_reader: true,
        one_value: true,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perl_oracle::{call, from_json, harness, same_value};

    fn s(b: &[u8]) -> Scalar {
        Scalar::Str(b.to_vec())
    }

    fn assert_same(what: &str, rust: &Scalar, perl: &Scalar) {
        assert!(
            same_value(rust, perl),
            "{what}: Rust {rust:?}, Perl {perl:?}"
        );
    }

    // Each case is compared with vendored ExifTool's own sub, called through
    // tools/perl-differential/call-harness.pl, e.g.
    //   echo '{"id":1,"sub":"Image::ExifTool::XMP::UnescapeXML","args":["a&amp;b"]}' |
    //     perl tools/perl-differential/call-harness.pl
    fn list(items: &[&[u8]]) -> Scalar {
        Scalar::new_array(items.iter().map(|i| s(i)).collect())
    }

    // Each case is compared with vendored ExifTool's GetXMPTagID in list
    // context, called with the property path and two empty arrays, e.g.
    //   echo '{"id":1,"sub":"Image::ExifTool::XMP::GetXMPTagID","context":"list",
    //          "args":[{"array":["x:xmpmeta","rdf:RDF","rdf:Description",
    //          "xmpMM:History","rdf:Seq","rdf:li 10","stEvt:action"]},
    //          {"array":[]},{"array":[]}]}' | perl tools/perl-differential/call-harness.pl
    // which returns ["HistoryAction","xmpMM"] and fills the arrays with
    // [["History","10"],["action"]] and ["xmpMM","stEvt"].
    #[test]
    fn get_xmp_tag_id_matches_perl() {
        let top: &[&[u8]] = &[b"x:xmpmeta", b"rdf:RDF", b"rdf:Description"];
        let cases: &[&[&[u8]]] = &[
            &[b"xmpMM:History", b"rdf:Seq", b"rdf:li 10", b"stEvt:action"],
            &[b"xmpMM:History", b"rdf:Seq", b"rdf:li 211", b"stEvt:when"],
            &[b"exif:Flash", b"exif:Fired"],
            &[b"crs:ToneCurve", b"rdf:Seq", b"rdf:li 15"],
            &[b"dc:subject", b"rdf:Bag", b"rdf:_1"],
            &[b"dc:creator #abc"],
            &[b"tiff:XRESOLUTION"],
            &[b"exif:FLASH_PIX_VERSION"],
            &[b"zzz:SOME_NAME"],
            &[b"value"],
            &[b"rdf:about"],
            &[],
        ];
        for case in cases {
            let props: Vec<Vec<u8>> = top.iter().chain(case.iter()).map(|p| p.to_vec()).collect();
            let mut struct_props = Vec::new();
            let mut ns_list = Vec::new();
            let (tag, ns) =
                get_xmp_tag_id(&props, Some(&mut struct_props), Some(&mut ns_list)).unwrap();
            let refs: Vec<&[u8]> = props.iter().map(Vec::as_slice).collect();
            let args = [list(&refs), list(&[]), list(&[])];
            let perl = call("Image::ExifTool::XMP::GetXMPTagID", &args, "list");
            let what = format!("{props:?}");
            let perl_list = perl.list.expect("list result");
            assert_same(
                &what,
                &tag.map_or(Scalar::Undef, Scalar::Str),
                &perl_list[0],
            );
            assert_same(&what, &s(&ns), &perl_list[1]);
            let after = |i: usize| {
                perl.args_after
                    .iter()
                    .find(|(n, _)| *n == i)
                    .map_or(list(&[]), |(_, v)| v.clone())
            };
            let rust_struct = Scalar::new_array(
                struct_props
                    .iter()
                    .map(|p| Scalar::new_array(p.iter().map(|x| s(x)).collect()))
                    .collect(),
            );
            assert_same(&what, &rust_struct, &after(1));
            let rust_ns = Scalar::new_array(ns_list.iter().map(|x| s(x)).collect());
            assert_same(&what, &rust_ns, &after(2));
        }
    }

    #[test]
    fn unescape_xml_matches_perl() {
        let cases: &[&[u8]] = &[
            b"",
            b"plain",
            b"a&amp;b&lt;c&gt;&quot;&apos;",
            b"&#65;&#x42;&#x263a;&#233;&#xe9;",
            b"&#0065;&#x0;&#127;&#128;&#x7ff;&#x800;&#xffff;&#x10000;",
            b"&#xD800;&#x10FFFF;&#x110000;&#x1FFFFF;&#x200000;&#x3FFFFFF;&#x4000000;&#x7FFFFFFF;",
            b"&nbsp;&unknown;&#;&#x;&#12a;&#xg;& amp;&amp",
            b"&\xe9;&a\xe9b;",
            b"\xe2\x98\xba&amp;\n&#10;",
        ];
        for &case in cases {
            let rust = unescape_xml(case).unwrap();
            let perl = call("Image::ExifTool::XMP::UnescapeXML", &[s(case)], "scalar");
            assert_same(
                &String::from_utf8_lossy(case),
                &s(&rust),
                perl.result.as_ref().expect("UnescapeXML returns"),
            );
        }
    }

    #[test]
    fn unescape_char_beyond_perl_utf8_is_unsupported() {
        assert!(matches!(
            unescape_xml(b"&#x80000000;"),
            Err(PerlError::Unsupported(_))
        ));
    }

    #[test]
    fn decode_base64_matches_perl() {
        let all: Vec<u8> = (0..=255).flat_map(|b: u8| [b, b ^ 0x5a, 255 - b]).collect();
        let long = crate::writexmp::encode_base64(&all);
        // (whole and partial chunks of 60 characters, of every length)
        let mut cases: Vec<Vec<u8>> = (0..130).map(|n| long[..n].to_vec()).collect();
        cases.push(long);
        cases.extend(
            [
                &b"\0abc"[..],
                b" \t\n==",
                b"QUJD",
                b"QUI=",
                b"Q U\r\nJD",
                b"QQ==QUJD",
                b"QUJDRA-QUJD",
                b"QUJD\xffQUJD",
                b"+/+/",
            ]
            .map(<[u8]>::to_vec),
        );
        for case in cases {
            let rust = decode_base64(&case).unwrap_or_else(|e| panic!("{case:?}: {e}"));
            let perl = call("Image::ExifTool::XMP::DecodeBase64", &[s(&case)], "scalar");
            let perl = perl.result.expect("DecodeBase64 returns");
            assert_same("DecodeBase64", &Scalar::new_scalar_ref(s(&rust)), &perl);
        }
    }

    #[test]
    fn standard_lang_case_matches_perl() {
        for case in [
            &b"en-us"[..],
            b"EN-US",
            b"x-default",
            b"I-KLINGON",
            b"zh-Hant-TW",
            b"de-CH-1901",
            b"en-usa",
            b"en-u",
            b"en-us\nfoo",
            b"en_us",
            b"",
            b"fr",
        ] {
            let rust = standard_lang_case(case).unwrap();
            let perl = call(
                "Image::ExifTool::XMP::StandardLangCase",
                &[s(case)],
                "scalar",
            );
            assert_same(
                &String::from_utf8_lossy(case),
                &s(&rust),
                perl.result.as_ref().unwrap(),
            );
        }
    }

    #[test]
    fn convert_xmp_date_matches_perl() {
        let cases = [
            s(b"2024-01-02T03:04:05+01:00"),
            s(b"2024-01-02T03:04"),
            s(b"2024-01-02 03:04:05.123Z"),
            s(b"2024-01-02T03:04:05 +01:00"),
            s(b"2024-01-02T03:04:05\n"),
            s(b"2024-01-02T03:04:05 a b"),
            s(b"2024-01-02"),
            s(b"2024-01"),
            s(b"2024"),
            s(b"2024-1-x-y"),
            s(b"not a date"),
            s(b""),
            Scalar::Int(2024),
            Scalar::Float(2024.5),
            Scalar::Undef,
        ];
        for case in &cases {
            for unsure in [false, true] {
                let (val, std_date) = convert_xmp_date(case, unsure).unwrap();
                let args = [case.clone(), Scalar::from_bool(unsure)];
                let list = call("Image::ExifTool::XMP::ConvertXMPDate", &args, "list")
                    .list
                    .expect("list result");
                let what = format!("{case:?} unsure={unsure}");
                assert_same(&what, &val, &list[0]);
                assert_eq!(std_date, list.len() == 2, "{what}: {list:?}");
                let scalar = call("Image::ExifTool::XMP::ConvertXMPDate", &args, "scalar");
                assert_same(&what, &val, scalar.result.as_ref().unwrap());
            }
        }
    }

    // RegisterNamespace changes the table it is given and XMP.pm's namespace
    // lookups:
    //   echo '{"id":1,"sub":"Image::ExifTool::XMP::RegisterNamespace","args":[{"hash":
    //     [["NAMESPACE",{"hash":[["zz","http://z/"],["aa","http://a/"]]}]]}]}' |
    //     perl tools/perl-differential/call-harness.pl
    // returns "aa" and leaves NAMESPACE "aa". Afterwards $nsURI{aa} is
    // http://a/ and $nsURI{zz} is http://z/ (and $nsURI{bb} http://b/ after
    // the list form):
    //   perl -Ithird-party/exiftool/lib -MImage::ExifTool -MImage::ExifTool::XMP -e '
    //     Image::ExifTool::XMP::RegisterNamespace($_) for {NAMESPACE => {zz => "http://z/",
    //     aa => "http://a/"}}, {NAMESPACE => ["bb", "http://b/"]};
    //     print "$_=$Image::ExifTool::XMP::nsURI{$_} " for qw(aa bb zz)'
    //   => aa=http://a/ bb=http://b/ zz=http://z/
    #[test]
    fn register_namespace_matches_perl() {
        use serde_json::json;
        let cases = [
            (json!("dc"), vec![]),
            (
                json!({"hash": [["zz", "http://z/"], ["aa", "http://a/"]]}),
                vec![("aa", "http://a/"), ("zz", "http://z/")],
            ),
            (
                json!({"array": ["bb", "http://b/"]}),
                vec![("bb", "http://b/")],
            ),
        ];
        for (namespace, registered) in cases {
            let table_json = json!({"hash": [["NAMESPACE", namespace]]});
            let table = from_json(&table_json);
            let rust = register_namespace(&table).unwrap();
            let perl = harness(&json!({
                "id": 1,
                "sub": "Image::ExifTool::XMP::RegisterNamespace",
                "args": [table_json],
            }));
            let what = namespace.to_string();
            assert_same(&what, &rust, &from_json(&perl["result"]));
            let after = match perl["args_after"].as_array().unwrap().first() {
                Some(changed) => from_json(&changed["after"]),
                None => from_json(&table_json),
            };
            assert_same(&what, &table, &after);
            let ns_uri = xmp_var("%Image::ExifTool::XMP::nsURI");
            let uri2ns = xmp_var("my %Image::ExifTool::XMP::uri2ns");
            for (ns, uri) in registered {
                assert_same(ns, &hget(&ns_uri, ns.as_bytes()), &s(uri.as_bytes()));
                assert_same(uri, &hget(&uri2ns, uri.as_bytes()), &s(ns.as_bytes()));
            }
        }
        // a prefix already registered with another URI makes Perl print
        // "User-defined namespace prefix 'dc' conflicts with existing
        // namespace" on stderr
        let conflict = from_json(&json!(
            {"hash": [["NAMESPACE", {"hash": [["dc", "http://other/"]]}]]}
        ));
        assert!(matches!(
            register_namespace(&conflict),
            Err(PerlError::Unsupported(_))
        ));
    }

    #[test]
    fn convert_rational_matches_perl() {
        for case in [
            &b"1/3"[..],
            b"-10/4",
            b"10/-4",
            b"6/3",
            b"1/0",
            b"-1/0",
            b"0/0",
            b"-0/0",
            b"00/0",
            b"1/3\n",
            b"1.5/3",
            b"abc",
            b"99999999999999999999/3",
        ] {
            let mut rust = s(case);
            let converted = convert_rational(&mut rust).unwrap();
            let perl = call(
                "Image::ExifTool::XMP::ConvertRational",
                &[s(case)],
                "scalar",
            );
            let what = String::from_utf8_lossy(case).into_owned();
            let perl_result = perl.result.as_ref().unwrap();
            assert_eq!(converted, perl_result.is_true(), "{what}: {perl_result:?}");
            let after = perl
                .args_after
                .iter()
                .find(|(i, _)| *i == 0)
                .map_or(s(case), |(_, v)| v.clone());
            assert_same(&what, &rust, &after);
        }
    }
}
