//! Integration tests: malformed compressed input must be rejected via
//! [`fastpfor::FastPForResult::Err`] through the public [`fastpfor::AnyLenCodec`] API
//! ([`fastpfor::FastPForSequential32x128`] and [`fastpfor::FastPForInterleaved32x128`]).
//!
//! Error cases that previously lived in `fastpfor.rs` unit tests (`try_decode` /
//! `decode_blocks`) are exercised here via `decompress` and `AnyLenCodec::decode`.

#![cfg(feature = "rust")]
#![allow(clippy::unwrap_used)]

#[path = "../src/test_utils.rs"]
mod test_utils;

use bytemuck::cast_slice_mut;
use fastpfor::{
    FastPForBlock, FastPForError, FastPForInterleaved32x128, FastPForSequential32x128,
    FastPForSequential32x256, Interleaved, Sequential,
};

use crate::test_utils::{block_compress, decompress};

/// Matches `DEFAULT_PAGE_SIZE` in `fastpfor` (64 Ki integers per page).
const DEFAULT_PAGE_SIZE: u32 = 65536;

fn compressed_with_exceptions() -> Vec<u32> {
    let data: Vec<u32> = (0..128u32)
        .map(|i| if i % 2 == 0 { 1u32 << 30 } else { 3 })
        .collect();
    block_compress::<FastPForBlock<Sequential, u32, 128>>(&data).unwrap()
}

fn interleaved_compressed_with_exceptions() -> Vec<u32> {
    let data: Vec<u32> = (0..128u32)
        .map(|i| if i % 2 == 0 { 1u32 << 30 } else { 3 })
        .collect();
    block_compress::<FastPForBlock<Interleaved, u32, 128>>(&data).unwrap()
}

fn meta_byte_start(compressed: &[u32]) -> usize {
    let where_meta = compressed[1] as usize;
    (1 + where_meta + 1) * 4
}

fn bitmap_idx(compressed: &[u32]) -> usize {
    let where_meta = compressed[1] as usize;
    let bytesize_idx = 1 + where_meta;
    let bytesize = compressed[bytesize_idx] as usize;
    bytesize_idx + 1 + bytesize.div_ceil(4)
}

fn find_exception_block(bytes: &[u8], meta_start: usize) -> Option<(usize, usize, usize)> {
    let mut pos = meta_start;
    while pos + 1 < bytes.len() {
        if bytes[pos + 1] > 0 {
            return Some((pos, pos + 1, pos + 2));
        }
        pos += 2;
    }
    None
}

#[test]
fn decode_returns_error_for_libfuzzer_arbitrary_words() {
    let data: &[u32] = &[
        42_926_275,
        589_967,
        4_522_053,
        589_967,
        3_646_554_563,
        55_438,
        u32::MAX,
        36,
    ];
    decompress::<FastPForSequential32x128>(data, None).unwrap_err();
}

#[test]
fn decode_returns_error_for_minimal_three_word_garbage() {
    decompress::<FastPForSequential32x128>(&[0x200, 0, 1], None).unwrap_err();
}

#[test]
fn decode_returns_error_when_block_stream_truncated() {
    let compressed = block_compress::<FastPForBlock<Sequential, u32, 128>>(&[42u32; 128]).unwrap();
    for truncated_len in [1, 2, compressed.len() / 2, compressed.len() - 1] {
        decompress::<FastPForSequential32x128>(&compressed[..truncated_len], Some(128))
            .unwrap_err();
    }
}

#[test]
fn decode_returns_error_when_where_meta_word_points_past_buffer() {
    let mut compressed =
        block_compress::<FastPForBlock<Sequential, u32, 128>>(&[1u32; 128]).unwrap();
    compressed[1] = u32::MAX;
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_only_out_length_word_present() {
    decompress::<FastPForSequential32x128>(&[128u32], Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_where_meta_out_of_bounds_on_exception_stream() {
    let mut compressed = compressed_with_exceptions();
    compressed[1] = u32::MAX;
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_bytesize_points_past_end() {
    let mut compressed = compressed_with_exceptions();
    compressed[1] = compressed.len() as u32 - 1;
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_bytesize_overflows_length() {
    let mut compressed = compressed_with_exceptions();
    let bytesize_idx = 1 + compressed[1] as usize;
    compressed[bytesize_idx] = u32::MAX - 3;
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_bitmap_reads_past_end() {
    let mut compressed = compressed_with_exceptions();
    let bytesize_idx = 1 + compressed[1] as usize;
    let remaining = (compressed.len() - bytesize_idx - 1) as u32;
    compressed[bytesize_idx] = remaining * 4;
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_exception_group_size_exceeds_page() {
    let mut compressed = compressed_with_exceptions();
    let size_idx = bitmap_idx(&compressed) + 1;
    compressed[size_idx] = DEFAULT_PAGE_SIZE + 1;
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_exception_bitstream_truncated() {
    let compressed = compressed_with_exceptions();
    decompress::<FastPForSequential32x128>(&compressed[..compressed.len() - 2], Some(128))
        .unwrap_err();
}

#[test]
fn decode_returns_error_when_packed_bit_width_byte_too_large() {
    let mut compressed = compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    cast_slice_mut::<_, u8>(&mut compressed)[start] = 33;
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_packed_region_truncated_before_metadata() {
    let compressed = compressed_with_exceptions();
    let where_meta = compressed[1] as usize;
    decompress::<FastPForSequential32x128>(&compressed[..where_meta], Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_exception_maxbits_too_large() {
    let mut compressed = compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    let bytes: &mut [u8] = cast_slice_mut(&mut compressed);
    if let Some((_, _, mb_off)) = find_exception_block(bytes, start) {
        bytes[mb_off] = 33;
    }
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_exception_index_underflows_optimal_bits() {
    let mut compressed = compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    let bytes: &mut [u8] = cast_slice_mut(&mut compressed);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start) {
        bytes[mb_off] = bytes[bb_off].saturating_sub(1);
    }
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_exception_index_equals_optimal_bits() {
    let mut compressed = compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    let bytes: &mut [u8] = cast_slice_mut(&mut compressed);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start) {
        bytes[mb_off] = bytes[bb_off];
    }
    decompress::<FastPForSequential32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_index1_exception_position_byte_truncated() {
    let mut data = vec![1u32; 128];
    data[0] = 3;
    let compressed = block_compress::<FastPForBlock<Sequential, u32, 128>>(&data).unwrap();
    decompress::<FastPForSequential32x128>(&compressed[..compressed.len() - 1], Some(128))
        .unwrap_err();
}

#[test]
fn decode_returns_error_when_exception_position_byte_truncated() {
    let compressed = compressed_with_exceptions();
    decompress::<FastPForSequential32x128>(&compressed[..compressed.len() - 1], Some(128))
        .unwrap_err();
}

#[test]
fn decode_returns_error_when_index1_exception_position_out_of_block() {
    let mut data = vec![1u32; 128];
    data[0] = 3;
    let mut buf = block_compress::<FastPForBlock<Sequential, u32, 128>>(&data).unwrap();
    let start = meta_byte_start(&buf);
    let bytes: &mut [u8] = cast_slice_mut(&mut buf);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start)
        && bytes[mb_off].wrapping_sub(bytes[bb_off]) == 1
        && mb_off + 1 < bytes.len()
    {
        bytes[mb_off + 1] = 200;
    }
    decompress::<FastPForSequential32x128>(&buf, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_exception_position_out_of_block() {
    let data: Vec<u32> = (0..128u32)
        .map(|i| if i % 4 == 0 { 1u32 << 30 } else { 1 })
        .collect();
    let mut buf = block_compress::<FastPForBlock<Sequential, u32, 128>>(&data).unwrap();
    let start = meta_byte_start(&buf);
    let bytes: &mut [u8] = cast_slice_mut(&mut buf);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start)
        && bytes[mb_off].wrapping_sub(bytes[bb_off]) > 1
        && mb_off + 1 < bytes.len()
    {
        bytes[mb_off + 1] = 200;
    }
    decompress::<FastPForSequential32x128>(&buf, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_for_libfuzzer_arbitrary_words() {
    let data: &[u32] = &[
        42_926_275,
        589_967,
        4_522_053,
        589_967,
        3_646_554_563,
        55_438,
        u32::MAX,
        36,
    ];
    decompress::<FastPForInterleaved32x128>(data, None).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_for_minimal_three_word_garbage() {
    decompress::<FastPForInterleaved32x128>(&[0x200, 0, 1], None).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_block_stream_truncated() {
    let compressed = block_compress::<FastPForBlock<Interleaved, u32, 128>>(&[42u32; 128]).unwrap();
    for truncated_len in [1, 2, compressed.len() / 2, compressed.len() - 1] {
        decompress::<FastPForInterleaved32x128>(&compressed[..truncated_len], Some(128))
            .unwrap_err();
    }
}

#[test]
fn interleaved_decode_returns_error_when_where_meta_word_points_past_buffer() {
    let mut compressed =
        block_compress::<FastPForBlock<Interleaved, u32, 128>>(&[1u32; 128]).unwrap();
    compressed[1] = u32::MAX;
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_only_out_length_word_present() {
    decompress::<FastPForInterleaved32x128>(&[128u32], Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_where_meta_out_of_bounds_on_exception_stream() {
    let mut compressed = interleaved_compressed_with_exceptions();
    compressed[1] = u32::MAX;
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_bytesize_points_past_end() {
    let mut compressed = interleaved_compressed_with_exceptions();
    compressed[1] = compressed.len() as u32 - 1;
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_bytesize_overflows_length() {
    let mut compressed = interleaved_compressed_with_exceptions();
    let bytesize_idx = 1 + compressed[1] as usize;
    compressed[bytesize_idx] = u32::MAX - 3;
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_bitmap_reads_past_end() {
    let mut compressed = interleaved_compressed_with_exceptions();
    let bytesize_idx = 1 + compressed[1] as usize;
    let remaining = (compressed.len() - bytesize_idx - 1) as u32;
    compressed[bytesize_idx] = remaining * 4;
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_exception_group_size_exceeds_page() {
    let mut compressed = interleaved_compressed_with_exceptions();
    let size_idx = bitmap_idx(&compressed) + 1;
    compressed[size_idx] = DEFAULT_PAGE_SIZE + 1;
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_exception_bitstream_truncated() {
    let compressed = interleaved_compressed_with_exceptions();
    decompress::<FastPForInterleaved32x128>(&compressed[..compressed.len() - 2], Some(128))
        .unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_packed_bit_width_byte_too_large() {
    let mut compressed = interleaved_compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    cast_slice_mut::<_, u8>(&mut compressed)[start] = 33;
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_packed_region_truncated_before_metadata() {
    let compressed = interleaved_compressed_with_exceptions();
    let where_meta = compressed[1] as usize;
    decompress::<FastPForInterleaved32x128>(&compressed[..where_meta], Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_exception_maxbits_too_large() {
    let mut compressed = interleaved_compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    let bytes: &mut [u8] = cast_slice_mut(&mut compressed);
    if let Some((_, _, mb_off)) = find_exception_block(bytes, start) {
        bytes[mb_off] = 33;
    }
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_exception_index_underflows_optimal_bits() {
    let mut compressed = interleaved_compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    let bytes: &mut [u8] = cast_slice_mut(&mut compressed);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start) {
        bytes[mb_off] = bytes[bb_off].saturating_sub(1);
    }
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_exception_index_equals_optimal_bits() {
    let mut compressed = interleaved_compressed_with_exceptions();
    let start = meta_byte_start(&compressed);
    let bytes: &mut [u8] = cast_slice_mut(&mut compressed);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start) {
        bytes[mb_off] = bytes[bb_off];
    }
    decompress::<FastPForInterleaved32x128>(&compressed, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_index1_exception_position_byte_truncated() {
    let mut data = vec![1u32; 128];
    data[0] = 3;
    let compressed = block_compress::<FastPForBlock<Interleaved, u32, 128>>(&data).unwrap();
    decompress::<FastPForInterleaved32x128>(&compressed[..compressed.len() - 1], Some(128))
        .unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_exception_position_byte_truncated() {
    let compressed = interleaved_compressed_with_exceptions();
    decompress::<FastPForInterleaved32x128>(&compressed[..compressed.len() - 1], Some(128))
        .unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_index1_exception_position_out_of_block() {
    let mut data = vec![1u32; 128];
    data[0] = 3;
    let mut buf = block_compress::<FastPForBlock<Interleaved, u32, 128>>(&data).unwrap();
    let start = meta_byte_start(&buf);
    let bytes: &mut [u8] = cast_slice_mut(&mut buf);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start)
        && bytes[mb_off].wrapping_sub(bytes[bb_off]) == 1
        && mb_off + 1 < bytes.len()
    {
        bytes[mb_off + 1] = 200;
    }
    decompress::<FastPForInterleaved32x128>(&buf, Some(128)).unwrap_err();
}

#[test]
fn interleaved_decode_returns_error_when_exception_position_out_of_block() {
    let data: Vec<u32> = (0..128u32)
        .map(|i| if i % 4 == 0 { 1u32 << 30 } else { 1 })
        .collect();
    let mut buf = block_compress::<FastPForBlock<Interleaved, u32, 128>>(&data).unwrap();
    let start = meta_byte_start(&buf);
    let bytes: &mut [u8] = cast_slice_mut(&mut buf);
    if let Some((bb_off, _, mb_off)) = find_exception_block(bytes, start)
        && bytes[mb_off].wrapping_sub(bytes[bb_off]) > 1
        && mb_off + 1 < bytes.len()
    {
        bytes[mb_off + 1] = 200;
    }
    decompress::<FastPForInterleaved32x128>(&buf, Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_meta_offset_is_0() {
    decompress::<FastPForSequential32x256>(&[256, 0, 0], Some(256)).unwrap_err();
    decompress::<FastPForInterleaved32x128>(&[128, 0, 0], Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_blocks_read_metadata_past_its_size() {
    decompress::<FastPForSequential32x256>(&[256, 1, 1, 0, 0], Some(256)).unwrap_err();
    decompress::<FastPForInterleaved32x128>(&[128, 1, 1, 0, 0], Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_packed_blocks_end_before_the_metadata() {
    decompress::<FastPForSequential32x256>(&[256, 2, 0, 2, 0, 0], Some(256)).unwrap_err();
    decompress::<FastPForInterleaved32x128>(&[128, 2, 0, 2, 0, 0], Some(128)).unwrap_err();
}

#[test]
fn decode_returns_error_when_packed_block_runs_over_the_metadata() {
    let mut sequential = vec![256, 1, 2, 1, 0];
    sequential.resize(5 + 5, 0x8080_8080);
    decompress::<FastPForSequential32x256>(&sequential, Some(276)).unwrap_err();
    let mut interleaved = vec![128, 1, 2, 1, 0];
    interleaved.resize(5 + 1, 0x8080_8080);
    decompress::<FastPForInterleaved32x128>(&interleaved, Some(132)).unwrap_err();
}

#[test]
fn decode_returns_error_when_tail_value_has_a_fifth_byte_without_end_bit() {
    let slow_path = decompress::<FastPForSequential32x256>(&[0, 0x7f7f_7f7f, 0x0000_007f], Some(1));
    assert!(
        matches!(slow_path, Err(FastPForError::NotEnoughData)),
        "{slow_path:?}"
    );
    let fast_path = decompress::<FastPForSequential32x256>(
        &[0, 0x7f7f_7f7f, 0x8181_817f, 0x8181_8181],
        Some(8),
    );
    assert!(
        matches!(fast_path, Err(FastPForError::NotEnoughData)),
        "{fast_path:?}"
    );
}
