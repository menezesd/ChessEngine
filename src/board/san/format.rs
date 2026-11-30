use std::fmt::Write;

use crate::board::{Board, Move, Piece};

impl Board {
    /// Format a move in Standard Algebraic Notation.
    ///
    /// Returns notation like "e4", "Nf3", "Bxc6+", "O-O-O", "e8=Q#".
    #[must_use]
    pub fn move_to_san(&self, mv: &Move) -> String {
        let mut san = String::new();
        let piece = self.piece_on(mv.from());

        if mv.is_castling() {
            if mv.is_castle_kingside() {
                san.push_str("O-O");
            } else {
                san.push_str("O-O-O");
            }
        } else {
            if let Some(p) = piece {
                self.append_san_piece_prefix(&mut san, *mv, p);
            }

            if mv.is_capture() {
                san.push('x');
            }

            write!(san, "{}", mv.to()).expect("writing to a string is infallible");

            if let Some(promo) = mv.promotion() {
                san.push('=');
                san.push(promo.to_char().to_ascii_uppercase());
            }
        }

        if mv.is_castling()
            || mv.is_promotion()
            || piece.is_none_or(|piece| self.ordinary_move_gives_check(*mv, piece))
        {
            let mut test_board = self.clone();
            test_board.make_search_move(*mv);
            if test_board.is_in_check(test_board.side_to_move()) {
                san.push(if test_board.has_legal_move() {
                    '+'
                } else {
                    '#'
                });
            }
        }

        san
    }

    fn append_san_piece_prefix(&self, san: &mut String, mv: Move, piece: Piece) {
        if piece == Piece::Pawn {
            if mv.is_capture() {
                san.push((b'a' + mv.from().file() as u8) as char);
            }
            return;
        }

        san.push(piece.to_char().to_ascii_uppercase());
        let (needs_file, needs_rank) = self.needs_disambiguation(mv, piece);
        if needs_file {
            san.push((b'a' + mv.from().file() as u8) as char);
        }
        if needs_rank {
            san.push((b'1' + mv.from().rank() as u8) as char);
        }
    }

    /// Determine if disambiguation is needed for a piece move.
    /// Returns (`needs_file`, `needs_rank`).
    pub(super) fn needs_disambiguation(&self, mv: Move, piece: Piece) -> (bool, bool) {
        let mut alternate = false;
        let mut same_file = false;
        let mut same_rank = false;
        for from in self.pieces_of(self.side_to_move(), piece).iter() {
            if from == mv.from() || self.legal_move_at(from, mv.to(), None).is_none() {
                continue;
            }
            alternate = true;
            same_file |= from.file() == mv.from().file();
            same_rank |= from.rank() == mv.from().rank();
        }
        if !alternate {
            return (false, false);
        }

        match (same_file, same_rank) {
            (false, _) => (true, false),
            (true, false) => (false, true),
            (true, true) => (true, true),
        }
    }
}
