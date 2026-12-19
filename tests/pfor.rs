//! Integration tests for the `Pfor` codec.

#![cfg(feature = "rust")]
#![allow(clippy::unwrap_used)]

use fastpfor::{FastPForError, Pfor, PforInt};
use rand::rngs::StdRng;
use rand::{RngExt as _, SeedableRng as _};
use rstest::rstest;

const CHUNKS: [usize; 4] = [1, 64, 128, 256];

/// `len` values of `width` bits, with `outlier_pct` percent of them as wide as the type.
fn values<T: PforInt>(rng: &mut StdRng, len: usize, width: u8, outlier_pct: u32) -> Vec<T> {
    let bits = |w: u8| if w == 0 { 0 } else { u64::MAX >> (64 - w) };
    (0..len)
        .map(|_| {
            let w = if rng.random_range(0..100) < outlier_pct {
                T::WIDTH
            } else {
                width
            };
            T::try_from(rng.random::<u64>() & bits(w) & bits(T::WIDTH))
                .ok()
                .unwrap()
        })
        .collect()
}

fn encode<T: PforInt>(pfor: Pfor, values: &[T]) -> Vec<u8> {
    let mut bytes = Vec::new();
    pfor.encode(values, &mut bytes);
    bytes
}

fn check<T: PforInt + std::fmt::Debug>(pfor: Pfor, values: &[T]) {
    let bytes = encode(pfor, values);
    assert_eq!(bytes.is_empty(), values.is_empty());
    let mut out = vec![T::zero(); values.len()];
    assert_eq!(pfor.decode(&bytes, &mut out).unwrap(), bytes.len());
    assert_eq!(out, values);
    assert!(pfor.max_values(bytes.len()) >= values.len());
}

#[rstest]
fn round_trip_u32(#[values(1, 64, 128, 256)] chunk: usize, #[values(0, 1, 10)] outliers: u32) {
    let (pfor, mut rng) = (Pfor::new(chunk).unwrap(), StdRng::seed_from_u64(1));
    for width in 0..=32 {
        for len in (0..=600)
            .step_by(7)
            .chain([31, 32, 33, 255, 256, 257, 511, 512])
        {
            check(pfor, &values::<u32>(&mut rng, len, width, outliers));
        }
    }
}

#[rstest]
fn round_trip_u64(#[values(1, 64, 128, 256)] chunk: usize, #[values(0, 1, 10)] outliers: u32) {
    let (pfor, mut rng) = (Pfor::new(chunk).unwrap(), StdRng::seed_from_u64(2));
    for width in [0, 1, 7, 31, 32, 33, 63, 64] {
        for len in (0..=600).step_by(13).chain([1, 32, 256, 257]) {
            check(pfor, &values::<u64>(&mut rng, len, width, outliers));
        }
    }
}

/// Each chunk costs at most its header plus plain bit packing at its widest value's width.
#[rstest]
fn never_larger_than_bit_packing(
    #[values(1, 100, 256)] chunk: usize,
    #[values(0, 1, 10)] outliers: u32,
) {
    let (pfor, mut rng) = (Pfor::new(chunk).unwrap(), StdRng::seed_from_u64(3));
    let values = values::<u32>(&mut rng, 1000, 5, outliers);
    let packed: usize = values
        .chunks(chunk)
        .map(|c| {
            let max = c
                .iter()
                .map(|v| u32::BITS - v.leading_zeros())
                .max()
                .unwrap();
            1 + (c.len() * usize::try_from(max).unwrap()).div_ceil(8)
        })
        .sum();
    assert!(encode(pfor, &values).len() <= packed);
}

#[test]
fn every_length_round_trips() {
    let mut rng = StdRng::seed_from_u64(3);
    for chunk in CHUNKS {
        for len in 0..=600 {
            check(
                Pfor::new(chunk).unwrap(),
                &values::<u32>(&mut rng, len, 5, 1),
            );
        }
    }
}

#[test]
fn documented_example() {
    let values: [u32; 16] = [402, 1, 10, 0, 0, 0, 0, 9, 10, 0, 9, 10, 9, 0, 0, 0];
    let bytes = encode(Pfor::new(128).unwrap(), &values);
    assert_eq!(
        bytes,
        [
            0x84, 0x12, 0x0A, 0x00, 0x90, 0x0A, 0xA9, 0x09, 0x00, 0x01, 0x05, 0x00, 0x19
        ]
    );
}

#[test]
fn every_truncation_errors() {
    let mut rng = StdRng::seed_from_u64(4);
    for chunk in CHUNKS {
        let pfor = Pfor::new(chunk).unwrap();
        for len in [1, 31, 32, 100, 300] {
            let values = values::<u32>(&mut rng, len, 6, 10);
            let bytes = encode(pfor, &values);
            for cut in 0..bytes.len() {
                let result = pfor.decode(&bytes[..cut], &mut vec![0u32; len]);
                assert!(matches!(result, Err(FastPForError::NotEnoughData)), "{cut}");
            }
        }
    }
}

#[test]
fn corrupt_chunks_error() {
    // 5 values: indexes take 3 bits. Every chunk below has width 0 and exceptions of width 1, unless noted.
    let pfor = Pfor::new(5).unwrap();
    let decode = |bytes: &[u8]| pfor.decode(bytes, &mut [0u32; 5]);
    assert!(decode(&[0x80, 1, 1, 0, 0]).is_ok());
    assert!(decode(&[33, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err()); // low width above u32
    assert!(decode(&[0x80, 0, 1, 0, 0]).is_err()); // no exceptions
    assert!(decode(&[0x80, 5, 1, 0, 0]).is_err()); // as many exceptions as values
    assert!(decode(&[0x80, 1, 0, 0, 0]).is_err()); // exception width 0
    assert!(decode(&[0x80, 1, 33, 0, 0, 0, 0, 0, 0, 0]).is_err()); // exception width above u32
    let wide = [&[0x80 | 32][..], &[0; 20], &[1, 1, 0, 0]].concat();
    assert!(decode(&wide).is_err()); // low and exception widths add up to above u32
    assert!(decode(&[0x80, 2, 1, 0b00_111_001, 0b11]).is_err()); // index 7 of 5
    assert!(decode(&[0x80, 2, 1, 0b00_001_001, 0b11]).is_err()); // repeated index
    assert!(decode(&[0x80, 2, 1, 0b00_001_011, 0b11]).is_err()); // decreasing indexes
}

#[test]
fn random_bytes_never_panic() {
    let mut rng = StdRng::seed_from_u64(5);
    for chunk in CHUNKS {
        let pfor = Pfor::new(chunk).unwrap();
        for _ in 0..2000 {
            let bytes: Vec<u8> = (0..rng.random_range(0..64)).map(|_| rng.random()).collect();
            let len = rng.random_range(0..600);
            let _ = pfor.decode(&bytes, &mut vec![0u32; len]);
            let _ = pfor.decode(&bytes, &mut vec![0u64; len]);
        }
    }
}

#[test]
fn chunk_size_and_max_values() {
    assert!(Pfor::new(0).is_err());
    assert!(Pfor::new(257).is_err());
    assert_eq!(Pfor::new(128).unwrap().max_values(3), 384);
    assert_eq!(Pfor::new(256).unwrap().max_values(usize::MAX), usize::MAX);
}
