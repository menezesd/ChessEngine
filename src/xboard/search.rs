use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use crate::board::search::SEARCH_THREAD_STACK_SIZE;
use crate::board::{
    find_best_move, search, Board, Move, SearchClock, SearchConfig, SearchLimits, SearchResult,
};
use crate::engine::time::{TimeConfig, TimeControl};
use crate::timer::deadline_after_ms;

use super::output::format_search_info;
use super::state::{PonderState, XBoardHandler};

const XBOARD_MOVE_OVERHEAD_MS: u64 = 0;
const XBOARD_SOFT_TIME_PERCENT: u64 = 5;
const XBOARD_HARD_TIME_PERCENT: u64 = 15;
const XBOARD_DEFAULT_MAX_NODES: u64 = 0;
const HINT_DEPTH: u32 = 4;

impl XBoardHandler {
    /// Use the same search, stack size, and live output switch in every mode.
    fn spawn_search(
        &self,
        mut board: Board,
        ponder: Option<(Move, Arc<AtomicBool>)>,
        mut config: SearchConfig,
        stop: Arc<AtomicBool>,
        name: &str,
    ) -> thread::JoinHandle<SearchResult> {
        let ponder = ponder.map(|(mv, hit)| {
            let prefix = board.move_to_san(&mv);
            board.make_move(mv);
            (prefix, hit)
        });
        let root = board.clone();
        let post = Arc::clone(&self.post_thinking);
        config.info_callback = Some(Arc::new(move |info| {
            if post.load(Ordering::Relaxed) {
                let mut stdout = io::stdout().lock();
                let prefix = ponder.as_ref().and_then(|(prefix, hit)| {
                    (!hit.load(Ordering::Acquire)).then_some(prefix.as_str())
                });
                writeln!(stdout, "{}", format_search_info(&root, info, prefix)).ok();
                stdout.flush().ok();
            }
        }));
        let state = Arc::clone(&self.state);
        thread::Builder::new()
            .name(name.to_string())
            .stack_size(SEARCH_THREAD_STACK_SIZE)
            .spawn(move || {
                let mut state = state.lock();
                state.prepare_search();
                search(&mut board, &mut state, config, &stop)
            })
            .expect("failed to spawn XBoard search thread")
    }

    /// Cancel a move search and discard the result before changing position.
    pub(super) fn stop_thinking(&mut self) {
        if let Some(handle) = self.thinking.take() {
            self.stop_flag.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }

    /// Stop any active ponder search.
    pub(super) fn stop_ponder(&mut self) {
        if let Some(ponder) = self.ponder.take() {
            ponder.stop.store(true, Ordering::Relaxed);
            let _ = ponder.handle.join();
        }
    }

    /// Stop any active analyze search.
    pub(super) fn stop_analyze(&mut self) {
        if let Some((stop, handle)) = self.analyze_handle.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }

    /// Start analyze mode (continuous search with output).
    pub(super) fn start_analyze(&mut self) {
        self.stop_analyze();

        if self.paused || self.edit_mode {
            return;
        }

        let stop = Arc::new(AtomicBool::new(false));
        let handle = self.spawn_search(
            self.board.clone(),
            None,
            SearchConfig::depth(self.max_depth).with_ponder(false),
            Arc::clone(&stop),
            "xboard-analysis",
        );

        self.analyze_handle = Some((stop, handle));
    }

    /// Start pondering on the expected opponent move.
    pub(super) fn start_ponder(&mut self, ponder_move: Move) {
        self.stop_ponder();

        let stop = Arc::new(AtomicBool::new(false));
        let hit = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(SearchClock::new(Instant::now(), None, None));
        let mut config = SearchConfig::depth(self.max_depth);
        config.clock = Some(Arc::clone(&clock));
        let handle = self.spawn_search(
            self.board.clone(),
            Some((ponder_move, Arc::clone(&hit))),
            config,
            Arc::clone(&stop),
            "xboard-ponder",
        );

        self.ponder = Some(PonderState {
            expected_move: ponder_move,
            depth: self.max_depth,
            clock,
            hit,
            stop,
            handle,
        });
    }

    /// The board already includes the opponent's move.
    pub(super) fn accept_ponder(&mut self, played: Move) {
        let time_control = self.time_control();
        if self.should_think()
            && self.ponder.as_ref().is_some_and(|ponder| {
                ponder.expected_move == played && ponder.depth == self.search_depth(time_control)
            })
        {
            let ponder = self.ponder.take().unwrap();
            let start = Instant::now();
            let (soft, hard) = Self::deadlines_at(time_control, start);
            ponder.clock.reset(start, soft, hard);
            ponder.hit.store(true, Ordering::Release);
            self.stop_flag = ponder.stop;
            self.thinking = Some(ponder.handle);
        } else {
            self.stop_ponder();
        }
    }

    /// Start a move search without blocking command processing.
    pub(super) fn start_thinking(&mut self) {
        if self.thinking.is_some() || !self.should_think() || !self.board.has_legal_move() {
            return;
        }
        self.stop_ponder();
        self.stop_analyze();
        self.stop_flag = Arc::new(AtomicBool::new(false));

        let time_control = self.time_control();
        let mut config = if time_control.is_unlimited() {
            SearchConfig::depth(self.max_depth)
        } else {
            SearchConfig::from_limits(&self.search_limits(time_control))
        };
        // CECP depth and clock limits apply simultaneously.
        config.max_depth = Some(self.search_depth(time_control));
        self.thinking = Some(self.spawn_search(
            self.board.clone(),
            None,
            config,
            Arc::clone(&self.stop_flag),
            "xboard-search",
        ));
    }

    fn search_depth(&self, time_control: TimeControl) -> u32 {
        if matches!(time_control, TimeControl::Incremental { .. })
            && self.board.has_single_legal_move()
        {
            self.max_depth.min(1)
        } else {
            self.max_depth
        }
    }

    pub(super) fn time_control(&self) -> TimeControl {
        if let Some(seconds) = self.time_per_move_sec {
            TimeControl::from_xboard_st(seconds)
        } else if let Some(time_cs) = self.engine_time_cs {
            let moves_to_go = if self.moves_per_session == 0 {
                None
            } else {
                let played = self
                    .board
                    .fullmove_number()
                    .saturating_sub(1)
                    .saturating_sub(self.level_start_fullmove);
                Some(self.moves_per_session - played % self.moves_per_session)
            };
            TimeControl::from_xboard_time_ms(time_cs, self.increment_ms, moves_to_go)
        } else {
            TimeControl::Depth
        }
    }

    fn xboard_time_config() -> TimeConfig {
        TimeConfig {
            move_overhead_ms: XBOARD_MOVE_OVERHEAD_MS,
            soft_time_percent: XBOARD_SOFT_TIME_PERCENT,
            hard_time_percent: XBOARD_HARD_TIME_PERCENT,
            default_max_nodes: XBOARD_DEFAULT_MAX_NODES,
        }
    }

    fn search_limits(&self, time_control: TimeControl) -> SearchLimits {
        let start = Instant::now();
        let (soft_deadline, hard_deadline) = Self::deadlines_at(time_control, start);
        let clock = Arc::new(SearchClock::new(start, soft_deadline, hard_deadline));
        SearchLimits {
            clock,
            stop: self.stop_flag.clone(),
        }
    }

    fn deadlines_at(
        time_control: TimeControl,
        start: Instant,
    ) -> (Option<Instant>, Option<Instant>) {
        let (soft_ms, hard_ms) = time_control.compute_limits(&Self::xboard_time_config());
        (
            deadline_after_ms(start, soft_ms),
            deadline_after_ms(start, hard_ms),
        )
    }

    /// Get a hint (quick search).
    pub(super) fn get_hint(&mut self) -> Option<Move> {
        // A running move, ponder, or analysis search owns the state lock.
        let mut state = self.state.try_lock()?;
        find_best_move(
            &mut self.board,
            &mut state,
            HINT_DEPTH,
            &AtomicBool::new(false),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::timer::deadline_after_ms;
    use std::time::Instant;

    #[test]
    fn deadline_after_returns_none_when_duration_overflows_instant() {
        assert!(deadline_after_ms(Instant::now(), u64::MAX).is_none());
    }
}
