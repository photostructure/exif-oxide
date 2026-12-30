//! Hand-ported table code from RIFF.pm's tables, in source order.

use crate::exiftool::{convert_unix_time, do_unpack_std};
use crate::expr::port::{arg, group, numeric_use, reader_call, string_use, substitute};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, sprintf, unpack, Match, PerlError, Scalar};
use crate::reader::{hget, hset};
use crate::regex;
use crate::riff::convert_timecode;

use super::exif::{elem, get, get_list, put};
use super::olympus::split_val;

fn unsupported<T>(why: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// `$text =~ s/pattern//`, or with `g`.
fn removed(pattern: &[u8], global: bool, text: &[u8]) -> Result<Vec<u8>, PerlError> {
    Ok(substitute(pattern, "", global, text, &mut |_, _| Ok(Vec::new()))?.0)
}

/// RIFF::Main labl and note ValueConv: the cue point's number and text.
fn cue_point_text(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    if val.len() < 4 {
        return unsupported("cue point text without a number (Perl warns)");
    }
    let text = removed(br"\0+$", false, &val[4..])?;
    let number = elem(&unpack(b"V", &val)?, 0);
    Ok(Scalar::Str([&number.to_bytes()[..], b" ", &text].concat()))
}

/// RIFF::Main ltxt ValueConv.
fn labeled_text(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let mut a = unpack(b"VVa4vvvv", &val)?;
    if val.len() < 18 {
        return unsupported("LabeledText with too few values (Perl warns)");
    }
    let quote = Scalar::from("'");
    a[2] = quote.concat(&a[2]).concat(&quote);
    // remove null terminator
    a.push(Scalar::Str(removed(br"\0+$", false, &val[18..])?));
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// RIFF::Main fact RawConv: `Get32u(\$val, 0)`.
fn number_of_samples(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = Scalar::new_scalar_ref(get(env, "val"));
    do_unpack_std(env, b'L', &val, &Scalar::Int(0))
}

/// RIFF::BroadcastExt DateTimeOriginal ValueConv.
fn broadcast_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let text: Vec<u8> = val
        .iter()
        .map(|&b| if b == b'-' { b':' } else { b })
        .collect();
    let mut spaced = |s: &[u8], m: &Match| Ok([&group(s, m, 1).to_bytes()[..], b" "].concat());
    let (text, _) = substitute(br"^(\d{4}:\d{2}:\d{2})", "", false, &text, &mut spaced)?;
    Ok(Scalar::Str(text))
}

/// RIFF::BroadcastExt TimeReference ValueConv: a 64-bit integer.
fn time_reference(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    if v.len() < 2 {
        return unsupported("TimeReference with one value (Perl warns)");
    }
    Ok(v[0].add(&v[1].mul(&Scalar::Int(4294967296))))
}

/// RIFF::BroadcastExt BWF_UMID ValueConv: hexadecimal digits without the
/// zeros of an unused second half.
fn umid(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let digits = elem(&unpack(b"H*", &get(env, "val").to_bytes())?, 0);
    let digits = removed(b"0{64}$", false, &digits.to_bytes())?;
    Ok(perl::uc(&Scalar::Str(digits)))
}

/// RIFF::Sampler SMPTEOffset ValueConv: a time from the number's bytes.
fn smpte_offset(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let text = sprintf(b"%.8x", &[get(env, "val")])?;
    let mut time = |s: &[u8], m: &Match| {
        let parts: Vec<Vec<u8>> = (1..=4)
            .map(|n| group(s, m, n).to_bytes().into_owned())
            .collect();
        Ok(parts.join(&b':'))
    };
    let (text, _) = substitute(b"(..)(..)(..)(..)", "", false, &text, &mut time)?;
    Ok(Scalar::Str(text))
}

/// RIFF::Info DateCreated ValueConv: `$_=$val; s/-/:/g; $_`.
fn colons(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let mut colon = |_: &[u8], _: &Match| Ok(b":".to_vec());
    let (text, _) = substitute(b"-", "", true, &val.to_bytes(), &mut colon)?;
    Ok(Scalar::Str(text))
}

/// RIFF::Info Software ValueConv: remove trailing nulls and spaces, and
/// split at the first null.
fn software(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let text = removed(br"(\s*\0)+$", false, &val)?;
    let (text, _) = substitute(br"(\s*\0)", "", false, &text, &mut |_, _| Ok(b", ".into()))?;
    Ok(Scalar::Str(removed(br"\0+", true, &text)?))
}

/// RIFF::Info DTIM ValueConv: 100 ns intervals since 1601 as two integers,
/// or a date.
fn info_date_time(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    if v.len() != 2 {
        return Ok(Scalar::Undef);
    }
    // the Kodak EASYSHARE Sport stores this incorrectly as a string:
    let val = get(env, "val");
    let date = br"^\d{4}:\d{2}:\d{2} \d{2}:\d{2}:\d{2}$";
    if regex::is_match_at(date, "", &val.to_bytes())? {
        return Ok(val);
    }
    for x in &v {
        numeric_use(env, x, "", "multiplication (*)")?;
    }
    // get time in seconds
    let intervals = v[0].mul(&Scalar::Int(4294967296)).add(&v[1]);
    let mut time = Scalar::Float(1e-7).mul(&intervals);
    // shift from Jan 1, 1601 to Jan 1, 1970
    if !time.num_eq(&Scalar::Int(0)) {
        time = time.sub(&Scalar::Int(134774 * 24 * 3600));
    }
    put(env, "val", time.clone());
    convert_unix_time(env, &time, &Scalar::Undef, &Scalar::Undef)
}

/// RIFF::AVIHeader MaxDataRate PrintConv: with an SI prefix, or a binary one
/// if the ByteUnit option is Binary.
fn data_rate(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let binary = env.reader.option("ByteUnit").to_bytes().as_ref() == b"Binary";
    let (mut unit, div) = if binary {
        ("KiB/s", 1024)
    } else {
        ("kB/s", 1000)
    };
    let mut tmp = get(env, "val").div(&Scalar::Int(div))?;
    if tmp.num_gt(&Scalar::Int(9999)) {
        tmp = tmp.div(&Scalar::Int(div))?;
        unit = if binary { "MiB/s" } else { "MB/s" };
    }
    Ok(Scalar::Str(sprintf(
        b"%.4g %s",
        &[tmp, Scalar::from(unit)],
    )?))
}

/// RIFF::Stream TextFormat RawConv: nothing, or a hint about its option.
fn text_format(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    if !env.reader.option("ExtractEmbedded").is_true() {
        let hint = Scalar::from("Use ExtractEmbedded option to extract timed text");
        reader_call(env, "Image::ExifTool::Warn", &[hint, Scalar::Int(3)])?;
    }
    Ok(Scalar::Undef)
}

/// RIFF::StreamHeader StreamType RawConv: count the streams and remember
/// this one's type.
fn stream_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let num = env.reader.member(b"RIFFStreamNum").unwrap_or_default();
    env.reader
        .set_member(b"RIFFStreamNum", num.add(&Scalar::Int(1)));
    let val = get(env, "val");
    env.reader.set_member(b"RIFFStreamType", val.clone());
    Ok(val)
}

/// RIFF::StreamHeader AudioCodec, VideoCodec and Codec RawConv: remember the
/// stream's codec.
fn stream_codec(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let num = env.reader.member(b"RIFFStreamNum").unwrap_or_default();
    let codecs = env.reader.member(b"RIFFStreamCodec").unwrap_or_default();
    let val = get(env, "val");
    let (Scalar::ArrayRef(codecs), Ok(index)) = (&codecs, usize::try_from(num.to_iv() - 1)) else {
        return unsupported("codec of an AVI stream without a type");
    };
    super::exif::set_elem(&mut codecs.borrow_mut(), index, val.clone());
    Ok(val)
}

/// RIFF::StreamData UnknownData RawConv: data that is text.
fn unknown_text(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let text = regex::is_match_at(br"^[^\0-\x1f\x7f-\xff]+$", "", &val.to_bytes())?;
    Ok(if text { val } else { Scalar::Undef })
}

/// RIFF::VP8L ImageWidth RawConv: add " (lossless)" to the FileType.
fn lossless(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let values = env.reader.member(b"VALUE").unwrap_or_default();
    let file_type = hget(&values, b"FileType").concat(&Scalar::from(" (lossless)"));
    let args = [file_type, Scalar::Undef, Scalar::from("webp")];
    reader_call(env, "Image::ExifTool::OverrideFileType", &args)?;
    Ok(get(env, "val"))
}

/// RIFF::ANMF Duration RawConv: the sum of the frames' durations.
fn frame_duration(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let duration = Scalar::Int(get(env, "val").to_iv() & 0x0fff);
    let values = env.reader.member(b"VALUE").unwrap_or_default();
    let total = hget(&values, b"Duration");
    if total.is_defined() {
        hset(&values, b"Duration", total.add(&duration));
        return Ok(Scalar::Undef);
    }
    Ok(duration)
}

/// RIFF::Acidizer Meter PrintConv: denominator comes first, so swap them.
fn meter(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let mut swap = |s: &[u8], m: &Match| {
        let (a, b) = (group(s, m, 1), group(s, m, 2));
        Ok([&b.to_bytes()[..], b"/", &a.to_bytes()].concat())
    };
    let (text, n) = substitute(br"(\d+) (\d+)", "", false, &val.to_bytes(), &mut swap)?;
    if n > 0 {
        put(env, "val", Scalar::Str(text));
    }
    Ok(get(env, "val"))
}

/// RIFF Composite Duration RawConv: `CalcDuration($self, @val)`.
fn duration(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get_list(env, "val");
    reader_call(env, "Image::ExifTool::RIFF::CalcDuration", &val)
}

/// RIFF Composite Duration2 RawConv: the duration of an uncompressed
/// audio-only file.
fn audio_duration(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get_list(env, "val");
    let file_type = env.reader.member(b"FileType").unwrap_or_default();
    if regex::is_match_at(b"^(LA|OFR|PAC|WV)$", "", &file_type.to_bytes())?
        || arg(&val, 2).is_true()
        || arg(&val, 3).is_true()
    {
        return Ok(Scalar::Undef);
    }
    let mut len = env.reader.member(b"RIFFDataLen").unwrap_or_default();
    if !len.is_true() {
        len = arg(&val, 1);
    }
    let rate = arg(&val, 0);
    if !(rate.is_true() && len.is_true()) {
        return Ok(Scalar::Undef);
    }
    len.div(&rate)
}

const CUE_POINT_TEXT: &str =
    r#"my $str=substr($val,4); $str=~s/\0+$//; unpack("V",$val) . " " . $str"#;

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: CUE_POINT_TEXT,
        port: cue_point_text,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @a = unpack('VVa4vvvv', $val);
            $a[2] = "'$a[2]'";
            my $txt = substr($val, 18);
            $txt =~ s/\0+$//;   # remove null terminator
            return join(' ', @a, $txt);
        "#,
        port: labeled_text,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"Get32u(\$val, 0)",
        port: number_of_samples,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$_=$val; tr/-/:/; s/^(\d{4}:\d{2}:\d{2})/$1 /; $_",
        port: broadcast_date,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @v=split(" ",$val); $v[0] + $v[1] * 4294967296"#,
        port: time_reference,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$_=unpack("H*",$val); s/0{64}$//; uc $_"#,
        port: umid,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            my $str = sprintf('%.8x', $val);
            $str =~ s/(..)(..)(..)(..)/$1:$2:$3:$4/;
            return $str;
        ",
        port: smpte_offset,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$_=$val; s/-/:/g; $_",
        port: colons,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$_=$val; s/(\s*\0)+$//; s/(\s*\0)/, /; s/\0+//g; $_",
        port: software,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            my @v = split ' ', $val;
            return undef unless @v == 2;
            # the Kodak EASYSHARE Sport stores this incorrectly as a string:
            return $val if $val =~ /^\d{4}:\d{2}:\d{2} \d{2}:\d{2}:\d{2}$/;
            # get time in seconds
            $val = 1e-7 * ($v[0] * 4294967296 + $v[1]);
            # shift from Jan 1, 1601 to Jan 1, 1970
            $val -= 134774 * 24 * 3600 if $val != 0;
            return Image::ExifTool::ConvertUnixTime($val);
        ",
        port: info_date_time,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            my ($unit, $div) = $self->Options('ByteUnit') eq 'Binary' ? ('KiB/s',1024) : ('kB/s',1000);
            my $tmp = $val / $div;
            $tmp > 9999 and $tmp /= $div, $unit =~ s/^./M/;
            sprintf('%.4g %s', $tmp, $unit);
        ",
        port: data_rate,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$self->Options("ExtractEmbedded") or $self->Warn("Use ExtractEmbedded option to extract timed text",3); undef"#,
        port: text_format,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "$$self{RIFFStreamNum} = ($$self{RIFFStreamNum} || 0) + 1; $$self{RIFFStreamType} = $val",
        port: stream_type,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "$$self{RIFFStreamCodec}[$$self{RIFFStreamNum}-1] = $val",
        port: stream_codec,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$_=$val; /^[^\0-\x1f\x7f-\xff]+$/ ? $_ : undef",
        port: unknown_text,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            $self->OverrideFileType($$self{VALUE}{FileType} . ' (lossless)', undef, 'webp');
            return $val;
        ",
        port: lossless,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            if (defined $$self{VALUE}{Duration}) {
                $$self{VALUE}{Duration} += $val & 0x0fff;
                return undef;
            }
            return $val & 0x0fff;
        ",
        port: frame_duration,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val =~ s/(\d+) (\d+)/$2\/$1/; $val",
        port: meter,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "Image::ExifTool::RIFF::CalcDuration($self, @val)",
        port: duration,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return undef if $$self{FileType} =~ /^(LA|OFR|PAC|WV)$/ or $val[2] or $val[3];
            return undef unless $val[0] and ($$self{RIFFDataLen} or $val[1]);
            return(($$self{RIFFDataLen} || $val[1]) / $val[0]);
        ",
        port: audio_duration,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Named("Image::ExifTool::RIFF::ConvertTimecode"),
    port: convert_timecode,
}];
