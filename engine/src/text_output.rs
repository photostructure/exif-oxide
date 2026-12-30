//! The text output of the `exiftool` script's `GetImageInfo`: the lines it
//! prints for one tag when no output format (`-j`, `-X`, ...) is asked for.

/// GetImageInfo's cleaning of a printed value: unprintable characters become
/// dots, and nulls and trailing spaces go.
pub(crate) fn clean_value(val: &[u8]) -> Vec<u8> {
    // $val =~ tr/\x01-\x1f\x7f/./;
    // $val =~ s/\x00//g;
    let mut out: Vec<u8> = val
        .iter()
        .filter(|&&b| b != 0)
        .map(|&b| if b < 0x20 || b == 0x7f { b'.' } else { b })
        .collect();
    // $val =~ s/\s+$//;   (a space is the only white space left)
    while out.last() == Some(&b' ') {
        out.pop();
    }
    out
}

/// GetImageInfo's line for one tag, by `$outFormat`: the tag's description
/// (0, the default) or name (1, `-s`) in a column, `NAME: VALUE` (2, `-s2`),
/// or the value alone (3 and up, `-s3`). `group` is `$group`, undef without
/// `-G`.
pub(crate) fn tag_line(
    out_format: i64,
    group: Option<&[u8]>,
    desc: &[u8],
    tag_name: &[u8],
    val: &[u8],
) -> Vec<u8> {
    let mut buff = Vec::new();
    match out_format {
        0 | 1 => {
            let mut len = 0;
            if let Some(group) = group {
                // $buff = sprintf("%-15s ", "[$group]");
                buff = [b"[", group, b"]"].concat();
                buff.resize(buff.len().max(15), b' ');
                buff.push(b' ');
                len = 16;
            }
            // pad description to a constant length
            // (LengthUTF8 counts bytes unless $fixLen is set, for -lang)
            let wid = 32 - (buff.len() as i64 - len);
            let pad_len = (wid - desc.len() as i64).max(0);
            buff.extend_from_slice(desc);
            buff.resize(buff.len() + pad_len as usize, b' ');
            buff.extend_from_slice(b": ");
        }
        2 => {
            if let Some(group) = group {
                buff = [b"[", group, b"] "].concat();
            }
            buff.extend_from_slice(tag_name);
            buff.extend_from_slice(b": ");
        }
        _ => {
            if let Some(group) = group {
                buff = [group, b" "].concat();
            }
        }
    }
    buff.extend_from_slice(val);
    buff.push(b'\n');
    buff
}
