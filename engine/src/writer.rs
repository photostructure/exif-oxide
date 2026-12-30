//! Ports of subs from `lib/Image/ExifTool/Writer.pl` that the read path
//! reaches (ExifTool autoloads them), in source order.

use md5::Digest;

use crate::exiftool::{add_tag_to_table, make_description, the_raf};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::random_access::RandomAccess;
use crate::reader::{hget, ExifTool};

/// Writer.pl `GetLangInfo($tagInfo, $langCode)`: the tag information for
/// one language of a tag, added to the tag's table on first use.
pub fn get_lang_info(tag_info: &Scalar, lang_code: &[u8]) -> Result<Scalar, PerlError> {
    // make a new tagInfo hash for this locale
    let table = hget(tag_info, b"Table");
    let tag_id = [
        hget(tag_info, b"TagID").to_bytes().as_ref(),
        b"-",
        lang_code,
    ]
    .concat();
    let lang_info = hget(&table, &tag_id);
    if lang_info.is_true() {
        return Ok(lang_info);
    }
    // make a new tagInfo entry for this locale
    let Scalar::HashRef(src) = tag_info else {
        panic!("tag information is a hash: {tag_info:?}")
    };
    let mut h: PerlHash = src.borrow().clone();
    let name = hget(tag_info, b"Name").to_bytes().into_owned();
    h.insert(
        b"Name".to_vec(),
        Scalar::Str([name.as_slice(), b"-", lang_code].concat()),
    );
    let desc = [
        make_description(&name, None)?.as_slice(),
        b" (",
        lang_code,
        b")",
    ]
    .concat();
    h.insert(b"Description".to_vec(), Scalar::Str(desc));
    h.insert(b"LangCode".to_vec(), Scalar::from(lang_code));
    h.insert(b"SrcTagInfo".to_vec(), tag_info.clone()); // save reference to original tagInfo
    let lang_info = Scalar::new_hash(h);
    add_tag_to_table(&table, &tag_id, lang_info.clone(), false)?;
    Ok(lang_info)
}

/// Writer.pl `MakeTiffHeader($w, $h, $cols, $bits, $res, $cmap)`: a
/// little-endian TIFF header for uncompressed image data, at 72 dpi unless
/// `res` is given. A color map (`cmap`, empty for none) of another size than
/// `3 * 2**$bits` or `6 * 2**$bits` bytes is left out.
pub(crate) fn make_tiff_header(
    w: i64,
    h: i64,
    cols: i64,
    bits: i64,
    res: Option<i64>,
    cmap: &[u8],
) -> Vec<u8> {
    // Set32u and Set16u (pack 'V' and 'v')
    let int32u = |v: i64| (v as u32).to_le_bytes();
    let res = int32u(res.unwrap_or(72));
    let colors = 1_usize << bits;
    let cmap = if cmap.len() == 3 * colors {
        // convert to short
        cmap.iter().flat_map(|&b| [b, b]).collect()
    } else if cmap.len() == 6 * colors {
        cmap.to_vec()
    } else {
        Vec::new()
    };
    let has_cmap = !cmap.is_empty();
    let cmo = if has_cmap { 12 } else { 0 }; // offset due to ColorMap IFD entry
    let photometric = match cols {
        _ if has_cmap => 3,
        1 => 1,
        _ => 2,
    };
    let cmap_entry = if has_cmap {
        let count = int32u(3 << bits);
        [&b"\x40\x01\x03\0"[..], &count, b"\xd8\0\0\0"].concat()
    } else {
        Vec::new()
    };
    let bits_per_sample = (bits as u16).to_le_bytes();
    [
        &b"\x49\x49\x2a\0\x08\0\0\0\x0e\0"[..], // 0x00 14 menu entries:
        b"\xfe\x00\x04\0\x01\0\0\0\x00\0\0\0",  // 0x0a SubfileType = 0
        b"\x00\x01\x04\0\x01\0\0\0",            // 0x16 ImageWidth
        &int32u(w),
        b"\x01\x01\x04\0\x01\0\0\0", // 0x22 ImageHeight
        &int32u(h),
        b"\x02\x01\x03\0", // 0x2e BitsPerSample
        &int32u(cols),
        &int32u(if cols == 1 { bits } else { 0xb6 + cmo }),
        b"\x03\x01\x03\0\x01\0\0\0\x01\0\0\0", // 0x3a Compression = 1
        b"\x06\x01\x03\0\x01\0\0\0",           // 0x46 PhotometricInterpretation
        &int32u(photometric),
        b"\x11\x01\x04\0\x01\0\0\0", // 0x52 StripOffsets
        &int32u(0xcc + cmo + cmap.len() as i64),
        b"\x15\x01\x03\0\x01\0\0\0", // 0x5e SamplesPerPixel
        &int32u(cols),
        b"\x16\x01\x04\0\x01\0\0\0", // 0x6a RowsPerStrip
        &int32u(h),
        b"\x17\x01\x04\0\x01\0\0\0", // 0x76 StripByteCounts
        &int32u(w * h * cols * ((bits + 7) / 8)),
        b"\x1a\x01\x05\0\x01\0\0\0", // 0x82 XResolution
        &int32u(0xbc + cmo),
        b"\x1b\x01\x05\0\x01\0\0\0", // 0x8e YResolution
        &int32u(0xc4 + cmo),
        b"\x1c\x01\x03\0\x01\0\0\0\x01\0\0\0", // 0x9a PlanarConfiguration = 1
        b"\x28\x01\x03\0\x01\0\0\0\x02\0\0\0", // 0xa6 ResolutionUnit = 2
        &cmap_entry,                           // 0xb2 ColorMap [optional]
        b"\0\0\0\0",                           // 0xb2+$cmo (no IFD1)
        &bits_per_sample,                      // 0xb6+$cmo BitsPerSample value
        &bits_per_sample,
        &bits_per_sample,
        &res, // 0xbc+$cmo XResolution = 72
        b"\x01\0\0\0",
        &res, // 0xc4+$cmo YResolution = 72
        b"\x01\0\0\0",
        &cmap, // 0xcc or 0xd8 (cmap and data go here)
    ]
    .concat()
}

/// Writer.pl `ImageDataHash($raf, $size)`: add up to `size` bytes from the
/// current file position to the image data hash. False if a read finds
/// nothing, where Perl warns when the caller gave a `$type`.
pub fn image_data_hash(et: &mut ExifTool, mut size: u64) -> bool {
    let Some(hash) = &mut et.image_data_hash else {
        return true;
    };
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    while size != 0 {
        let n = size.min(65536);
        size -= n;
        if raf.read(&mut buff, n as i64) == 0 {
            return false;
        }
        hash.update(&buff);
    }
    true
}

/// Writer.pl `ImageDataHash($raf, undef)`: add the rest of the file, or of
/// `data`, the `$raf` that isn't `$$self{RAF}`, to the image data hash.
pub fn image_data_hash_to_end(et: &mut ExifTool, data: &mut Option<RandomAccess>) {
    if et.image_data_hash.is_none() {
        return;
    }
    let mut buff = Vec::new();
    while the_raf(et, data).read(&mut buff, 65536) != 0 {
        let hash = et.image_data_hash.as_mut().expect("hash");
        hash.update(&buff);
    }
}
