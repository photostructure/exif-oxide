//! Ports of subs from `lib/Image/ExifTool/QuickTimeStream.pl`, in source
//! order: what a Canon CR3, ImageDataHash and an Insta360 trailer need.
//! ProcessMOV sets the ExtractEmbedded option itself for a CR3; the user's own
//! ExtractEmbedded option isn't ported.

use md5::Digest;

use crate::exiftool::{
    get64, get_int, get_tag_info, get_tag_table, handle_tag, options_get, warn, HandleParms,
};
use crate::perl::{PerlError, Scalar};
use crate::reader::{as_offset, hget, new_data_pt, package_var, DirInfo, ExifTool};
use crate::regex;

fn unsupported<T>(what: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `$$et{ee}`: what ParseTag saves of a track's sample tables. `None` in a
/// list is an element that isn't a number: ReadValue returns an empty string
/// when there is nothing to read.
#[derive(Debug, Default)]
pub(crate) struct SampleTables {
    size: Option<Sizes>,
    stco: Option<Vec<Option<i64>>>,
    /// First chunk, and samples per chunk. (ProcessSamples doesn't use the
    /// sample description index.)
    stsc: Option<Vec<(i64, i64)>>,
    stts: Option<Vec<i64>>,
    jpeg: Option<Scalar>,
}

/// The sample sizes: one size for every sample, or each one's.
#[derive(Debug)]
enum Sizes {
    Same(i64, usize),
    Each(Vec<Option<i64>>),
}

impl Sizes {
    fn len(&self) -> usize {
        match self {
            Sizes::Same(_, n) => *n,
            Sizes::Each(sizes) => sizes.len(),
        }
    }

    /// The size of a sample, for arithmetic.
    fn get(&self, i: usize) -> Result<i64, PerlError> {
        let size = match self {
            Sizes::Same(size, n) => (i < *n).then_some(*size),
            Sizes::Each(sizes) => sizes.get(i).copied().flatten(),
        };
        match size {
            Some(size) => Ok(size),
            None => unsupported("sample without a size (a warning on stderr)"),
        }
    }
}

/// `FoundSomething($et, $tagTbl, $time, $dur)`: start a document for a
/// sample.
fn found_something(
    et: &mut ExifTool,
    table: &Scalar,
    time: Option<Scalar>,
    dur: Option<Scalar>,
) -> Result<(), PerlError> {
    let doc = et.member(b"DOC_COUNT").add(&Scalar::Int(1));
    et.set_member(b"DOC_COUNT", doc.clone());
    et.set_member(b"DOC_NUM", doc);
    for (tag, val) in [(&b"SampleTime"[..], time), (b"SampleDuration", dur)] {
        if val.is_some() {
            handle_tag(et, table, tag, val, HandleParms::default())?;
        }
    }
    Ok(())
}

/// ProcessSamples: where each sample starts, or each chunk of samples if we
/// are only interested in calculating the hash, with its size, decoding time
/// and duration.
#[derive(Default)]
struct Samples {
    start: Vec<Option<i64>>,
    size: Vec<i64>,
    time: Vec<Scalar>,
    dur: Vec<Scalar>,
}

/// ProcessSamples: determine sample start offsets from chunk offsets (stco)
/// and sample-to-chunk table (stsc), and sample time/duration from
/// time-to-sample (stts). `None` if it returns.
fn sample_offsets(
    et: &mut ExifTool,
    ee: SampleTables,
    as_chunks: bool,
) -> Result<Option<Samples>, PerlError> {
    let Some(size) = ee.size else {
        return Ok(None);
    };
    let (Some(stco), Some(stsc)) = (ee.stco, ee.stsc.filter(|stsc| !stsc.is_empty())) else {
        return Ok(None);
    };
    let mut stsc = stsc.into_iter().peekable();
    let mut stts = ee.stts.unwrap_or_default().into_iter();
    let (mut time, mut time_count, mut time_delta) = (None, 0, 0);
    if stts.len() > 1 {
        time = Some(0_i64);
        time_count = stts.next().expect("checked");
        time_delta = stts.next().expect("checked");
    }
    let ts = et.member(b"MediaTS");
    let ts = if ts.is_true() { ts } else { Scalar::Int(1) };
    let mut samples = Samples::default();
    let mut chunk_sizes = Vec::new(); // total size of each chunk
    let mut count = 0; // @$start
    let (mut next_chunk, mut samples_per_chunk) = (0, 0);
    for (i_chunk, chunk_start) in (1..).zip(&stco) {
        if i_chunk >= next_chunk {
            if let Some((_, per_chunk)) = stsc.next() {
                samples_per_chunk = per_chunk;
                if let Some((first, _)) = stsc.peek() {
                    next_chunk = *first;
                }
            }
        }
        if (size.len() as i64) < count as i64 + samples_per_chunk {
            warn(et, b"Sample size error", 0)?;
            break;
        }
        let Some(chunk_start) = *chunk_start else {
            break;
        };
        let mut sample_start = chunk_start;
        let mut chunk_size = 0;
        let mut i = 0;
        'sample: loop {
            count += 1;
            if !as_chunks {
                samples.start.push(Some(sample_start));
            }
            if let Some(now) = &mut time {
                while time_count == 0 {
                    if stts.len() < 2 {
                        time = None;
                        break 'sample;
                    }
                    time_count = stts.next().expect("checked");
                    time_delta = stts.next().expect("checked");
                }
                if !as_chunks {
                    samples.time.push(Scalar::Int(*now).div(&ts)?);
                    samples.dur.push(Scalar::Int(time_delta).div(&ts)?);
                }
                *now += time_delta;
                time_count -= 1;
            }
            let this = size.get(count - 1)?;
            chunk_size += this;
            i += 1;
            if i >= samples_per_chunk {
                break;
            }
            sample_start += this;
        }
        chunk_sizes.push(chunk_size);
    }
    if count != size.len() {
        warn(et, b"Incorrect sample start/size count", 0)?;
        return Ok(None);
    }
    if as_chunks {
        samples.start = stco;
        samples.size = chunk_sizes;
    } else {
        samples.size = (0..count).map(|i| size.get(i)).collect::<Result<_, _>>()?;
    }
    Ok(Some(samples))
}

/// `ProcessSamples($et)`: extract metadata from the samples of a track, or
/// add its video or audio data to the image data hash. Not ported: text,
/// `gps `, camm and djmd samples, and an approximate GPSDateTime.
pub(crate) fn process_samples(et: &mut ExifTool) -> Result<(), PerlError> {
    let Some(ee) = et.ee.take() else {
        return Ok(()); // (use only once)
    };
    let ee_opt = options_get(et, "ExtractEmbedded").is_true();
    let mut type_ = et.member(b"HandlerType").to_bytes().into_owned();
    let mut hash = false;
    if type_ == b"vide" {
        // only process specific types of video streams
        hash = et.image_data_hash.is_some();
        // only process specific video types if ExtractEmbedded was used
        // (otherwise we are only here to calculate the audio/video hash)
        // (avcC is saved only if ExtractEmbedded is 2 or higher)
        if ee_opt {
            if ee.jpeg.as_ref().is_some_and(Scalar::is_true) {
                type_ = b"JPEG".to_vec();
            } else if !hash {
                return Ok(());
            }
        }
    } else if type_ == b"soun" {
        hash = et.image_data_hash.is_some();
        if !hash {
            return Ok(());
        }
    } else if !ee_opt {
        return Ok(()); // (don't do hash on other types)
    }

    // process as chunks if we are only interested in calculating hash
    let as_chunks = type_ == b"soun" || type_ == b"vide";
    let Some(samples) = sample_offsets(et, ee, as_chunks)? else {
        return Ok(());
    };
    let table = get_tag_table(b"Image::ExifTool::QuickTime::Stream")?.expect("QuickTime::Stream");
    let meta_format = et.member(b"MetaFormat");
    let meta_format = if meta_format.is_true() {
        meta_format.to_bytes().into_owned()
    } else {
        Vec::new()
    };
    let tell = et.raf.as_mut().expect("open file").tell() as i64;
    // for range-checking samples when hash is done
    let mut mdat = None;
    if hash && et.member(b"MediaDataSize").is_defined() {
        let offset = et.member(b"MediaDataOffset");
        if offset.is_defined() {
            mdat = Some((
                as_offset(&offset)?,
                as_offset(&et.member(b"MediaDataSize"))?,
            ));
        }
    }
    let by_meta_format = package_var("my %Image::ExifTool::QuickTime::processByMetaFormat")?;
    let by_meta_format = hget(&by_meta_format, &type_).is_true();

    // loop through all samples
    for (i, (start, size)) in samples.start.iter().zip(&samples.size).enumerate() {
        // initialize our flags for setting GPSDateTime
        et.delete_member(b"FoundGPSLatitude");
        et.delete_member(b"FoundGPSDateTime");
        let start = start.expect("sample_offsets stops at a chunk without an offset");
        // range check the sample data for hash if necessary
        let mut size = *size;
        if let Some((offset, len)) = mdat {
            let sample = format!("Sample {i} for '");
            let what = [sample.as_bytes(), &type_, b"' data "].concat();
            if start < offset {
                let text = [&what[..], b"is before start of mdat"].concat();
                warn(et, &text, 0)?;
            } else if start + size > offset + len {
                let text = [&what[..], b"runs off end of mdat"].concat();
                warn(et, &text, 0)?;
                size = (offset + len - start).max(0);
            }
        }
        // read the sample data
        if !et.raf.as_mut().expect("open file").seek(start, 0) {
            warn(et, &[b"Seek error in ", &type_[..], b" data"].concat(), 0)?;
            continue;
        }
        let mut buff = Vec::new();
        let n = if as_chunks {
            hash_chunk(et, size)
        } else {
            let n = et.raf.as_mut().expect("open file").read(&mut buff, size) as i64;
            if let Some(md5) = et.image_data_hash.as_mut().filter(|_| hash) {
                md5.update(&buff);
            }
            n
        };
        if n != size {
            warn(et, &[b"Error reading ", &type_[..], b" data"].concat(), 0)?;
            if n == 0 {
                continue;
            }
        }
        if as_chunks {
            continue; // (the Stream table has no `soun` or `vide`)
        }
        let (time, dur) = (samples.time.get(i).cloned(), samples.dur.get(i).cloned());
        if type_ == b"text"
            || (type_ == b"sbtl"
                && meta_format == b"tx3g"
                && regex::is_match_at(br"^..PNDM", "s", &buff)?)
        {
            return unsupported("text samples (Process_text)");
        }
        let tag = if by_meta_format { &meta_format } else { &type_ };
        if by_meta_format && matches!(&tag[..], b"camm" | b"djmd") {
            let name = String::from_utf8_lossy(tag);
            return unsupported(format!("{name} samples"));
        }
        if type_ == b"gps " {
            return unsupported("freeGPS samples (ProcessFreeGPS)");
        }
        if hget(&table, tag).is_true() {
            let val_pt = Scalar::new_scalar_ref(Scalar::Str(buff.clone()));
            let args = Some((val_pt, Scalar::Undef, Scalar::Undef));
            let found = get_tag_info(et, &table, tag, args)?.info().cloned();
            let known = |info: &Scalar| {
                let unknown = hget(info, b"Unknown");
                !by_meta_format
                    || !unknown.is_true()
                    || !options_get(et, "Unknown").num_lt(&unknown)
            };
            if let Some(info) = found.filter(known) {
                found_something(et, &table, time, dur)?;
                let parms = HandleParms {
                    data_pt: Some(new_data_pt(buff)),
                    base: Some(start), // (Base must be set for CR3 files)
                    tag_info: Some(info),
                    ..HandleParms::default()
                };
                handle_tag(et, &table, tag, None, parms)?;
            }
        }
        // generate approximate GPSDateTime if necessary
        if et.member(b"FoundGPSLatitude").is_true() && !et.member(b"FoundGPSDateTime").is_true() {
            return unsupported("approximate GPSDateTime (SetGPSDateTime)");
        }
    }
    // clean up
    et.raf.as_mut().expect("open file").seek(tell, 0); // restore original file position
    et.delete_member(b"DOC_NUM");
    et.set_member(b"HandlerType", Scalar::from(""));
    Ok(())
}

/// Add `size` bytes from the current file position to the image data hash, a
/// block at a time: the number of bytes there were.
fn hash_chunk(et: &mut ExifTool, size: i64) -> i64 {
    let md5 = et.image_data_hash.as_mut().expect("ImageDataHash");
    let raf = et.raf.as_mut().expect("open file");
    let mut buff = Vec::new();
    let mut done = 0;
    while done < size {
        let n = raf.read(&mut buff, (size - done).min(65536));
        if n == 0 {
            break;
        }
        md5.update(&buff);
        done += n as i64;
    }
    done
}

/// ParseTag's `ReadValue($dataPt, $offset, $format, $num, $size)` in list
/// context, for unsigned integers of `bytes` bytes. `None` is the empty
/// string, or undef, that ReadValue returns when it reads nothing.
fn read_list(
    et: &ExifTool,
    data: &[u8],
    offset: i64,
    bytes: usize,
    num: Option<i64>,
) -> Result<Vec<Option<i64>>, PerlError> {
    let size = data.len() as i64 - offset;
    let count = num.unwrap_or(0).min(size / bytes as i64);
    if count < 1 {
        return Ok(vec![None]);
    }
    (0..count)
        .map(|i| {
            let pos = offset + i * bytes as i64;
            Ok(Some(match bytes {
                8 => as_offset(&get64(et, data, pos, false)?)?,
                _ => get_int(et, data, pos, bytes)?,
            }))
        })
        .collect()
}

/// `ParseTag($et, $tag, $dataPt)`: save what ProcessSamples needs of a
/// sample table atom.
pub(crate) fn parse_tag(et: &mut ExifTool, tag: &[u8], data: &[u8]) -> Result<(), PerlError> {
    let len = data.len();
    // unpack('N', substr($$dataPt, $pos)): big-endian, undef past the end
    let unpack = |pos: usize| {
        let bytes = data.get(pos..pos + 4)?;
        Some(i64::from(u32::from_be_bytes(
            bytes.try_into().expect("4 bytes"),
        )))
    };
    if matches!(tag, b"stsz" | b"stco") && len < 4 {
        return unsupported("sample table of fewer than 4 bytes (unpack dies)");
    }
    if tag == b"stsz" || (tag == b"stz2" && len > 12) {
        // read the sample sizes
        let (Some(sz), num) = (unpack(4), unpack(8)) else {
            return unsupported("stsz of fewer than 8 bytes (a warning on stderr)");
        };
        let size = if tag == b"stsz" {
            if sz == 0 {
                Sizes::Each(read_list(et, data, 12, 4, num)?)
            } else {
                let Some(num) = num else {
                    return unsupported("stsz without a count (a warning on stderr)");
                };
                Sizes::Same(sz, num as usize)
            }
        } else {
            match sz & 0xff {
                4 => {
                    let num = num.map(|num| (num + 1) / 2);
                    let mut sizes = Vec::new();
                    for byte in read_list(et, data, 12, 1, num)? {
                        let Some(byte) = byte else {
                            return unsupported("stz2 without sizes (a warning on stderr)");
                        };
                        sizes.push(Some(byte >> 4));
                        sizes.push(Some(byte & 0xff));
                    }
                    Sizes::Each(sizes)
                }
                sz @ (8 | 16) => Sizes::Each(read_list(et, data, 12, sz as usize / 8, num)?),
                _ => Sizes::Each(Vec::new()),
            }
        };
        tables(et).size = Some(size);
    } else if tag == b"stco" || (tag == b"co64" && len > 8) {
        // read the chunk offsets
        let bytes = if tag == b"stco" { 4 } else { 8 };
        let offsets = read_list(et, data, 8, bytes, unpack(4))?;
        tables(et).stco = Some(offsets);
    } else if matches!(tag, b"stsc" | b"stts") && len > 8 {
        // read the sample-to-chunk box, or the time-to-sample box
        let num = unpack(4).expect("more than 8 bytes") as usize;
        let entry = if tag == b"stsc" { 12 } else { 8 };
        if len >= 8 + num * entry {
            let numbers = data[8..8 + num * entry]
                .chunks_exact(4)
                .map(|n| i64::from(u32::from_be_bytes(n.try_into().expect("4 bytes"))));
            if tag == b"stts" {
                tables(et).stts = Some(numbers.collect());
            } else {
                // list of (first-chunk, samples-per-chunk, sample-description-index)
                let numbers: Vec<i64> = numbers.collect();
                let entries = numbers.chunks_exact(3).map(|n| (n[0], n[1]));
                tables(et).stsc = Some(entries.collect());
            }
        }
    } else if tag == b"JPEG" {
        tables(et).jpeg = Some(Scalar::from(data));
    } else if tag == b"gps " && len > 8 {
        // decode Novatek 'gps ' box (ref 2)
        if options_get(et, "ExtractEmbedded").is_true() {
            return unsupported("'gps ' atom (ProcessFreeGPS)");
        }
        // (without ExtractEmbedded, ProcessSamples only forgets the sample
        //  tables)
        et.set_member(b"HandlerType", Scalar::from(tag)); // fake handler type
        et.ee = None;
    } else if tag == b"GPS " {
        return unsupported("'GPS ' atom");
    }
    Ok(())
}

/// `$$et{ee}`, made when it is first used.
fn tables(et: &mut ExifTool) -> &mut SampleTables {
    et.ee.get_or_insert_with(SampleTables::default)
}

/// `ProcessInsta360($et, $dirInfo)`, reading without ExtractEmbedded: check the
/// trailer that ends `$$dirInfo{Offset}` bytes before the end of the file, or
/// at `$$dirInfo{DirEnd}`, and say that the option would read more. Returns 0
/// for no trailer, or 1. Sets DataPos and DirLen. (It always reads
/// `$$et{RAF}`.)
pub(crate) fn process_insta360(
    et: &mut ExifTool,
    dir_info: &mut DirInfo,
) -> Result<i64, PerlError> {
    let mut offset = dir_info.offset.unwrap_or(0);
    let raf = et.raf.as_mut().expect("open file");
    if let Some(dir_end) = dir_info.dir_end.filter(|&end| end != 0) {
        raf.seek(0, 2);
        offset = raf.tell() as i64 - dir_end;
    }
    let mut buff = Vec::new();
    if !(raf.seek(-78 - offset, 2)
        && raf.read(&mut buff, 78) == 78
        && buff[46..] == *b"8db42d694ccc418790edff439fe026bf")
    {
        return Ok(0); // check magic number
    }
    let trail_end = raf.tell() as i64;
    get_tag_table(b"Image::ExifTool::QuickTime::Stream")?;
    let trailer_len = i64::from(u32::from_le_bytes(buff[38..42].try_into().expect("4")));
    if trailer_len > trail_end {
        warn(et, b"Bad Insta360 trailer size", 0)?;
        return Ok(0);
    }
    dir_info.dir_len = Some(trailer_len);
    dir_info.data_pos = Some(trail_end - trailer_len);
    if options_get(et, "Verbose").is_true() || et.member(b"HTML_DUMP").is_true() {
        return unsupported("DumpTrailer");
    }
    if options_get(et, "ExtractEmbedded").is_true() {
        return unsupported("Insta360 records (ExtractEmbedded option)");
    }
    // can arrive here when reading Insta360 trailer on JPEG image (INSP file)
    let text = b"Use ExtractEmbedded option to extract timed metadata from Insta360 trailer";
    warn(et, text, 3)?;
    Ok(1)
}

/// `ScanMediaData($et)`: scan media data for "freeGPS" and GoPro metadata.
/// Neither is ported, so this only looks for them.
pub(crate) fn scan_media_data(et: &mut ExifTool) -> Result<(), PerlError> {
    let block_size = package_var("my $Image::ExifTool::QuickTime::gpsBlockSize")?.to_iv();
    // don't rescan for freeGPS if we already found embedded metadata
    let data_pos = et.member(b"MediaDataOffset");
    if et.member(b"FoundEmbedded").is_true() || !data_pos.is_true() {
        return Ok(());
    }
    let data_len = et.member(b"MediaDataSize");
    if !data_len.is_true() {
        return Ok(());
    }
    let data_len = as_offset(&data_len)?;
    let raf = et.raf.as_mut().expect("open file");
    if !raf.seek(as_offset(&data_pos)?, 0) {
        return Ok(());
    }
    let (mut pos, mut buf2, mut read) = (0, Vec::new(), Vec::new());
    // loop through 'mdat' media data looking for GPS information
    loop {
        let n = block_size.min(data_len - pos);
        let have = buf2.len() as i64;
        if n <= have || raf.read(&mut read, n - have) == 0 {
            return Ok(());
        }
        let buff = [&buf2[..], &read[..]].concat();
        // look for "freeGPS " or GoPro record
        if regex::is_match_at(br"(\0..\0freeGPS |GP\x06\0\0)", "s", &buff)? {
            return unsupported("freeGPS or GoPro data in the media data");
        }
        buf2 = buff[buff.len().saturating_sub(12)..].to_vec();
        pos += buff.len() as i64 - 12;
        // in all of my samples the first freeGPS block is within 2 MB of the start
        // of the mdat, so limit the scan to the first 20 MB to be fast and safe
        if pos >= 20_000_000 {
            return Ok(());
        }
    }
}
