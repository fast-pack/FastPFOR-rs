//! Vector backend of the interleaved kernels, on the [`wide`] crate: SSE2 on `x86_64` and NEON on
//! `aarch64`, where both are part of the baseline, so there is no runtime detection and no `unsafe`.
#![expect(
    clippy::inline_always,
    reason = "the lane operations must inline into the unrolled kernels, whatever the caller"
)]

use bytemuck::cast;
use wide::{u32x4, u64x2};

use crate::rust::kernels::lanes::Lane;

/// The vector backend: `wide`'s 128-bit types.
pub struct Wide;

/// Four `u32` lanes in one vector register.
#[derive(Clone, Copy)]
pub struct W32(u32x4);

/// Two `u64` lanes in one vector register.
#[derive(Clone, Copy)]
pub struct W64(u64x2);

crate::rust::kernels::lanes::backend!(Wide, W32, W64);

impl Lane for W32 {
    type E = u32;
    const BITS: u32 = 32;
    const LANES: usize = 4;

    #[inline(always)]
    fn from_words(words: &[u32]) -> Self {
        Self::from_elems(words)
    }
    #[inline(always)]
    fn to_words(self, out: &mut [u32]) {
        self.to_elems(out);
    }
    #[inline(always)]
    fn from_elems(src: &[u32]) -> Self {
        Self(u32x4::from(
            <[u32; 4]>::try_from(&src[..4]).expect("4-element subslice"),
        ))
    }
    #[inline(always)]
    fn to_elems(self, out: &mut [u32]) {
        out[..4].copy_from_slice(&self.0.to_array());
    }
    #[inline(always)]
    fn mask(bits: u32) -> Self {
        Self(u32x4::splat(u32::MAX >> (32 - bits)))
    }
    #[inline(always)]
    fn zero() -> Self {
        Self(u32x4::splat(0))
    }
    #[inline(always)]
    fn and(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
    #[inline(always)]
    fn or(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
    #[inline(always)]
    fn shl(self, s: u32) -> Self {
        Self(self.0 << s)
    }
    #[inline(always)]
    fn shr(self, s: u32) -> Self {
        Self(self.0 >> s)
    }
}

impl Lane for W64 {
    type E = u64;
    const BITS: u32 = 64;
    const LANES: usize = 2;

    #[inline(always)]
    fn from_words(words: &[u32]) -> Self {
        // Both targets are little-endian here (see the module gate in `kernels`):
        // the low word of each lane comes first, as the layout requires.
        Self(cast::<[u32; 4], u64x2>(
            words[..4].try_into().expect("4-word subslice"),
        ))
    }
    #[inline(always)]
    fn to_words(self, out: &mut [u32]) {
        out[..4].copy_from_slice(&cast::<u64x2, [u32; 4]>(self.0));
    }
    #[inline(always)]
    fn from_elems(src: &[u64]) -> Self {
        Self(u64x2::from(
            <[u64; 2]>::try_from(&src[..2]).expect("2-element subslice"),
        ))
    }
    #[inline(always)]
    fn to_elems(self, out: &mut [u64]) {
        out[..2].copy_from_slice(&self.0.to_array());
    }
    #[inline(always)]
    fn mask(bits: u32) -> Self {
        Self(u64x2::splat(u64::MAX >> (64 - bits)))
    }
    #[inline(always)]
    fn zero() -> Self {
        Self(u64x2::splat(0))
    }
    #[inline(always)]
    fn and(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
    #[inline(always)]
    fn or(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
    #[inline(always)]
    fn shl(self, s: u32) -> Self {
        Self(self.0 << s)
    }
    #[inline(always)]
    fn shr(self, s: u32) -> Self {
        Self(self.0 >> s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust::kernels::lanes::tests::check_backend;

    #[test]
    fn wide_matches_model() {
        check_backend::<Wide>();
    }
}
