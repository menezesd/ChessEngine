//! Search evaluation and incremental NNUE accumulators.

use super::SimpleSearchContext;
use crate::board::nnue::bucketed::BucketedStack;
use crate::board::nnue::network::feature_index;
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
        if let Some(network) = network
            .and_then(|n| n.bucketed.as_deref())
            .filter(|_| slots > 0)
        {
            let stack = match storage {
                AccumulatorStorage::Bucketed(mut stack)
                    if stack.len() == slots && stack.matches(network) =>
                {
                    stack.reset_cache(network);
                    stack
                }
                _ => BucketedStack::new(network, slots),
            };
            return Self {
                storage: AccumulatorStorage::Bucketed(stack),
                output_fits_i32: true,
            };
        }
        let entries = match storage {
            AccumulatorStorage::Wide(entries) if entries.len() == slots => entries,
            _ => vec![NnueAccumulator::default(); slots].into(),
        };
        Self {
            storage: AccumulatorStorage::Wide(entries),
            output_fits_i32: slots > 0 && network.is_some_and(NnueNetwork::output_fits_i32),
        }
    }

    #[cfg(test)]
    pub(super) fn at(&self, ply: usize) -> &NnueAccumulator {
        match &self.storage {
            AccumulatorStorage::Wide(entries) => &entries[ply],
            AccumulatorStorage::Bucketed(_) => unreachable!("test context uses wide storage"),
        }
    }

    fn refresh(&mut self, board: &Board, ply: usize, network: Option<&NnueNetwork>) {
        if let Some(network) = network {
            match &mut self.storage {
                AccumulatorStorage::Bucketed(stack) => {
                    if let Some(network) = network.bucketed.as_deref().filter(|_| ply < stack.len())
                    {
                        stack.start(network, ply, &board.pieces);
                    }
                }
                AccumulatorStorage::Wide(entries) => {
                    if let Some(accumulator) = entries.get_mut(ply) {
                        *accumulator = board.nnue_accumulator(network);
                    }
                }
            }
        }
    }

    fn copy_to_child(&mut self, ply: usize) {
        match &mut self.storage {
            AccumulatorStorage::Wide(entries) => {
                if ply + 1 < entries.len() {
                    entries[ply + 1] = entries[ply].clone();
                }
            }
            AccumulatorStorage::Bucketed(stack) => stack.pass(ply),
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
    pub(super) fn evaluate_main(&mut self, ply: usize) -> i32 {
        let stack = &mut self.acc_stack;
        self.state.evaluate_main(self.board, |network| {
            Self::evaluate_accumulator(self.board, stack, ply, network)
        })
    }

    /// Evaluation for pruning and quiescence.
    #[inline]
    pub(super) fn evaluate_static(&mut self, ply: usize) -> i32 {
        if self.state.trace
            && ply <= STATIC_TRACE_MAX_PLY
            && self.nodes.trailing_zeros() >= STATIC_TRACE_NODE_INTERVAL_LOG2
        {
            println!("info string staticevalfen {}", self.board.to_fen());
        }

        let (main, fixed) = (&mut self.acc_stack, &mut self.static_acc_stack);
        self.state.evaluate_for_pruning(
            self.board,
            |network| Self::evaluate_accumulator(self.board, main, ply, network),
            |network| Self::evaluate_accumulator(self.board, fixed, ply, network),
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
        let entries = match stack {
            AccumulatorStorage::Bucketed(stack) => {
                if let Some(network) = network.bucketed.as_deref() {
                    stack.record(
                        network,
                        ply,
                        moving_color,
                        (moving_piece, m.from().index()),
                        (m.promotion().unwrap_or(moving_piece), m.to().index()),
                        captured.map(|(color, piece)| (color, piece, m.capture_square().index())),
                        m.is_castling().then(|| {
                            let (from, to) = m.castling_rook_squares();
                            (from.index(), to.index())
                        }),
                    );
                }
                return;
            }
            AccumulatorStorage::Wide(entries) => entries,
        };
        if ply + 1 >= entries.len() {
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
        let (parents, children) = entries.split_at_mut(ply + 1);
        let child = &mut children[0];
        child.update_from_parent(&parents[ply], from, to, captured, network);
        if let Some((from, to)) = rook {
            child.sub_feature(from.0, from.1, network);
            child.add_feature(to.0, to.1, network);
        }
    }

    #[inline]
    fn evaluate_accumulator(
        board: &Board,
        stack: &mut AccumulatorStack,
        ply: usize,
        network: &NnueNetwork,
    ) -> i32 {
        let acc = match &mut stack.storage {
            AccumulatorStorage::Bucketed(entries) => {
                let network = network
                    .bucketed
                    .as_deref()
                    .expect("bucketed stack has its network");
                return entries.evaluate(
                    network,
                    ply,
                    &board.pieces,
                    board.all_occupied.popcount(),
                    board.white_to_move,
                );
            }
            AccumulatorStorage::Wide(entries) => &entries[ply],
        };
        let evaluate = |acc| {
            network.evaluate_with_bounded_output(acc, board.white_to_move, stack.output_fits_i32)
        };
        if network.supports_tactical_features() {
            let mut acc = acc.clone();
            board.add_nnue_dynamic_features(&mut acc, network);
            evaluate(&acc)
        } else {
            evaluate(acc)
        }
    }
}

#[cfg(test)]
mod bucketed_tests {
    use super::{accumulator_stacks, Board, NnueNetwork, SearchState};
    use crate::board::nnue::bucketed::tests::random_network;
    use rand::rngs::StdRng;
    use rand::seq::SliceRandom;
    use rand::{Rng, SeedableRng};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    /// Walk random lines, backing up and evaluating only some plies.
    #[test]
    fn lazy_bucketed_accumulators_match_rebuilds() {
        let network = Arc::new(NnueNetwork::from_bytes(&random_network(4)).unwrap());
        let mut state = SearchState::new(1);
        state.tables.nnue = Some(network.clone());
        state.static_eval_options.nnue_pure = true;
        let mut rng = StdRng::seed_from_u64(11);
        for fen in [
            "r3k2r/pppq1ppp/2npbn2/2b1p3/2B1P3/2NPBN2/PPPQ1PPP/R3K2R w KQkq - 0 1",
            "8/2P1k3/8/3pP3/8/4K3/1p6/8 w - d6 0 1",
            "4k3/8/8/8/3Kq3/8/8/1R6 b - - 0 1",
        ] {
            for _ in 0..40 {
                let mut board = Board::from_fen(fen);
                let (main, fixed) = accumulator_stacks(&mut state);
                let stop = AtomicBool::new(false);
                let mut ctx = super::super::test_context(&mut board, &mut state, &stop);
                ctx.acc_stack = main;
                ctx.static_acc_stack = fixed;
                ctx.init_accumulator(0);
                let mut played = Vec::new();
                for _ in 0..80 {
                    let moves = ctx.board.generate_moves();
                    if played.len() > 30
                        || moves.is_empty()
                        || (rng.gen_bool(0.3) && !played.is_empty())
                    {
                        let Some((mv, undo)) = played.pop() else {
                            break;
                        };
                        ctx.board.unmake_move(mv, undo);
                    } else {
                        let mv = *moves.iter().collect::<Vec<_>>().choose(&mut rng).unwrap();
                        let undo = ctx.board.make_search_move(*mv);
                        let ply = played.len();
                        ctx.update_accumulator_for_move(
                            ply,
                            *mv,
                            undo.moving_piece,
                            undo.captured_piece_info,
                        );
                        played.push((*mv, undo));
                    }
                    if rng.gen_bool(0.5) {
                        let expected = ctx.board.evaluate_nnue(&network);
                        assert_eq!(
                            ctx.evaluate_main(played.len()),
                            expected.clamp(-27999, 27999),
                            "{fen}"
                        );
                    }
                }
                let main =
                    std::mem::replace(&mut ctx.acc_stack, super::AccumulatorStack::new(0, None));
                state.accumulator_storage = [main.storage, super::AccumulatorStorage::default()];
            }
        }
    }
}

#[cfg(all(test, feature = "embedded_nnue"))]
mod tests {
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
