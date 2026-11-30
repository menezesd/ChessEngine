//! Helper methods for evaluation.
//!
//! Contains attack computation methods used by multiple evaluation terms.

use crate::board::attack_tables::{
    pawn_attacks_from_bitboard, slider_attacks, KING_ATTACKS, KNIGHT_ATTACKS,
};
use crate::board::state::Board;
use crate::board::types::{Bitboard, Color, Piece};

/// Cached attack information for both colors.
///
/// Computing attacks is expensive, so we cache them here to avoid
/// redundant calculations across multiple evaluation terms.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_field_names)]
pub struct AttackContext {
    /// All squares attacked by white pieces
    pub white_attacks: Bitboard,
    /// All squares attacked by black pieces
    pub black_attacks: Bitboard,
    /// Squares attacked by white pawns only
    pub white_pawn_attacks: Bitboard,
    /// Squares attacked by black pawns only
    pub black_pawn_attacks: Bitboard,
}

impl AttackContext {
    /// Get all attacks for a color
    #[inline]
    pub fn all_attacks(&self, color: Color) -> Bitboard {
        match color {
            Color::White => self.white_attacks,
            Color::Black => self.black_attacks,
        }
    }

    /// Get pawn attacks for a color
    #[inline]
    pub fn pawn_attacks(&self, color: Color) -> Bitboard {
        match color {
            Color::White => self.white_pawn_attacks,
            Color::Black => self.black_pawn_attacks,
        }
    }
}

/// Compute attack squares for a single pawn.
///
/// Returns `None` if the pawn cannot attack (on promotion/first rank).
/// This is a standalone function to avoid code duplication in eval terms.
#[inline]
#[must_use]
pub fn single_pawn_attacks(sq: usize, color: Color) -> Option<u64> {
    let file = sq % 8;
    let rank = sq / 8;

    match color {
        Color::White => {
            if rank >= 7 {
                return None;
            }
            let mut attacks = 0u64;
            if file > 0 {
                attacks |= 1u64 << (sq + 7);
            }
            if file < 7 {
                attacks |= 1u64 << (sq + 9);
            }
            Some(attacks)
        }
        Color::Black => {
            if rank == 0 {
                return None;
            }
            let mut attacks = 0u64;
            if file > 0 {
                attacks |= 1u64 << (sq - 9);
            }
            if file < 7 {
                attacks |= 1u64 << (sq - 7);
            }
            Some(attacks)
        }
    }
}

impl Board {
    /// Get all squares attacked by pawns of a color.
    #[must_use]
    pub fn pawn_attacks(&self, color: Color) -> Bitboard {
        Bitboard(pawn_attacks_from_bitboard(
            self.pieces_of(color, Piece::Pawn).0,
            color == Color::White,
        ))
    }

    /// Get all squares attacked by any piece of a color.
    #[must_use]
    pub fn all_attacks(&self, color: Color) -> Bitboard {
        let mut attacks = self.pawn_attacks(color);

        attacks.0 |= self.knight_attacks_for(color);
        attacks.0 |= self.slider_attacks_for(color, Piece::Bishop, true);
        attacks.0 |= self.slider_attacks_for(color, Piece::Rook, false);
        attacks.0 |= self.queen_attacks_for(color);
        attacks.0 |= self.king_attacks_for(color);

        attacks
    }

    fn knight_attacks_for(&self, color: Color) -> u64 {
        let mut attacks = 0;
        for sq in self.pieces_of(color, Piece::Knight).iter() {
            attacks |= KNIGHT_ATTACKS[sq.index()];
        }
        attacks
    }

    fn slider_attacks_for(&self, color: Color, piece: Piece, bishop: bool) -> u64 {
        let mut attacks = 0;
        for sq in self.pieces_of(color, piece).iter() {
            attacks |= slider_attacks(sq.index(), self.all_occupied.0, bishop);
        }
        attacks
    }

    fn queen_attacks_for(&self, color: Color) -> u64 {
        let mut attacks = 0;
        for sq in self.pieces_of(color, Piece::Queen).iter() {
            attacks |= slider_attacks(sq.index(), self.all_occupied.0, true);
            attacks |= slider_attacks(sq.index(), self.all_occupied.0, false);
        }
        attacks
    }

    fn king_attacks_for(&self, color: Color) -> u64 {
        let mut attacks = 0;
        for sq in self.pieces_of(color, Piece::King).iter() {
            attacks |= KING_ATTACKS[sq.index()];
        }
        attacks
    }

    /// Material balance from `us`'s point of view (P=1, N=B=3, R=5, Q=9).
    #[must_use]
    pub fn material_lead(&self, us: Color) -> i32 {
        let count = |c: Color| {
            self.pieces_of(c, Piece::Pawn).0.count_ones() as i32
                + 3 * (self.pieces_of(c, Piece::Knight).0.count_ones() as i32
                    + self.pieces_of(c, Piece::Bishop).0.count_ones() as i32)
                + 5 * self.pieces_of(c, Piece::Rook).0.count_ones() as i32
                + 9 * self.pieces_of(c, Piece::Queen).0.count_ones() as i32
        };
        count(us) - count(us.opponent())
    }

    /// Number of squares around `us`'s king attacked by the enemy, or 0
    /// when the enemy has no queen.
    #[must_use]
    pub fn king_zone_pressure(&self, us: Color) -> u32 {
        let them = us.opponent();
        if self.pieces_of(them, Piece::Queen).0 == 0 {
            return 0;
        }
        let Some(king) = self.pieces_of(us, Piece::King).iter().next() else {
            return 0;
        };
        let zone = KING_ATTACKS[king.index()] | (1u64 << king.index());
        let attacks = self.pawn_attacks(them).0
            | self.knight_attacks_for(them)
            | self.slider_attacks_for(them, Piece::Bishop, true)
            | self.slider_attacks_for(them, Piece::Rook, false)
            | self.queen_attacks_for(them);
        (attacks & zone).count_ones()
    }

    /// Compute attack context for all evaluation terms.
    ///
    /// This computes attacks once and caches them for use by all evaluation functions.
    #[must_use]
    pub fn compute_attack_context(&self) -> AttackContext {
        let white_pawn_attacks = self.pawn_attacks(Color::White);
        let black_pawn_attacks = self.pawn_attacks(Color::Black);
        let white_attacks = self.all_attacks(Color::White);
        let black_attacks = self.all_attacks(Color::Black);

        AttackContext {
            white_attacks,
            black_attacks,
            white_pawn_attacks,
            black_pawn_attacks,
        }
    }
}

#[cfg(test)]
mod tests;
