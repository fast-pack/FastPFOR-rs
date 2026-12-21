//! Tests for the `Pfor` codec.

#![cfg(feature = "rust")]

use fastpfor::{FastPForError, Pfor, PforInt};
use rand::rngs::StdRng;
use rand::{RngExt as _, SeedableRng as _};
use rstest::rstest;

/// `len` random values of `width` bits. `outliers` percent of them have all the bits of the type.
fn random_values<T: PforInt>(rng: &mut StdRng, len: usize, width: u8, outliers: u32) -> Vec<T> {
    let mask = |bits: u8| u64::MAX.checked_shr(64 - u32::from(bits)).unwrap_or(0);
    (0..len)
        .map(|_| {
            let bits = if rng.random_range(0..100) < outliers {
                T::WIDTH
            } else {
                width
            };
            T::try_from(rng.random::<u64>() & mask(bits)).ok().unwrap()
        })
        .collect()
}

/// The chunks are around the sizes where `decode` switches its buffer, and the ends of the range.
#[rstest]
fn round_trip_u32(
    #[values(1, 3, 33, 64, 65, 128, 129, 256)] chunk: usize,
    #[values(0, 1, 10)] outliers: u32,
    #[values(0, 1, 5, 20, 32)] width: u8,
) {
    let pfor = Pfor::new(chunk).unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    for len in [0, 1, 15, 16, 31, 32, 33, 255, 256, 257, 600] {
        let values = random_values::<u32>(&mut rng, len, width, outliers);

        let mut bytes = Vec::new();
        pfor.encode(&values, &mut bytes);
        let mut decoded = vec![0; len];

        assert_eq!(pfor.decode(&bytes, &mut decoded).unwrap(), bytes.len());
        assert_eq!(decoded, values);
    }
}

#[rstest]
fn round_trip_u64(
    #[values(1, 3, 33, 64, 65, 128, 129, 256)] chunk: usize,
    #[values(0, 1, 10)] outliers: u32,
    #[values(0, 1, 32, 33, 64)] width: u8,
) {
    let pfor = Pfor::new(chunk).unwrap();
    let mut rng = StdRng::seed_from_u64(2);
    for len in [0, 1, 31, 32, 33, 256, 257, 600] {
        let values = random_values::<u64>(&mut rng, len, width, outliers);

        let mut bytes = Vec::new();
        pfor.encode(&values, &mut bytes);
        let mut decoded = vec![0; len];

        assert_eq!(pfor.decode(&bytes, &mut decoded).unwrap(), bytes.len());
        assert_eq!(decoded, values);
    }
}

/// The bytes are worked out by hand from the format.
#[rstest]
// 3 bits per value: 001, 010, 011 and 100, from the lowest bit up, make 0x08D1.
#[case::no_exceptions(128, &[1, 2, 3, 4], &[0x03, 0xD1, 0x08])]
// Width 0, and one exception: 255 at index 15, which takes 4 bits.
#[case::one_exception(128, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255], &[0x80, 0x01, 0x08, 0x0F, 0xFF])]
// A chunk of one value has no exceptions, and no index bits.
#[case::chunk_of_one(1, &[5, 300], &[0x03, 0x05, 0x09, 0x2C, 0x01])]
fn encodes_to_known_bytes(#[case] chunk: usize, #[case] values: &[u32], #[case] expected: &[u8]) {
    let pfor = Pfor::new(chunk).unwrap();

    let mut bytes = Vec::new();
    pfor.encode(values, &mut bytes);
    assert_eq!(bytes, expected);

    let mut decoded = vec![0; values.len()];
    assert_eq!(pfor.decode(&bytes, &mut decoded).unwrap(), bytes.len());
    assert_eq!(decoded, values);
}

#[test]
fn encodes_u64_above_32_bits_to_known_bytes() {
    let pfor = Pfor::new(128).unwrap();
    // Four values of 33 one-bits: width 33, so 132 bits, which are 16 bytes and a nibble.
    let values = [0x1_FFFF_FFFF_u64; 4];
    let expected = [&[0x21][..], &[0xFF; 16], &[0x0F]].concat();

    let mut bytes = Vec::new();
    pfor.encode(&values, &mut bytes);
    assert_eq!(bytes, expected);

    let mut decoded = [0; 4];
    assert_eq!(pfor.decode(&bytes, &mut decoded).unwrap(), bytes.len());
    assert_eq!(decoded, values);
}

/// The SIMD kernels and the portable ones write the same bytes, and read them back the same.
#[cfg(feature = "__testing")]
#[rstest]
fn simd_and_portable_agree(
    #[values(1, 8, 16, 33, 128, 256)] chunk: usize,
    #[values(0, 3, 30)] outliers: u32,
) {
    use fastpfor::__testing::with_simd_fallback;

    let pfor = Pfor::new(chunk).unwrap();
    let mut rng = StdRng::seed_from_u64(3);
    for width in 0..=32 {
        let values = random_values::<u32>(&mut rng, 300, width, outliers);

        let mut simd = Vec::new();
        pfor.encode(&values, &mut simd);
        let mut portable = Vec::new();
        with_simd_fallback(|| pfor.encode(&values, &mut portable));
        assert_eq!(simd, portable, "u32 width {width}");

        let mut decoded = vec![0; values.len()];
        with_simd_fallback(|| pfor.decode(&simd, &mut decoded)).unwrap();
        assert_eq!(decoded, values, "u32 width {width}");
    }
    for width in 0..=64 {
        let values = random_values::<u64>(&mut rng, 300, width, outliers);

        let mut simd = Vec::new();
        pfor.encode(&values, &mut simd);
        let mut portable = Vec::new();
        with_simd_fallback(|| pfor.encode(&values, &mut portable));
        assert_eq!(simd, portable, "u64 width {width}");

        let mut decoded = vec![0; values.len()];
        with_simd_fallback(|| pfor.decode(&simd, &mut decoded)).unwrap();
        assert_eq!(decoded, values, "u64 width {width}");
    }
}

#[test]
fn encode_below_stops_at_the_limit() {
    let pfor = Pfor::new(64).unwrap();
    let values: Vec<u32> = (0..200).collect();
    let mut expected = Vec::new();
    pfor.encode(&values, &mut expected);

    let mut out = vec![0xAA];
    assert!(!pfor.encode_below(&values, expected.len(), &mut out));
    assert_eq!(out, [0xAA]);

    assert!(pfor.encode_below(&values, expected.len() + 1, &mut out));
    assert_eq!(out[0], 0xAA);
    assert_eq!(out[1..], expected);
}

#[test]
fn every_truncation_is_not_enough_data() {
    let pfor = Pfor::new(64).unwrap();
    let values: Vec<u32> = (0..200)
        .map(|i| if i % 50 == 0 { 1 << 20 } else { i % 7 })
        .collect();
    let mut bytes = Vec::new();
    pfor.encode(&values, &mut bytes);

    for len in 0..bytes.len() {
        let result = pfor.decode(&bytes[..len], &mut [0u32; 200]);
        assert!(matches!(result, Err(FastPForError::NotEnoughData)), "{len}");
    }
}

/// Chunks of 5 values, whose exception indexes take 3 bits. The header 0x80 is width 0 with exceptions.
#[rstest]
#[case::width_above_the_type(&[33], "low width above the element width")]
#[case::no_exceptions(&[0x80, 0, 1], "exception count out of range")]
#[case::all_values_are_exceptions(&[0x80, 5, 1], "exception count out of range")]
#[case::exception_width_zero(&[0x80, 1, 0], "exception width out of range")]
#[case::exception_width_above_the_type(&[0x80, 1, 33], "exception width out of range")]
// Width 32 takes 20 bytes, and leaves no bits for an exception.
#[case::widths_add_up_above_the_type(&[0xA0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1], "exception width out of range")]
// The indexes are 1 and 7, 1 and 1, 3 and 1.
#[case::index_out_of_range(&[0x80, 2, 1, 0b00_111_001, 0b11], "exception index out of range or not increasing")]
#[case::index_repeated(&[0x80, 2, 1, 0b00_001_001, 0b11], "exception index out of range or not increasing")]
#[case::index_decreasing(&[0x80, 2, 1, 0b00_001_011, 0b11], "exception index out of range or not increasing")]
fn corrupt_chunk_is_an_error(#[case] bytes: &[u8], #[case] message: &str) {
    let result = Pfor::new(5).unwrap().decode(bytes, &mut [0u32; 5]);
    assert!(
        matches!(result, Err(FastPForError::CorruptPfor(m)) if m == message),
        "{result:?}"
    );
}

#[test]
fn chunk_must_be_from_1_to_256() {
    assert!(matches!(
        Pfor::new(0),
        Err(FastPForError::InvalidInputLength(0))
    ));
    assert!(matches!(
        Pfor::new(257),
        Err(FastPForError::InvalidInputLength(257))
    ));
}

#[test]
fn max_values_is_a_chunk_per_byte() {
    assert_eq!(Pfor::new(128).unwrap().max_values(3), 384);
    assert_eq!(Pfor::new(256).unwrap().max_values(usize::MAX), usize::MAX);
}
