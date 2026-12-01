//! Shared material and position indexing for the complete four-piece tables.
use super::{anchored, transform, KING_PAIR_COUNT};

pub const BLOCK_SIZE: usize = 32;
pub const MATERIAL_COUNT: usize = 30;
pub const EP_TABLE: usize = MATERIAL_COUNT;
pub const EP_UNAVAILABLE: i8 = i8::MIN;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Kind {
    Pawn,
    Knight,
    Bishop,
    Rook,
    Queen,
}

impl Kind {
    pub const ALL: [Self; 5] = [
        Self::Pawn,
        Self::Knight,
        Self::Bishop,
        Self::Rook,
        Self::Queen,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Material {
    pub pieces: [Kind; 2],
    pub split: bool,
}

impl Material {
    pub fn id(self) -> usize {
        let [low, high] = self.pieces.map(|piece| piece as usize);
        debug_assert!(low <= high);
        (high * (high + 1) / 2 + low) * 2 + usize::from(self.split)
    }

    pub fn sparse(self) -> bool {
        self.split
            && self
                .pieces
                .iter()
                .all(|piece| matches!(piece, Kind::Knight | Kind::Bishop))
    }

    pub fn pawn_count(self) -> usize {
        self.pieces
            .iter()
            .filter(|&&piece| piece == Kind::Pawn)
            .count()
    }

    pub fn turns(self) -> usize {
        if self.split && self.pieces[0] == self.pieces[1] {
            1
        } else {
            2
        }
    }

    pub fn count(self) -> usize {
        let placements = match self.pawn_count() {
            0 => KING_PAIR_COUNT * 64 * 64,
            1 => 24 * 64 * 64 * 64,
            _ => 24 * 48 * 64 * 64,
        };
        placements * self.turns()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub kings: [usize; 2],
    pub pieces: [usize; 2],
    pub turn: usize,
}

impl Position {
    pub fn index(mut self, material: Material) -> usize {
        let turns = material.turns();
        let pawns = material.pawn_count();
        if turns == 1 && self.turn == 1 {
            self.kings.swap(0, 1);
            self.pieces.swap(0, 1);
            self.turn = 0;
            if pawns != 0 {
                self.kings = self.kings.map(|square| square ^ 0x38);
                self.pieces = self.pieces.map(|square| square ^ 0x38);
            }
        }
        let identical = !material.split && material.pieces[0] == material.pieces[1];
        let index = if pawns == 0 {
            let (pair, pieces) = anchored(self.kings[0], self.kings[1], |flip, transpose| {
                let [a, b] = self.pieces.map(|square| transform(square, flip, transpose));
                if identical {
                    a.min(b) * 64 + a.max(b)
                } else {
                    a * 64 + b
                }
            });
            pair * 64 * 64 + pieces
        } else {
            let index = self.pawn_index(pawns);
            if identical {
                self.pieces.swap(0, 1);
                index.min(self.pawn_index(pawns))
            } else {
                index
            }
        };
        index * turns + self.turn
    }

    fn pawn_index(self, count: usize) -> usize {
        let flip = if self.pieces[0] % 8 >= 4 { 7 } else { 0 };
        let [a, b] = self.pieces.map(|square| square ^ flip);
        let a = (a / 8 - 1) * 4 + a % 8;
        let pieces = if count == 1 {
            a * 64 + b
        } else {
            a * 48 + b - 8
        };
        (pieces * 64 + (self.kings[0] ^ flip)) * 64 + (self.kings[1] ^ flip)
    }

    /// Normalize both colors to a black pawn capturing en passant on rank four.
    pub fn ep_index(mut self) -> Option<usize> {
        if self.turn == 1 {
            self.pieces.swap(0, 1);
            self.kings.swap(0, 1);
            self.pieces = self.pieces.map(|square| square ^ 0x38);
            self.kings = self.kings.map(|square| square ^ 0x38);
        }
        let [a, b] = self.pieces;
        if a / 8 != 3 || b / 8 != 3 || a.abs_diff(b) != 1 {
            return None;
        }
        let flip = if a % 8 >= 4 { 7 } else { 0 };
        let [a, b] = [a ^ flip, b ^ flip];
        let file_pair = (a % 8) * 2 - usize::from(b < a);
        Some((file_pair * 64 + (self.kings[0] ^ flip)) * 64 + (self.kings[1] ^ flip))
    }
}
