//! Ports of subs from `lib/Image/ExifTool/WriteXMP.pl` that the read path
//! reaches (XMP.pm autoloads them).

use std::collections::{BTreeMap, BTreeSet};

use crate::exiftool::found_tag;
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, DirInfo, ExifTool};
use crate::regex;
use crate::xmp::{found_xmp, process_xmp};

/// `EncodeBase64($data, 1)`: base64 without newlines.
pub(crate) fn encode_base64(data: &[u8]) -> Vec<u8> {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let mut bytes = [0u8; 4];
        bytes[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(bytes);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                DIGITS[(bits >> (18 - 6 * i)) as usize & 63]
            } else {
                b'='
            });
        }
    }
    out
}

/// ParseXMPElement's `$blankInfo`. The maps are ordered because
/// ProcessBlankInfo sorts their keys.
#[derive(Default)]
pub(crate) struct BlankInfo {
    /// `NodeID`: the `rdf:nodeID` of the element being parsed, or of the one
    /// that contains it.
    pub(crate) node_id: Option<Vec<u8>>,
    /// `Prop`: what was found for each nodeID.
    prop: BTreeMap<Vec<u8>, BlankNode>,
    /// How many ParseXMPElement calls are running (not in Perl's hash). Perl
    /// warns on stderr at the 100th ("Deep recursion on subroutine").
    pub(crate) depth: usize,
}

#[derive(Default)]
struct BlankNode {
    /// `Pre`: the property paths that lead to the node.
    pre: BTreeSet<Vec<u8>>,
    /// `Post`: the value and the whole property path for each path after the
    /// node.
    post: BTreeMap<Vec<u8>, (Vec<u8>, Vec<u8>)>,
}

/// `SaveBlankInfo($blankInfo, $propListPt, $val)`: save a property value found
/// in an element with a nodeID. (Reading passes no `$attrs`.)
pub(crate) fn save_blank_info(
    blank_info: &mut BlankInfo,
    prop_list: &[Vec<u8>],
    val: &[u8],
) -> Result<(), PerlError> {
    let prop_path = prop_list.join(&b'/');
    // split the property path at each nodeID
    for m in regex::find_all(b" #([^ /]*)", "", &prop_path)? {
        let id = regex::group(&prop_path, &m, 1).expect("group 1 always takes part");
        // (Perl puts the ID in a pattern without escaping it)
        if id.iter().any(|b| br"\()[]{}?*+|^$".contains(b)) {
            return Err(PerlError::Unsupported(
                "an rdf:nodeID with regular expression characters".into(),
            ));
        }
        let pattern = [&br"^(.*?)/([^/]*) #"[..], id, br"((/.*)?)$"].concat();
        let Some(m) = regex::find_at(&pattern, "", &prop_path, 0)? else {
            return Err(PerlError::Unsupported(
                "internal error parsing nodeID's (a Perl warning)".into(),
            ));
        };
        let group = |n| regex::group(&prop_path, &m, n).expect("groups 1-3 always take part");
        let mut pre = group(1).to_vec();
        let prop = group(2);
        let mut post = group(3).to_vec();
        // the element with the nodeID should be in the path prefix for subject
        // nodes and the path suffix for object nodes
        if prop != b"rdf:Description" {
            if !post.is_empty() {
                post = [b"/", prop, &post].concat();
            } else {
                pre = [&pre[..], b"/", prop].concat();
            }
        }
        let node = blank_info.prop.entry(id.to_vec()).or_default();
        node.pre.insert(pre);
        if !post.is_empty() || !val.is_empty() {
            // save the property value for each unique path suffix
            node.post.insert(post, (val.to_vec(), prop_path.clone()));
        }
    }
    Ok(())
}

/// `ProcessBlankInfo($et, $tagTablePtr, $blankInfo)`: store the properties
/// that SaveBlankInfo saved.
pub(crate) fn process_blank_info(
    et: &mut ExifTool,
    table: &Scalar,
    blank_info: &BlankInfo,
) -> Result<(), PerlError> {
    let mut found = |path: Vec<u8>, val: &[u8]| -> Result<(), PerlError> {
        let props: Vec<Vec<u8>> = regex::split(b"/", "", &Scalar::Str(path), 0)?
            .iter()
            .map(|prop| prop.to_bytes().into_owned())
            .collect();
        found_xmp(et, table, &props, val.to_vec(), None)?;
        Ok(())
    };
    // handle each nodeID separately
    for node in blank_info.prop.values() {
        let mut unused = true;
        // combine property paths for all possible paths through this node
        for pre in &node.pre {
            // there will be no description for the object of a blank node
            if !regex::is_match_at(b"/rdf:Description/", "", pre)? {
                continue;
            }
            for (post, (val, _)) in &node.post {
                found([&pre[..], post].concat(), val)?;
            }
            unused = false;
        }
        // save information from unused properties (if RDF is malformed like f-spot output)
        if unused {
            for (val, prop_path) in node.post.values() {
                found(prop_path.clone(), val)?;
            }
        }
    }
    Ok(())
}

/// `ProcessGSpherical($et, $dirInfo, $tagTablePtr)`: read the XMP of a
/// spherical video.
pub(crate) fn process_gspherical(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    // extract SphericalVideoXML as a block if requested
    if hget(&et.member(b"REQ_TAG_LOOKUP"), b"sphericalvideoxml").is_true() {
        let data_pt = dir_info.data_pt.as_ref().expect("DataPt");
        let block = data_pt.borrow().get(16..).map(Scalar::from);
        let Some(block) = block else {
            return Err(PerlError::Unsupported(
                "SphericalVideoXML of less than 16 bytes (Perl warns)".into(),
            ));
        };
        found_tag(et, &Scalar::from("SphericalVideoXML"), block, &[])?;
    }
    process_xmp(et, dir_info, Some(table))
}
