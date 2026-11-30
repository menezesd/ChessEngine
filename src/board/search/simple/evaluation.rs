//! Search evaluation and incremental NNUE accumulators.

use super::SimpleSearchContext;
use crate::board::nnue::network::{feature_index, CompactAccumulator};
use crate::board::nnue::{NnueAccumulator, NnueNetwork};
use crate::board::search::state::AccumulatorStorage;
use crate::board::{Board, Color, Move, Piece, SearchState, MAX_PLY};

const STATIC_TRACE_MAX_PLY: usize = 8;
const STATIC_TRACE_NODE_INTERVAL_LOG2: u32 = 6;

pub(super) struct AccumulatorStack {
    pub(super) storage: AccumulatorStorage,
    output_fits_i32: bool,
}

impl AccumulatorStack {
    #[cfg(test)]
    pub(super) fn new(slots: usize, network: Option<&NnueNetwork>) -> Self {
        Self::with_storage(AccumulatorStorage::default(), slots, network)
    }

    fn with_storage(
        storage: AccumulatorStorage,
        slots: usize,
        network: Option<&NnueNetwork>,
    ) -> Self {
        let compact = slots > 0 && {
            #[cfg(feature = "embedded_nnue")]
            {
                network.is_some_and(NnueNetwork::supports_compact_accumulator)
            }
            #[cfg(not(feature = "embedded_nnue"))]
            {
                false
            }
        };
        let storage = match (storage, compact) {
            (AccumulatorStorage::Wide(entries), false) if entries.len() == slots => {
                AccumulatorStorage::Wide(entries)
            }
            (AccumulatorStorage::Compact(entries), true) if entries.len() == slots => {
                AccumulatorStorage::Compact(entries)
            }
            (_, false) => AccumulatorStorage::Wide(vec![NnueAccumulator::default(); slots].into()),
            (_, true) => AccumulatorStorage::Compact(
                vec![CompactAccumulator::from_wide(&NnueAccumulator::default()); slots].into(),
            ),
        };
        Self {
            storage,
            output_fits_i32: compact
                || (slots > 0 && network.is_some_and(NnueNetwork::output_fits_i32)),
        }
    }

    #[cfg(test)]
    pub(super) fn at(&self, ply: usize) -> &NnueAccumulator {
        match &self.storage {
            AccumulatorStorage::Wide(entries) => &entries[ply],
            AccumulatorStorage::Compact(_) => unreachable!("test context uses wide storage"),
        }
    }

    fn refresh(&mut self, board: &Board, ply: usize, network: Option<&NnueNetwork>) {
        if let Some(network) = network {
            match &mut self.storage {
                AccumulatorStorage::Wide(entries) => {
                    if let Some(accumulator) = entries.get_mut(ply) {
                        *accumulator = board.nnue_accumulator(network);
                    }
                }
                AccumulatorStorage::Compact(entries) => {
                    if let Some(accumulator) = entries.get_mut(ply) {
                        *accumulator =
                            CompactAccumulator::from_wide(&board.nnue_accumulator(network));
                    }
                }
            }
        }
    }

    fn copy_to_child(&mut self, ply: usize) {
        fn copy<T: Clone>(entries: &mut [T], ply: usize) {
            if ply + 1 < entries.len() {
                entries[ply + 1] = entries[ply].clone();
            }
        }
        match &mut self.storage {
            AccumulatorStorage::Wide(entries) => copy(entries, ply),
            AccumulatorStorage::Compact(entries) => copy(entries, ply),
        }
    }
}

pub(super) fn accumulator_stacks(state: &mut SearchState) -> (AccumulatorStack, AccumulatorStack) {
    let (main_slots, static_slots) = accumulator_slots(state);
    // The root is refreshed and every visited child is overwritten before
    // evaluation, so the storage can be reused across positions and nets.
    let [main, static_eval] = std::mem::take(&mut state.accumulator_storage);
    (
        AccumulatorStack::with_storage(main, main_slots, state.active_main_nnue()),
        AccumulatorStack::with_storage(static_eval, static_slots, state.active_static_nnue()),
    )
}

fn accumulator_slots(state: &SearchState) -> (usize, usize) {
    let full_stack = MAX_PLY + 1;
    let main_slots = if state.active_main_nnue().is_none() {
        0
    } else if state.uses_main_evaluator_for_pruning() {
        full_stack
    } else {
        1
    };
    let static_slots = if state.active_static_nnue().is_some() {
        full_stack
    } else {
        0
    };
    (main_slots, static_slots)
}

impl SimpleSearchContext<'_> {
    /// Evaluate the position from the side-to-move perspective.
    #[inline]
    pub(super) fn evaluate_main(&self, ply: usize) -> i32 {
        self.state.evaluate_main(self.board, |network| {
            self.evaluate_accumulator(&self.acc_stack, ply, network)
        })
    }

    /// Evaluation for pruning and quiescence.
    #[inline]
    pub(super) fn evaluate_static(&self, ply: usize) -> i32 {
        if self.state.trace
            && ply <= STATIC_TRACE_MAX_PLY
            && self.nodes.trailing_zeros() >= STATIC_TRACE_NODE_INTERVAL_LOG2
        {
            println!("info string staticevalfen {}", self.board.to_fen());
        }

        self.state.evaluate_for_pruning(
            self.board,
            |network| self.evaluate_accumulator(&self.acc_stack, ply, network),
            |network| self.evaluate_accumulator(&self.static_acc_stack, ply, network),
        )
    }

    /// Initialize the accumulator at the given ply from the current board state.
    pub(super) fn init_accumulator(&mut self, ply: usize) {
        self.acc_stack
            .refresh(self.board, ply, self.state.active_main_nnue());
        self.static_acc_stack
            .refresh(self.board, ply, self.state.active_static_nnue());
    }

    /// Update the child accumulator for a move that passed pruning.
    /// The board is on the child's turn after making the move.
    pub(super) fn update_accumulator_for_move(
        &mut self,
        ply: usize,
        m: Move,
        moving_piece: Piece,
        captured: Option<(Color, Piece)>,
    ) {
        let moving_color = self.board.side_to_move().opponent();
        if let Some(ref nnue) = self.state.tables.nnue {
            Self::update_accumulator_stack_for_move(
                &mut self.acc_stack.storage,
                nnue,
                ply,
                m,
                moving_piece,
                moving_color,
                captured,
            );
        }
        if let Some(ref static_nnue) = self.state.tables.static_nnue {
            Self::update_accumulator_stack_for_move(
                &mut self.static_acc_stack.storage,
                static_nnue,
                ply,
                m,
                moving_piece,
                moving_color,
                captured,
            );
        }
    }

    /// Copy accumulator forward for null moves (no pieces change).
    #[inline]
    pub(super) fn copy_accumulator_for_null_move(&mut self, ply: usize) {
        self.acc_stack.copy_to_child(ply);
        self.static_acc_stack.copy_to_child(ply);
    }

    fn update_accumulator_stack_for_move(
        stack: &mut AccumulatorStorage,
        network: &NnueNetwork,
        ply: usize,
        m: Move,
        moving_piece: Piece,
        moving_color: Color,
        captured: Option<(Color, Piece)>,
    ) {
        let len = match stack {
            AccumulatorStorage::Wide(entries) => entries.len(),
            AccumulatorStorage::Compact(entries) => entries.len(),
        };
        if ply + 1 >= len {
            return;
        }

        let feat = |piece: Piece, color: Color, sq: usize| -> (usize, usize) {
            (
                feature_index(piece.index(), color.index(), sq, 0),
                feature_index(piece.index(), color.index(), sq, 1),
            )
        };

        let captured =
            captured.map(|(color, piece)| feat(piece, color, m.capture_square().index()));
        let from = feat(moving_piece, moving_color, m.from().index());
        let to = feat(
            m.promotion().unwrap_or(moving_piece),
            moving_color,
            m.to().index(),
        );
        let rook = m.is_castling().then(|| {
            let (from, to) = m.castling_rook_squares();
            (
                feat(Piece::Rook, moving_color, from.index()),
                feat(Piece::Rook, moving_color, to.index()),
            )
        });
        match stack {
            AccumulatorStorage::Wide(entries) => {
                let (parents, children) = entries.split_at_mut(ply + 1);
                let child = &mut children[0];
                child.update_from_parent(&parents[ply], from, to, captured, network);
                if let Some((from, to)) = rook {
                    child.sub_feature(from.0, from.1, network);
                    child.add_feature(to.0, to.1, network);
                }
            }
            AccumulatorStorage::Compact(entries) => {
                let (parents, children) = entries.split_at_mut(ply + 1);
                let child = &mut children[0];
                child.update_from_parent(&parents[ply], from, to, captured, network);
                if let Some((from, to)) = rook {
                    child.relocate_feature(from, to, network);
                }
            }
        }
    }

    #[inline]
    fn evaluate_accumulator(
        &self,
        stack: &AccumulatorStack,
        ply: usize,
        network: &NnueNetwork,
    ) -> i32 {
        let acc = match &stack.storage {
            AccumulatorStorage::Wide(entries) => &entries[ply],
            AccumulatorStorage::Compact(entries) => {
                return network.evaluate_compact(&entries[ply], self.board.white_to_move);
            }
        };
        let evaluate = |acc| {
            network.evaluate_with_bounded_output(
                acc,
                self.board.white_to_move,
                stack.output_fits_i32,
            )
        };
        if network.supports_tactical_features() {
            let mut acc = acc.clone();
            self.board.add_nnue_dynamic_features(&mut acc, network);
            evaluate(&acc)
        } else {
            evaluate(acc)
        }
    }
}

#[cfg(all(test, feature = "embedded_nnue"))]
mod tests {
    #[test]
    fn compact_search_accumulators_match_wide_rebuilds() {
        use super::{accumulator_stacks, AccumulatorStorage, Board, NnueNetwork, SearchState};
        use std::sync::atomic::AtomicBool;

        let mut state = SearchState::for_play(1);
        let shared = NnueNetwork::shared_embedded();
        assert!(shared.supports_compact_accumulator());
        assert!(!NnueNetwork::from_embedded().supports_compact_accumulator());

        for fen in [
            Board::default().to_fen(),
            "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1".to_owned(),
            "7k/8/8/3pP3/8/8/8/K7 w - d6 0 1".to_owned(),
            "r6k/1P6/8/8/8/8/8/K7 w - - 0 1".to_owned(),
        ] {
            let mut board = Board::from_fen(&fen);
            let (main, static_eval) = accumulator_stacks(&mut state);
            let stop = AtomicBool::new(false);
            let mut ctx = super::super::test_context(&mut board, &mut state, &stop);
            ctx.acc_stack = main;
            ctx.static_acc_stack = static_eval;
            ctx.init_accumulator(0);

            for mv in ctx.board.generate_moves() {
                let (_, piece) = ctx.board.piece_at(mv.from()).unwrap();
                let undo = ctx.board.make_search_move(mv);
                ctx.update_accumulator_for_move(0, mv, piece, undo.captured_piece_info);
                let AccumulatorStorage::Compact(entries) = &ctx.acc_stack.storage else {
                    panic!("expected embedded network to use compact storage");
                };
                let wide = ctx.board.nnue_accumulator(&shared);
                assert!(entries[1].matches_wide(&wide), "{fen} {mv}");
                assert_eq!(
                    shared.evaluate_compact(&entries[1], ctx.board.white_to_move),
                    shared.evaluate(&wide, ctx.board.white_to_move),
                    "{fen} {mv}"
                );
                ctx.board.unmake_move(mv, undo);
            }
        }
    }

    #[test]
    fn accumulator_slots_follow_the_active_evaluator() {
        use super::{accumulator_slots, SearchState, MAX_PLY};
        use crate::board::nnue::NnueNetwork;
        use std::sync::Arc;

        let mut state = SearchState::new(1);
        assert_eq!(accumulator_slots(&state), (0, 0));
        let network = Arc::new(NnueNetwork::from_embedded());
        state.tables.nnue = Some(network.clone());
        assert_eq!(accumulator_slots(&state), (1, 0));
        state.static_eval_options.nnue_pure = true;
        assert_eq!(accumulator_slots(&state), (MAX_PLY + 1, 0));
        state.nnue_hce_blend = 0;
        assert_eq!(accumulator_slots(&state), (0, 0));
        state.nnue_hce_blend = 100;
        state.tables.static_nnue = Some(network);
        state.nnue_static_blend = 0;
        assert_eq!(accumulator_slots(&state), (1, 0));
        state.nnue_static_blend = 50;
        assert_eq!(accumulator_slots(&state), (1, MAX_PLY + 1));
        state.tables.nnue = None;
        assert_eq!(accumulator_slots(&state), (0, MAX_PLY + 1));
    }
}
