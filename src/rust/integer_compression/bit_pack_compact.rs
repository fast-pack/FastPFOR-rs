//! Compact loop-based 32-value bit-packing kernels for WebAssembly.
//!
//! On native targets, `bit_pack32`, `bit_unpack32`, and `bit_pack64` expand a
//! separate unrolled kernel per bit width (33 for `u32`, 64 for `u64`), which
//! adds tens to hundreds of KiB of Wasm code. On `wasm`, these small loops
//! implement the exact same little-endian bitstream layout in a fraction of
//! the binary size.

/// Packs 32 `u32` values from `input[inpos..]` into `output[outpos..]` at `bit` bits each.
pub fn pack32(input: &[u32], inpos: usize, output: &mut [u32], outpos: usize, bit: u8) {
    assert!(bit <= 32, "Unsupported bit width");
    if bit == 0 {
        return;
    }
    let src = &input[inpos..inpos + 32];
    let dst = &mut output[outpos..outpos + usize::from(bit)];
    if bit == 32 {
        dst.copy_from_slice(src);
        return;
    }
    let b = u32::from(bit);
    let mask = (1u64 << b) - 1;
    let mut acc = 0u64;
    let mut avail = 0u32;
    let mut out_idx = 0usize;
    for &val in src {
        acc |= (u64::from(val) & mask) << avail;
        avail += b;
        if avail >= 32 {
            dst[out_idx] = acc as u32;
            out_idx += 1;
            acc >>= 32;
            avail -= 32;
        }
    }
}

/// Unpacks 32 `u32` values from `input[inpos..]` into `output[outpos..]` at `bit` bits each.
pub fn unpack32(input: &[u32], inpos: usize, output: &mut [u32], outpos: usize, bit: u8) {
    assert!(bit <= 32, "Unsupported bit width");
    let dst = &mut output[outpos..outpos + 32];
    if bit == 0 {
        dst.fill(0);
        return;
    }
    let src = &input[inpos..inpos + usize::from(bit)];
    if bit == 32 {
        dst.copy_from_slice(src);
        return;
    }
    let b = u32::from(bit);
    let mask = (1u64 << b) - 1;
    let mut acc = 0u64;
    let mut avail = 0u32;
    let mut in_idx = 0usize;
    for slot in dst {
        if avail < b {
            acc |= u64::from(src[in_idx]) << avail;
            in_idx += 1;
            avail += 32;
        }
        *slot = (acc & mask) as u32;
        acc >>= b;
        avail -= b;
    }
}

/// Packs 32 `u64` values from `input[inpos..]` into `output[outpos..]` at `bit` bits each.
pub fn pack64(input: &[u64], inpos: usize, output: &mut [u32], outpos: usize, bit: u8) {
    assert!(bit <= 64, "Unsupported bit width");
    if bit == 0 {
        return;
    }
    let src = &input[inpos..inpos + 32];
    let dst = &mut output[outpos..outpos + usize::from(bit)];
    dst.fill(0);
    let b = u32::from(bit);
    let mask = u64::MAX >> (64 - b);
    let mut bit_pos = 0usize;
    for &raw in src {
        let v = raw & mask;
        let w = bit_pos >> 5;
        let s = (bit_pos & 31) as u32;
        dst[w] |= (v << s) as u32;
        if s + b > 32 {
            dst[w + 1] |= (v >> (32 - s)) as u32;
        }
        if s + b > 64 {
            dst[w + 2] |= (v >> (64 - s)) as u32;
        }
        bit_pos += usize::from(bit);
    }
}

/// Unpacks 32 `u64` values from `input[inpos..]` into `output[outpos..]` at `bit` bits each.
pub fn unpack64(input: &[u32], inpos: usize, output: &mut [u64], outpos: usize, bit: u8) {
    assert!(bit <= 64, "Unsupported bit width");
    let dst = &mut output[outpos..outpos + 32];
    if bit == 0 {
        dst.fill(0);
        return;
    }
    let src = &input[inpos..inpos + usize::from(bit)];
    let b = u32::from(bit);
    let mask = u64::MAX >> (64 - b);
    let mut bit_pos = 0usize;
    for slot in dst {
        let w = bit_pos >> 5;
        let s = (bit_pos & 31) as u32;
        let mut v = u64::from(src[w]) >> s;
        if s + b > 32 {
            v |= u64::from(src[w + 1]) << (32 - s);
        }
        if s + b > 64 {
            v |= u64::from(src[w + 2]) << (64 - s);
        }
        *slot = v & mask;
        bit_pos += usize::from(bit);
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::rust::integer_compression::{bit_pack32, bit_pack64, bit_unpack32};

    #[test]
    fn compact32_matches_unrolled_all_widths() {
        let values: [u32; 35] = std::array::from_fn(|i| (i as u32).wrapping_mul(2_654_435_761));
        for bit in 0..=32u8 {
            let mut ref_packed = vec![0xDEAD_BEEFu32; 3 + usize::from(bit) + 2];
            let mut cmp_packed = ref_packed.clone();
            bit_pack32::fast_pack(&values, 2, &mut ref_packed, 3, bit);
            pack32(&values, 2, &mut cmp_packed, 3, bit);
            assert_eq!(ref_packed, cmp_packed, "pack32 mismatch at bit={bit}");

            let mut ref_out = vec![0xCAFE_BABEu32; 5 + 32 + 2];
            let mut cmp_out = ref_out.clone();
            bit_unpack32::fast_unpack(&ref_packed, 3, &mut ref_out, 5, bit);
            unpack32(&cmp_packed, 3, &mut cmp_out, 5, bit);
            assert_eq!(ref_out, cmp_out, "unpack32 mismatch at bit={bit}");
        }
    }

    #[test]
    fn compact64_matches_unrolled_all_widths() {
        let values: [u64; 35] =
            std::array::from_fn(|i| (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        for bit in 0..=64u8 {
            let mut ref_packed = vec![0xDEAD_BEEFu32; 3 + usize::from(bit) + 2];
            let mut cmp_packed = ref_packed.clone();
            bit_pack64::pack_wide(&values, 2, &mut ref_packed, 3, bit);
            pack64(&values, 2, &mut cmp_packed, 3, bit);
            assert_eq!(ref_packed, cmp_packed, "pack64 mismatch at bit={bit}");

            let mut ref_out = vec![0xCAFE_BABE_DEAD_BEEFu64; 5 + 32 + 2];
            let mut cmp_out = ref_out.clone();
            bit_pack64::unpack_wide(&ref_packed, 3, &mut ref_out, 5, bit);
            unpack64(&cmp_packed, 3, &mut cmp_out, 5, bit);
            assert_eq!(ref_out, cmp_out, "unpack64 mismatch at bit={bit}");
        }
    }
}
