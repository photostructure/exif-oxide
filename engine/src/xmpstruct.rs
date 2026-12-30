//! Ports of subs from `lib/Image/ExifTool/XMPStruct.pl`, in source order.

use crate::exiftool::{delete_tag, found_tag, get_field_value, ordered_keys, warn};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::{
    aitems, apush, hdelete, hget, hkeys, hset, needs_known_tables, package_var,
    read_past_hash_order, same_ref, ExifTool,
};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

fn ucfirst(s: &[u8]) -> Vec<u8> {
    perl::ucfirst(&Scalar::from(s)).to_bytes().into_owned()
}

/// A Perl reference used as a hash key: its `HASH(0x...)` string.
fn ref_key(r: &Scalar) -> Vec<u8> {
    r.to_bytes().into_owned()
}

/// `$$a[$i] = $v`, growing the array with undef as Perl does.
fn aset(a: &Scalar, index: usize, v: Scalar) {
    let Scalar::ArrayRef(items) = a else {
        panic!("not an array reference: {a:?}")
    };
    let mut items = items.borrow_mut();
    if items.len() <= index {
        items.resize(index + 1, Scalar::Undef);
    }
    items[index] = v;
}

/// `$$a[$i]`
fn aget(a: &Scalar, index: usize) -> Scalar {
    let Scalar::ArrayRef(items) = a else {
        panic!("not an array reference: {a:?}")
    };
    items.borrow().get(index).cloned().unwrap_or_default()
}

/// `shift @$a`
fn ashift(a: &Scalar) -> Scalar {
    let Scalar::ArrayRef(items) = a else {
        panic!("not an array reference: {a:?}")
    };
    let mut items = items.borrow_mut();
    if items.is_empty() {
        Scalar::Undef
    } else {
        items.remove(0)
    }
}

fn alen(a: &Scalar) -> usize {
    aitems(a).len()
}

/// A list index from a property path: the index with its digit count
/// removed (`substr $index, 1`), as a number.
fn list_index(index: &Scalar) -> Result<usize, PerlError> {
    let text = index.to_bytes();
    std::str::from_utf8(&text[1..])
        .ok()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| PerlError::Unsupported(format!("list index {index:?}")))
}

/// `SerializeStruct($et, $obj, $ket)`: a structure or other value as a simple
/// string, for the StructFormat option's default (undef).
pub(crate) fn serialize_struct(obj: &Scalar, ket: Option<u8>) -> Result<Vec<u8>, PerlError> {
    match obj {
        Scalar::HashRef(hash) => {
            let mut vals = Vec::new();
            for key in ordered_keys(&hash.borrow())? {
                let val = serialize_struct(&hget(obj, &key), Some(b'}'))?;
                vals.push([&key[..], b"=", &val].concat());
            }
            Ok([b"{", &vals.join(&b","[..])[..], b"}"].concat())
        }
        Scalar::ArrayRef(_) => {
            let vals: Result<Vec<_>, _> = aitems(obj)
                .iter()
                .map(|val| serialize_struct(val, Some(b']')))
                .collect();
            Ok([b"[", &vals?.join(&b","[..])[..], b"]"].concat())
        }
        // allow undefined list items
        Scalar::Undef => Ok(Vec::new()),
        _ => {
            // $obj = $$obj if ref $obj eq 'SCALAR';
            let text = match obj {
                Scalar::ScalarRef(value) => value.borrow().to_bytes().into_owned(),
                value => value.to_bytes().into_owned(),
            };
            // escape necessary characters in string (closing bracket plus "," and "|")
            // my $pat = $ket ? "\\$ket|,|\\|" : ',|\\|';  s/($pat)/|$1/g
            let mut out = Vec::with_capacity(text.len());
            // also must escape opening bracket or whitespace at start of string
            // $rtnVal =~ s/^([\s\[\{])/|$1/;
            if regex::is_match(r"/^[\s\[\{]/", &text)? {
                out.push(b'|');
            }
            for b in text {
                if b == b',' || b == b'|' || Some(b) == ket {
                    out.push(b'|');
                }
                out.push(b);
            }
            Ok(out)
        }
    }
}

/// XMPStruct.pl `ConvertStruct($et, $tagInfo, $value, $type, $parentID)`:
/// a structure or list value with each field converted by GetValue.
pub fn convert_struct(
    et: &mut ExifTool,
    tag_info: &Scalar,
    value: &Scalar,
    type_: &[u8],
    parent_id: Option<&[u8]>,
) -> Result<Scalar, PerlError> {
    match value.ref_type() {
        Some("HASH") => {
            let mut out = PerlHash::new();
            let table = hget(tag_info, b"Table");
            let parent_id = match parent_id.filter(|p| !p.is_empty() && *p != b"0") {
                Some(p) => p.to_vec(),
                None => hget(tag_info, b"TagID").to_bytes().into_owned(),
            };
            let ordered = hget(value, b"_ordered_keys_").is_true();
            if ordered {
                out.insert(b"_ordered_keys_".to_vec(), Scalar::new_array(Vec::new()));
            }
            let keys = match value {
                Scalar::HashRef(h) => crate::exiftool::ordered_keys(&h.borrow())?,
                _ => unreachable!(),
            };
            for key in keys {
                let mut tag_id = [parent_id.as_slice(), &ucfirst(&key)].concat();
                let mut flat_info = hget(&table, &tag_id);
                if !flat_info.is_true() {
                    // handle variable-namespace structures
                    if let Some(m) = regex::find_at(b"^XMP-(.*?:)(.*)", "", &key, 0)? {
                        let g = |n| regex::group(&key, &m, n).expect("group");
                        tag_id = [g(1), parent_id.as_slice(), &ucfirst(g(2))].concat();
                        flat_info = hget(&table, &tag_id);
                    }
                    if !flat_info.is_true() {
                        flat_info = tag_info.clone();
                    }
                }
                if flat_info.ref_type() != Some("HASH") {
                    return unsupported("a structure field with the ID of a table directive");
                }
                let v = hget(value, &key);
                let v = if v.ref_type().is_some() {
                    convert_struct(et, &flat_info, &v, type_, Some(&tag_id))?
                } else {
                    get_field_value(et, &flat_info, type_, v)?
                };
                if v.is_defined() {
                    // save the converted value
                    out.insert(key.clone(), v);
                    // maintain ordered keys if necessary
                    if ordered {
                        apush(&out[b"_ordered_keys_".as_slice()], Scalar::Str(key));
                    }
                }
            }
            Ok(Scalar::new_hash(out))
        }
        Some("ARRAY") => {
            if et.option("ListItem").is_defined() {
                return unsupported("ListItem option");
            }
            let mut list = Vec::new();
            for val in aitems(value) {
                let v = convert_struct(et, tag_info, &val, type_, parent_id)?;
                if v.is_defined() {
                    list.push(v);
                }
            }
            Ok(Scalar::new_array(list))
        }
        _ => get_field_value(et, tag_info, type_, value.clone()),
    }
}

/// RestoreStruct's Unsupported cause when two flattened tags write the same
/// list item or structure field: the one Perl keeps is the one its hash
/// order visits last.
const OVERWRITE: &str = "two XMP values for one structure field or list item \
                         (Perl keeps the one its hash order visits last)";

/// RestoreStruct's Unsupported cause in a list of lists, where Perl reads
/// the element under the previous level's index (`$nextStruct =
/// $$struct[$index]` before `$index` moves on) and may continue into
/// another item's list or structure: whether that one exists yet depends on
/// the order Perl's hash visits the flattened tags. Decided from the item's
/// own path (the two indices differ) and, after the last level, from
/// whether any item of the tag goes on into a structure, never from what
/// this port happened to build first.
const STALE: &str = "XMP list of lists whose items Perl merges in hash order";

/// RestoreStruct's Unsupported cause when one item's path needs a list
/// where another item made a structure or value: Perl stops descending
/// (`last`) and merges into what is there, or the other item replaces the
/// list, depending on the order its hash visits the tags.
const SHAPE: &str = "XMP list item that other items make a structure or value";

/// RestoreStruct's Unsupported cause for its `$err`: Perl then deletes the
/// structure unless an earlier tag started it, so the result depends on its hash
/// order.
fn struct_error(err: i64) -> String {
    format!("XMP structure error {err} (result depends on Perl hash order)")
}

/// XMPStruct.pl `RestoreStruct($et, $keepFlat)`: rebuild the structures
/// and lists of the XMP just read from its flattened tags.
///
/// Where a structure's result depends on Perl's hash order, the file has no
/// answer. The engine reads on, because only the values and keys of that
/// structure and its tags depend on it: the table entries are added whichever
/// tag comes first ([`add_structures`]), and the tags of two structures never
/// meet.
pub fn restore_struct(et: &mut ExifTool, keep_flat: bool) -> Result<(), PerlError> {
    add_structures(et)?;
    rebuild_structs(et, keep_flat)
}

/// The part of RestoreStruct's loop that adds an entry to the tag table for each
/// structure that has none.
fn add_structures(et: &mut ExifTool) -> Result<(), PerlError> {
    let tag_extra = et.member_hash(b"TAG_EXTRA");
    let tag_infos = et.member_hash(b"TAG_INFO");
    let std_xlat_ns = package_var("%Image::ExifTool::XMP::stdXlatNS").expect("XMP.pm data");
    for key in hkeys(&tag_infos) {
        let struct_props = hget(&hget(&tag_extra, &key), b"Struct");
        // (one property is a normal list tag, which is its own $strInfo)
        if !struct_props.is_true() || alen(&struct_props) < 2 {
            continue;
        }
        let table = hget(&hget(&tag_infos, &key), b"Table");
        let tag_bytes = aget(&aget(&struct_props, 0), 0).to_bytes().into_owned();
        if hget(&table, &tag_bytes).is_true() {
            continue;
        }
        // (a simple property with this ID isn't a structure)
        needs_known_tables("an XMP structure that isn't in the tables")?;
        // create new entry in tag table for this structure
        let g0 = hget(&hget(&table, b"GROUPS"), b"0");
        let mut g1 = if g0.is_true() {
            g0.to_bytes().into_owned()
        } else {
            b"XMP".to_vec()
        };
        let mut name = tag_bytes.clone();
        // tag keys will have a group 1 prefix when coming from import of XML from -X option
        if let Some(m) = regex::find_at(b"(.+):(.+)", "", &tag_bytes, 0)? {
            let g = |n| regex::group(&tag_bytes, &m, n).expect("group").to_vec();
            let mut ns = g(1);
            name = g(2);
            // remove leading "XMP-" if it exists because we add it later
            if let Some(x) = regex::find_at(b"^XMP-", "", &ns, 0)? {
                ns.drain(x.start..x.end);
            }
            let x = hget(&std_xlat_ns, &ns);
            if x.is_true() {
                ns = x.to_bytes().into_owned();
            }
            g1 = [g1.as_slice(), b"-", &ns].concat();
        }
        let mut info = PerlHash::new();
        info.insert(b"Name".to_vec(), Scalar::Str(ucfirst(&name)));
        let mut groups = PerlHash::new();
        groups.insert(b"1".to_vec(), Scalar::Str(g1));
        info.insert(b"Groups".to_vec(), Scalar::new_hash(groups));
        // this is a structure
        let mut s = PerlHash::new();
        s.insert(b"STRUCT_NAME".to_vec(), Scalar::from("XMP Unknown"));
        info.insert(b"Struct".to_vec(), Scalar::new_hash(s));
        crate::exiftool::add_tag_to_table(&table, &tag_bytes, Scalar::new_hash(info), false)?;
    }
    Ok(())
}

/// RestoreStruct after [`add_structures`].
fn rebuild_structs(et: &mut ExifTool, keep_flat: bool) -> Result<(), PerlError> {
    let value_hash = et.member_hash(b"VALUE");
    let file_order = et.member_hash(b"FILE_ORDER");
    let tag_extra = et.member_hash(b"TAG_EXTRA");
    let tag_infos = et.member_hash(b"TAG_INFO");
    let std_xlat_ns = package_var("%Image::ExifTool::XMP::stdXlatNS").expect("XMP.pm data");
    // %structs: keyed by the structure tag's information hash (as a string)
    let structs = Scalar::new_hash(PerlHash::new());
    // %var: [strInfo, file order] by the same key
    let mut var: std::collections::BTreeMap<Vec<u8>, (Scalar, Scalar)> = Default::default();
    // %lists: list arrays by their reference string
    let mut lists: std::collections::BTreeMap<Vec<u8>, Scalar> = Default::default();
    // %listKeys: tag key by the list's reference string
    let mut list_keys: std::collections::BTreeMap<Vec<u8>, Vec<u8>> = Default::default();
    // The tags (by table and top-level property) with an item of a list of
    // lists that goes on into a structure: in those, Perl may merge one
    // item into another's structure (see STALE). Found from every tag's
    // property path before any is rebuilt, so it doesn't depend on the order
    // the tags are visited in.
    let mut nested_struct_tags: std::collections::BTreeSet<(Vec<u8>, Vec<u8>)> = Default::default();
    for key in hkeys(&tag_infos) {
        let props = aitems(&hget(&hget(&tag_extra, &key), b"Struct"));
        let nested_then_more = props
            .iter()
            .enumerate()
            .any(|(n, p)| aget(p, 2).is_true() && n + 1 < props.len());
        if nested_then_more {
            let table = hget(&hget(&tag_infos, &key), b"Table");
            let top = aget(&props[0], 0).to_bytes().into_owned();
            nested_struct_tags.insert((ref_key(&table), top));
        }
    }
    // (Perl visits the tags in hash order. The result depends on that order
    //  when two tags write the same place, when an item of a list of lists
    //  may be merged into another, when items disagree whether a place is a
    //  list, and when the structure is in error; all are Unsupported below)
    // why it does, by the same key as %structs, and the names of each
    // structure's tags
    let mut unordered: std::collections::BTreeMap<Vec<u8>, String> = Default::default();
    let mut names: std::collections::BTreeMap<Vec<u8>, Vec<Vec<u8>>> = Default::default();
    for key in hkeys(&tag_infos) {
        let extra = hget(&tag_extra, &key);
        let struct_props = hget(&extra, b"Struct");
        if !struct_props.is_true() {
            continue;
        }
        hdelete(&extra, b"Struct"); // (don't re-use)
        let tag_info = hget(&tag_infos, &key); // tagInfo for flattened tag
        let table = hget(&tag_info, b"Table");
        let mut prop = ashift(&struct_props);
        let tag = aget(&prop, 0);
        let may_merge =
            nested_struct_tags.contains(&(ref_key(&table), tag.to_bytes().into_owned()));
        // get reference to structure tag (or normal list tag if not a structure)
        // (add_structures added it if it wasn't in the table)
        let str_info = if alen(&struct_props) > 0 {
            hget(&table, &tag.to_bytes())
        } else {
            tag_info.clone()
        };
        if str_info.ref_type() != Some("HASH") {
            continue; // (just to be safe)
        }
        if alen(&struct_props) > 0 && !hget(&str_info, b"Struct").is_true() {
            // this could happen for invalid XMP containing mixed lists
            if !et.member(b"NO_STRUCT_WARN").is_true() {
                let name = hget(&str_info, b"Name").to_bytes().into_owned();
                warn(et, &[name.as_slice(), b" is not a structure!"].concat(), 0)?;
            }
            continue;
        }
        // use strInfo ref for base key to avoid collisions
        let mut tag_key = ref_key(&str_info);
        let mut tag_is_ref = true;
        let mut cur = structs.clone();
        let si = ref_key(&str_info);
        let struct_names = names.entry(si.clone()).or_default();
        for info in [&str_info, &tag_info] {
            struct_names.push(hget(info, b"Name").to_bytes().into_owned());
        }
        if unordered.contains_key(&si) {
            continue;
        }
        let old_struct = hget(&structs, &si);
        // (fyi: 'lang-alt' Writable type will be valid even if tag is not pre-defined)
        let writable = hget(&tag_info, b"Writable");
        let writable = if writable.is_true() {
            writable.to_bytes().into_owned()
        } else {
            Vec::new()
        };
        // walk through the stored structure property information
        // to rebuild this structure
        let conflict: Option<String> = 'walk: loop {
            let mut index = aget(&prop, 1);
            if index.is_true() && alen(&struct_props) == 0 {
                // ignore this list if it is a simple lang-alt tag
                if writable == b"lang-alt" {
                    if let Scalar::ArrayRef(items) = &prop {
                        items.borrow_mut().pop(); // remove lang-alt index
                    }
                    if alen(&prop) < 2 {
                        index = Scalar::Undef;
                    }
                }
                // add language code if necessary
                let lc = hget(&tag_info, b"LangCode");
                if lc.is_true() && !tag_is_ref {
                    tag_key = [tag_key.as_slice(), b"-", &lc.to_bytes()].concat();
                }
            }
            let mut next_struct = hget(&cur, &tag_key);
            if index.is_defined() {
                // the field is a list
                let mut idx = list_index(&index)?;
                if next_struct.is_true() {
                    if next_struct.ref_type() != Some("ARRAY") {
                        break Some(struct_error(2));
                    }
                    cur = next_struct;
                } else {
                    if next_struct.is_defined() {
                        break 'walk Some(OVERWRITE.into());
                    }
                    let list = Scalar::new_array(Vec::new());
                    hset(&cur, &tag_key, list.clone());
                    cur = list;
                }
                next_struct = aget(&cur, idx);
                // the index next_struct was read with
                let mut read_idx = idx;
                // descend into multi-dimensional lists
                let mut i = 2;
                while aget(&prop, i).is_true() {
                    // (from the second level on, next_struct was read with the
                    //  previous level's index; which list it holds then
                    //  depends on the order Perl visits the tags)
                    if read_idx != idx {
                        break 'walk Some(STALE.into());
                    }
                    if next_struct.is_true() {
                        if next_struct.ref_type() != Some("ARRAY") {
                            // (Perl's `last`: another item made this slot a
                            //  structure or value, and which one wins depends
                            //  on the order Perl visits the tags)
                            break 'walk Some(SHAPE.into());
                        }
                        cur = next_struct;
                    } else {
                        // (Perl read next_struct with the previous level's
                        //  index, so check the slot this writes)
                        if aget(&cur, idx).is_defined() {
                            break 'walk Some(OVERWRITE.into());
                        }
                        lists.insert(ref_key(&cur), cur.clone());
                        let list = Scalar::new_array(Vec::new());
                        aset(&cur, idx, list.clone());
                        cur = list;
                    }
                    next_struct = aget(&cur, idx);
                    read_idx = idx;
                    idx = list_index(&aget(&prop, i))?;
                    i += 1;
                }
                if read_idx != idx && may_merge {
                    break 'walk Some(STALE.into());
                }
                if next_struct.ref_type() == Some("HASH") {
                    cur = next_struct; // continue building sub-structure
                } else if alen(&struct_props) > 0 {
                    // (after the nested-list loop, next_struct comes from the
                    //  previous level's index, so check the slot this writes)
                    if aget(&cur, idx).is_defined() {
                        break 'walk Some(OVERWRITE.into());
                    }
                    lists.insert(ref_key(&cur), cur.clone());
                    let h = Scalar::new_hash(PerlHash::new());
                    aset(&cur, idx, h.clone());
                    cur = h;
                } else {
                    lists.insert(ref_key(&cur), cur.clone());
                    if aget(&cur, idx).is_defined() {
                        break 'walk Some(OVERWRITE.into());
                    }
                    aset(&cur, idx, hget(&value_hash, &key));
                    break None;
                }
            } else if next_struct.is_true() {
                if next_struct.ref_type() != Some("HASH") {
                    break Some(struct_error(3));
                }
                cur = next_struct;
            } else if alen(&struct_props) > 0 {
                if next_struct.is_defined() {
                    break 'walk Some(OVERWRITE.into());
                }
                let h = Scalar::new_hash(PerlHash::new());
                hset(&cur, &tag_key, h.clone());
                cur = h;
            } else {
                if next_struct.is_defined() {
                    break 'walk Some(OVERWRITE.into());
                }
                hset(&cur, &tag_key, hget(&value_hash, &key));
                break None;
            }
            prop = ashift(&struct_props);
            if !prop.is_true() {
                break None;
            }
            let t = aget(&prop, 0).to_bytes().into_owned();
            tag_is_ref = false;
            tag_key = if let Some(m) = regex::find_at(b"(.+):(.+)", "", &t, 0)? {
                // tag in variable-namespace tables will have a leading
                // XMP namespace on the tag name.  In this case, add
                // the corresponding group1 name to the tag ID.
                let g = |n| regex::group(&t, &m, n).expect("group").to_vec();
                let mut ns = g(1);
                let x = hget(&std_xlat_ns, &ns);
                if x.is_true() {
                    ns = x.to_bytes().into_owned();
                }
                [b"XMP-", ns.as_slice(), b":", &ucfirst(&g(2))].concat()
            } else {
                ucfirst(&t)
            };
        };
        if let Some(cause) = conflict {
            unordered.insert(si, cause);
        } else if same_ref(&tag_info, &str_info) {
            // just a regular list tag (or an empty structure)
            if old_struct.is_true() {
                // keep tag with lowest numbered key (well, not exactly, since
                // "Tag (10)" is lt "Tag (2)", but at least "Tag" is lt
                // everything else, and this is really what we care about)
                if let Some(k) = list_keys.get(&ref_key(&old_struct)).cloned() {
                    let fo = |k: &[u8]| hget(&file_order, k);
                    if k < key {
                        // keep lowest file order
                        if fo(&k).num_gt(&fo(&key)) {
                            hset(&file_order, &k, fo(&key));
                        }
                        delete_tag(et, &key);
                        continue;
                    }
                    if fo(&key).num_gt(&fo(&k)) {
                        hset(&file_order, &key, fo(&k));
                    }
                    delete_tag(et, &k); // remove tag with greater copy number
                }
            }
            // replace existing value with new list
            let list = hget(&structs, &si);
            hset(&value_hash, &key, list.clone());
            list_keys.insert(ref_key(&list), key.clone()); // save key for this list tag
        } else {
            // save strInfo ref and file order
            let order = hget(&file_order, &key).sub(&Scalar::Float(0.5));
            match var.get_mut(&si) {
                // set file order to just before the first associated flattened tag
                Some(entry) => {
                    if entry.1.num_gt(&hget(&file_order, &key)) {
                        entry.1 = order;
                    }
                }
                None => {
                    var.insert(si.clone(), (str_info.clone(), order));
                }
            }
            // preserve original flattened tags if requested
            if keep_flat {
                let extra = hget(&tag_extra, &key);
                // restore list behaviour of this flattened tag
                if hget(&extra, b"NoList").is_true() {
                    hset(&value_hash, &key, hget(&extra, b"NoList"));
                    hdelete(&extra, b"NoList");
                } else if hget(&extra, b"NoListDel").is_true() {
                    // delete this tag since its value was included another list
                    delete_tag(et, &key);
                }
            } else {
                delete_tag(et, &key); // delete the flattened tag
            }
        }
    }
    for (si, cause) in unordered {
        hdelete(&structs, &si);
        read_past_hash_order(cause, names.remove(&si).expect("a visited structure"));
    }
    // fill in undefined items in lists.  In theory, undefined list items should
    // be fine, but in practice the calling code may not check for this (and
    // historically this wasn't necessary, so do this for backward compatibility)
    for list in lists.values() {
        if let Scalar::ArrayRef(items) = list {
            for item in items.borrow_mut().iter_mut() {
                if !item.is_defined() {
                    *item = Scalar::Str(Vec::new());
                }
            }
        }
    }
    // make a list of all new structures we generated
    let mut si_list: Vec<Vec<u8>> = hkeys(&structs)
        .into_iter()
        .filter(|k| var.contains_key(k))
        .collect();
    // save new structures in the same order they were read from file
    si_list.sort_by(|a, b| {
        var[a]
            .1
            .num_cmp(&var[b].1)
            .expect("file orders are numbers")
    });
    for si in si_list {
        // test to see if a tag for this structure has already been generated
        // (this could happen only if one of the structures in a list was empty)
        let (str_info, order) = var[&si].clone();
        let mut key = hget(&str_info, b"Name").to_bytes().into_owned();
        let mut found = false;
        if hget(&value_hash, &key).is_true() {
            let pattern = [&b"^"[..], &key, br"( \(\d+\))?$"].concat();
            for k in hkeys(&value_hash) {
                if regex::find_at(&pattern, "", &k, 0)?.is_none() {
                    continue;
                }
                if !same_ref(&hget(&value_hash, &k), &hget(&structs, &si)) {
                    continue;
                }
                // (Perl's `foreach $key (@keys)` puts `$key` back to the
                //  structure's Name after the loop, so the file order below
                //  goes to that key, not to the one found here)
                found = true;
                break;
            }
        }
        if !found {
            // otherwise, generate a new tag for this structure
            key = found_tag(et, &str_info, Scalar::from(""), &[])?
                .expect("FoundTag of a structure tag returns its key");
            hset(&value_hash, &key, hget(&structs, &si));
        }
        hset(&file_order, &key, order);
    }
    Ok(())
}
