//! `Pfor`, the short-array codec.

use crate::rust::integer_compression::fastpfor::UnpackFn;
use crate::rust::integer_compression::fastpfor_int::FastPForInt;
use crate::rust::kernels::{UnpackJob, run_unpack};
use crate::{FastPForError, FastPForResult};

/// Integer types [`Pfor`] codes: `u32` and `u64`. Sealed.
pub trait PforInt: FastPForInt + Into<u64> + TryFrom<u64> {}

impl PforInt for u32 {}
impl PforInt for u64 {}

/// Longest chunk: a chunk's exception count must fit in its one byte, and is below the chunk length.
const MAX_CHUNK: usize = 256;

/// A byte-oriented patched frame-of-reference codec for short integer arrays.
///
/// `FastPFor` works on blocks of 128 or 256 values inside pages, with a `VariableByte` tail, which
/// does not pay off for arrays of a few dozen values. `Pfor` has no pages and no tail: an array of `count` values
/// is coded as consecutive chunks of `chunk` values (the last may be shorter), each costing one header byte
/// plus the bits its values need. Most values of a chunk are stored in a common low width and the few
/// large ones, the exceptions, get their remaining high bits patched in.
///
/// The element type, the count and the chunk size are not stored: they are metadata the caller keeps.
///
/// # Format
///
/// Per chunk of `n` values. All fields are bit fields, least significant bit first, with values packed end to end;
/// each field starts on a fresh byte.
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
/// The encoder picks, per chunk, the `w` with the smallest size (as in `OptPFD`), preferring the larger `w` on ties.
///
/// # Example
///
/// Of these 16 `u32` values, only the first needs more than 4 bits. `Pfor` stores them in 13 bytes: header `0x84`
/// (`w = 4`, exceptions follow), eight bytes of low bits, then one exception (`c = 1`, `ew = 5`) at index 0 with high
/// bits `402 >> 4 = 25`. A `VariableByte` encoding takes 17 bytes, plain bit packing 19.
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
/// // The caller keeps the count: it sizes the output.
/// let mut decoded = [0u32; 16];
/// assert_eq!(pfor.decode(&bytes, &mut decoded).unwrap(), bytes.len());
/// assert_eq!(decoded, values);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Pfor {
    chunk: usize,
}

impl Pfor {
    /// Creates a codec that splits arrays into chunks of `chunk` values.
    ///
    /// Smaller chunks adapt to the data more closely but pay a header byte (and exception bookkeeping) more often;
    /// 128 is a good default. Encoder and decoder must use the same `chunk`.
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

    /// Upper bound on the number of values `encoded_len` bytes can hold: every chunk takes at least one byte.
    ///
    /// Lets a caller reject a corrupt value count before allocating an output for it.
    #[must_use]
    pub fn max_values(self, encoded_len: usize) -> usize {
        encoded_len.saturating_mul(self.chunk)
    }

    /// Appends the encoding of `values` to `out`. Empty `values` encode to no bytes.
    pub fn encode<T: PforInt>(self, values: &[T], out: &mut Vec<u8>) {
        for chunk in values.chunks(self.chunk) {
            encode_chunk(chunk, out);
        }
    }

    /// Fills all of `out` (its length is the value count) from the start of `input`, and returns the bytes read.
    ///
    /// Never reads past `input`, panics, or allocates on the heap, even on corrupt input. `u32` low bits are unpacked
    /// with the SIMD kernels, `u64` ones with scalar code.
    ///
    /// # Errors
    /// [`FastPForError::NotEnoughData`] if `input` ends early, and [`FastPForError::CorruptPfor`] if a chunk has an
    /// impossible width, exception count or exception index. `out` is then unspecified.
    pub fn decode<T: PforInt>(self, input: &[u8], out: &mut [T]) -> FastPForResult<usize> {
        // The low bits of whole chunks are the `Sequential` layout's bitstream, which the `u32` kernels unpack.
        // The width check matters: a `u64` slice casts to `u32` too.
        if T::WIDTH == 32
            && let Ok(out) = bytemuck::try_cast_slice_mut::<T, u32>(out)
        {
            return run_unpack(DecodeU32 {
                chunk: self.chunk,
                input,
                out,
            });
        }
        decode_chunks(self.chunk, input, out, unpack_scalar)
    }
}

/// Decodes `u32` chunks, unpacking their low bits with the kernels `run_unpack` picks.
struct DecodeU32<'a> {
    chunk: usize,
    input: &'a [u8],
    out: &'a mut [u32],
}

impl UnpackJob for DecodeU32<'_> {
    type Output = FastPForResult<usize>;

    #[expect(
        clippy::inline_always,
        reason = "the kernel must inline into the AVX2 caller"
    )]
    #[inline(always)]
    fn run(self, unpack: impl UnpackFn<u32>) -> Self::Output {
        // Zero-initialized once: later chunks leave stale words past their own, which only reach dropped values.
        let mut words = [0u32; MAX_CHUNK];
        decode_chunks(self.chunk, self.input, self.out, |low, w, out| {
            let (full, last) = low.as_chunks::<4>();
            for (word, bytes) in words.iter_mut().zip(full) {
                *word = u32::from_le_bytes(*bytes);
            }
            if let Some(word) = words.get_mut(full.len()) {
                let mut le = [0; 4];
                le[..last.len()].copy_from_slice(last);
                *word = u32::from_le_bytes(le);
            }
            let (whole, tail) = out.split_at_mut(out.len() / 32 * 32);
            let groups = whole.len() / 32;
            for group in 0..groups {
                unpack(&words, group * usize::from(w), whole, group * 32, w);
            }
            if !tail.is_empty() {
                let mut last = [0; 32];
                unpack(&words, groups * usize::from(w), &mut last, 0, w);
                tail.copy_from_slice(&last[..tail.len()]);
            }
            Ok(())
        })
    }
}

/// Decodes consecutive chunks into all of `out`, unpacking each chunk's low bits with `unpack`.
#[expect(
    clippy::inline_always,
    reason = "the kernel must inline into the AVX2 caller"
)]
#[inline(always)]
fn decode_chunks<T: PforInt>(
    chunk: usize,
    input: &[u8],
    out: &mut [T],
    mut unpack: impl FnMut(&[u8], u8, &mut [T]) -> FastPForResult<()>,
) -> FastPForResult<usize> {
    let mut rest = input;
    for values in out.chunks_mut(chunk) {
        rest = decode_chunk(rest, values, &mut unpack)?;
    }
    Ok(input.len() - rest.len())
}

/// Bytes of `count` fields of `bits` bits each.
fn bytes_for(count: usize, bits: u8) -> usize {
    (count * usize::from(bits)).div_ceil(8)
}

/// Bits of an exception index in a chunk of `n` values: `ceil(log2 n)`.
fn index_bits(n: usize) -> u8 {
    u8::try_from(n.next_power_of_two().ilog2()).expect("log2 of a chunk length is below 9")
}

/// Appends `bits`-bit fields, least significant bit first, padding the last byte with zeros.
fn write_fields(out: &mut Vec<u8>, fields: impl Iterator<Item = u64>, bits: u8) {
    // 64 field bits on top of up to 7 pending ones.
    let (mut acc, mut pending) = (0u128, 0u8);
    for field in fields {
        acc |= u128::from(field) << pending;
        pending += bits;
        while pending >= 8 {
            out.push(acc.to_le_bytes()[0]);
            acc >>= 8;
            pending -= 8;
        }
    }
    if pending > 0 {
        out.push(acc.to_le_bytes()[0]);
    }
}

/// Reads `count` fields of `bits` bits from `bytes`, which hold at least `bytes_for(count, bits)` bytes.
fn read_fields(bytes: &[u8], bits: u8, count: usize) -> impl Iterator<Item = u64> {
    let mask = (1u128 << bits) - 1;
    let (mut bytes, mut acc, mut available) = (bytes, 0u128, 0u8);
    (0..count).map(move |_| {
        if available < bits {
            // `available < 64` here, so a word fits. Eight bytes at a time, then byte by byte near the end.
            if let Some((word, rest)) = bytes.split_first_chunk() {
                acc |= u128::from(u64::from_le_bytes(*word)) << available;
                (bytes, available) = (rest, available + 64);
            } else {
                while available < bits {
                    let (&byte, rest) = bytes.split_first().unwrap_or((&0, &[]));
                    acc |= u128::from(byte) << available;
                    (bytes, available) = (rest, available + 8);
                }
            }
        }
        // At most `bits <= 64` bits are left after the mask.
        let field = (acc & mask) as u64;
        acc >>= bits;
        available -= bits;
        field
    })
}

fn encode_chunk<T: PforInt>(values: &[T], out: &mut Vec<u8>) {
    let n = values.len();
    let value = |v: &T| -> u64 { (*v).into() };

    // `widths[b]`: values of exactly `b` significant bits.
    let (mut widths, mut max) = ([0usize; 65], 0);
    for &v in values {
        let bits = v.significant_bits();
        widths[usize::from(bits)] += 1;
        max = max.max(bits);
    }

    // OptPFD: try every low width, from the maximum down, and keep the smallest size. `>` keeps the larger width
    // (fewer exceptions) on ties. Values wider than `w` are the exceptions, `max - w` bits wider at most.
    let index_bits = index_bits(n);
    let mut best = (max, 1 + bytes_for(n, max));
    let mut exceptions = 0;
    for w in (0..max).rev() {
        exceptions += widths[usize::from(w) + 1];
        if exceptions >= n {
            break; // every value is an exception, so no narrower width is valid
        }
        let size = 1
            + bytes_for(n, w)
            + 2
            + bytes_for(exceptions, index_bits)
            + bytes_for(exceptions, max - w);
        if size < best.1 {
            best = (w, size);
        }
    }

    let w = best.0;
    let mask = if w == 0 {
        0
    } else {
        u64::MAX >> (u64::BITS - u32::from(w))
    };
    let is_exception = |v: &&T| value(v) > mask;
    let count = values.iter().filter(is_exception).count();
    out.reserve(best.1);
    out.push(w | if count > 0 { 0x80 } else { 0 });
    write_fields(out, values.iter().map(|v| value(v) & mask), w);
    if count == 0 {
        return;
    }
    let ew = max - w;
    out.push(u8::try_from(count).expect("count < n <= 256"));
    out.push(ew);
    // Chunks hold at most 256 values, so `u8` numbers them all.
    let indexes = values
        .iter()
        .zip(0..=u8::MAX)
        .filter(|(v, _)| is_exception(v))
        .map(|(_, i)| u64::from(i));
    write_fields(out, indexes, index_bits);
    write_fields(
        out,
        values.iter().filter(is_exception).map(|v| value(v) >> w),
        ew,
    );
}

/// Narrows a decoded field to the element type.
fn narrow<T: PforInt>(field: u64) -> FastPForResult<T> {
    T::try_from(field).map_err(|_| FastPForError::CorruptPfor("value wider than the element type"))
}

/// Decodes one chunk from the front of `input` into all of `out`, returning the rest of `input`.
#[expect(
    clippy::inline_always,
    reason = "the kernel must inline into the AVX2 caller"
)]
#[inline(always)]
fn decode_chunk<'a, T: PforInt>(
    input: &'a [u8],
    out: &mut [T],
    unpack: &mut impl FnMut(&[u8], u8, &mut [T]) -> FastPForResult<()>,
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
    unpack(low, w, out)?;
    if header & 0x80 == 0 {
        return Ok(rest);
    }

    let (&[count, ew], rest) = rest
        .split_first_chunk()
        .ok_or(FastPForError::NotEnoughData)?;
    let count = usize::from(count);
    if count == 0 || count >= n {
        return Err(FastPForError::CorruptPfor("exception count out of range"));
    }
    if ew == 0 || ew > T::WIDTH - w {
        return Err(FastPForError::CorruptPfor("exception width out of range"));
    }
    let index_bits = index_bits(n);
    let (indexes, rest) = rest
        .split_at_checked(bytes_for(count, index_bits))
        .ok_or(FastPForError::NotEnoughData)?;
    let (highs, rest) = rest
        .split_at_checked(bytes_for(count, ew))
        .ok_or(FastPForError::NotEnoughData)?;

    let mut next_free = 0; // indexes must increase, so each is at least the previous one plus one
    for (index, high) in read_fields(indexes, index_bits, count).zip(read_fields(highs, ew, count))
    {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let slot =
            out.get_mut(index)
                .filter(|_| index >= next_free)
                .ok_or(FastPForError::CorruptPfor(
                    "exception index out of range or not increasing",
                ))?;
        // `high` has `ew` bits, and `w + ew <= T::WIDTH`, so the shift and the narrowing cannot lose bits.
        *slot = narrow((*slot).into() | high << w)?;
        next_free = index + 1;
    }
    Ok(rest)
}

/// Unpacks the `w`-bit low fields of `out.len()` values from `low`, which holds `bytes_for(out.len(), w)` bytes.
fn unpack_scalar<T: PforInt>(low: &[u8], w: u8, out: &mut [T]) -> FastPForResult<()> {
    let fields = read_fields(low, w, out.len());
    for (value, field) in out.iter_mut().zip(fields) {
        *value = narrow(field)?;
    }
    Ok(())
}
