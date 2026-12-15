//! Standard base64 with padding, for clipboard answers.

const fn sextet(v: u32) -> u8 {
    match v & 0x3f {
        n @ 0..=25 => b'A'.wrapping_add(n as u8),
        n @ 26..=51 => b'a'.wrapping_add(n.wrapping_sub(26) as u8),
        n @ 52..=61 => b'0'.wrapping_add(n.wrapping_sub(52) as u8),
        62 => b'+',
        _ => b'/',
    }
}

/// Appends the padded base64 of `bytes` to `out`.
pub(super) fn encode_into(bytes: &[u8], out: &mut Vec<u8>) {
    out.reserve(bytes.len().div_ceil(3).saturating_mul(4));
    for chunk in bytes.chunks(3) {
        let (a, b, c, len) = match chunk {
            [a] => (*a, 0, 0, 1_u8),
            [a, b] => (*a, *b, 0, 2),
            [a, b, c] => (*a, *b, *c, 3),
            _ => continue,
        };
        let n = u32::from(a).wrapping_shl(16) | u32::from(b).wrapping_shl(8) | u32::from(c);
        out.push(sextet(n.wrapping_shr(18)));
        out.push(sextet(n.wrapping_shr(12)));
        out.push(if len > 1 {
            sextet(n.wrapping_shr(6))
        } else {
            b'='
        });
        out.push(if len > 2 { sextet(n) } else { b'=' });
    }
}
