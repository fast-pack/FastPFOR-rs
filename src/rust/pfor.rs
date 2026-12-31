//! `Pfor`, a patched bit-packing codec for short arrays.

use crate::rust::integer_compression::fastpfor_int::FastPForInt;
use crate::rust::kernels::{BitPacker, WithBitPacker, dispatch};
use crate::{FastPForError, FastPForResult};

/// Integer types [`Pfor`] codes: `u32` and `u64`. Sealed.
pub trait PforInt: FastPForInt + Into<u64> + TryFrom<u64> {}

impl PforInt for u32 {}
impl PforInt for u64 {}

/// Longest chunk: the exception count of a chunk must fit in one byte, and is below the chunk length.
const MAX_CHUNK: usize = 256;

/// Words the kernels write for 32 values at most: one per bit, so 64 for `u64`.
const GROUP_WORDS: usize = 64;

/// Fewest values of a chunk to pack with the kernels, which work on 32 at a time. Shorter chunks waste their padding.
const MIN_PACK_VALUES: usize = 16;

/// A codec for short arrays of `u32` or `u64`, coded as patched bit-packing.
///
/// An array is cut into chunks of `chunk` values, the last one may be shorter. Each chunk takes one header byte and
/// the bits its values need. Most values of a chunk are stored with the same number of low bits. The few larger
/// ones, the exceptions, store their remaining high bits separately and are patched in when decoding.
///
/// Use it when arrays have a few dozen to a few thousand values. [`FastPFor`](crate::FastPForSequential32x128) works
/// on blocks of 128 or 256 values and is better for long arrays, and `VariableByte` costs more bytes for small values.
///
/// The count and the chunk size are not stored. The caller keeps them and gives the same `chunk` to the encoder and
/// the decoder.
///
/// # Format
///
/// A chunk of `n` values is a sequence of bit fields, least significant bit first. Every field starts on a new byte.
///
/// | Field | Size | Content |
/// |---|---|---|
/// | header | 1 byte | bits 0-6: width `w` of the low bits, up to the element width (32 or 64); bit 7: exceptions follow |
/// | low bits | `ceil(n * w / 8)` bytes | the low `w` bits of every value |
/// | exception count `c` | 1 byte | only with bit 7; `1 <= c < n` |
/// | exception width `ew` | 1 byte | only with bit 7; `1 <= ew`, and `w + ew` is at most the element width |
/// | indexes | `ceil(c * ceil(log2 n) / 8)` bytes | only with bit 7; `ceil(log2 n)` bits per exception (0 for `n = 1`), strictly increasing |
/// | high bits | `ceil(c * ew / 8)` bytes | only with bit 7; `value >> w` of each exception, in index order, `ew` bits each |
///
/// The encoder picks the `w` with the smallest size for each chunk, and the larger `w` on a tie.
///
/// # Example
///
/// Of these 16 values, only the first needs more than 4 bits. The encoding takes 13 bytes: the header `0x84`
/// (`w = 4`, exceptions follow), 8 bytes of low bits, and one exception (`c = 1`, `ew = 5`) at index 0 with high bits
/// `402 >> 4 = 25`.
///
/// ```
/// use fastpfor::Pfor;
///
/// let values: [u32; 16] = [402, 1, 10, 0, 0, 0, 0, 9, 10, 0, 9, 10, 9, 0, 0, 0];
/// let pfor = Pfor::new(128).unwrap();
///
/// let mut bytes = Vec::new();
/// pfor.encode(&values, &mut bytes);
/// assert_eq!(
///     bytes,
///     [0x84, 0x12, 0x0A, 0x00, 0x90, 0x0A, 0xA9, 0x09, 0x00, 0x01, 0x05, 0x00, 0x19]
/// );
///
/// let mut decoded = [0u32; 16];
/// assert_eq!(pfor.decode(&bytes, &mut decoded).unwrap(), bytes.len());
/// assert_eq!(decoded, values);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Pfor {
    chunk: usize,
}

impl Pfor {
    /// Creates a codec with chunks of `chunk` values.
    ///
    /// Short chunks follow the data more closely but pay for a header more often. 128 is a good start.
    ///
    /// # Errors
    /// [`FastPForError::InvalidInputLength`] unless `1 <= chunk <= 256`.
    pub fn new(chunk: usize) -> FastPForResult<Self> {
        if (1..=MAX_CHUNK).contains(&chunk) {
            Ok(Self { chunk })
        } else {
            Err(FastPForError::InvalidInputLength(chunk))
        }
    }

    /// The most values that `bytes` bytes can hold, as every chunk takes a byte at least.
    ///
    /// Use it to reject a corrupt value count before allocating for it.
    #[must_use]
    pub fn max_values(self, bytes: usize) -> usize {
        bytes.saturating_mul(self.chunk)
    }

    /// Appends the encoding of `values` to `out`. No values encode to no bytes.
    pub fn encode<T: PforInt>(self, values: &[T], out: &mut Vec<u8>) {
        dispatch(Encode {
            chunk: self.chunk,
            values,
            limit: usize::MAX,
            out,
        });
    }

    /// Appends the encoding of `values` to `out` if it takes fewer than `limit` bytes, and returns whether it did.
    /// Otherwise `out` stays as it was. A `limit` of 0 never succeeds.
    ///
    /// Use it to pick the smallest of several codecs, or with `usize::MAX` to get the encoded size. It stops at the
    /// first chunk that cannot fit.
    #[must_use]
    pub fn encode_below<T: PforInt>(self, values: &[T], limit: usize, out: &mut Vec<u8>) -> bool {
        dispatch(Encode {
            chunk: self.chunk,
            values,
            limit,
            out,
        })
    }

    /// Fills all of `out` from the start of `input`, and returns the number of bytes read.
    ///
    /// The length of `out` is the number of values, which the caller keeps. Corrupt input gives an error, and never
    /// a panic, an allocation or a read past `input`.
    ///
    /// # Errors
    /// [`FastPForError::NotEnoughData`] if `input` ends early, and [`FastPForError::CorruptPfor`] if a chunk has an
    /// impossible width, exception count or exception index. The content of `out` is then unspecified.
    pub fn decode<T: PforInt>(self, input: &[u8], out: &mut [T]) -> FastPForResult<usize> {
        // The kernels cost a dispatch and a zeroed word buffer per call, and a word copy per chunk. Short arrays and
        // short chunks do not repay that, and the numbers double for `u64`.
        let width = usize::from(T::WIDTH);
        if out.len() >= width / 2 && self.chunk >= width / 4 {
            return dispatch(Decode {
                chunk: self.chunk,
                input,
                out,
            });
        }
        let mut rest = input;
        for values in out.chunks_mut(self.chunk) {
            rest = decode_chunk(rest, values, |low, w, values| {
                let mut bits = BitReader::new(low);
                for value in values {
                    *value = T::try_from(bits.read(w)).map_err(|_| TOO_WIDE)?;
                }
                Ok(())
            })?;
        }
        Ok(input.len() - rest.len())
    }
}

const TOO_WIDE: FastPForError = FastPForError::CorruptPfor("value wider than the element type");

/// Writes bit fields to the end of a byte vector, least significant bit first.
struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    /// Bits not written yet: fewer than 64 after each `write`.
    acc: u128,
    pending: u8,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            acc: 0,
            pending: 0,
        }
    }

    /// Writes the low `bits` bits of `field`, up to 64; the others must be zeros.
    fn write(&mut self, field: u64, bits: u8) {
        self.acc |= u128::from(field) << self.pending;
        self.pending += bits;
        // Eight bytes at a time.
        if self.pending >= 64 {
            self.out.extend_from_slice(&self.acc.to_le_bytes()[..8]);
            self.acc >>= 64;
            self.pending -= 64;
        }
    }

    /// Writes the bytes left, the last one padded with zeros.
    fn finish(self) {
        let len = usize::from(self.pending.div_ceil(8));
        self.out.extend_from_slice(&self.acc.to_le_bytes()[..len]);
    }
}

/// Reads bit fields from bytes, least significant bit first. Past the end it reads zeros.
struct BitReader<'a> {
    bytes: &'a [u8],
    /// Bits taken from `bytes` and not read yet.
    acc: u128,
    available: u8,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            acc: 0,
            available: 0,
        }
    }

    /// Reads a field of `bits` bits, up to 64.
    fn read(&mut self, bits: u8) -> u64 {
        if self.available < bits {
            // Eight more bytes, or what is left of them, with zeros after.
            let mut word = [0; 8];
            let len = self.bytes.len().min(8);
            word[..len].copy_from_slice(&self.bytes[..len]);
            self.bytes = &self.bytes[len..];
            self.acc |= u128::from(u64::from_le_bytes(word)) << self.available;
            self.available += 64;
        }
        let field = self.acc & ((1 << bits) - 1);
        self.acc >>= bits;
        self.available -= bits;
        // At most 64 bits are left after the mask.
        field as u64
    }
}

/// Bytes of `count` fields of `bits` bits each.
fn bytes_for(count: usize, bits: u8) -> usize {
    (count * usize::from(bits)).div_ceil(8)
}

/// Bits of an exception index in a chunk of `n` values: `ceil(log2 n)`.
fn index_bits(n: usize) -> u8 {
    // The bits of `n - 1`, at most 8 for a chunk of at most 256 values.
    (usize::BITS - n.saturating_sub(1).leading_zeros()).to_le_bytes()[0]
}

/// Encodes the chunks of `values`.
struct Encode<'a, T> {
    chunk: usize,
    values: &'a [T],
    /// The encoding must take fewer bytes.
    limit: usize,
    out: &'a mut Vec<u8>,
}

impl<T: PforInt> WithBitPacker<T> for Encode<'_, T> {
    /// Whether the encoding took fewer than `limit` bytes. If not, `out` is as it was.
    type Output = bool;

    #[expect(
        clippy::inline_always,
        reason = "the kernels must inline into the AVX2 caller"
    )]
    #[inline(always)]
    fn run(self, packer: impl BitPacker<T>) -> bool {
        let start = self.out.len();
        let mut total = 0;
        let mut chunks = self.values.chunks(self.chunk);
        while let Some(values) = chunks.next() {
            let plan = plan_chunk(values);
            total += plan.size;
            // Every chunk still to come takes a byte at least.
            if total + chunks.len() >= self.limit {
                self.out.truncate(start);
                return false;
            }
            encode_chunk(values, &plan, self.out, packer);
        }
        total < self.limit
    }
}

/// Decodes the chunks of `out` with the kernels.
struct Decode<'a, T> {
    chunk: usize,
    input: &'a [u8],
    out: &'a mut [T],
}

impl<T: PforInt> WithBitPacker<T> for Decode<'_, T> {
    type Output = FastPForResult<usize>;

    #[expect(
        clippy::inline_always,
        reason = "the kernels must inline into the AVX2 caller"
    )]
    #[inline(always)]
    fn run(self, packer: impl BitPacker<T>) -> Self::Output {
        // The kernels read a group of 32 values from `T::WIDTH` words at most. The buffer is zeroed on every call, which
        // costs a `memset` that short chunks do not repay, so it is as long as the chunk needs: 64, 256 or 512 words.
        let words = self.chunk.div_ceil(32) * usize::from(T::WIDTH);
        if words <= 64 {
            self.decode::<64>(packer)
        } else if words <= 256 {
            self.decode::<256>(packer)
        } else {
            self.decode::<{ 2 * MAX_CHUNK }>(packer)
        }
    }
}

impl<T: PforInt> Decode<'_, T> {
    #[expect(
        clippy::inline_always,
        reason = "the kernels must inline into the AVX2 caller"
    )]
    #[inline(always)]
    fn decode<const WORDS: usize>(self, packer: impl BitPacker<T>) -> FastPForResult<usize> {
        // Later chunks leave stale words in it. They only reach the padding of a last group, which is dropped.
        let mut words = [0u32; WORDS];
        let mut rest = self.input;
        for values in self.out.chunks_mut(self.chunk) {
            rest = decode_chunk(rest, values, |low, w, values| {
                // Copy the low bits into words, which are little-endian.
                if let Some((dst, _)) =
                    bytemuck::cast_slice_mut::<u32, u8>(&mut words).split_at_mut_checked(low.len())
                {
                    dst.copy_from_slice(low);
                }
                for word in words.iter_mut().take(low.len().div_ceil(4)) {
                    *word = u32::from_le(*word);
                }
                let (whole, tail) = values.split_at_mut(values.len() / 32 * 32);
                let groups = whole.len() / 32;
                for group in 0..groups {
                    packer.unpack(&words, group * usize::from(w), whole, group * 32, w);
                }
                if !tail.is_empty() {
                    let mut last = [T::zero(); 32];
                    packer.unpack(&words, groups * usize::from(w), &mut last, 0, w);
                    tail.copy_from_slice(&last[..tail.len()]);
                }
                Ok(())
            })?;
        }
        Ok(self.input.len() - rest.len())
    }
}

/// How to encode a chunk.
struct Plan {
    /// Width of the low bits.
    w: u8,
    exceptions: usize,
    index_bits: u8,
    /// Width of the high bits of an exception.
    ew: u8,
    /// Encoded size in bytes.
    size: usize,
}

/// Significant bits of `v`: 0 for 0.
#[inline]
fn width<T: PforInt>(v: T) -> u8 {
    // `ilog2` of `2v | 1` needs no case for zero, which `leading_zeros` costs without the `lzcnt` instruction.
    // A `u32` shifted in `u64` cannot overflow. A `u64` cannot be shifted, so it keeps its case.
    if T::WIDTH == 32 {
        let v: u64 = v.into();
        ((v << 1) | 1).ilog2().to_le_bytes()[0]
    } else {
        v.significant_bits()
    }
}

/// Finds the cheapest coding of a non-empty chunk, as `OptPFD` does.
fn plan_chunk<T: PforInt>(values: &[T]) -> Plan {
    let n = values.len();
    // `widths[b]`: values of exactly `b` significant bits; a chunk has at most 256 values.
    let mut widths = [0u16; 65];
    for &v in values {
        widths[usize::from(width(v))] += 1;
    }
    // The widest value has the width of the OR of all.
    let max = width(values.iter().fold(T::zero(), |or, &v| or | v));

    // Try every low width from the maximum down, and keep the smallest size, and the larger width on a tie.
    // The values wider than `w` are the exceptions.
    let index_bits = index_bits(n);
    let mut best = (max, 1 + bytes_for(n, max));
    let mut exceptions = 0;
    let mut best_exceptions = 0;
    for w in (0..max).rev() {
        exceptions += usize::from(widths[usize::from(w) + 1]);
        if exceptions >= n {
            break; // Every value is an exception, and a chunk needs one that is not.
        }
        let size = 1
            + bytes_for(n, w)
            + 2
            + bytes_for(exceptions, index_bits)
            + bytes_for(exceptions, max - w);
        if size < best.1 {
            best = (w, size);
            best_exceptions = exceptions;
        }
    }

    Plan {
        w: best.0,
        exceptions: best_exceptions,
        index_bits,
        ew: max - best.0,
        size: best.1,
    }
}

/// Appends the encoding of a non-empty chunk, planned by `plan_chunk`, to `out`.
#[expect(
    clippy::inline_always,
    reason = "the kernels must inline into the AVX2 caller"
)]
#[inline(always)]
fn encode_chunk<T: PforInt>(
    values: &[T],
    plan: &Plan,
    out: &mut Vec<u8>,
    packer: impl BitPacker<T>,
) {
    let &Plan {
        w,
        exceptions: count,
        index_bits,
        ew,
        size,
    } = plan;
    let mask = if w == 0 {
        T::zero()
    } else {
        T::max_value() >> usize::from(T::WIDTH - w)
    };

    out.reserve(size);
    out.push(w | if count > 0 { 0x80 } else { 0 });

    if values.len() >= MIN_PACK_VALUES {
        // The kernels pack 32 values into `w` words. The last group is padded, and its padding is cut off.
        let start = out.len();
        let mut words = [0; GROUP_WORDS];
        for group in values.chunks(32) {
            let mut low = [T::zero(); 32];
            for (low, &v) in low.iter_mut().zip(group) {
                *low = v & mask;
            }
            packer.pack(&low, 0, &mut words, 0, w);
            let words = &words[..usize::from(w)];
            if cfg!(target_endian = "little") {
                out.extend_from_slice(bytemuck::cast_slice(words));
            } else {
                for word in words {
                    out.extend_from_slice(&word.to_le_bytes());
                }
            }
        }
        out.truncate(start + bytes_for(values.len(), w));
    } else {
        let mut bits = BitWriter::new(out);
        for &v in values {
            bits.write((v & mask).into(), w);
        }
        bits.finish();
    }

    if count == 0 {
        return;
    }
    out.push(u8::try_from(count).expect("fewer than the 256 values of a chunk"));
    out.push(ew);
    // The indexes of the exceptions, then their high bits.
    let mut bits = BitWriter::new(out);
    for (index, _) in values.iter().enumerate().filter(|&(_, &v)| v > mask) {
        bits.write(u64::try_from(index).unwrap_or_default(), index_bits);
    }
    bits.finish();
    let mut bits = BitWriter::new(out);
    for &v in values.iter().filter(|&&v| v > mask) {
        bits.write((v >> usize::from(w)).into(), ew);
    }
    bits.finish();
}

/// Decodes one chunk from the front of `input` into all of `out`, and returns the rest of `input`.
///
/// `unpack_low` fills `out` from the low bits, given the bytes that hold them and their width.
#[expect(
    clippy::inline_always,
    reason = "the kernels must inline into the AVX2 caller"
)]
#[inline(always)]
fn decode_chunk<'a, T: PforInt>(
    input: &'a [u8],
    out: &mut [T],
    unpack_low: impl FnOnce(&[u8], u8, &mut [T]) -> FastPForResult<()>,
) -> FastPForResult<&'a [u8]> {
    let n = out.len();
    let (&header, rest) = input.split_first().ok_or(FastPForError::NotEnoughData)?;
    let w = header & 0x7f;
    if w > T::WIDTH {
        return Err(FastPForError::CorruptPfor(
            "low width above the element width",
        ));
    }
    let (low, rest) = rest
        .split_at_checked(bytes_for(n, w))
        .ok_or(FastPForError::NotEnoughData)?;
    unpack_low(low, w, out)?;
    if header & 0x80 == 0 {
        return Ok(rest);
    }

    let (&[count, ew], rest) = rest
        .split_first_chunk()
        .ok_or(FastPForError::NotEnoughData)?;
    if count == 0 || usize::from(count) >= n {
        return Err(FastPForError::CorruptPfor("exception count out of range"));
    }
    if ew == 0 || ew > T::WIDTH - w {
        return Err(FastPForError::CorruptPfor("exception width out of range"));
    }
    let index_bits = index_bits(n);
    let (indexes, rest) = rest
        .split_at_checked(bytes_for(usize::from(count), index_bits))
        .ok_or(FastPForError::NotEnoughData)?;
    let (highs, rest) = rest
        .split_at_checked(bytes_for(usize::from(count), ew))
        .ok_or(FastPForError::NotEnoughData)?;

    let (mut indexes, mut highs) = (BitReader::new(indexes), BitReader::new(highs));
    // The indexes increase, so each is at least the one before plus 1.
    let mut next_index = 0;
    for _ in 0..count {
        let index = usize::try_from(indexes.read(index_bits)).unwrap_or(usize::MAX);
        let high = highs.read(ew);
        let value = out.get_mut(index).filter(|_| index >= next_index).ok_or(
            FastPForError::CorruptPfor("exception index out of range or not increasing"),
        )?;
        // `w + ew` is at most the element width, so the high bits fit.
        *value = T::try_from((*value).into() | high << w).map_err(|_| TOO_WIDE)?;
        next_index = index + 1;
    }
    Ok(rest)
}
