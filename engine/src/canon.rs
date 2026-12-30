//! Ports of subs from `lib/Image/ExifTool/Canon.pm`, in source order.

use crate::exiftool::{
    do_unpack_std, format_size, found_tag, get_int, get_tag_info, get_tag_table, handle_tag,
    options_get, options_set, process_directory, process_tiff, read_value, set_byte_order,
    toggle_byte_order, warn, HandleParms,
};
use crate::expr::port::{arg, group, numeric_use, string_use, substitute, warn_uninit};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::expr::{EvalSite, Vars};
use crate::perl;
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{as_offset, eval_string, hget, hset, new_data_pt, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}
/// Canon.pm `LensWithTC`: the lens name, with the teleconverter factor
/// (`+ 1.4x` ...) whose short focal length matches, unless the name already
/// ends in one.
fn lens_with_tc(
    env: &mut EvalEnv,
    lens: &Scalar,
    short_focal: &Scalar,
) -> Result<Scalar, PerlError> {
    let text = lens.to_bytes().into_owned();
    let mut out = text.clone();
    if regex::find_at(b"x$", "", &text, 0)?.is_none() {
        if let Some(m) = regex::find_at(br"(\d+)", "", &text, 0)? {
            let sf = group(&text, &m, 1);
            for tc in teleconverters() {
                numeric_use(env, short_focal, "$shortFocal", "subtraction (-)")?;
                if short_focal
                    .sub(&sf.mul(&tc))
                    .abs()
                    .num_gt(&Scalar::Float(0.9))
                {
                    continue;
                }
                if tc.num_gt(&Scalar::Int(1)) {
                    out.extend_from_slice(b" + ");
                    out.extend_from_slice(&tc.to_bytes());
                    out.push(b'x');
                }
                break;
            }
        }
    }
    Ok(Scalar::Str(out))
}

/// The teleconverter factors Canon.pm's lens subs try: `(1, 1.4, 2, 2.8)`.
fn teleconverters() -> [Scalar; 4] {
    [
        Scalar::Int(1),
        Scalar::Float(1.4),
        Scalar::Int(2),
        Scalar::Float(2.8),
    ]
}

/// Canon.pm `CalcSensorDiag`: the sensor diagonal in mm from the rational
/// values of FocalPlaneX/YResolution, or undef when they don't fit the
/// assumptions.
pub(crate) fn calc_sensor_diag(env: &mut EvalEnv, _args: &[Scalar]) -> Result<Scalar, PerlError> {
    // reading $$et{TAG_EXTRA}{...} autovivifies $$et{TAG_EXTRA}
    let tag_extra = match env.reader.member(b"TAG_EXTRA") {
        Some(h @ Scalar::HashRef(_)) => h,
        None | Some(Scalar::Undef) => {
            let h = Scalar::new_hash(PerlHash::new());
            env.reader.set_member(b"TAG_EXTRA", h.clone());
            h
        }
        Some(other) => {
            return Err(PerlError::Unsupported(format!(
                "$$et{{TAG_EXTRA}} is not a hash reference: {other:?}"
            )))
        }
    };
    let extra = |key: &[u8]| match &tag_extra {
        Scalar::HashRef(h) => h.borrow().get(key).cloned().unwrap_or_default(),
        _ => unreachable!(),
    };
    let x_info = extra(b"FocalPlaneXResolution");
    if !x_info.is_true() {
        return Ok(Scalar::Undef);
    }
    let y_info = extra(b"FocalPlaneYResolution");
    if !y_info.is_true() {
        return Ok(Scalar::Undef);
    }
    let rational = |info: &Scalar| match info {
        Scalar::HashRef(h) => Ok(h
            .borrow()
            .get(b"Rational".as_slice())
            .cloned()
            .unwrap_or_default()),
        other => Err(PerlError::Unsupported(format!(
            "TAG_EXTRA entry is not a hash reference: {other:?}"
        ))),
    };
    let xres = rational(&x_info)?;
    let yres = rational(&y_info)?;
    if !(xres.is_true() && yres.is_true()) {
        return Ok(Scalar::Undef);
    }
    let xs = regex::split(br"[ \/]", "", &xres, 0)?;
    let ys = regex::split(br"[ \/]", "", &yres, 0)?;
    let x0 = arg(&xs, 0);
    let x1 = arg(&xs, 1);
    let y0 = arg(&ys, 0);
    let y1 = arg(&ys, 1);
    let thousand = Scalar::Int(1000);
    let zero = Scalar::Int(0);
    // each test of the `and` chain, in order; the chain stops at the first
    // false one
    numeric_use(env, &x0, "$xres[0]", "modulus (%)")?;
    if !x0.modulo(&thousand)?.num_eq(&zero) {
        return Ok(Scalar::Undef);
    }
    numeric_use(env, &y0, "$yres[0]", "modulus (%)")?;
    if !y0.modulo(&thousand)?.num_eq(&zero) {
        return Ok(Scalar::Undef);
    }
    let ge = |a: &Scalar, b: i64| a.num_cmp(&Scalar::Int(b)).is_some_and(|o| o.is_ge());
    let lt = |a: &Scalar, b: i64| a.num_lt(&Scalar::Int(b));
    let tests: [(&Scalar, &str, &str, bool); 8] = [
        (&x0, "$xres[0]", "numeric ge (>=)", true),
        (&y0, "$yres[0]", "numeric ge (>=)", true),
        (&x0, "$xres[0]", "numeric lt (<)", false),
        (&y0, "$yres[0]", "numeric lt (<)", false),
        (&x1, "$xres[1]", "numeric ge (>=)", true),
        (&x1, "$xres[1]", "numeric lt (<)", false),
        (&y1, "$yres[1]", "numeric ge (>=)", true),
        (&y1, "$yres[1]", "numeric lt (<)", false),
    ];
    let limits = [640000, 480000, 10000000, 10000000, 61, 1500, 61, 1000];
    for ((v, name, op, is_ge), limit) in tests.into_iter().zip(limits) {
        numeric_use(env, v, name, op)?;
        let pass = if is_ge { ge(v, limit) } else { lt(v, limit) };
        if !pass {
            return Ok(Scalar::Undef);
        }
    }
    if x1.num_eq(&y1) {
        return Ok(Scalar::Undef);
    }
    let sum = x1.mul(&x1).add(&y1.mul(&y1));
    Ok(perl::sqrt(&sum)?.mul(&Scalar::Float(0.0254)))
}

/// Canon.pm `SwapWords`: swap the 16-bit words of each 32-bit integer in a
/// space-separated list. A ValueConv code reference.
pub(crate) fn swap_words(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let list = arg(args, 0);
    string_use(env, &list, "shift()", "split")?;
    let mut items = perl::split_awk(&list, 0);
    let sixteen = Scalar::Int(16);
    for item in items.iter_mut() {
        numeric_use(env, item, "$_", "right bitshift (>>)")?;
        *item = item
            .shift_right(&sixteen)
            .bit_or(&item.shift_left(&sixteen))
            .bit_and(&Scalar::Int(0xffffffff));
    }
    Ok(perl::join(&Scalar::from(" "), &items))
}

/// Canon.pm `Validate`: whether the first 16-bit word of the data at
/// `$offset` is one of the valid values.
fn validate(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let data_pt = arg(args, 0);
    let offset = arg(args, 1);
    let data_val = get16u(env, &data_pt, &offset)?;
    for val in args.iter().skip(2) {
        // `$val == $dataVal`: Perl reads the right operand first
        numeric_use(env, &data_val, "$dataVal", "numeric eq (==)")?;
        numeric_use(env, val, "$val", "numeric eq (==)")?;
        if val.num_eq(&data_val) {
            return Ok(Scalar::Int(1));
        }
    }
    Ok(Scalar::Undef)
}

/// Canon.pm `ValidateAFInfo`: whether CanonAFInfo data looks valid.
fn validate_af_info(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let data_pt = arg(args, 0);
    let offset = arg(args, 1);
    let size = arg(args, 2);
    let no = Ok(Scalar::Int(0));
    let yes = Ok(Scalar::Int(1));
    numeric_use(env, &size, "$size", "numeric lt (<)")?;
    if size.num_lt(&Scalar::Int(24)) {
        return no;
    }
    let af = get16u(env, &data_pt, &offset)?;
    string_use(env, &af, "$af", "pattern match (m//)")?;
    if regex::find_at(br"^(1|5|7|9|15|45|53)$", "", &af.to_bytes(), 0)?.is_none() {
        return no;
    }
    let at = |env: &mut EvalEnv, n: i64| -> Result<Scalar, PerlError> {
        numeric_use(env, &offset, "$offset", "addition (+)")?;
        get16u(env, &data_pt, &offset.add(&Scalar::Int(n)))
    };
    let w1 = at(env, 4)?;
    let h1 = at(env, 6)?;
    if !(h1.is_true() && w1.is_true()) {
        return no;
    }
    let f1 = w1.div(&h1)?;
    let near = |x: Scalar, target: f64| {
        x.sub(&Scalar::Float(target))
            .abs()
            .num_lt(&Scalar::Float(0.01))
    };
    if near(f1.clone(), 1.33) || near(f1.clone(), 1.67) {
        return yes;
    }
    if near(f1.clone(), 0.75) || near(f1.clone(), 0.60) {
        return yes;
    }
    let w2 = at(env, 8)?;
    let h2 = at(env, 10)?;
    if !(h2.is_true() && w2.is_true()) {
        return no;
    }
    if w1.str_eq(&h1) {
        return no;
    }
    let f2 = w2.div(&h2)?;
    let one = Scalar::Int(1);
    let small = |x: Scalar| x.abs().num_lt(&Scalar::Float(0.01));
    if small(one.sub(&f1.div(&f2)?)) {
        return yes;
    }
    if small(one.sub(&f1.mul(&f2))) {
        return yes;
    }
    no
}

/// `ReadODD($et, $offset)`: the OriginalDecisionData block at an offset in
/// the file, as a scalar reference, or undef (with a warning).
pub fn read_odd(et: &mut ExifTool, offset: &Scalar) -> Result<Scalar, PerlError> {
    if !offset.is_true() {
        return Ok(Scalar::Undef);
    }
    let offset = as_offset(offset)?;
    let Some(raf) = et.raf.as_mut() else {
        return Ok(Scalar::Undef);
    };
    let pos = raf.tell() as i64;
    let mut buff = Vec::new();
    let mut warning: Option<Vec<u8>> = None;
    if raf.seek(offset, 0)
        && raf.read(&mut buff, 8) == 8
        && crate::regex::is_match("/^\\xff{4}.\\0\\0/s", &buff)?
    {
        let mut err = true;
        // must set byte order in case it is different than current byte order
        let old_order = et.byte_order;
        let mut version = get_int(et, &buff, 4, 4)?;
        if version > 20 {
            toggle_byte_order(et);
            // unpack('N',pack('V',$version))
            version = (version as u32).swap_bytes() as i64;
        }
        let raf = et.raf.as_mut().expect("checked");
        let mut buf2 = Vec::new();
        if version == 1 || version == 2 {
            if raf.read(&mut buf2, 24) == 24 {
                buff.extend_from_slice(&buf2);
                let count = if et.byte_order == *b"II" {
                    u32::from_le_bytes(buf2[20..24].try_into().expect("4 bytes"))
                } else {
                    u32::from_be_bytes(buf2[20..24].try_into().expect("4 bytes"))
                } as i64;
                let raf = et.raf.as_mut().expect("checked");
                // read all records if the count is reasonable
                if count != 0 && count < 20 && raf.read(&mut buf2, count * 32) as i64 == count * 32
                {
                    buff.extend_from_slice(&buf2);
                    err = false;
                }
            }
        } else if version == 3 {
            let mut i = 0;
            loop {
                if i == 3 {
                    err = false; // success!
                    break;
                }
                let raf = et.raf.as_mut().expect("checked");
                if raf.read(&mut buf2, 4) != 4 {
                    break;
                }
                buff.extend_from_slice(&buf2);
                let mut len = if et.byte_order == *b"II" {
                    u32::from_le_bytes(buf2[..4].try_into().expect("4 bytes"))
                } else {
                    u32::from_be_bytes(buf2[..4].try_into().expect("4 bytes"))
                } as i64;
                // (the data length includes the length word itself - doh!)
                if i == 2 && len >= 4 {
                    len -= 4;
                }
                // make sure records are a reasonable size (<= 64kB)
                let raf = et.raf.as_mut().expect("checked");
                if !(len <= 0x10000 && raf.read(&mut buf2, len) as i64 == len) {
                    break;
                }
                buff.extend_from_slice(&buf2);
                i += 1;
            }
        } else {
            warning =
                Some(format!("Unsupported original decision data version {version}").into_bytes());
        }
        et.byte_order = old_order;
        if !err {
            if options_get(et, "HtmlDump").is_true() {
                return unsupported("HtmlDump");
            }
            et.raf.as_mut().expect("checked").seek(pos, 0); // restore original file position
            return Ok(Scalar::new_scalar_ref(Scalar::Str(buff)));
        }
    }
    let msg = warning.unwrap_or_else(|| b"Invalid original decision data".to_vec());
    warn(et, &msg, 0)?;
    et.raf.as_mut().expect("checked").seek(pos, 0); // restore original file position
    Ok(Scalar::Undef)
}

/// Canon.pm `PrintLensID`: the lens from LensType, narrowed by the
/// minimum and maximum focal lengths, the maximum aperture and LensModel
/// when several lenses share the LensType, with teleconverter factors.
/// Called by Exif.pm `PrintLensID`.
pub(crate) fn print_lens_id(
    env: &mut EvalEnv,
    print_conv: &Scalar,
    lens_type: &Scalar,
    short_focal: &Scalar,
    long_focal: &Scalar,
    max_aperture: &Scalar,
    lens_model: &Scalar,
) -> Result<Scalar, PerlError> {
    let key = lens_type.to_bytes().into_owned();
    let unknown_type = key == b"-1" || key == b"65535";
    let lens = if unknown_type {
        Scalar::Undef
    } else {
        hget(print_conv, &key)
    };
    let join_or = |v: &[Scalar]| perl::join(&Scalar::from(" or "), v);
    if lens.is_true() {
        let dot = |i: i64| [key.as_slice(), b".", i.to_string().as_bytes()].concat();
        // return this lens unless other lenses have the same LensType
        if !hget(print_conv, &dot(1)).is_true() {
            return lens_with_tc(env, &lens, short_focal);
        }
        let first = substitute(br" or .*", "s", false, &lens.to_bytes(), &mut |_, _| {
            Ok(Vec::new())
        })?
        .0;
        let mut lenses = vec![Scalar::Str(first)];
        let mut i = 1;
        while hget(print_conv, &dot(i)).is_true() {
            lenses.push(hget(print_conv, &dot(i)));
            i += 1;
        }
        let user_lens = crate::reader::package_var("%Image::ExifTool::userLens")?;
        let user: Vec<Scalar> = lenses
            .iter()
            .filter(|l| hget(&user_lens, &l.to_bytes()).is_true())
            .cloned()
            .collect();
        let (mut maybe, mut likely, mut matches): (Vec<Scalar>, Vec<Scalar>, Vec<Scalar>) =
            Default::default();
        let mut tcs: Vec<Scalar> = teleconverters().to_vec();
        if !lens_model.is_defined() {
            warn_uninit(env, "$lensModel", "pattern match (m//)")?;
        }
        let model = lens_model.to_bytes().into_owned();
        if let Some(m) = regex::find_at(br" \+ ((EXTENDER )?RF)?(\d+(\.\d*)?)x\b", "", &model, 0)? {
            tcs = vec![group(&model, &m, 3)];
        }
        let tol = |v: f64| Scalar::Float(v);
        for tc in &tcs {
            for lens in &lenses {
                let text = lens.to_bytes().into_owned();
                let Some(m) = regex::find_at(
                    br"(\d+)(?:-(\d+))?mm.*?(?:[fF]\/?)(\d+(?:\.\d+)?)(?:-(\d+(?:\.\d+)?))?",
                    "",
                    &text,
                    0,
                )?
                else {
                    continue;
                };
                let g = |n| group(&text, &m, n);
                let (mut sf, mut lf, mut sa, mut la) = (g(1), g(2), g(3), g(4));
                if sf.is_true() && !lf.is_true() {
                    lf = sf.clone();
                }
                if sa.is_true() && !la.is_true() {
                    la = sa.clone();
                }
                // account for converter-specific LensType's (ending with " + #.#x")
                if let Some(c) = regex::find_at(br" \+ (\d+(\.\d+)?)x$", "", &text, 0)? {
                    let f = group(&text, &c, 1);
                    sf = sf.mul(&f);
                    numeric_use(env, &lf, "$lf", "multiplication (*)")?;
                    lf = lf.mul(&f);
                    sa = sa.mul(&f);
                    numeric_use(env, &la, "$la", "multiplication (*)")?;
                    la = la.mul(&f);
                }
                numeric_use(env, short_focal, "$shortFocal", "subtraction (-)")?;
                if short_focal.sub(&sf.mul(tc)).abs().num_gt(&tol(0.9)) {
                    continue;
                }
                let mut tclens = text.clone();
                if let Some(c) = regex::find_at(br"^(.*) \+ (RF)?(\d+(\.\d*)?)x$", "", &text, 0)? {
                    if group(&text, &c, 3).to_bytes() != tc.to_bytes() {
                        continue;
                    }
                    // remove the previous entry if it is the same lens (the
                    // name goes into the pattern unquoted, as in Perl)
                    let lns = group(&text, &c, 1).to_bytes().into_owned();
                    let pattern = [b"^".as_slice(), &lns].concat();
                    for list in [&mut maybe, &mut likely, &mut matches] {
                        if let Some(last) = list.last() {
                            if regex::find_at(&pattern, "", &last.to_bytes(), 0)?.is_some() {
                                list.pop();
                            }
                        }
                    }
                } else if tc.num_gt(&Scalar::Int(1)) {
                    tclens.extend_from_slice(b" + ");
                    tclens.extend_from_slice(&tc.to_bytes());
                    tclens.push(b'x');
                }
                let tclens = Scalar::Str(tclens);
                maybe.push(tclens.clone());
                numeric_use(env, &lf, "$lf", "multiplication (*)")?;
                numeric_use(env, long_focal, "$longFocal", "subtraction (-)")?;
                if long_focal.sub(&lf.mul(tc)).abs().num_gt(&tol(0.9)) {
                    continue;
                }
                likely.push(tclens.clone());
                if max_aperture.is_true() {
                    numeric_use(env, max_aperture, "$maxAperture", "numeric lt (<)")?;
                    if max_aperture.num_lt(&sa.mul(tc).sub(&tol(0.18))) {
                        continue;
                    }
                    numeric_use(env, &la, "$la", "multiplication (*)")?;
                    if max_aperture.num_gt(&la.mul(tc).add(&tol(0.18))) {
                        continue;
                    }
                }
                matches.push(tclens);
            }
            if !maybe.is_empty() {
                break;
            }
        }
        if !user.is_empty() {
            // choose the best match if we have more than one
            if user.len() > 1 {
                for try_ in [&matches, &likely, &maybe] {
                    let mut good = Vec::new();
                    for l in try_.iter() {
                        let text = l.to_bytes().into_owned();
                        if hget(&user_lens, &text).is_true() {
                            good.push(l.clone());
                            continue;
                        }
                        // check for a match with the TC string removed
                        if let Some(c) = regex::find_at(br"^(.*) \+ \d+(\.\d+)?x$", "", &text, 0)? {
                            if hget(&user_lens, &group(&text, &c, 1).to_bytes()).is_true() {
                                good.push(l.clone());
                            }
                        }
                    }
                    if !good.is_empty() {
                        return Ok(join_or(&good));
                    }
                }
            }
            // default to the first user-defined lens
            return lens_with_tc(env, &user[0], short_focal);
        }
        // differentiate Sigma Art/Contemporary/Sports models
        if matches.len() > 1 && lens_model.is_true() {
            if let Some(m) = regex::find_at(br"(\| [ACS])", "", &model, 0)? {
                let quoted = regex::quotemeta(&group(&model, &m, 1).to_bytes());
                let mut best = Vec::new();
                for l in &matches {
                    if regex::find_at(&quoted, "", &l.to_bytes(), 0)?.is_some() {
                        best.push(l.clone());
                    }
                }
                if !best.is_empty() {
                    matches = best;
                }
            }
        }
        if matches.is_empty() {
            matches = likely;
        }
        if matches.is_empty() {
            matches = maybe;
        }
        // use the LensModel focal length and aperture if necessary and available
        let mm_f =
            br"(\d+(?:\.\d+)?(?:-\d+(?:\.\d+)?)?) ?mm ?f\/?(\d+(?:\.\d+)?(?:-\d+(?:\.\d+)?)?)";
        if matches.len() > 1 && lens_model.is_true() {
            if let Some(m) = regex::find_at(mm_f, "i", &model, 0)? {
                let (mm, fstop) = (group(&model, &m, 1), group(&model, &m, 2));
                let mut best = Vec::new();
                for l in &matches {
                    let text = l.to_bytes().into_owned();
                    let Some(c) = regex::find_at(mm_f, "i", &text, 0)? else {
                        continue;
                    };
                    let g = |n| group(&text, &c, n);
                    if mm.to_bytes() == g(1).to_bytes() && fstop.to_bytes() == g(2).to_bytes() {
                        best.push(l.clone());
                    }
                }
                if !best.is_empty() {
                    matches = best;
                }
            }
        }
        crate::exif::match_lens_model(&mut matches, lens_model)?;
        if !matches.is_empty() {
            return Ok(join_or(&matches));
        }
    } else if lens_model.is_true()
        && regex::find_at(br"\d", "", &lens_model.to_bytes(), 0)?.is_some()
    {
        // use the lens model as written by the camera; Canon cameras only
        // understand Canon lenses, so "Canon" goes first
        let canon_lens_types =
            crate::reader::package_var("%Image::ExifTool::Canon::canonLensTypes")?;
        if crate::reader::same_ref(print_conv, &canon_lens_types) {
            return Ok(Scalar::Str(
                [b"Canon ".as_slice(), &lens_model.to_bytes()].concat(),
            ));
        }
        return Ok(lens_model.clone());
    }
    let mut out = Vec::new();
    if short_focal.is_true() {
        numeric_use(env, short_focal, "$shortFocal", "sprintf")?;
        out.extend(perl::sprintf(b" %d", std::slice::from_ref(short_focal))?);
        if long_focal.is_true() && {
            numeric_use(env, long_focal, "$longFocal", "numeric ne (!=)")?;
            !long_focal.num_eq(short_focal)
        } {
            out.extend(perl::sprintf(b"-%d", std::slice::from_ref(long_focal))?);
        }
        out.extend_from_slice(b"mm");
    }
    if unknown_type {
        return Ok(Scalar::Str([b"Unknown".as_slice(), &out].concat()));
    }
    Ok(Scalar::Str(
        [b"Unknown (".as_slice(), &key, b")", &out].concat(),
    ))
}

/// Canon.pm `CameraISO`: the CameraISO value as a number or a name. The
/// inverse conversion (a second argument) is Unsupported: it calls
/// ExifTool.pm's `ReverseLookup`, and only writing reaches it.
fn camera_iso(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    if arg(args, 1).is_true() {
        return Err(PerlError::Unsupported(
            "CameraISO inverse conversion (ReverseLookup)".into(),
        ));
    }
    numeric_use(env, &val, "$val", "numeric ne (!=)")?;
    if val.num_eq(&Scalar::Int(0x7fff)) {
        return Ok(Scalar::Undef);
    }
    string_use(env, &val, "$val", "bitwise and (&)")?;
    if val.bit_and(&Scalar::Int(0x4000)).is_true() {
        return Ok(val.bit_and(&Scalar::Int(0x3fff)));
    }
    string_use(env, &val, "$val", "hash element")?;
    let found = match val.to_bytes().as_ref() {
        b"0" => Some(Scalar::from("n/a")),
        b"14" => Some(Scalar::from("Auto High")),
        b"15" => Some(Scalar::from("Auto")),
        b"16" => Some(Scalar::Int(50)),
        b"17" => Some(Scalar::Int(100)),
        b"18" => Some(Scalar::Int(200)),
        b"19" => Some(Scalar::Int(400)),
        b"20" => Some(Scalar::Int(800)),
        _ => None,
    };
    match found {
        Some(v) if v.is_true() => Ok(v),
        _ => {
            string_use(env, &val, "$val", "concatenation (.) or string")?;
            let mut s = b"Unknown (".to_vec();
            s.extend_from_slice(&val.to_bytes());
            s.push(b')');
            Ok(Scalar::Str(s))
        }
    }
}

/// Canon.pm `PrintFocalRange`: "S mm" or "S - L mm", scaled by the optional
/// third argument.
fn print_focal_range(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let short = arg(args, 0);
    let long = arg(args, 1);
    let mut scale = arg(args, 2);
    if !scale.is_true() {
        scale = Scalar::Int(1);
    }
    // `$short == $long`: Perl reads the right operand first
    numeric_use(env, &long, "$long", "numeric eq (==)")?;
    numeric_use(env, &short, "$short", "numeric eq (==)")?;
    // `$short * $scale`: Perl reads the right operand first
    if short.num_eq(&long) {
        numeric_use(env, &scale, "$scale", "multiplication (*)")?;
        string_use(env, &short, "$short", "multiplication (*)")?;
        Ok(Scalar::Str(perl::sprintf(
            b"%.1f mm",
            &[short.mul(&scale)],
        )?))
    } else {
        numeric_use(env, &scale, "$scale", "multiplication (*)")?;
        string_use(env, &short, "$short", "multiplication (*)")?;
        let s = short.mul(&scale);
        string_use(env, &long, "$long", "multiplication (*)")?;
        let l = long.mul(&scale);
        Ok(Scalar::Str(perl::sprintf(b"%.1f - %.1f mm", &[s, l])?))
    }
}

/// `ProcessSerialData($et, $dirInfo, $tagTablePtr)`: read tags one after
/// another, each at the end of the last, until the table runs out.
pub fn process_serial_data(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let offset = dir_info.dir_start.expect("DirStart");
    let size = dir_info.dir_len.expect("DirLen");
    let data_pos = dir_info.data_pos.unwrap_or(0);
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option");
    }
    // temporarily set Unknown option so GetTagInfo() will return existing unknown tags
    let unknown = options_get(et, "Unknown");
    options_set(et, "Unknown", Scalar::Int(1))?;
    // but disable unknown tag generation (because processing ends when we run out of tags)
    et.set_member(b"NO_UNKNOWN", Scalar::Int(1));
    // get default format ('int8u' unless specified)
    let fmt = hget(table, b"FORMAT");
    let default_format = if fmt.is_true() {
        fmt.to_bytes().into_owned()
    } else {
        b"int8u".to_vec()
    };
    let vals = Scalar::new_hash(PerlHash::new()); // %val
    let mut pos: i64 = 0;
    let mut index: i64 = 0;
    while hget(table, index.to_string().as_bytes()).is_true() && pos <= size {
        let Some(tag_info) = get_tag_info(et, table, index.to_string().as_bytes(), None)?
            .info()
            .cloned()
        else {
            break;
        };
        let format_val = hget(&tag_info, b"Format");
        let mut count: i64 = 1;
        let mut format: Vec<u8>;
        if format_val.is_true() {
            format = format_val.to_bytes().into_owned();
            // if ($format =~ /(.*)\[(.*)\]/)
            if let Some(close) = format.iter().rposition(|&b| b == b']') {
                let Some(open) = format[..close].iter().rposition(|&b| b == b'[') else {
                    return unsupported("malformed Format");
                };
                let count_expr = format[open + 1..close].to_vec();
                format.truncate(open);
                let done = eval_string(
                    et,
                    EvalSite::CanonSerialFormat,
                    &count_expr,
                    Vars::SerialFormat {
                        val: vals.clone(),
                        size: Scalar::Int(size),
                    },
                )?;
                match done.result {
                    Ok(c) => count = as_offset(&c)?,
                    Err(_) => return unsupported("Format count died (a warning on stderr)"),
                }
            } else if format == b"string" {
                // allow string with no specified count to run to end of block
                count = if size > pos { size - pos } else { 0 };
            }
        } else {
            format = default_format.clone();
        }
        let len = format_size(&format).filter(|&s| s != 0).unwrap_or(1) * count;
        if pos + len > size {
            break;
        }
        let (val, _) = read_value(
            et,
            &data_pt.borrow(),
            pos + offset,
            &format,
            Some(count),
            Some(size - pos),
            false,
        )?;
        if !val.is_defined() {
            break;
        }
        hset(&vals, index.to_string().as_bytes(), val.clone());
        let subdir = hget(&tag_info, b"SubDirectory");
        if subdir.is_true() {
            let Some(sub_table) = get_tag_table(&hget(&subdir, b"TagTable").to_bytes())? else {
                return unsupported("missing SubDirectory table");
            };
            let bytes = val.to_bytes().into_owned();
            let mut sub = DirInfo {
                dir_len: Some(bytes.len() as i64),
                data_pt: Some(new_data_pt(bytes)),
                data_pos: Some(data_pos + pos),
                dir_start: Some(0),
                ..DirInfo::default()
            };
            process_directory(et, &mut sub, &sub_table, None)?;
        } else if !hget(&tag_info, b"Unknown").is_true() || unknown.is_true() {
            // don't extract zero-length information
            if count != 0 {
                found_tag(et, &tag_info, val, &[])?;
                if et.option("SaveFormat").is_true() || et.option("SaveBin").is_true() {
                    return unsupported("SaveFormat or SaveBin option");
                }
            }
        }
        pos += len;
        index += 1;
    }
    options_set(et, "Unknown", unknown)?; // restore Unknown option
    et.delete_member(b"NO_UNKNOWN");
    Ok(1)
}

/// Canon.pm `PrintAFPoints1D`: the focusing point and the selected points
/// of a 1D-series 8-byte AF point record.
///
/// The point positions and row letters are `my` lists inside the Perl sub,
/// so they are part of its port here rather than extracted data (56-19 A).
fn print_af_points_1d(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let len = perl::length(&val);
    string_use(env, &len, "length($val)", "numeric eq (==)")?;
    if !len.num_eq(&Scalar::Int(8)) {
        return Ok(Scalar::from("Unknown"));
    }
    // list of focus point values for decoding the first byte of the 8-byte
    // record. they are the x/y positions of each bit in the AF point mask
    // (y is upper 3 bits / x is lower 5 bits)
    #[rustfmt::skip]
    const FOCUS_PTS: [u8; 56] = [0,0,
              0x04,0x06,0x08,0x0a,0x0c,0x0e,0x10,         0,0,
      0x21,0x23,0x25,0x27,0x29,0x2b,0x2d,0x2f,0x31,0x33,
    0x40,0x42,0x44,0x46,0x48,0x4a,0x4c,0x4d,0x50,0x52,0x54,
      0x61,0x63,0x65,0x67,0x69,0x6b,0x6d,0x6f,0x71,0x73,  0,0,
              0x84,0x86,0x88,0x8a,0x8c,0x8e,0x90,   0,0,0,0,0
    ];
    const ROWS: &[u8; 56] = b"  AAAAAAA  BBBBBBBBBBCCCCCCCCCCCDDDDDDDDDD  EEEEEEE     ";
    let bytes = val.to_bytes();
    let focus = bytes[0];
    // split //, unpack('b*', substr($val,1)): each byte's bits, low bit first
    let bits = bytes[1..]
        .iter()
        .flat_map(|b| (0..8).map(move |i| b >> i & 1 == 1));
    let (mut focusing, mut points) = (Vec::new(), Vec::new());
    let (mut last_row, mut col) = (None, 0);
    for ((&focus_pt, &row), bit) in FOCUS_PTS.iter().zip(ROWS).zip(bits) {
        col = if last_row == Some(row) { col + 1 } else { 1 };
        last_row = Some(row);
        let name = [&[row][..], col.to_string().as_bytes()].concat();
        if focus == focus_pt {
            focusing = name.clone();
        }
        if bit {
            points.push(name);
        }
    }
    if focusing.is_empty() {
        focusing = if focus == 0xff {
            b"Auto".to_vec()
        } else {
            perl::sprintf(b"Unknown (0x%.2x)", &[Scalar::Int(focus.into())])?
        };
    }
    Ok(Scalar::Str(
        [
            focusing,
            b" (".to_vec(),
            points.join(&b","[..]),
            b")".to_vec(),
        ]
        .concat(),
    ))
}

/// Canon.pm `CanonEv`: a Canon hex-based EV (modulo 0x20, with 0x0c and
/// 0x14 for thirds) as a number.
pub(crate) fn canon_ev(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = arg(args, 0);
    numeric_use(env, &val, "$val", "numeric lt (<)")?;
    let sign = if val.num_lt(&Scalar::Int(0)) {
        val = val.neg();
        Scalar::Int(-1)
    } else {
        Scalar::Int(1)
    };
    string_use(env, &val, "$val", "bitwise and (&)")?;
    let mut frac = val.bit_and(&Scalar::Int(0x1f));
    val = val.sub(&frac);
    if frac.num_eq(&Scalar::Int(0x0c)) {
        frac = Scalar::Int(0x20).div(&Scalar::Int(3))?;
    } else if frac.num_eq(&Scalar::Int(0x14)) {
        frac = Scalar::Int(0x40).div(&Scalar::Int(3))?;
    }
    sign.mul(&val.add(&frac)).div(&Scalar::Int(0x20))
}

/// `ProcessCMT3($et, $dirInfo, $tagTablePtr)`: the maker notes of a CR3,
/// which are a TIFF.
pub fn process_cmt3(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    // extract the static maker notes to copying to other file types if requested
    let requested = options_get(et, "MakerNotes").is_true()
        || hget(&et.member(b"REQ_TAG_LOOKUP"), b"makernotecanon").is_true();
    if requested && dir_info.dir_len.unwrap_or(0) > 8 {
        let data_pt = dir_info.data_pt.clone().expect("DataPt");
        // remove old (unused) trailer
        let (data, _) = substitute(
            br"(II\x2a\0|MM\0\x2a)\0{4,10}$",
            "",
            false,
            &data_pt.borrow(),
            &mut |_, _| Ok(Vec::new()),
        )?;
        // remove TIFF header and append as the Canon makernote trailer
        // (so offsets will be interpreted correctly)
        let Some((header, rest)) = data.split_at_checked(8) else {
            return unsupported("CMT3 of fewer than 8 bytes (a warning on stderr)");
        };
        let val = Scalar::new_scalar_ref(Scalar::Str([rest, header].concat()));
        *data_pt.borrow_mut() = data;
        let uuid = get_tag_table(b"Image::ExifTool::Canon::uuid")?.expect("Canon::uuid");
        found_tag(et, &hget(&uuid, b"CMT3"), val, &[])?;
    }
    process_tiff(et, dir_info, Some(table))
}

/// `ProcessExifInfo($et, $dirInfo, $tagTablePtr)`: the TIFF-format EXIF and
/// maker note records of a CTMD record.
pub fn process_exif_info(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let start = dir_info.dir_start.unwrap_or(0);
    let dir_len = match dir_info.dir_len {
        Some(len) if len != 0 => len,
        _ => data_pt.borrow().len() as i64 - start,
    };
    let dir_end = start + dir_len;
    // loop through TIFF-format EXIF/MakerNote records
    let mut pos = start;
    while pos + 8 < dir_end {
        let len = get_int(et, &data_pt.borrow(), pos, 4)?;
        let tag = get_int(et, &data_pt.borrow(), pos + 4, 4)?.to_string();
        // test size/tag for valid ExifInfo (not EXIF in CRM files)
        if len < 8 || pos + len > dir_end || !hget(table, tag.as_bytes()).is_true() {
            break;
        }
        let parms = HandleParms {
            data_pt: Some(data_pt.clone()),
            base: Some(dir_info.base.unwrap_or(0) + pos + 8), // base for TIFF pointers
            data_pos: Some(-(pos + 8)),                       // (relative to Base)
            start: Some(pos + 8),
            size: Some(len - 8),
            ..HandleParms::default()
        };
        handle_tag(et, table, tag.as_bytes(), None, parms)?;
        pos += len;
    }
    Ok(1)
}

/// `ProcessCTMD($et, $dirInfo, $tagTablePtr)`: the records of Canon Timed
/// MetaData.
pub fn process_ctmd(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let dir_len = data_pt.borrow().len() as i64;
    let mut pos = 0;
    set_byte_order(et, b"II");
    while pos + 6 < dir_len {
        let size = get_int(et, &data_pt.borrow(), pos, 4)?;
        let type_ = get_int(et, &data_pt.borrow(), pos + 4, 2)?.to_string();
        if size < 12 {
            warn(et, b"Short CTMD record", 0)?;
            break;
        }
        if pos + size > dir_len {
            warn(et, b"Truncated CTMD record", 0)?;
            break;
        }
        if hget(table, type_.as_bytes()).is_true() {
            let parms = HandleParms {
                data_pt: Some(data_pt.clone()),
                base: dir_info.base,
                start: Some(pos + 12),
                size: Some(size - 12),
                ..HandleParms::default()
            };
            handle_tag(et, table, type_.as_bytes(), None, parms)?;
        }
        pos += size;
    }
    if pos != dir_len {
        warn(et, b"Error parsing Canon CTMD data", 1)?;
    }
    Ok(1)
}

/// `ProcessFilters($et, $dirInfo, $tagTablePtr)`: the creative filter
/// records, each a list of int32s parameters.
pub fn process_filters(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
    table: &Scalar,
) -> Result<i64, PerlError> {
    let data_pt = dir_info.data_pt.clone().expect("DataPt");
    let mut pos = dir_info.dir_start.expect("DirStart");
    let dir_len = dir_info.dir_len.expect("DirLen");
    let data_pos = dir_info.data_pos.unwrap_or(0);
    let end = pos + dir_len;
    if options_get(et, "Verbose").is_true() {
        return unsupported("Verbose option");
    }
    if dir_len < 8 {
        return Ok(0);
    }
    let data = data_pt.borrow().clone();
    let num_filters = get_int(et, &data, pos + 4, 4)?;
    pos += 8;
    let mut err: Option<String> = None;
    for i in 0..num_filters {
        if pos + 12 > end {
            err = Some(format!("Truncated data for filter {i}"));
            break;
        }
        let size = get_int(et, &data, pos + 4, 4)?;
        let nparm = get_int(et, &data, pos + 8, 4)?;
        let nxt = pos + 4 + size;
        if nxt > end {
            err = Some(format!("Invalid size ({size}) for filter {i}"));
            break;
        }
        pos += 12;
        for j in 0..nparm {
            if pos + 12 > end {
                err = Some(format!("Truncated data for filter {i} param {j}"));
                break;
            }
            let tag = get_int(et, &data, pos, 4)?;
            let count = get_int(et, &data, pos + 4, 4)?;
            pos += 8;
            if pos + 4 * count > end {
                err = Some(format!("Truncated value for filter {i} param {j}"));
                break;
            }
            let (val, _) = read_value(
                et,
                &data,
                pos,
                b"int32s",
                Some(count),
                Some(4 * count),
                false,
            )?;
            handle_tag(
                et,
                table,
                tag.to_string().as_bytes(),
                Some(val),
                HandleParms {
                    data_pt: Some(data_pt.clone()),
                    data_pos: Some(data_pos),
                    start: Some(pos),
                    size: Some(4 * count),
                    ..HandleParms::default()
                },
            )?;
            pos += 4 * count;
        }
        pos = nxt; // step to next filter
    }
    if let Some(err) = err {
        warn(et, err.as_bytes(), 1)?;
    }
    Ok(1)
}

/// ExifTool.pm `Get16u`, which Canon.pm imports.
fn get16u(env: &mut EvalEnv, data_pt: &Scalar, pos: &Scalar) -> Result<Scalar, PerlError> {
    do_unpack_std(env, b'S', data_pt, pos)
}

/// The Canon.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[
    Helper {
        name: "Image::ExifTool::Canon::CalcSensorDiag",
        port: calc_sensor_diag,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Canon::Validate",
        port: validate,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Canon::ValidateAFInfo",
        port: validate_af_info,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Canon::CameraISO",
        port: camera_iso,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Canon::PrintFocalRange",
        port: print_focal_range,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Canon::PrintAFPoints1D",
        port: print_af_points_1d,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::Canon::CanonEv",
        port: canon_ev,
        takes_reader: false,
        one_value: true,
    },
];
