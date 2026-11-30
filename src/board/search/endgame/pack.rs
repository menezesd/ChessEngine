use std::collections::{hash_map::Entry, HashMap};

use super::indexing::{
    read_packed_offset, turn_grouped_index, NO_WIN, PACKED_OFFSET_BYTES, PACKED_PALETTE_BITS,
    PACKED_PALETTE_MASK, PAWN_DISTANCE_BLOCK_SIZE, PAWN_DISTANCE_PALETTE_SIZE,
};

/// Group by side to move so blocks share more distance patterns.
pub(super) fn turn_grouped_distances(
    values: impl ExactSizeIterator<Item = i8>,
    block_size: usize,
) -> Vec<u8> {
    let count = values.len();
    assert_eq!(count % 2, 0);
    let mut grouped = vec![NO_WIN as i8; count.next_multiple_of(block_size)];
    for (index, value) in values.enumerate() {
        grouped[turn_grouped_index(index, count)] = value;
    }
    distances(&grouped, block_size)
}

/// Encode each (mate distance, clock requirement) pair as one palette entry.
pub(super) fn pawns(mates: &[u8], clock_requirements: &[u8]) -> Vec<u8> {
    assert_eq!(mates.len(), clock_requirements.len());
    let mut palette = vec![NO_WIN; PAWN_DISTANCE_PALETTE_SIZE * 2];
    let mut codes = HashMap::new();
    let values: Vec<_> = mates
        .iter()
        .zip(clock_requirements)
        .map(|(&mate, &requirement)| {
            let next = codes.len();
            *codes.entry([mate, requirement]).or_insert_with(|| {
                let code = u8::try_from(next).expect("pawn distance pairs fit in a byte");
                palette[2 * next..][..2].copy_from_slice(&[mate, requirement]);
                code
            })
        })
        .collect();
    palette.extend(turn_grouped_distances(
        values.into_iter().map(|code| code as i8),
        PAWN_DISTANCE_BLOCK_SIZE,
    ));
    palette
}

fn packed_offset(value: usize) -> [u8; PACKED_OFFSET_BYTES] {
    assert!(value < 1 << (8 * PACKED_OFFSET_BYTES));
    let [low, mid, high, _] = (value as u32).to_le_bytes();
    [low, mid, high]
}

/// The directory points to blocks of packed indices. Each block starts with
/// a word holding its palette offset and index width. Sorting the palette
/// lets blocks share it even when their values first occur in different orders.
pub(super) fn distances(values: &[i8], block_size: usize) -> Vec<u8> {
    assert!(block_size >= 8 && block_size.is_power_of_two());
    assert_eq!(values.len() % block_size, 0);
    let directory_size = values.len() / block_size * PACKED_OFFSET_BYTES;
    let mut packed = vec![0; directory_size];
    let mut codes = Vec::new();
    let mut offsets = HashMap::new();
    let mut palettes = HashMap::<Vec<u8>, usize>::new();

    for (index, block) in values.chunks_exact(block_size).enumerate() {
        let offset = match offsets.entry(block) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let offset = codes.len();
                entry.insert(offset);

                let mut palette = [0; 256];
                let mut count = 0;
                let mut indices = [u8::MAX; 256];
                for &value in block {
                    let code = value as u8;
                    let index = &mut indices[usize::from(code)];
                    if *index == u8::MAX {
                        *index = 0;
                        palette[count] = code;
                        count += 1;
                    }
                }
                let width = usize::BITS as usize - (count - 1).leading_zeros() as usize;
                let palette = &mut palette[..count];
                palette.sort_unstable();
                let palette_offset = if let Some(&offset) = palettes.get(palette) {
                    offset
                } else {
                    let offset = packed.len();
                    packed.extend_from_slice(palette);
                    palettes.insert(palette.to_vec(), offset);
                    offset
                };
                assert!(palette_offset <= PACKED_PALETTE_MASK);
                codes.extend(packed_offset(
                    palette_offset | (width << PACKED_PALETTE_BITS),
                ));
                for (index, &code) in palette.iter().enumerate() {
                    indices[usize::from(code)] = index as u8;
                }
                let mut pending = 0u16;
                let mut bits = 0;
                for &value in block {
                    pending |= u16::from(indices[usize::from(value as u8)]) << bits;
                    bits += width;
                    if bits >= 8 {
                        codes.push(pending as u8);
                        pending >>= 8;
                        bits -= 8;
                    }
                }
                offset
            }
        };
        let start = index * PACKED_OFFSET_BYTES;
        packed[start..][..PACKED_OFFSET_BYTES].copy_from_slice(&packed_offset(offset));
    }

    let codes_start = packed.len();
    for start in (0..directory_size).step_by(PACKED_OFFSET_BYTES) {
        let offset = codes_start + read_packed_offset(&packed, start);
        packed[start..][..PACKED_OFFSET_BYTES].copy_from_slice(&packed_offset(offset));
    }
    packed.extend(codes);
    // Random access to an index may read one byte past the final block.
    packed.push(0);
    packed
}
