# `FastPFor` for Rust

[![GitHub repo](https://img.shields.io/badge/github-fast--pack/FastPFOR--rs-8da0cb?logo=github)](https://github.com/fast-pack/FastPFOR-rs)
[![crates.io version](https://img.shields.io/crates/v/fastpfor)](https://crates.io/crates/fastpfor)
[![crate usage](https://img.shields.io/crates/d/fastpfor)](https://crates.io/crates/fastpfor)
[![docs.rs status](https://img.shields.io/docsrs/fastpfor)](https://docs.rs/fastpfor)
[![crates.io license](https://img.shields.io/crates/l/fastpfor)](https://github.com/fast-pack/FastPFOR-rs/blob/main/LICENSE-APACHE)
[![CI build status](https://github.com/fast-pack/FastPFOR-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/fast-pack/FastPFOR-rs/actions)
[![Codecov](https://img.shields.io/codecov/c/github/fast-pack/FastPFOR-rs)](https://app.codecov.io/gh/fast-pack/FastPFOR-rs)

A Rust implementation of [FastPFOR](https://github.com/fast-pack/FastPFor) integer compression
([Decoding billions of integers per second through vectorization, 2012](https://arxiv.org/abs/1209.2137)).

* **Pure Rust, `u32` and `u64`:** `FastPFor` codecs for both integer widths, with 128- or 256-value blocks,
  in both wire formats of the C++ library, sequential and interleaved. Both formats have portable and SIMD kernels.
  The Rust code is safe except for one `unsafe` call into the AVX2 kernels, made after runtime CPU feature detection;
  the crate has `#![deny(unsafe_code)]`, with the generated C++ FFI bridge as the only other exemption.
  Without the default `simd` feature (and without `cpp`), the crate itself contains no `unsafe` code at all,
  enforced by `#![forbid(unsafe_code)]`.
* **Optional C++ wrappers:** the `cpp` feature wraps the original [C++ library](https://github.com/fast-pack/FastPFor),
  including its other codecs.

### Choosing a format

The two formats compress equally well, but are **not interchangeable** (see [Wire format](#wire-format)), and differ in
compatibility and speed:

|                             | Sequential (`FastPForSequential*`)                       | Interleaved (`FastPForInterleaved*`)                      |
|-----------------------------|----------------------------------------------------------|-----------------------------------------------------------|
| C++ equivalent              | `FastPFor`, `u32` and `u64`                              | `SIMDFastPFor`, `u32` only                                |
| SIMD on `x86_64`            | AVX2, detected at runtime; portable on older CPUs        | SSE2: every `x86_64` CPU, no detection                    |
| SIMD on `aarch64`           | NEON, little-endian (`u64` wider than 32 bits: portable) | NEON, little-endian                                       |
| `u32` decode (cycles/value) | 1.21-1.29                                                | **0.92-1.02**                                             |
| `u64` decode (cycles/value) | 2.45-2.49                                                | **1.86-1.91**                                             |
| `u32` encode (cycles/value) | 5.07-5.43                                                | **4.44-5.02**                                             |
| `u64` encode (cycles/value) | 6.30-7.38                                                | **5.86-6.50**                                             |
| Code size (`u64`)           | smaller                                                  | about 140 KB more: unrolled kernels for each of 64 widths |

The speeds are CPU cycles per value for 128- and 256-value blocks with the default `Auto` kernels, from one machine
(see [Benchmarks](#benchmarks), which also compares them with the C++ library), so treat them only as relative data points.

The Rust `FastPFor` codecs, scalar **and** `Simd`, write byte-identical streams, and those streams are identical to
the **non-SIMD** C++ `FastPFor` codec (`CppFastPFor128` / `CppFastPFor256`) for both `u32` and `u64`.
`Simd` is a faster implementation of the same format, so encoders and decoders can be mixed freely.
Tests and fuzzing check the scalar codecs byte-for-byte against the C++ library, and `Simd` against scalar, on` x86_64` and `aarch64`.

**In short:** use sequential to stay compatible with existing data and with the C++ `FastPFor`.
Use interleaved to read or write C++ `SIMDFastPFor` data, or for the fastest decoding on any `x86_64` or `aarch64` CPU.

## Wire format

`FastPFor` has two wire formats, sequential and interleaved. They are **not interchangeable**, and decoding one as the
other is not detected: the output is silently wrong. Pick one per data set. Each codec's name says which format it
writes, then the value width in bits and the block size: `FastPFor<Format><value bits>x<block size>`.

| Codec | Format | Values | Block | C++ equivalent |
|---|---|---|---|---|
| `FastPForSequential32x128` | sequential | `u32` | 128 | `FastPFor<4>` (`CppFastPFor128`) |
| `FastPForSequential32x256` | sequential | `u32` | 256 | `FastPFor<8>` (`CppFastPFor256`) |
| `FastPForSequential64x128` | sequential | `u64` | 128 | `FastPFor<4>`, 64-bit path (`CppFastPFor128::encode64`) |
| `FastPForSequential64x256` | sequential | `u64` | 256 | `FastPFor<8>`, 64-bit path (`CppFastPFor256::encode64`) |
| `FastPForInterleaved32x128` | interleaved | `u32` | 128 | `SIMDFastPFor<4>` (`CppSimdFastPFor128`) |
| `FastPForInterleaved32x256` | interleaved | `u32` | 256 | `SIMDFastPFor<8>` (`CppSimdFastPFor256`) |
| `FastPForInterleaved64x128` | interleaved | `u64` | 128 | none: this crate's extension |
| `FastPForInterleaved64x256` | interleaved | `u64` | 256 | none: this crate's extension |

Every Rust codec is byte-identical to its C++ equivalent, and decodes its output. Tests and fuzzing check this
against the C++ library on `x86_64` and `aarch64`.

* **Sequential** is what C++ calls `FastPFor`: each block is bit-packed 32 values at a time into one
  continuous bitstream.
* **Interleaved** is what C++ calls `SIMDFastPFor`: each block is bit-packed 128 values at a time,
  interleaved over the lanes of a 128-bit vector. Value `i` goes to lane `i % 4`, and each lane is packed on its own.
  The bulk of each exception array uses the same layout. The encoder's bit-width choice also differs slightly,
  so the two formats' sizes can differ by a word or two. Neither format pads blocks.
* C++ has no 64-bit `SIMDFastPFor`. The `u64` interleaved format is this crate's extension of the same layout,
  with two 64-bit lanes per vector, so for `u64` there is nothing in C++ to interoperate with.

Despite the C++ names, the format and the implementation are independent: both formats have portable and SIMD
implementations in Rust (see [SIMD](#simd)).

## Usage

### Rust implementation (default)

Pick a codec from the [table above](#wire-format). The codecs handle any input length: they compress whole
blocks with `FastPFor` and the remaining values with `VariableByte`.

```rust
use fastpfor::{AnyLenCodec, FastPForSequential32x256};

let mut codec = FastPForSequential32x256::default();
let input: Vec<u32> = (0..1000).collect();

let mut encoded = Vec::new();
codec.encode(&input, &mut encoded).unwrap();

let mut decoded = Vec::new();
codec.decode(&encoded, &mut decoded, None).unwrap();

assert_eq!(decoded, input);
```

`u64` values work the same way. Those codecs also implement `BlockCodec64` (`encode64` / `decode64`),
the interface the C++ wrappers use for 64-bit values.

```rust
use fastpfor::{AnyLenCodec, FastPForSequential64x256};

let mut codec = FastPForSequential64x256::default();
let input: Vec<u64> = (0..600).map(|i| i * 1_000_000_000).collect();

let mut encoded = Vec::new();
codec.encode(&input, &mut encoded).unwrap();

let mut decoded = Vec::new();
codec.decode(&encoded, &mut decoded, None).unwrap();

assert_eq!(decoded, input);
```

The two formats write different bytes for the same input:

```rust
use fastpfor::{AnyLenCodec, FastPForInterleaved32x256, FastPForSequential32x256};

let input: Vec<u32> = (0..1000).collect();

let mut interleaved = Vec::new();
FastPForInterleaved32x256::default().encode(&input, &mut interleaved).unwrap();

let mut sequential = Vec::new();
FastPForSequential32x256::default().encode(&input, &mut sequential).unwrap();

assert_ne!(interleaved, sequential);
```

For block-aligned input, each codec has a block-only counterpart without the tail, named
`FastPFor<Format>Block<value bits>x<block size>` (for example `FastPForSequentialBlock32x256`), through the
lower-level `BlockCodec` API:

```rust
use fastpfor::{BlockCodec, FastPForSequentialBlock32x256, slice_to_blocks};

type Codec = FastPForSequentialBlock32x256;

let mut codec = Codec::default();
let input: Vec<u32> = (0..512).collect();   // exactly 2 blocks of 256

let (blocks, remainder) = slice_to_blocks::<Codec>(&input);
assert_eq!(blocks.len(), 2);
assert!(remainder.is_empty());

let mut encoded = Vec::new();
codec.encode_blocks(blocks, &mut encoded).unwrap();

let mut decoded = Vec::new();
codec.decode_blocks(&encoded, Some(u32::try_from(blocks.len() * 256).expect("block count fits in u32")), &mut decoded).unwrap();

assert_eq!(decoded, input);
```

### Short arrays: `Pfor`

`Pfor` is for arrays of a few dozen to a few thousand `u32` or `u64` values, in Rust only.
`FastPFor` works on blocks of 128 or 256 values and codes the rest with `VariableByte`, which does not pay off for short arrays.
`Pfor` cuts the array into chunks and stores the few large values of a chunk apart, so they do not widen the others.

You keep the count and the chunk size, as they are not stored.
`max_values` rejects a corrupt count before you allocate for it, and `encode_below` encodes only if the result is smaller than a limit.
The [format](https://docs.rs/fastpfor/latest/fastpfor/struct.Pfor.html) is in the API docs.

Prior art:
- Lucene's `PForDeltaDocIdSet` has nearly the same format.
- The width search is `OptPFD` (Yan, Ding and Suel, 2009).

```rust
use fastpfor::Pfor;

let pfor = Pfor::new(128).unwrap();
let input: Vec<u32> = (0..100).map(|i| if i == 7 { 100_000 } else { i % 8 }).collect();

let mut encoded = Vec::new();
pfor.encode(&input, &mut encoded);

let mut decoded = vec![0; input.len()];
pfor.decode(&encoded, &mut decoded).unwrap();

assert_eq!(decoded, input);
```

### C++ Wrapper (`cpp` feature)

Enable the `cpp` feature in `Cargo.toml`:

```toml
fastpfor = { version = "0.10", features = ["cpp"] }
```

All C++ codecs implement the same `AnyLenCodec` trait (`encode` / `decode`), so
the usage pattern is identical to the Rust examples above — just swap the codec type,
e.g. `cpp::CppFastPFor128::new()`.

**Thread safety:** C++ codec instances have internal state and are **not thread-safe**.
Create one instance per thread or synchronize access externally.

## Crate Features

| Feature        | Default | Description                                                                                  |
|----------------|---------|----------------------------------------------------------------------------------------------|
| `rust`         | **yes** | Pure-Rust implementation — safe code, no build dependencies                                  |
| `simd`         | **yes** | SIMD kernels (AVX2, SSE2, NEON); without it the codecs always use the portable code          |
| `cpp`          | no      | C++ wrapper via CXX — requires a C++14 compiler with SIMD support                            |
| `cpp_portable` | no      | Enables `cpp`, compiles C++ with SSE4.2 baseline (runs on any x86-64 from ~2008+)            |
| `cpp_native`   | no      | Enables `cpp`, compiles C++ with `-march=native` for maximum throughput on the build machine |

The `FASTPFOR_SIMD_MODE` environment variable (`portable` or `native`) can override the SIMD mode at build time.

**Recommendation:** Use `cpp_portable` (not `cpp_native`) for distributable binaries.

### SIMD

The Rust codecs pick the fastest implementation available, and every implementation writes the same bytes, so
the format, value width and block size in the codec's name are the only choices that matter for the data.

* With the default `simd` feature: AVX2 on `x86_64` for the sequential format, selected at runtime, and SSE2 for the
  interleaved one; NEON on little-endian `aarch64` for both.
* Without a SIMD implementation for the target (for example WASM), or on an `x86_64` CPU without AVX2 for the
  sequential format, the codecs use the portable code. So does every target when the `simd` feature is disabled,
  which also leaves this crate with no `unsafe` code (its dependencies, such as `bytemuck`, still have their own):

```toml
fastpfor = { version = "0.10", default-features = false, features = ["rust"] }
```

**Advanced:** benchmarks, tests and low-level code can choose the implementation in code instead.
`FastPForBlock` and `FastPForCodec`, which the named codecs are aliases of, take it as their last type parameter:
`Auto` (the default: the behavior above) or `Portable` (always the portable code).

```rust
use fastpfor::{AnyLenCodec, FastPForCodec, FastPForSequential32x256, Portable, Sequential};

let input: Vec<u32> = (0..1000).collect();

let mut default = Vec::new();
FastPForSequential32x256::default().encode(&input, &mut default).unwrap();

let mut portable = Vec::new();
FastPForCodec::<Sequential, u32, 256, Portable>::default().encode(&input, &mut portable).unwrap();

assert_eq!(default, portable);
```

## Supported Algorithms

### Rust (`rust` feature)

The `FastPFor` codecs are listed under [Wire format](#wire-format). They are `CompositeCodec`s of a block-only
`FastPForBlock` and a `VariableByte` tail; `CompositeCodec` can chain other block and tail codecs as well.

| Codec                  | Description                                                                         |
|------------------------|-------------------------------------------------------------------------------------|
| `FastPForSequential32x*`, `FastPForSequential64x*`   | Sequential format (C++ `FastPFor`), any length, `u32` or `u64`      |
| `FastPForInterleaved32x*`, `FastPForInterleaved64x*` | Interleaved format (C++ `SIMDFastPFor`), any length, `u32` or `u64` |
| `FastPForSequentialBlock*`, `FastPForInterleavedBlock*` | The same, for whole blocks only                                  |
| `FastPForBlock`        | `FastPFor` for whole blocks only, generically: `FastPForBlock<Format, T, BLOCK_SIZE>` |
| `Pfor`                 | Byte-oriented patched frame-of-reference for short arrays, `u32` or `u64`; see [above](#short-arrays-pfor) |
| `VariableByte`         | Variable-byte encoding, MSB is opposite to protobuf's varint                        |
| `JustCopy`             | No compression; useful as a baseline                                                |

### C++ (`cpp` feature)

All C++ codecs are composite (any-length) and implement `AnyLenCodec` only.
`u64`-capable codecs (`CppFastPFor128`, `CppFastPFor256`, `CppVarInt`) also implement `BlockCodec64` with `encode64` / `decode64`.

| Codec                       | Notes                                                                  |
|-----------------------------|------------------------------------------------------------------------|
| `CppFastPFor128`            | `FastPFor<4> + VByte`, sequential: `FastPForSequential32x128` / `64x128` in Rust |
| `CppFastPFor256`            | `FastPFor<8> + VByte`, sequential: `FastPForSequential32x256` / `64x256` in Rust |
| `CppSimdFastPFor128`        | `SIMDFastPFor<4> + VByte`, interleaved: `FastPForInterleaved32x128` in Rust |
| `CppSimdFastPFor256`        | `SIMDFastPFor<8> + VByte`, interleaved: `FastPForInterleaved32x256` in Rust |
| `CppBP32`                   | Binary packing, 32-bit blocks                                          |
| `CppFastBinaryPacking8`     | Binary packing, 8-bit groups                                           |
| `CppFastBinaryPacking16`    | Binary packing, 16-bit groups                                          |
| `CppFastBinaryPacking32`    | Binary packing, 32-bit groups                                          |
| `CppSimdBinaryPacking`      | SIMD-optimized binary packing                                          |
| `CppPFor`                   | Patched frame-of-reference                                             |
| `CppSimplePFor`             | Simplified `PFor` variant                                              |
| `CppNewPFor`                | `PFor` with improved exception handling                                |
| `CppOptPFor`                | Optimized `PFor`                                                       |
| `CppPFor2008`               | Reference implementation from original paper                           |
| `CppSimdPFor`               | SIMD `PFor`                                                            |
| `CppSimdSimplePFor`         | SIMD `SimplePFor`                                                      |
| `CppSimdNewPFor`            | SIMD `NewPFor`                                                         |
| `CppSimdOptPFor`            | SIMD `OptPFor`                                                         |
| `CppSimple16`               | 16 packing modes in 32-bit words                                       |
| `CppSimple9`                | 9 packing modes                                                        |
| `CppSimple9Rle`             | Simple9 with run-length encoding                                       |
| `CppSimple8b`               | 8 packing modes in 64-bit words                                        |
| `CppSimple8bRle`            | Simple8b with run-length encoding                                      |
| `CppSimdGroupSimple`        | SIMD group-simple encoding                                             |
| `CppSimdGroupSimpleRingBuf` | SIMD group-simple with ring buffer                                     |
| `CppVByte`                  | Standard variable-byte encoding                                        |
| `CppMaskedVByte`            | SIMD masked variable-byte                                              |
| `CppStreamVByte`            | SIMD stream variable-byte                                              |
| `CppVarInt`                 | Standard varint. Also supports `u64`.                                  |
| `CppVarIntGb`               | Group varint                                                           |
| `CppCopy`                   | No compression (baseline)                                              |

## Benchmarks

Rust (the default `Auto` kernels) against the original C++ library, in CPU cycles per value: lower is better.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="benches/charts/decode-dark.svg">
  <img alt="Decoding: CPU cycles per value of Rust and C++ for each format, value type and block size" src="benches/charts/decode-light.svg">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="benches/charts/encode-dark.svg">
  <img alt="Encoding: CPU cycles per value of Rust and C++ for each format, value type and block size" src="benches/charts/encode-light.svg">
</picture>

Rust is faster in every configuration that C++ supports: it encodes in 1.3-1.5× fewer cycles, and decodes the
sequential format in 1.3-1.5× fewer cycles and the interleaved format in 1.1-1.2× fewer. C++ has no 64-bit
`SIMDFastPFor`, so interleaved `u64` has no C++ counterpart.

| Format      | Type  | Block | Encode: Rust |  C++ | Rust speedup | Decode: Rust |  C++ | Rust speedup |
|-------------|-------|-------|-------------:|-----:|-------------:|-------------:|-----:|-------------:|
| Sequential  | `u32` | 128   |         5.43 | 8.13 |        1.50× |         1.21 | 1.85 |        1.53× |
| Sequential  | `u32` | 256   |         5.07 | 7.74 |        1.53× |         1.29 | 1.63 |        1.26× |
| Sequential  | `u64` | 128   |         7.38 | 9.33 |        1.26× |         2.49 | 3.76 |        1.51× |
| Sequential  | `u64` | 256   |         6.30 | 8.56 |        1.36× |         2.45 | 3.69 |        1.51× |
| Interleaved | `u32` | 128   |         5.02 | 7.19 |        1.43× |         1.02 | 1.09 |        1.06× |
| Interleaved | `u32` | 256   |         4.44 | 6.85 |        1.54× |         0.92 | 1.05 |        1.15× |
| Interleaved | `u64` | 128   |         6.50 |  n/a |          n/a |         1.91 |  n/a |          n/a |
| Interleaved | `u64` | 256   |         5.86 |  n/a |          n/a |         1.86 |  n/a |          n/a |

"Rust speedup" is C++ cycles divided by Rust cycles.

**How this was measured:** three runs of `just bench perf` (hardware counters through `perf stat`, pinned to one core)
on an Intel i9-10885H laptop, with the C++ library built with `-march=native` and called through the `cpp` feature's
wrappers. Each run encodes and decodes 131,172 values (two 65,536-value pages plus a partial block), a mix of small,
clustered, ascending, sparse (many exceptions), and large values; for `u64`, also values wider than 32 bits.
The charts show the median run, with whiskers from the fastest to the slowest one: a single run can be a third
slower than the median on this machine, so compare medians, not single runs.

* `just bench perf [mode] [cpu]` counts cycles and instructions with the CPU's hardware counters. It needs
  `kernel.perf_event_paranoid` of 2 or lower, and explains how to set it if not. `mode` is how the C++ library is
  built (`native` or `portable`). With `--save <file>` it keeps the raw counts, and
  `benches/charts/render.py <files>` redraws the charts from them.
* `just bench instructions [mode]` counts instructions with valgrind instead: slower, but exact, and needs no kernel
  setting. Both accept `--filter <case>`, e.g. `--filter Interleaved-u32-128`.
* CI runs the valgrind benchmark on every pull request, for the pull request and its base commit, and posts the
  results as a PR comment.

## Build Requirements

- **Rust feature** (`rust`, the default): no additional dependencies.
- **C++ feature** (`cpp`): requires a C++14-capable compiler with SIMD intrinsics.
  See [FastPFor C++ requirements](https://github.com/fast-pack/FastPFor?tab=readme-ov-file#software-requirements).

### Linux

The default GitHub Actions runner has all needed dependencies.

For local development:

```bash
# This list may be incomplete
sudo apt-get install build-essential
```

On ARM/aarch64, the C++ library uses native NEON intrinsics and needs no extra packages.

### macOS

The Xcode command line tools are enough, on both Intel and Apple Silicon.

## Development

This project uses [just](https://github.com/casey/just#readme) as a task runner:

```bash
cargo install just   # install once
just                 # list available commands
just test            # run all tests
```

## License

Licensed under either of

* Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
* MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)
  at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the
Apache-2.0 license, shall be dual-licensed as above, without any
additional terms or conditions.
