//! LEB128 for `u32`: canonical form only, at most five bytes.

/// Appends `value` in the shortest form.
pub fn encode_varint(mut value: u32, out: &mut Vec<u8>) {
    loop {
        let low = u8::try_from(value & 0x7F).unwrap_or(0);
        value = value.wrapping_shr(7);
        if value == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

/// Reads one varint from the start of `buf`; returns the value and the bytes used. `None` for a
/// truncated, overlong (a trailing zero byte after the first) or over-32-bit encoding.
pub fn read_varint(buf: &[u8]) -> Option<(u32, usize)> {
    let mut value = 0_u32;
    for (i, shift) in [0_u32, 7, 14, 21, 28].into_iter().enumerate() {
        let byte = *buf.get(i)?;
        if i == 4 && byte > 0x0F {
            return None;
        }
        value |= u32::from(byte & 0x7F).wrapping_shl(shift);
        if byte & 0x80 == 0 {
            if i > 0 && byte == 0 {
                return None;
            }
            return Some((value, i.saturating_add(1)));
        }
    }
    None
}

#[cfg(kani)]
#[path = "../../../kani/storage_block.rs"]
mod proofs;
