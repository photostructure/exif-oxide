//! BPG.pm subs other modules call. BPG images are not read natively; its
//! `Get_ue7` also decodes ProcessBinaryData's `var_ue7` format.

/// BPG.pm `Get_ue7($dataPt, $pos)`: the ue7 integer at `pos` (7 bits a
/// byte, high bits first, at most 32 bits) and the number of bytes it takes,
/// or `None` where Perl returns an empty list.
pub(crate) fn get_ue7(data: &[u8], pos: i64) -> Option<(i64, i64)> {
    let size = data.len() as i64;
    let mut val = 0i64;
    let mut i = 0;
    loop {
        if pos + i >= size || i >= 5 {
            return None;
        }
        let byte = data[(pos + i) as usize];
        val = (val << 7) | i64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            if i == 4 && byte & 0x70 != 0 {
                return None; // error if bits 32-34 are set
            }
            break; // this was the last byte
        }
        if i == 0 && byte == 0x80 {
            return None; // error if first byte is 0x80
        }
        i += 1; // step to the next byte
    }
    Some((val, i + 1))
}
