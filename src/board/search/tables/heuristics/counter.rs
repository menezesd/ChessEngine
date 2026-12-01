use crate::board::{Move, Piece, EMPTY_MOVE};

const BOARD_SQUARES: usize = 64;
const HISTORY_OUTER_SIZE: usize = Piece::ALL.len() * BOARD_SQUARES;
const HISTORY_INNER_SIZE: usize = BOARD_SQUARES * BOARD_SQUARES;
const HISTORY_MAX: i16 = 16000;
const HISTORY_DECAY_SHIFT: u32 = 2;
// Decay shifts every entry toward zero (a negative entry stops at -1).
// After this many decays even a saturated entry is at most one unit from
// zero, so an untouched row is dropped from the sweep.
const ROW_LIFETIME: u8 = (HISTORY_MAX.ilog2() / HISTORY_DECAY_SHIFT + 1) as u8;

struct HistoryRows<const WIDTH: usize> {
    entries: [Option<Box<[i16; WIDTH]>>; HISTORY_OUTER_SIZE],
    remaining_decays: [u8; HISTORY_OUTER_SIZE],
}

impl<const WIDTH: usize> HistoryRows<WIDTH> {
    fn new() -> Self {
        Self {
            entries: std::array::from_fn(|_| None),
            remaining_decays: [0; HISTORY_OUTER_SIZE],
        }
    }

    fn score(&self, row: usize, column: usize) -> i32 {
        self.active_row(row)
            .map_or(0, |entries| i32::from(entries[column]))
    }

    fn active_row(&self, row: usize) -> Option<&[i16; WIDTH]> {
        self.entries.get(row).and_then(Option::as_deref)
    }

    /// Pull an entry toward a signed bonus (history gravity), keeping it
    /// within `[-HISTORY_MAX, HISTORY_MAX]`.
    fn update(&mut self, row: usize, column: usize, bonus: i32) {
        if let Some(entries) = self.entries.get_mut(row) {
            let scores = entries.get_or_insert_with(|| Box::new([0; WIDTH]));
            let max = i32::from(HISTORY_MAX);
            let bonus = bonus.clamp(-max, max);
            let e = i32::from(scores[column]);
            scores[column] = (e + bonus - e * bonus.abs() / max).clamp(-max, max) as i16;
            self.remaining_decays[row] = ROW_LIFETIME;
        }
    }

    fn decay(&mut self) {
        for (row, remaining) in self.entries.iter_mut().zip(&mut self.remaining_decays) {
            let Some(scores) = row else {
                continue;
            };
            *remaining -= 1;
            if *remaining == 0 {
                // The last shift would make every score in this row zero.
                *row = None;
            } else {
                for score in scores.iter_mut() {
                    *score >>= HISTORY_DECAY_SHIFT;
                }
            }
        }
    }

    fn reset(&mut self) {
        self.entries.fill_with(|| None);
        self.remaining_decays.fill(0);
    }
}

pub struct CounterMoveTable {
    entries: [[Move; BOARD_SQUARES]; BOARD_SQUARES],
}

impl Default for CounterMoveTable {
    fn default() -> Self {
        Self::new()
    }
}

impl CounterMoveTable {
    #[must_use]
    pub fn new() -> Self {
        CounterMoveTable {
            entries: [[EMPTY_MOVE; BOARD_SQUARES]; BOARD_SQUARES],
        }
    }

    #[must_use]
    pub fn get(&self, from: usize, to: usize) -> Move {
        if from < BOARD_SQUARES && to < BOARD_SQUARES {
            self.entries[from][to]
        } else {
            EMPTY_MOVE
        }
    }

    pub fn set(&mut self, from: usize, to: usize, mv: Move) {
        if from < BOARD_SQUARES && to < BOARD_SQUARES {
            self.entries[from][to] = mv;
        }
    }

    pub fn reset(&mut self) {
        for counters in &mut self.entries {
            counters.fill(EMPTY_MOVE);
        }
    }
}

/// Continuation history table - tracks what moves work well after previous moves.
///
/// Indexed by `[prev_piece][prev_to][curr_from][curr_to]` simplified to
/// `[prev_piece * 64 + prev_to][curr_from * 64 + curr_to]`.
/// We use 6 piece types * 64 squares = 384 outer slots, each with 4096 inner entries.
pub struct ContinuationHistory {
    /// [piece * 64 + to] -> [from * 64 + to] -> score
    rows: HistoryRows<HISTORY_INNER_SIZE>,
}

impl Default for ContinuationHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl ContinuationHistory {
    #[must_use]
    pub fn new() -> Self {
        ContinuationHistory {
            rows: HistoryRows::new(),
        }
    }

    /// Get continuation history score for a move following a previous move
    #[must_use]
    pub fn score(&self, prev_piece: Piece, prev_to: usize, mv: Move) -> i32 {
        let outer_idx = piece_square_index(prev_piece, prev_to);
        let inner_idx = move_index(mv);
        self.rows.score(outer_idx, inner_idx)
    }

    pub(in crate::board::search) fn active_row(
        &self,
        prev_piece: Piece,
        prev_to: usize,
    ) -> Option<&[i16; HISTORY_INNER_SIZE]> {
        self.rows
            .active_row(piece_square_index(prev_piece, prev_to))
    }

    /// Update continuation history on beta cutoff
    /// Add a signed bonus (a malus when negative) with history gravity.
    pub fn update(&mut self, prev_piece: Piece, prev_to: usize, mv: Move, bonus: i32) {
        let outer_idx = piece_square_index(prev_piece, prev_to);
        let inner_idx = move_index(mv);
        self.rows.update(outer_idx, inner_idx, bonus);
    }

    pub fn decay(&mut self) {
        self.rows.decay();
    }

    pub fn reset(&mut self) {
        self.rows.reset();
    }
}

/// Countermove history groups replies by moving piece and destination square.
/// Indexed by `[opp_piece * 64 + opp_to][our_piece * 64 + our_to]`.
pub struct CountermoveHistory {
    /// `[prev_piece * 64 + prev_to]` -> `[piece * 64 + to]` -> score
    rows: HistoryRows<HISTORY_OUTER_SIZE>,
}

impl Default for CountermoveHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl CountermoveHistory {
    #[must_use]
    pub fn new() -> Self {
        CountermoveHistory {
            rows: HistoryRows::new(),
        }
    }

    /// Get countermove history score for responding to opponent's move
    #[must_use]
    pub fn score(&self, opp_piece: Piece, opp_to: usize, our_piece: Piece, mv: Move) -> i32 {
        let outer_idx = piece_square_index(opp_piece, opp_to);
        let inner_idx = piece_square_index(our_piece, mv.to().index());
        self.rows.score(outer_idx, inner_idx)
    }

    pub(in crate::board::search) fn active_row(
        &self,
        opp_piece: Piece,
        opp_to: usize,
    ) -> Option<&[i16; HISTORY_OUTER_SIZE]> {
        self.rows.active_row(piece_square_index(opp_piece, opp_to))
    }

    pub(in crate::board::search) fn score_from_row(
        row: &[i16; HISTORY_OUTER_SIZE],
        piece: Piece,
        mv: Move,
    ) -> i32 {
        i32::from(row[piece_square_index(piece, mv.to().index())])
    }

    /// Update countermove history on beta cutoff
    /// Add a signed bonus (a malus when negative) with history gravity.
    pub fn update(
        &mut self,
        opp_piece: Piece,
        opp_to: usize,
        our_piece: Piece,
        mv: Move,
        bonus: i32,
    ) {
        let outer_idx = piece_square_index(opp_piece, opp_to);
        let inner_idx = piece_square_index(our_piece, mv.to().index());
        self.rows.update(outer_idx, inner_idx, bonus);
    }

    pub fn decay(&mut self) {
        self.rows.decay();
    }

    pub fn reset(&mut self) {
        self.rows.reset();
    }
}

fn piece_square_index(piece: Piece, square: usize) -> usize {
    piece as usize * BOARD_SQUARES + square
}

fn move_index(mv: Move) -> usize {
    mv.from().index() * BOARD_SQUARES + mv.to().index()
}

#[cfg(test)]
mod tests {
    use super::{HistoryRows, HISTORY_DECAY_SHIFT, HISTORY_MAX, ROW_LIFETIME};

    #[test]
    fn history_rows_preserve_exact_decay_and_reset() {
        let mut rows = HistoryRows::<2>::new();
        rows.update(0, 0, i32::MAX);
        rows.update(1, 0, i32::MAX);
        for i in 1..=ROW_LIFETIME {
            rows.decay();
            assert_eq!(
                rows.score(0, 0),
                i32::from(HISTORY_MAX) >> (u32::from(i) * HISTORY_DECAY_SHIFT)
            );
            if i == 3 {
                rows.update(1, 1, i32::MAX);
            }
        }
        assert_eq!(rows.remaining_decays[0], 0);
        assert_eq!(
            rows.score(1, 1),
            i32::from(HISTORY_MAX) >> ((u32::from(ROW_LIFETIME) - 3) * HISTORY_DECAY_SHIFT)
        );
        rows.reset();
        assert_eq!(rows.score(1, 1), 0);
        assert_eq!(rows.remaining_decays[1], 0);
    }

    #[test]
    fn gravity_bounds_bonus_and_malus() {
        let mut rows = HistoryRows::<1>::new();
        rows.update(0, 0, i32::MAX);
        assert_eq!(rows.score(0, 0), i32::from(HISTORY_MAX));
        rows.update(0, 0, i32::MIN);
        assert_eq!(rows.score(0, 0), -i32::from(HISTORY_MAX));
    }
}
