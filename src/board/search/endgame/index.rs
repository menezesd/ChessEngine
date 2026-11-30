#[cfg(feature = "full_endgames")]
#[path = "complete_index.rs"]
pub(super) mod complete;

pub const PAWN_POSITION_COUNT: usize = 6 * 4 * 64 * 64 * 2;
pub const MAJOR_POSITION_COUNT: usize = (KING_PAIR_COUNT * 64 - DIAGONAL_KING_PAIR_COUNT * 28) * 2;
pub const PAWN_DISTANCE_BLOCK_SIZE: usize = 32;
pub const PAWN_DISTANCE_PALETTE_SIZE: usize = 256;
pub const QUEEN_MATE_BLOCK_SIZE: usize = 256;
pub const ROOK_MATE_BLOCK_SIZE: usize = 128;
pub const KNIGHT_PAIR_DISTANCE_BITS: u32 = 7;
pub const BISHOP_KNIGHT_BLOCK_SIZE: usize = 64;
pub const BISHOP_PAIR_BLOCK_SIZE: usize = 512;
const ANCHORS: [usize; 10] = [0, 8, 9, 16, 17, 18, 24, 25, 26, 27];
// Canonical pairs with distinct, non-adjacent kings. Only 21 pairs
// leave both kings fixed under reflection across the main diagonal.
pub const KING_PAIR_COUNT: usize = 462;
const DIAGONAL_KING_PAIR_COUNT: usize = 21;
const DIAGONAL_ROW: u16 = 1 << 15;
type PairSlots = [[u16; 64]; ANCHORS.len()];
const KING_PAIR_MASK: u16 = (1 << 9) - 1;
const FLIP_SHIFT: usize = 9;
const TRANSPOSE_PAIR: u16 = 1 << 11;
const TIED_PAIR: u16 = 1 << 12;
const FLIPS: [usize; 4] = [0, 7, 56, 63];
const CANONICAL_KINGS: [[u16; 64]; 64] = canonical_king_lookup();
const MAJOR_OFFSETS: [u16; KING_PAIR_COUNT] = king_pair_tables().2;
pub const KNIGHT_PAIR_COUNT: usize = 64 * 63 / 2;
pub const MAJOR_PAIR_POSITION_COUNT: usize = KING_PAIR_COUNT * 64 * 64 * 2;
pub const ROOK_KNIGHT_BLOCK_SIZE: usize = 64;
pub const ROOK_BISHOP_BLOCK_SIZE: usize = 64;
pub const ROOK_ROOK_BLOCK_SIZE: usize = 64;
pub const ROOK_QUEEN_BLOCK_SIZE: usize = 64;
pub const ROOK_PAWN_BLOCK_SIZE: usize = 32;
pub const MAJOR_PAWN_STATES_PER_SQUARE: usize = 64 * 64 * 64 * 2;
pub const MAJOR_PAWN_STATES_PER_RANK: usize = 4 * MAJOR_PAWN_STATES_PER_SQUARE;
pub const ROOK_PAWN_POSITION_COUNT: usize = 6 * MAJOR_PAWN_STATES_PER_RANK;
pub const QUEEN_PAWN_POSITION_COUNT: usize = 2 * MAJOR_PAWN_STATES_PER_SQUARE;
pub const QUEEN_PAWN_BLOCK_SIZE: usize = 32;
pub const NO_WIN: u8 = u8::MAX;
pub const CONVERSION_MATE_IN_ONE: i8 = i8::MAX;
pub const PACKED_OFFSET_BYTES: usize = 3;
pub const PACKED_PALETTE_BITS: usize = 21;
pub const PACKED_PALETTE_MASK: usize = (1 << PACKED_PALETTE_BITS) - 1;
pub const CLOCK_STATE_SHIFT: usize = 14;
pub const CLOCK_DISTANCE_MASK: u32 = 0x7f;

pub const fn turn_grouped_index(index: usize, count: usize) -> usize {
    index / 2 + (index & 1) * (count / 2)
}

pub const fn clock_entry(state: usize, budget: u8, mate: u8) -> u32 {
    ((state as u32) << CLOCK_STATE_SHIFT) | ((budget as u32) << 7) | mate as u32
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MinorMaterial {
    BishopKnight,
    BishopPair,
    KnightPair,
}

impl MinorMaterial {
    pub const fn positions_per_pair(self) -> usize {
        let full_board = 64 * 64;
        match self {
            Self::BishopKnight => full_board,
            Self::KnightPair => KNIGHT_PAIR_COUNT,
            Self::BishopPair => full_board / 4,
        }
    }

    pub const fn position_count(self) -> usize {
        KING_PAIR_COUNT * self.positions_per_pair() * 2
    }
}

#[derive(Clone, Copy)]
pub struct MinorPosition {
    pub defender: usize,
    pub king: usize,
    pub first: usize,
    pub second: usize,
    pub attacking: bool,
}

pub const fn square_color(square: usize) -> usize {
    (square ^ (square / 8)) & 1
}

const fn transform(square: usize, flip: usize, transpose: bool) -> usize {
    let square = square ^ flip;
    if transpose {
        (square % 8) * 8 + square / 8
    } else {
        square
    }
}

pub fn read_packed_offset(table: &[u8], offset: usize) -> usize {
    let [low, mid, high] = table[offset..][..PACKED_OFFSET_BYTES] else {
        unreachable!()
    };
    u32::from_le_bytes([low, mid, high, 0]) as usize
}

pub const fn on_diagonal(square: usize) -> bool {
    square / 8 == square % 8
}

pub const fn king_pair_tables() -> (
    PairSlots,
    [[usize; 2]; KING_PAIR_COUNT],
    [u16; KING_PAIR_COUNT],
) {
    let mut slots = [[u16::MAX; 64]; ANCHORS.len()];
    let mut pairs = [[0; 2]; KING_PAIR_COUNT];
    let mut major_offsets = [0; KING_PAIR_COUNT];
    let mut next = 0;
    let mut major_offset = 0;
    let mut anchor_slot = 0;
    while anchor_slot < ANCHORS.len() {
        let anchor = ANCHORS[anchor_slot];
        let diagonal = on_diagonal(anchor);
        let mut second = 0;
        while second < 64 {
            let reflected = transform(second, 0, true);
            if (anchor / 8).abs_diff(second / 8) <= 1 && (anchor % 8).abs_diff(second % 8) <= 1 {
                second += 1;
                continue;
            }
            if !diagonal || second <= reflected {
                slots[anchor_slot][second] = next as u16;
                pairs[next] = [anchor, second];
                assert!(major_offset < DIAGONAL_ROW as usize);
                major_offsets[next] = major_offset as u16;
                if diagonal && second == reflected {
                    major_offsets[next] |= DIAGONAL_ROW;
                    major_offset += 36;
                } else {
                    major_offset += 64;
                }
                next += 1;
            } else {
                slots[anchor_slot][second] = slots[anchor_slot][reflected];
            }
            second += 1;
        }
        anchor_slot += 1;
    }
    assert!(next == KING_PAIR_COUNT);
    assert!(major_offset * 2 == MAJOR_POSITION_COUNT);
    (slots, pairs, major_offsets)
}

/// Store the king-pair index, the transform to its canonical orientation,
/// and whether the remaining pieces need to break a diagonal tie.
const fn canonical_king_lookup() -> [[u16; 64]; 64] {
    let slots = king_pair_tables().0;
    let mut lookup = [[u16::MAX; 64]; 64];
    let mut first = 0;
    while first < 64 {
        let flip_index = (first % 8 >= 4) as usize | (((first / 8 >= 4) as usize) << 1);
        let flip = FLIPS[flip_index];
        let anchor = first ^ flip;
        let (rank, file) = (anchor / 8, anchor % 8);
        let transpose = file > rank;
        let (low, high) = if transpose {
            (rank, file)
        } else {
            (file, rank)
        };
        let anchor_index = high * (high + 1) / 2 + low;
        let mut second = 0;
        while second < 64 {
            let square = transform(second, flip, transpose);
            let pair = slots[anchor_index][square];
            if pair != u16::MAX {
                let reflected = transform(square, 0, true);
                let transpose = transpose || (rank == file && square > reflected);
                let tied = rank == file && square == reflected;
                lookup[first][second] = pair
                    | ((flip_index as u16) << FLIP_SHIFT)
                    | if transpose { TRANSPOSE_PAIR } else { 0 }
                    | if tied { TIED_PAIR } else { 0 };
            }
            second += 1;
        }
        first += 1;
    }
    lookup
}

fn anchored(
    anchor: usize,
    second: usize,
    remaining_index: impl Fn(usize, bool) -> usize,
) -> (usize, usize) {
    let entry = CANONICAL_KINGS[anchor][second];
    let pair = usize::from(entry & KING_PAIR_MASK);
    debug_assert!(
        pair < KING_PAIR_COUNT,
        "kings must be distinct and non-adjacent"
    );
    let flip = FLIPS[(usize::from(entry) >> FLIP_SHIFT) & 3];
    let remaining = if entry & TIED_PAIR != 0 {
        remaining_index(flip, false).min(remaining_index(flip, true))
    } else {
        remaining_index(flip, entry & TRANSPOSE_PAIR != 0)
    };
    (pair, remaining)
}

impl MinorPosition {
    /// Use the defending king first, then the attacking king to break ties.
    pub fn index(self, material: MinorMaterial) -> usize {
        let (pair, pieces) = anchored(self.defender, self.king, |flip, transpose| {
            self.pieces_index(material, flip, transpose)
        });
        (pair * material.positions_per_pair() + pieces) * 2 + usize::from(self.attacking)
    }

    fn pieces_index(self, material: MinorMaterial, flip: usize, transpose: bool) -> usize {
        let first = transform(self.first, flip, transpose);
        let second = transform(self.second, flip, transpose);
        if material == MinorMaterial::BishopPair {
            // Each bishop has 32 possible squares. Store the dark bishop first.
            let (dark, light) = if square_color(first) == 0 {
                (first, second)
            } else {
                (second, first)
            };
            dark / 2 * 32 + light / 2
        } else if material == MinorMaterial::KnightPair {
            let high = first.max(second);
            high * high.saturating_sub(1) / 2 + first.min(second)
        } else {
            first * 64 + second
        }
    }
}

#[derive(Clone, Copy)]
pub struct MajorPairPosition {
    /// The opposing side and the major-piece side occupy indices zero and one.
    pub kings: [usize; 2],
    pub pieces: [usize; 2],
    pub turn: usize,
}

impl MajorPairPosition {
    pub fn index(self) -> usize {
        let (pair, pieces) = anchored(self.kings[0], self.kings[1], |flip, transpose| {
            let major = transform(self.pieces[1], flip, transpose);
            let other = transform(self.pieces[0], flip, transpose);
            major * 64 + other
        });
        (pair * 64 * 64 + pieces) * 2 + self.turn
    }

    pub fn swap_sides(self) -> Self {
        Self {
            kings: [self.kings[1], self.kings[0]],
            pieces: [self.pieces[1], self.pieces[0]],
            turn: self.turn ^ 1,
        }
    }

    /// Equal material has no fixed attacker. Treat the mover as side one.
    pub fn same_material_index(self) -> usize {
        let pos = if self.turn == 1 {
            self
        } else {
            self.swap_sides()
        };
        pos.index() / 2
    }
}

/// Swap the piece coordinates to make the rook square vary fastest.
/// This keeps the same canonical position and leaves the turn bit intact.
pub const fn rook_square_fastest(index: usize, has_turn: bool) -> usize {
    let other = 63 << has_turn as usize;
    let rook = other << 6;
    (index & !(other | rook)) | ((index & other) << 6) | ((index & rook) >> 6)
}

/// Squares are normalized to a black pawn. The pawn side is first.
#[derive(Clone, Copy)]
pub struct MajorPawnPosition {
    pub kings: [usize; 2],
    pub pawn: usize,
    pub major: usize,
    pub turn: usize,
}

impl MajorPawnPosition {
    pub fn index(self) -> usize {
        let flip = self.file_flip();
        let pawn = (self.pawn ^ flip) - 8;
        let pawn_slot = pawn / 8 * 4 + pawn % 8;
        self.index_for_file(pawn_slot, flip)
    }

    /// Only rook and bishop pawns one rank from promotion are supported.
    pub fn queen_index(self) -> Option<usize> {
        let flip = self.file_flip();
        let pawn_slot = match self.pawn ^ flip {
            8 => 0,
            10 => 1,
            _ => return None,
        };
        Some(self.index_for_file(pawn_slot, flip))
    }

    fn file_flip(self) -> usize {
        if self.pawn % 8 >= 4 {
            7
        } else {
            0
        }
    }

    fn index_for_file(self, pawn_slot: usize, flip: usize) -> usize {
        (((pawn_slot * 64 + (self.kings[0] ^ flip)) * 64 + (self.kings[1] ^ flip)) * 64
            + (self.major ^ flip))
            * 2
            + self.turn
    }
}

const fn index(piece_index: usize, king: usize, defender: usize, attacking: bool) -> usize {
    (((piece_index * 64) + king) * 64 + defender) * 2 + attacking as usize
}

/// Normalize to a white pawn on files a-d before indexing.
pub const fn pawn_index(king: usize, defender: usize, pawn: usize, attacking: bool) -> usize {
    let flip = if pawn % 8 >= 4 { 7 } else { 0 };
    let pawn = pawn ^ flip;
    let piece_index = (pawn / 8 - 1) * 4 + pawn % 8;
    index(piece_index, king ^ flip, defender ^ flip, attacking)
}

/// Fold both kings first. If both lie on the diagonal, fold the major
/// piece into the 36 squares on or above it.
pub fn major_index(king: usize, defender: usize, major: usize, attacking: bool) -> usize {
    let (pair, square) = anchored(defender, king, |flip, transpose| {
        transform(major, flip, transpose)
    });
    let offset = MAJOR_OFFSETS[pair];
    let square = if offset & DIAGONAL_ROW != 0 {
        let (rank, file) = (square / 8, square % 8);
        file * (file + 1) / 2 + rank
    } else {
        square
    };
    (usize::from(offset & !DIAGONAL_ROW) + square) * 2 + usize::from(attacking)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_rows_use_each_slot_once() {
        let mut seen = vec![false; MAJOR_POSITION_COUNT / 2];
        for [defender, king] in king_pair_tables().1 {
            for major in 0..64 {
                if on_diagonal(defender) && on_diagonal(king) && major > transform(major, 0, true) {
                    continue;
                }
                let slot = major_index(king, defender, major, false) / 2;
                assert!(!std::mem::replace(&mut seen[slot], true));
            }
        }
        assert!(seen.into_iter().all(|used| used));
    }

    #[test]
    fn pawnless_indices_are_invariant_under_board_symmetries() {
        for (defender, king) in [(0, 18), (0, 21), (16, 18)] {
            let pieces = [35, 36];
            let rook = MajorPairPosition {
                kings: [defender, king],
                pieces,
                turn: 1,
            };
            let minor = MinorPosition {
                defender,
                king,
                first: pieces[0],
                second: pieces[1],
                attacking: true,
            };
            for flip in [0, 7, 56, 63] {
                for transpose in [false, true] {
                    let square = |square| transform(square, flip, transpose);
                    let mirrored_rook = MajorPairPosition {
                        kings: rook.kings.map(square),
                        pieces: rook.pieces.map(square),
                        ..rook
                    };
                    let mirrored_minor = MinorPosition {
                        defender: square(defender),
                        king: square(king),
                        first: square(minor.first),
                        second: square(minor.second),
                        ..minor
                    };
                    let swapped_knights = MinorPosition {
                        first: mirrored_minor.second,
                        second: mirrored_minor.first,
                        ..mirrored_minor
                    };
                    assert_eq!(rook.index(), mirrored_rook.index());
                    assert_eq!(
                        rook.same_material_index(),
                        mirrored_rook.swap_sides().same_material_index()
                    );
                    assert_eq!(
                        minor.index(MinorMaterial::BishopKnight),
                        mirrored_minor.index(MinorMaterial::BishopKnight)
                    );
                    assert_eq!(
                        minor.index(MinorMaterial::KnightPair),
                        swapped_knights.index(MinorMaterial::KnightPair)
                    );
                    assert_eq!(
                        minor.index(MinorMaterial::BishopPair),
                        swapped_knights.index(MinorMaterial::BishopPair)
                    );
                    assert_eq!(
                        major_index(king, defender, pieces[1], true),
                        major_index(square(king), square(defender), square(pieces[1]), true)
                    );
                }
            }
        }
    }
}
