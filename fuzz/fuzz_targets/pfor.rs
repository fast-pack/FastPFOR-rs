#![no_main]

//! Fuzz `Pfor`: values must round-trip, and arbitrary bytes must decode or fail without panicking.

use arbitrary::Arbitrary;
use fastpfor::Pfor;
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct Input {
    /// Chunk size, folded into `1..=256`.
    chunk: u16,
    values: Vec<u32>,
    wide_values: Vec<u64>,
    /// Arbitrary bytes to decode, into this many values.
    bytes: Vec<u8>,
    count: u16,
}

fuzz_target!(|input: Input| {
    let pfor = Pfor::new(usize::from(input.chunk % 256) + 1).unwrap();

    let mut encoded = Vec::new();
    pfor.encode(&input.values, &mut encoded);
    let mut decoded = vec![0u32; input.values.len()];
    assert_eq!(pfor.decode(&encoded, &mut decoded).unwrap(), encoded.len());
    assert_eq!(decoded, input.values);

    let mut encoded = Vec::new();
    pfor.encode(&input.wide_values, &mut encoded);
    let mut decoded = vec![0u64; input.wide_values.len()];
    assert_eq!(pfor.decode(&encoded, &mut decoded).unwrap(), encoded.len());
    assert_eq!(decoded, input.wide_values);

    let count = usize::from(input.count).min(pfor.max_values(input.bytes.len()));
    let _ = pfor.decode(&input.bytes, &mut vec![0u32; count]);
    let _ = pfor.decode(&input.bytes, &mut vec![0u64; count]);
});
