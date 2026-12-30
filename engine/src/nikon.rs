//! Ports of subs from `lib/Image/ExifTool/Nikon.pm`, in source order.

use crate::exiftool::{
    format_size, get_int, get_tag_info, get_tag_table, handle_tag, options_get,
    process_binary_data, read_value, require_module, set_byte_order, substr_bytes, tag_table_keys,
    warn, Found, HandleParms,
};
use crate::expr::port::{arg, group, numeric_use, string_use, substitute};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{
    aitems, hget, hhash, hkeys, hset, new_data_pt, package_var, DirInfo, ExifTool,
};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// The bytes of a string of hex bytes: `$val =~ tr/ //d; unpack 'C*', pack
/// 'H*', $val`.
fn hex_bytes(env: &mut EvalEnv, val: &Scalar) -> Result<Vec<u8>, PerlError> {
    string_use(env, val, "$val", "transliteration (tr///)")?;
    string_use(env, val, "$val", "pack")?;
    let mut hex = val.to_bytes().into_owned();
    hex.retain(|&b| b != b' ');
    perl::pack(b"H*", &[Scalar::Str(hex)])
}

/// Nikon.pm `PrintAFPoints`: the names of the AF points whose bits are set
/// in a string of hex bytes, sorted. `af_points` is a hash by bit number
/// (starting at 1) or an array by bit.
pub(crate) fn print_af_points(
    env: &mut EvalEnv,
    val: &Scalar,
    af_points: &Scalar,
) -> Result<Scalar, PerlError> {
    let dat = hex_bytes(env, val)?;
    let list = match af_points {
        Scalar::ArrayRef(_) => Some(aitems(af_points)),
        _ => None,
    };
    let mut points: Vec<Vec<u8>> = Vec::new();
    // loop through all bytes to find active AF points
    for (i, byte) in dat.iter().enumerate() {
        for j in 0..8 {
            if byte & (1 << j) == 0 {
                continue;
            }
            let point = match &list {
                Some(list) => list.get(i * 8 + j).cloned().unwrap_or_default(),
                None => hget(af_points, (i * 8 + j + 1).to_string().as_bytes()),
            };
            if point.is_defined() {
                points.push(point.to_bytes().into_owned());
            }
        }
    }
    if points.is_empty() {
        return Ok(Scalar::from("(none)"));
    }
    // sort the points and return as comma-separated string
    let pad = |p: &[u8]| [&p[..1], b"0", &p[1..]].concat();
    points.sort_by(|a, b| {
        if a.len() == b.len() {
            a.cmp(b)
        } else if a.len() == 2 {
            pad(a).cmp(b)
        } else {
            a.cmp(&pad(b))
        }
    });
    Ok(Scalar::Str(points.join(&b',')))
}

/// Nikon.pm `GetAFPointGrid` without its inverse, which only the writer
/// uses: the name of a point in a grid of `ncol` columns.
pub(crate) fn get_af_point_grid(
    env: &mut EvalEnv,
    val: &Scalar,
    ncol: i64,
) -> Result<Scalar, PerlError> {
    let ncol = Scalar::Int(ncol);
    numeric_use(env, val, "$val", "addition (+)")?;
    let row = val
        .add(&Scalar::Float(0.5))
        .div(&ncol)?
        .int()
        .bit_and(&Scalar::Int(0xff));
    numeric_use(env, val, "$val", "subtraction (-)")?;
    let col = val.sub(&ncol.mul(&row)).add(&Scalar::Int(1));
    Ok(perl::chr(&Scalar::Int(65).add(&row))?.concat(&col))
}

/// Nikon.pm `PrintAFPointsGrid`: the names of the grid points whose bits
/// are set in a string of hex bytes.
pub(crate) fn print_af_points_grid(
    env: &mut EvalEnv,
    val: &Scalar,
    ncol: i64,
) -> Result<Scalar, PerlError> {
    let dat = hex_bytes(env, val)?;
    let mut points = Vec::new();
    // loop through all bytes to find active AF points
    for (i, byte) in dat.iter().enumerate() {
        for j in 0..8 {
            if byte & (1 << j) != 0 {
                let bit = Scalar::Int((i * 8 + j) as i64);
                points.push(get_af_point_grid(env, &bit, ncol)?);
            }
        }
    }
    if points.is_empty() {
        return Ok(Scalar::from("(none)"));
    }
    Ok(perl::join(&Scalar::from(","), &points))
}

/// What `PrintAFPointsLeftRight` and `PrintAFPointsUpDown` share: the
/// distance of `pos` from the center of `count` positions, followed by
/// `before` or `after`.
fn from_center(
    env: &mut EvalEnv,
    pos: &Scalar,
    name: &str,
    count: i64,
    before: &str,
    after: &str,
) -> Result<Scalar, PerlError> {
    let center = Scalar::Int(count + 1).div(&Scalar::Int(2))?;
    numeric_use(env, pos, name, "numeric eq (==)")?;
    if pos.num_eq(&Scalar::Int(0)) {
        return Ok(Scalar::from("n/a")); // out of focus
    }
    if pos.num_eq(&center) {
        return Ok(Scalar::from("C"));
    }
    // (the callers' values come from an int16u, so they are never NaN)
    let (distance, side) = if pos.num_lt(&center) {
        (center.sub(pos), before)
    } else {
        (pos.sub(&center), after)
    };
    let distance = Scalar::Str(perl::sprintf(b"%d", &[distance])?);
    Ok(distance.concat(&Scalar::from(side)))
}

/// Nikon.pm `PrintAFPointsLeftRight`: a focus column relative to the center.
pub(crate) fn print_af_points_left_right(
    env: &mut EvalEnv,
    col: &Scalar,
    ncol: i64,
) -> Result<Scalar, PerlError> {
    from_center(env, col, "$col", ncol, "L of Center", "R of Center")
}

/// Nikon.pm `PrintAFPointsUpDown`: a focus row relative to the center.
pub(crate) fn print_af_points_up_down(
    env: &mut EvalEnv,
    row: &Scalar,
    nrow: i64,
) -> Result<Scalar, PerlError> {
    from_center(env, row, "$row", nrow, "U from Center", "D from Center")
}

/// Nikon.pm `PrintPC($val, $norm, $fmt, $div)`: a PictureControl value
/// (with 0x80 subtracted).
fn print_pc(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, norm, fmt, div) = (arg(args, 0), arg(args, 1), arg(args, 2), arg(args, 3));
    let or = |v: Scalar, default: Scalar| if v.is_true() { v } else { default };
    numeric_use(env, &val, "$val", "numeric eq (==)")?;
    if val.num_eq(&Scalar::Int(0)) {
        return Ok(or(norm, Scalar::from("Normal")));
    }
    // -127 = custom curve created in Camera Control Pro (show as "User" by D3)
    for (special, text) in [(0x7f, "n/a"), (-128, "Auto"), (-127, "User")] {
        if val.num_eq(&Scalar::Int(special)) {
            return Ok(Scalar::from(text));
        }
    }
    let fmt = or(fmt, Scalar::from("%+d"));
    let quotient = val.div(&or(div, Scalar::Int(1)))?;
    Ok(Scalar::Str(perl::sprintf(&fmt.to_bytes(), &[quotient])?))
}

/// Nikon.pm `LensIDConv`, the `OTHER` sub of `%nikonLensIDs`: the lenses
/// that share a LensID, or the lens that differs from it only in LensFStops,
/// LensIDNumber or bits 4-7 of LensType.
pub(crate) fn lens_id_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, conv) = (arg(args, 0), arg(args, 2));
    if arg(args, 1).is_true() {
        return Ok(Scalar::Undef);
    }
    string_use(env, &val, "$val", "concatenation (.) or string")?;
    let id = val.to_bytes().into_owned();
    let numbered = |i: usize| hget(&conv, &[&id[..], b".", i.to_string().as_bytes()].concat());
    // multiple lenses with the same LensID are distinguished by decimal values
    if numbered(1).is_true() {
        let user_lens = package_var("%Image::ExifTool::userLens")?;
        let lenses: Vec<Scalar> = (1..)
            .map(numbered)
            .take_while(|lens| lens.is_true())
            .collect();
        let (user, vals): (Vec<Scalar>, Vec<Scalar>) = lenses
            .into_iter()
            .partition(|lens| hget(&user_lens, &lens.to_bytes()).is_true());
        let list = if user.is_empty() { vals } else { user };
        return Ok(perl::join(&Scalar::from(" or "), &list));
    }
    // $text =~ s/$pattern/$replacement/, where the replacement may use $1
    let subst = |text: &[u8], pattern: &[u8], replacement: &[u8]| {
        substitute(pattern, "", false, text, &mut |s, m| {
            let kept = m.groups.first().copied().flatten();
            Ok([replacement, kept.map_or(&b""[..], |(a, b)| &s[a..b])].concat())
        })
        .map(|(out, _)| out)
    };
    // grep /^$pat$/, @ids
    let grep = |pat: Vec<u8>, ids: &[Vec<u8>]| -> Result<Vec<Vec<u8>>, PerlError> {
        let pat = [b"^", &pat[..], b"$"].concat();
        let mut found = Vec::new();
        for id in ids {
            if regex::find_at(&pat, "", id, 0)?.is_some() {
                found.push(id.clone());
            }
        }
        Ok(found)
    };
    // Sigma has been changing the LensIDNumber on some new lenses
    // and with some Sigma lenses the LensFStops changes! (argh!)
    // Also, older cameras my not set bits 4-7 of LensType
    let pat = subst(&id, br"^\w+ \w+", b".. ..")?; // ignore LensIDNumber and LensFStops
    let pat = subst(&pat, br"\w(\w)$", b".")?; // ignore bits 4-7 of LensType
    let mut ids = grep(pat, &hkeys(&conv))?;
    ids.sort();
    // first try different LensFStops (2nd value)
    if let Some(good) = grep(subst(&id, br" \w+", b" ..")?, &ids)?.first() {
        return Ok(hget(&conv, good));
    }
    // then try different LensIDNumber (1st value), and then
    // older cameras may not set bits 4-7 of LensType
    for (pattern, replacement) in [(&br"^\w+"[..], &b".."[..]), (br"\w(\w)$", b".")] {
        if let Some(good) = grep(subst(&id, pattern, replacement)?, &ids)?.first() {
            let lens = hget(&conv, good);
            return Ok(Scalar::Str(
                [b"Unknown (", &id[..], b") ", &lens.to_bytes(), b" ?"].concat(),
            ));
        }
    }
    Ok(Scalar::Undef)
}

/// Nikon.pm `FormatString`: a string value without trailing spaces, its
/// words in more sensible case, or cut to the LimitLongValues option.
pub(crate) fn format_string(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    if val.ref_type().is_some() {
        return unsupported("Nikon FormatString of a reference");
    }
    // limit string length (can be very long for some unknown tags)
    let lim = env.reader.option("LimitLongValues");
    string_use(env, &val, "", "numeric gt (>)")?;
    let mut text = val.to_bytes().into_owned();
    if Scalar::Int(text.len() as i64).num_gt(&lim) && !lim.num_lt(&Scalar::Int(5)) {
        let keep = lim.sub(&Scalar::Int(5));
        let start = perl::substr(&val, &Scalar::Int(0), Some(&keep));
        return Ok(start.concat(&Scalar::from("[...]")));
    }
    string_use(env, &val, "$str", "substitution (s///)")?;
    // a substitution on $str: whether it matched
    let subst = |text: &mut Vec<u8>, pattern: &[u8], flags: &str, by: &[u8]| {
        let (out, count) = substitute(pattern, flags, false, text, &mut |_, _| Ok(by.to_vec()))?;
        *text = out;
        Ok::<bool, PerlError>(count > 0)
    };
    // $1\L$2, on every match
    let lower = |text: &mut Vec<u8>, pattern: &[u8]| {
        let (out, count) = substitute(pattern, "", true, text, &mut |s, m| {
            let group = |n: usize| {
                let (a, b) = m.groups[n].expect("both groups always take part");
                &s[a..b]
            };
            Ok([group(0), &group(1).to_ascii_lowercase()].concat())
        })?;
        *text = out;
        Ok::<bool, PerlError>(count > 0)
    };
    let trimmed = subst(&mut text, br"\s+$", "", b"")?; // remove trailing white space
    string_use(env, &val, "$str", "pattern match (m//)")?;
    // Don't change case of non-words (no vowels)
    let mut changed = trimmed;
    if regex::find_at(b"[AEIOUY]", "", &text, 0)?.is_some() {
        // change all letters but the first to lower case,
        // but only in words containing a vowel
        if lower(&mut text, br"\b([AEIOUY])([A-Z]+)")? {
            changed = true;
            // patch for "AF"
            subst(&mut text, br"\bAf\b", "", b"AF")?;
            // patch for a number of models that write improper string
            // terminator for ImageStabilization (VR-OFF, VR-ON)
            subst(&mut text, br"  +.$", "s", b"")?;
        }
        if lower(&mut text, br"\b([A-Z])([A-Z]*[AEIOUY][A-Z]*)")? {
            changed = true;
            subst(&mut text, br"\bRaw\b", "", b"RAW")?; // patch for "RAW"
        }
    }
    Ok(if changed { Scalar::Str(text) } else { val })
}

/// The variables Nikon.pm's `Decrypt` keeps between calls for one encrypted
/// block: `$ci0`, `$cj0` and `$decryptStart`. Every block's first call sets
/// them, so they live only as long as the block.
pub(crate) struct Decryption {
    ci0: i64,
    cj0: i64,
    start: Option<i64>,
}

/// `$ck0`, which `Decrypt` always sets to this
const CK0: i64 = 0x60;

impl Decryption {
    /// The start of `Decrypt` when it is given the serial number and
    /// shutter count.
    pub(crate) fn new(serial: &Scalar, count: &Scalar) -> Result<Decryption, PerlError> {
        let byte = |v: &Scalar| v.bit_and(&Scalar::Int(0xff)).to_iv();
        let key = (0..4).fold(0, |key, i| {
            key ^ byte(&count.shift_right(&Scalar::Int(i * 8)))
        });
        let xlat = aitems(&package_var("my @Image::ExifTool::Nikon::xlat")?);
        let entry = |row: usize, i: i64| aitems(&xlat[row])[i as usize].to_iv();
        Ok(Decryption {
            ci0: entry(0, byte(serial)),
            cj0: entry(1, key),
            start: None,
        })
    }

    /// The rest of `Decrypt`: decrypt `len` bytes of `data` at `start`, in
    /// place. The first call for a block names the start of the encrypted
    /// data, which later calls count from.
    pub(crate) fn decrypt(
        &mut self,
        data: &mut [u8],
        start: i64,
        len: i64,
    ) -> Result<(), PerlError> {
        let len = len.min(data.len() as i64 - start);
        let n = start - *self.start.get_or_insert(start);
        if len <= 0 {
            return Ok(());
        }
        // initialize decryption parameters for this start position
        let steps = i128::from(n) * i128::from(n - 1) / 2 + i128::from(n * CK0);
        let Ok(sum) = i64::try_from(i128::from(self.cj0) + i128::from(self.ci0) * steps) else {
            return unsupported("Decrypt so far into a block that Perl's integers may be floats");
        };
        let mut cj = sum & 0xff;
        let mut ck = (CK0 + n) & 0xff;
        for ch in &mut data[start as usize..(start + len) as usize] {
            cj = (cj + self.ci0 * ck) & 0xff;
            ck = (ck + 1) & 0xff;
            *ch ^= cj as u8;
        }
        Ok(())
    }
}

/// Nikon.pm `SerialKey`: the serial number as a decryption key.
fn serial_key(et: &ExifTool, serial: Scalar) -> Result<Scalar, PerlError> {
    // use serial number as key if integral
    if !serial.is_defined() || regex::find_at(br"^\d+$", "", &serial.to_bytes(), 0)?.is_some() {
        return Ok(serial);
    }
    let model = et.member(b"Model");
    if regex::find_at(br"\bD50$", "", &model.to_bytes(), 0)?.is_some() {
        return Ok(Scalar::Int(0x22)); // D50 (ref 8)
    }
    Ok(Scalar::Int(0x60)) // D200 (ref 10), D40X (ref PH), etc
}

/// `$$hash{key}` where `ref $hash eq 'HASH'`, else undef.
fn hget_if_hash(hash: &Scalar, key: &[u8]) -> Scalar {
    match hash {
        Scalar::HashRef(_) => hget(hash, key),
        _ => Scalar::Undef,
    }
}

/// Nikon.pm `GetTagEnd`: the offset of the end of a tag's value, undef if it
/// can't be determined.
fn get_tag_end(table: &Scalar, tag_id: &[u8], ignore_subdir: bool) -> Result<Scalar, PerlError> {
    let mut tag_info = hget(table, tag_id);
    if let Scalar::ArrayRef(_) = &tag_info {
        tag_info = aitems(&tag_info).swap_remove(0);
    }
    // (can't pre-determine position of offset-based subdirectories)
    if ignore_subdir && hget_if_hash(&tag_info, b"SubDirectory").is_true() {
        return Ok(Scalar::Undef);
    }
    let format = [hget_if_hash(&tag_info, b"Format"), hget(table, b"FORMAT")]
        .into_iter()
        .find(Scalar::is_true)
        .unwrap_or_else(|| Scalar::from("int8u"))
        .to_bytes()
        .into_owned();
    let (format, count) = match regex::find_at(br"\[(\d+)\]$", "", &format, 0)? {
        Some(m) => (format[..m.start].to_vec(), group(&format, &m, 1)),
        None => (format, Scalar::Int(1)),
    };
    let Some(size) = format_size(&format).filter(|&size| size != 0) else {
        return Ok(Scalar::Undef);
    };
    let id = Scalar::from(tag_id).int();
    Ok(id.add(&Scalar::Int(size).mul(&count)))
}

/// The tag IDs of a table in numerical order.
fn sorted_tag_ids(table: &Scalar) -> Vec<Vec<u8>> {
    let mut ids = tag_table_keys(table);
    let number = |id: &[u8]| Scalar::from(id).to_nv();
    ids.sort_by(|a, b| number(a).total_cmp(&number(b)));
    ids
}

/// Nikon.pm `InitEncryptedSubdir`: set the KnownStart and KnownEnd limits of
/// the tags in an encrypted table, in the SubDirectory of its tag and, for a
/// table of offsets, in each SubDirectory of the table.
fn init_encrypted_subdir(tag_info: &Scalar, table: &Scalar) -> Result<(), PerlError> {
    // for encrypted NIKON_OFFSETS tables we loop through all SubDirectory tags in this table
    // and set the KnownEnd for each of these according to the last tag in the child tables
    let vars = hhash(table, b"VARS");
    if hget(&vars, b"NIKON_OFFSETS").is_true() && !hget(&vars, b"NIKON_INITIALIZED").is_true() {
        hset(&vars, b"NIKON_INITIALIZED", Scalar::Int(1));
        for tag_id in tag_table_keys(table) {
            let subdir = hget_if_hash(&hget(table, &tag_id), b"SubDirectory");
            if !subdir.is_true() {
                continue;
            }
            let name = hget(&subdir, b"TagTable").to_bytes().into_owned();
            let child = get_tag_table(&name)?.expect("a table or Unsupported");
            let last = sorted_tag_ids(&child).pop().expect("a table with tags");
            hset(&subdir, b"KnownEnd", get_tag_end(&child, &last, true)?);
        }
    }
    // for other encrypted Nikon tables we set the KnownStart/KnownEnd entries in the
    // SubDirectory of the parent tag
    if hget(tag_info, b"NikonInitialized").is_true() {
        return Ok(());
    }
    hset(tag_info, b"NikonInitialized", Scalar::Int(1));
    let subdir = hget(tag_info, b"SubDirectory");
    let start = Scalar::Int(hget(&subdir, b"DecryptStart").to_iv());
    let mut tag_ids = sorted_tag_ids(table);
    let dir_offset = hget(&subdir, b"DirOffset");
    let off = if dir_offset.is_defined() {
        dir_offset.add(&start) // (DirOffset, if specified, is relative to DecryptStart)
    } else {
        // ignore tags that come before the start of encryption
        tag_ids.retain(|id| !Scalar::from(&id[..]).num_lt(&start));
        Scalar::Int(0)
    };
    let (Some(first), Some(last)) = (tag_ids.first(), tag_ids.last()) else {
        hset(&subdir, b"KnownStart", start.clone());
        hset(&subdir, b"KnownEnd", start);
        return Ok(());
    };
    let first = Scalar::from(&first[..]);
    if first.add(&off).num_gt(&start) {
        hset(&subdir, b"KnownStart", first.int().add(&off));
    }
    let end = get_tag_end(table, last, false)?;
    if !end.is_defined() {
        return unsupported("Internal error setting KnownEnd (a warning on stderr)");
    }
    hset(&subdir, b"KnownEnd", end.add(&off));
    Ok(())
}

/// Nikon.pm `PrepareNikonOffsets` in its piecewise mode, the one a read uses
/// without the Unknown option: decrypt the offsets in a table of
/// subdirectories, set the length of each subdirectory, and decrypt the
/// known part of each.
fn prepare_nikon_offsets(
    et: &mut ExifTool,
    data: &mut [u8],
    table: &Scalar,
    start: i64,
    decryption: &mut Decryption,
) -> Result<(), PerlError> {
    let offset = hget(&hget(table, b"VARS"), b"NIKON_OFFSETS").to_iv();
    let data_len = data.len() as i64;
    if offset + 4 > data_len || offset < start {
        return Ok(());
    }
    let dpos = offset + 4; // decrypt up to NumberOffsets
    decryption.decrypt(data, start, dpos - start)?;
    let num_offsets = get_int(et, data, offset, 4)?;
    let more = num_offsets * 4; // more bytes to decrypt entire offsets table
    if offset + 4 + more > data_len {
        return Ok(());
    }
    decryption.decrypt(data, dpos, more)?;
    // extract non-zero offsets
    let mut offsets = Vec::new();
    for i in 0..num_offsets {
        let pos = offset + 4 + 4 * i;
        let off = get_int(et, data, pos, 4)?;
        if off != 0 {
            offsets.push((off, pos));
        }
    }
    // sort offsets in ascending order, and use the differences to calculate
    // directory lengths and update the SubDirectory DirLen's accordingly
    offsets.sort_unstable();
    for (i, &(off, pos)) in offsets.iter().enumerate() {
        let len = offsets.get(i + 1).map_or(data_len, |next| next.0) - off;
        let tag_id = pos.to_string().into_bytes();
        let mut tag_info = hget(table, &tag_id);
        if tag_info.is_true() && !hget_if_hash(&tag_info, b"AlwaysDecrypt").is_true() {
            tag_info = match get_tag_info(et, table, &tag_id, None)? {
                Found::Info(info) => info,
                _ => Scalar::Undef,
            };
        }
        // set DirLen in SubDirectory entry
        let subdir = hget_if_hash(&tag_info, b"SubDirectory");
        if subdir.is_defined() {
            hset(&subdir, b"DirLen", Scalar::Int(len));
        }
        if !tag_info.is_true() || hget_if_hash(&tag_info, b"Unknown").is_true() {
            continue;
        }
        // decrypt data piecewise as necessary
        let mut n = len;
        let known_end = hget_if_hash(&subdir, b"KnownEnd");
        if known_end.is_true() {
            n = known_end.to_iv();
            if n > len {
                if !hget(&tag_info, b"AlwaysDecrypt").is_true() {
                    let name = hget(&tag_info, b"Name").to_bytes().into_owned();
                    warn(et, &[b"Data too short for ", &name[..]].concat(), 1)?;
                }
                n = len;
            }
        }
        decryption.decrypt(data, off, n)?;
    }
    Ok(())
}

/// `ProcessNikonEncrypted($et, $dirInfo, $tagTablePtr)`: decrypt a data block
/// and process it as binary data.
pub fn process_nikon_encrypted(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let serial = et.member(b"NikonSerialKey");
    let count = et.member(b"NikonCountKey");
    let integral = |v: &Scalar| -> Result<bool, PerlError> {
        Ok(v.is_defined() && regex::find_at(br"^\d+$", "", &v.to_bytes(), 0)?.is_some())
    };
    if !(integral(&serial)? && integral(&count)?) {
        let msg = match (serial.is_defined(), count.is_defined()) {
            (true, true) if integral(&serial)? => Some("invalid ShutterCount"),
            (true, true) => Some("invalid SerialNumber"),
            (true, false) => Some("no ShutterCount"),
            (false, true) => Some("no SerialNumber"),
            (false, false) => None,
        };
        if let Some(msg) = msg {
            let msg = format!("Can't decrypt Nikon information ({msg} key)");
            warn(et, msg.as_bytes(), 0)?;
        }
        et.delete_member(b"NikonSerialKey");
        et.delete_member(b"NikonCountKey");
        return Ok(0);
    }
    if et.option("Verbose").is_true() {
        return unsupported("Verbose option");
    }
    if et.option("Unknown").num_gt(&Scalar::Int(1)) {
        // (decrypt mode 2, which decrypts all the data)
        return unsupported("Unknown option on encrypted Nikon data");
    }
    let old_order = (et.byte_order, et.byte_order_set);
    let dir_start = dir_info.dir_start.expect("DirStart");
    let mut data = substr_bytes(
        &dir_info.data_pt.as_ref().expect("DataPt").borrow(),
        dir_start,
        dir_info.dir_len.expect("DirLen"),
    );
    let mut decryption = Decryption::new(&serial, &count)?;
    let (mut start, mut offset, mut len) = (0, 0, 0);
    let mut did_decrypt = false;
    let tag_info = dir_info.tag_info.clone().unwrap_or_default();
    let subdir = hget_if_hash(&tag_info, b"SubDirectory");
    if subdir.is_true() {
        // initialize SubDirectory entries used in encryption (KnownStart, KnownEnd)
        init_encrypted_subdir(&tag_info, table)?;
        start = hget(&subdir, b"DecryptStart").to_iv();
        // DirOffset, if specified, is the offset to the start of the
        // directory relative to start of encrypted data
        let dir_offset = hget(&subdir, b"DirOffset");
        if dir_offset.is_defined() {
            offset = dir_offset.to_iv() + start;
        }
        // must set byte ordering before calling PrepareNikonOffsets()
        let order = hget(&subdir, b"ByteOrder");
        if order.is_true() {
            set_byte_order(et, &order.to_bytes());
        }
        // prepare for processing NIKON_OFFSETS directory if necessary
        if hget(&hget(table, b"VARS"), b"NIKON_OFFSETS").is_true() {
            prepare_nikon_offsets(et, &mut data, table, start, &mut decryption)?;
            did_decrypt = true;
        } else {
            let known_start = hget(&subdir, b"KnownStart");
            if known_start.is_true() {
                // initialize decryption parameters for address DecryptStart address
                decryption.decrypt(&mut data, start, 0)?;
                // change decryption start to skip unnecessary data
                start = known_start.to_iv();
            }
            let known_end = hget(&subdir, b"KnownEnd");
            if known_end.is_true() {
                len = known_end.to_iv() - start;
            }
        }
    }
    let max_len = data.len() as i64 - start;
    // decrypt all the data unless the length was specified
    if len == 0 || len >= max_len {
        len = max_len;
    }
    if !did_decrypt {
        decryption.decrypt(&mut data, start, len)?;
    }
    // process the decrypted information
    let mut subdir_info = DirInfo {
        dir_start: Some(offset),
        dir_len: Some(data.len() as i64 - offset),
        dir_name: dir_info.dir_name.clone(),
        data_pos: Some(dir_info.data_pos.unwrap_or(0) + dir_start),
        base: dir_info.base,
        data_pt: Some(new_data_pt(data)),
        ..DirInfo::default()
    };
    let result = process_binary_data(et, &mut subdir_info, table)?;
    (et.byte_order, et.byte_order_set) = old_order;
    Ok(result)
}

/// Nikon.pm `PrescanExif`: the values of the tags in `tags` that the
/// directory holds, put there before the directory is processed.
fn prescan_exif(
    et: &mut ExifTool,
    dir_info: &DirInfo,
    tags: &mut [(i64, Scalar)],
) -> Result<(), PerlError> {
    let mut data = dir_info.data_pt.as_ref().expect("DataPt").borrow().clone();
    let mut data_pos = dir_info.data_pos.unwrap_or(0);
    let mut data_len = dir_info.data_len.expect("DataLen");
    let mut dir_start = dir_info.dir_start.unwrap_or(0);
    let base = dir_info.base.unwrap_or(0);
    // `$raf->Seek($pos,0) and $raf->Read($buff,$len) == $len`
    let read_file = |et: &mut ExifTool, pos: i64, len: i64| {
        let raf = et.raf.as_mut().filter(|_| dir_info.raf)?;
        let mut buff = Vec::new();
        (raf.seek(pos, 0) && raf.read(&mut buff, len) as i64 == len).then_some(buff)
    };

    // get number of entries in IFD
    let mut num_entries = 0;
    if dir_start >= 0 && dir_start <= data_len - 2 {
        num_entries = get_int(et, &data, dir_start, 2)?;
        // read from file if necessary
        if dir_start + 2 + 12 * num_entries > data_len {
            num_entries = 0;
        }
    }
    // read IFD from file if necessary
    if num_entries == 0 {
        data_pos += dir_start; // read data from the start of the directory
        let Some(mut dir) = read_file(et, data_pos + base, 2) else {
            return Ok(());
        };
        num_entries = get_int(et, &dir, 0, 2)?;
        let Some(entries) = read_file(et, data_pos + base + 2, 12 * num_entries) else {
            return Ok(());
        };
        dir.extend(entries);
        // update variables for the newly loaded IFD (already updated dataPos)
        data = dir;
        data_len = data.len() as i64;
        dir_start = 0;
    }
    let format_size = package_var("@Image::ExifTool::Exif::formatSize")?;
    let format_name = package_var("@Image::ExifTool::Exif::formatName")?;
    let (format_size, format_name) = (aitems(&format_size), aitems(&format_name));
    // loop through Nikon MakerNote IFD entries
    for index in 0..num_entries {
        let entry = dir_start + 2 + 12 * index;
        let tag_id = get_int(et, &data, entry, 2)?;
        // only extract required tags
        let Some((_, value)) = tags.iter_mut().find(|(id, _)| *id == tag_id) else {
            continue;
        };
        let format = get_int(et, &data, entry + 2, 2)?;
        if !(1..=13).contains(&format) {
            continue;
        }
        let count = get_int(et, &data, entry + 4, 4)?;
        let size = count * format_size[format as usize].to_iv();
        let format = format_name[format as usize].to_bytes().into_owned();
        let read = |et: &ExifTool, data: &[u8], pos: i64| {
            read_value(et, data, pos, &format, Some(count), Some(size), false).map(|(v, _)| v)
        };
        let mut value_ptr = entry + 8; // pointer to value within data
        if size > 4 {
            if size > 0x1000000 {
                continue; // set a reasonable limit on data size (16MB)
            }
            // convert offset to pointer in data
            // (don't yet handle EntryBased or FixOffsets)
            value_ptr = get_int(et, &data, value_ptr, 4)? - data_pos;
            if value_ptr < 0 || value_ptr + size > data_len {
                if let Some(buff) = read_file(et, base + value_ptr + data_pos, size) {
                    *value = read(et, &buff, 0)?;
                }
                continue;
            }
        }
        *value = read(et, &data, value_ptr)?;
    }
    Ok(())
}

/// `ProcessNikonCaptureOffsets($et, $dirInfo, $tagTablePtr)`: a count, then
/// 12 bytes per offset.
pub fn process_nikon_capture_offsets(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let data = data_pt.borrow().clone();
    let dir_start = dir_info.dir_start.expect("DirStart");
    let dir_len = dir_info.dir_len.expect("DirLen");
    let mut success = 0;
    if dir_len <= 2 {
        return Ok(0);
    }
    let count = get_int(et, &data, dir_start, 2)?;
    if count == 0 || count * 12 + 2 > dir_len {
        return Ok(0);
    }
    for index in 0..count {
        let pos = dir_start + 12 * index + 2;
        let tag_id = get_int(et, &data, pos, 4)?;
        let value = get_int(et, &data, pos + 4, 4)?;
        let found = handle_tag(
            et,
            table,
            tag_id.to_string().as_bytes(),
            Some(Scalar::Int(value)),
            HandleParms {
                index: Some(index),
                data_pt: Some(data_pt.clone()),
                start: Some(pos),
                size: Some(12),
                ..HandleParms::default()
            },
        )?;
        if found.is_some() {
            success = 1;
        }
    }
    Ok(success)
}

/// `ProcessNikon($et, $dirInfo, $tagTablePtr)`: the Nikon maker notes, with
/// the serial number and shutter count that decrypt parts of them known
/// before the first tag is read.
pub fn process_nikon(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    // pre-scan IFD to get SerialNumber (0x001d) and ShutterCount (0x00a7) for use in decryption
    let mut need_tags = [(0x001d, Scalar::Int(0)), (0x00a7, Scalar::Undef)];
    prescan_exif(et, dir_info, &mut need_tags)?;
    let [(_, serial), (_, count)] = need_tags;
    let serial = serial_key(et, serial)?;
    et.set_member(b"NikonSerialKey", serial);
    et.set_member(b"NikonCountKey", count);

    // process Nikon makernotes
    let result = crate::exif::process_exif(et, dir_info, table)?;
    et.delete_member(b"NikonSerialKey");
    et.delete_member(b"NikonCountKey");
    Ok(result)
}

/// `ProcessNikonApp($et, $dirInfo)`, reading: the "NIKON APP" trailer that
/// ends `$$dirInfo{Offset}` bytes before the end of the file, which holds
/// XMP. Sets DataPos and DirLen. Always reads `$$et{RAF}`.
pub(crate) fn process_nikon_app(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    let offset = dir_info.offset.unwrap_or(0);
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    // check magic number
    if !(raf.seek(-20 - offset, 2)
        && raf.read(&mut buff, 20) == 20
        && buff.ends_with(b"\0\0\0\0\0\0/NIKON APP"))
    {
        return Ok(0);
    }
    let file_end = raf.tell() as i64;
    let int32u = |b: &[u8]| i64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let trailer_len = int32u(&buff);
    if trailer_len > file_end {
        warn(et, b"Bad NikonApp trailer size", 0)?;
        return Ok(0);
    }
    dir_info.dir_len = Some(trailer_len);
    dir_info.data_pos = Some(file_end - trailer_len);
    if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
        return unsupported("DumpTrailer");
    }
    let raf = et.raf.as_mut().expect("open file");
    if !(trailer_len >= 0x40
        && raf.seek(file_end - trailer_len, 0)
        && raf.read(&mut buff, 0x40) == 0x40
        && buff.windows(10).any(|w| w == b"NIKON APP\0"))
    {
        warn(et, b"Error reading NikonApp trailer", 0)?;
        return Ok(0);
    }
    et.set_member(b"SET_GROUP0", Scalar::from("NikonApp"));
    while et.raf.as_mut().expect("open file").read(&mut buff, 8) == 8 {
        let (id, len) = (int32u(&buff), int32u(&buff[4..]));
        if len & 0x8000_0000 != 0 {
            warn(et, b"Invalid NikonApp record length", 0)?;
            break;
        }
        if id == 0 && len == 0 {
            break;
        }
        if et.raf.as_mut().expect("open file").read(&mut buff, len) as i64 != len {
            warn(et, b"Truncated NikonApp record", 0)?;
            break;
        }
        if id == 1 {
            require_module("Image::ExifTool::XMP")?;
            let mut info = DirInfo {
                data_pt: Some(new_data_pt(buff.clone())),
                ..DirInfo::default()
            };
            crate::xmp::process_xmp(et, &mut info, None)?;
        } else {
            // (haven't seen any other types of records)
            warn(et, format!("Unknown NikonApp record {id}").as_bytes(), 0)?;
            break;
        }
    }
    et.delete_member(b"SET_GROUP0");
    Ok(1)
}

/// The Nikon.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::Nikon::PrintPC",
    port: print_pc,
    takes_reader: false,
    one_value: true,
}];
