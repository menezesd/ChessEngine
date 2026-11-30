mod go;
mod output;
mod time_control;

use std::io::{self, BufRead, Write};
use std::time::Instant;

use crate::board::DEFAULT_TT_MB;
use crate::engine::EngineController;
use crate::eval_math::scaled_eval;
use crate::uci::command::{parse_uci_command, UciCommand};
use crate::uci::options::{UciOptionAction, UciOptions};
use crate::uci::print::print_perft_info;
use crate::uci::report::print_ready;
use crate::uci::{apply_position_moves, parse_position_tokens};

use output::default_info_callback;

const KNOWN_COMMANDS: &[&str] = &[
    "uci",
    "isready",
    "ucinewgame",
    "position",
    "go",
    "eval",
    "evalfeatures",
    "perft",
    "setoption",
    "debug",
    "stop",
    "ponderhit",
    "quit",
];

pub(super) struct UciSession {
    pub(in crate::uci::session) engine: EngineController,
    pub(in crate::uci::session) options: UciOptions,
    debug: bool,
    advertisement: String,
    position_with_moves: String,
}

impl UciSession {
    fn new(default_tt_mb: usize) -> Self {
        let mut options = UciOptions::new(default_tt_mb);
        let mut engine = EngineController::new(options.hash_mb);
        let advertisement = {
            let state = engine.search_state().lock();
            options.use_nnue = state.tables.nnue.is_some();
            options.advertisement(&state)
        };
        engine.set_info_callback(Some(default_info_callback()));
        UciSession {
            engine,
            options,
            debug: false,
            advertisement,
            position_with_moves: String::new(),
        }
    }

    /// Handle the "setoption" command
    fn handle_setoption(&mut self, name: &str, value: Option<&str>) {
        self.engine.stop_search();
        #[cfg(feature = "syzygy")]
        if name.eq_ignore_ascii_case("SyzygyPath") {
            if let Some(path) = value {
                let path = if path == "<empty>" { "" } else { path };
                let mut state = self.engine.search_state().lock();
                match state.set_syzygy_path(path) {
                    Ok(()) => {
                        path.clone_into(&mut self.options.syzygy_path);
                        self.advertisement = self.options.advertisement(&state);
                    }
                    Err(error) => println!("info string SyzygyPath: {error}"),
                }
            }
            return;
        }

        let action = {
            let mut state = self.engine.search_state().lock();
            let action = self.options.apply_setoption(name, value, &mut state);
            self.advertisement = self.options.advertisement(&state);
            action
        };
        if let Some(action) = action {
            self.apply_option_action(action);
        }
    }

    fn apply_option_action(&mut self, action: UciOptionAction) {
        match action {
            UciOptionAction::ReinitHash(new_mb) => {
                self.engine.resize_hash(new_mb);
            }
            UciOptionAction::SetThreads(threads) => {
                self.engine.set_threads(threads);
            }
        }
    }

    fn handle_position(&mut self, line: String) {
        // A GUI often resends the entire history with one or two new moves.
        // Reuse a validated prefix on a copy so a bad suffix changes nothing.
        let extension = line
            .strip_prefix(self.position_with_moves.as_str())
            .filter(|tail| {
                !self.position_with_moves.is_empty()
                    && (tail.is_empty() || tail.starts_with(char::is_whitespace))
            });
        let parsed = if let Some(tail) = extension {
            let mut board = self.engine.board().clone();
            apply_position_moves(&mut board, tail.split_whitespace()).map(|()| board)
        } else {
            parse_position_tokens(line.split_whitespace().skip(1))
        };
        match parsed {
            Ok(board) => {
                self.engine.set_board(board);
                if line.split_whitespace().any(|token| token == "moves") {
                    self.position_with_moves = line;
                } else {
                    self.position_with_moves.clear();
                }
            }
            Err(error) => eprintln!("Error: {error}"),
        }
    }

    fn handle_perft(&mut self, depth: usize) {
        let board = self.engine.board_mut();
        let start = Instant::now();
        let nodes = board.perft(depth);
        print_perft_info(depth, nodes, start.elapsed());
    }

    fn handle_eval(&self) {
        // Non-blocking: a running search holds the state lock for its full
        // duration, and blocking here would freeze the protocol loop.
        let ran = self.engine.try_with_search_state_ref(|state| {
            let board = self.engine.board();
            let raw_nnue = state.tables.nnue.as_ref().map(|network| board.evaluate_nnue(network));
            let nnue = raw_nnue.map(|score| scaled_eval(score, state.nnue_eval_scale));
            let blend = state.nnue_hce_blend;
            let needs_hce = nnue.is_none() || blend < 100 || !state.static_eval_options.nnue_pure;
            let hce = needs_hce.then(|| state.hce_eval(board, state.hce_options.use_full));
            let blended = state.evaluate_main_with_hce(
                || hce.expect("this blend needs the reported HCE score"),
                |_| raw_nnue.expect("the active network was evaluated for this report"),
            );
            let static_score = if state.uses_main_evaluator_for_pruning() {
                blended
            } else {
                state.evaluate_static_position(board)
            };
            println!(
                "info string eval hce {hce} nnue {nnue} blend {blend} blended {blended} static {static_score}",
                hce = hce.map_or_else(|| "none".to_string(), |v| v.to_string()),
                nnue = nnue.map_or_else(|| "none".to_string(), |v| v.to_string())
            );
        });
        if ran.is_none() {
            println!("info string eval unavailable while searching");
        }
    }

    fn handle_eval_features(&self) {
        let features = self.engine.board().hce_feature_breakdown();
        let names = crate::board::HCE_FEATURE_NAMES.join(",");
        let values = features
            .values
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "info string evalfeatures names {names} values {values} tempo {tempo} phase {phase} full_white {full_white} tuned_full_white {tuned_full_white}",
            tempo = features.tempo,
            phase = features.phase_score,
            full_white = features.full_white,
            tuned_full_white = features.tuned_full_white
        );
    }

    fn handle_unknown(&self, line: &str) {
        if self.debug {
            eprintln!("Unknown command: {line}");
            eprintln!("Known commands: {}", KNOWN_COMMANDS.join(", "));
        }
    }

    /// Process a single UCI command. Returns false if the engine should quit.
    fn handle_command(&mut self, cmd: UciCommand) -> bool {
        match cmd {
            UciCommand::Uci => {
                // The search owns the state lock. Print the full option list
                // cached when the session last configured the engine.
                print!("{}", self.advertisement);
            }
            UciCommand::IsReady => {
                print_ready();
            }
            UciCommand::UciNewGame => {
                self.engine.new_game();
                self.position_with_moves.clear();
            }
            UciCommand::Position(line) => {
                self.handle_position(line);
            }
            UciCommand::Perft(depth) => {
                self.handle_perft(depth);
            }
            UciCommand::Go(params) => {
                self.handle_go(&params);
            }
            UciCommand::Eval => {
                self.handle_eval();
            }
            UciCommand::EvalFeatures => {
                self.handle_eval_features();
            }
            UciCommand::Stop => {
                self.engine.signal_stop();
            }
            UciCommand::PonderHit => {
                self.engine.ponderhit();
            }
            UciCommand::SetOption { name, value } => {
                self.handle_setoption(&name, value.as_deref());
            }
            UciCommand::Debug(value) => {
                self.debug = matches!(value.as_deref(), Some("on"));
                self.engine.set_trace(self.debug);
            }
            UciCommand::Quit => {
                self.engine.stop_search();
                return false;
            }
            UciCommand::Unknown(line) => {
                self.handle_unknown(&line);
            }
        }
        true
    }
}

pub fn run_uci_session<R: BufRead>(first_line: Option<String>, reader: R) {
    let mut stdout = io::stdout();
    let mut session = UciSession::new(DEFAULT_TT_MB);

    if let Some(line) = first_line {
        if let Some(cmd) = parse_uci_command(&line) {
            if !session.handle_command(cmd) {
                return;
            }
        }
        let _ = stdout.flush();
    }

    for line in reader.lines() {
        let Ok(line) = line else { continue };
        if let Some(cmd) = parse_uci_command(&line) {
            let keep_running = session.handle_command(cmd);
            if !keep_running {
                break;
            }
        }

        let _ = stdout.flush();
    }
}

pub fn run_uci() {
    let stdin = io::stdin();
    run_uci_session(None, stdin.lock());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_extensions_match_fresh_replays() {
        let mut session = UciSession::new(1);
        for (source, moves) in [
            (
                "position startpos moves",
                "e2e4 a7a6 e4e5 d7d5 e5d6 c7d6 g1f3 b8c6 f1e2 g8f6 e1g1",
            ),
            (
                "position fen 2k5/8/1QP4p/8/8/8/8/5K2 w - - 0 1 moves",
                "b6a7 c8d8 a7b6 d8c8 b6a7 c8d8 a7b6 d8c8",
            ),
        ] {
            let mut command = source.to_owned();
            let mut hashes = Vec::new();
            for mv in moves.split_whitespace() {
                command.push(' ');
                command.push_str(mv);
                session.handle_position(command.clone());
                let expected = parse_position_tokens(command.split_whitespace().skip(1)).unwrap();
                let board = session.engine.board();
                assert_eq!(board.to_fen(), expected.to_fen());
                assert_eq!(board.hash(), expected.hash());
                hashes.push(board.hash());
                for &hash in &hashes {
                    assert_eq!(
                        board.repetition_counts.get(hash),
                        expected.repetition_counts.get(hash)
                    );
                }
            }
        }
        assert!(session.engine.board().is_draw());
    }

    #[test]
    fn position_cache_survives_rejections_and_resets_for_other_lines() {
        let mut session = UciSession::new(1);
        let original = "position startpos moves e2e4";
        session.handle_position(original.to_owned());
        let expected = session.engine.board().to_fen();
        for bad in [" e7e5 e1e3", "junk e7e5"] {
            session.handle_position(format!("{original}{bad}"));
            assert_eq!(session.engine.board().to_fen(), expected);
            assert_eq!(session.position_with_moves, original);
        }

        session.handle_command(UciCommand::UciNewGame);
        session.handle_position("position startpos moves e2e4 e7e5".to_owned());
        session.handle_position(original.to_owned()); // Take back the last move.
        assert_eq!(session.engine.board().to_fen(), expected);
        session.handle_position("position\tstartpos moves e2e4 c7c5".to_owned());
        let expected =
            parse_position_tokens(["startpos", "moves", "e2e4", "c7c5"].into_iter()).unwrap();
        assert_eq!(session.engine.board().to_fen(), expected.to_fen());
    }
}
