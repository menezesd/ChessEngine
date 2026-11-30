use crate::board::{SearchParams, SearchState};
use crate::engine::time::TimeConfig;

mod apply;
mod output;
mod parse;

use output::{write_check, write_spin, write_string};

pub use parse::parse_setoption;
pub(in crate::uci) use parse::parse_setoption_line;

pub(super) const HASH_MIN_MB: usize = 1;
pub(super) const HASH_MAX_MB: usize = 65_536;
pub(super) const THREADS_MIN: usize = 1;
pub(super) const THREADS_MAX: usize = 256;
pub(super) const MOVE_OVERHEAD_MIN_MS: u64 = 0;
pub(super) const MOVE_OVERHEAD_MAX_MS: u64 = 1000;
pub(super) const SOFT_TIME_PERCENT_MIN: u64 = 1;
pub(super) const SOFT_TIME_PERCENT_MAX: u64 = 100;
pub(super) const HARD_TIME_PERCENT_MIN: u64 = 1;
pub(super) const HARD_TIME_PERCENT_MAX: u64 = 100;
pub(super) const MAX_NODES_MIN: u64 = 0;
pub(super) const MULTIPV_MIN: u32 = 1;
pub(super) const MULTIPV_MAX: u32 = 64;
pub(super) const NNUE_SCALE_MIN: i32 = 25;
pub(super) const NNUE_SCALE_MAX: i32 = 400;
pub(super) const NNUE_BLEND_MIN: i32 = 0;
pub(super) const NNUE_BLEND_MAX: i32 = 100;
pub(super) const RFP_MARGIN_MIN: i32 = 50;
pub(super) const RFP_MARGIN_MAX: i32 = 300;
pub(super) const NULL_REDUCTION_MIN: u32 = 1;
pub(super) const NULL_REDUCTION_MAX: u32 = 5;
pub(super) const FUTILITY_MARGIN_MIN: i32 = 50;
pub(super) const FUTILITY_MARGIN_MAX: i32 = 250;
pub(super) const IIR_MIN_DEPTH_MIN: u32 = 3;
pub(super) const IIR_MIN_DEPTH_MAX: u32 = 8;
pub(super) const LMR_MIN_DEPTH_MIN: u32 = 2;
pub(super) const LMR_MIN_DEPTH_MAX: u32 = 6;

#[derive(Clone, Copy)]
pub enum UciOptionAction {
    ReinitHash(usize),
    SetThreads(usize),
}

pub struct UciOptions {
    pub hash_mb: usize,
    pub threads: usize,
    pub default_max_nodes: u64,
    pub move_overhead_ms: u64,
    pub soft_time_percent: u64,
    pub hard_time_percent: u64,
    pub multi_pv: u32,
    pub ponder: bool,
    pub use_nnue: bool,
    pub eval_file: String,
    pub static_eval_file: String,
    #[cfg(feature = "syzygy")]
    pub syzygy_path: String,
}

impl UciOptions {
    #[must_use]
    pub fn new(hash_mb: usize) -> Self {
        let time = TimeConfig::default();
        UciOptions {
            hash_mb,
            threads: 1,
            default_max_nodes: time.default_max_nodes,
            move_overhead_ms: time.move_overhead_ms,
            soft_time_percent: time.soft_time_percent,
            hard_time_percent: time.hard_time_percent,
            multi_pv: 1,
            ponder: false,
            use_nnue: false,
            eval_file: String::new(),
            static_eval_file: String::new(),
            #[cfg(feature = "syzygy")]
            syzygy_path: String::new(),
        }
    }

    const ID: &str = "id name chess_engine\nid author Dean Menezes\n";

    pub fn print(&self, state: &SearchState) {
        print!("{}", self.advertisement(state));
    }

    pub fn print_basic(&self) {
        let mut output = Self::ID.to_owned();
        self.write_engine_options(&mut output);
        output.push_str("uciok\n");
        print!("{output}");
    }

    pub(super) fn advertisement(&self, state: &SearchState) -> String {
        let mut output = Self::ID.to_owned();
        self.write_engine_options(&mut output);
        self.write_nnue_options(&mut output, state);
        Self::write_search_options(&mut output, state.params());
        output.push_str("uciok\n");
        output
    }

    fn write_engine_options(&self, output: &mut String) {
        write_spin(output, "Hash", self.hash_mb, HASH_MIN_MB, HASH_MAX_MB);
        write_spin(output, "Threads", self.threads, THREADS_MIN, THREADS_MAX);
        write_spin(
            output,
            "Move Overhead",
            self.move_overhead_ms,
            MOVE_OVERHEAD_MIN_MS,
            MOVE_OVERHEAD_MAX_MS,
        );
        write_spin(
            output,
            "Soft Time Percent",
            self.soft_time_percent,
            SOFT_TIME_PERCENT_MIN,
            SOFT_TIME_PERCENT_MAX,
        );
        write_spin(
            output,
            "Hard Time Percent",
            self.hard_time_percent,
            HARD_TIME_PERCENT_MIN,
            HARD_TIME_PERCENT_MAX,
        );
        write_spin(
            output,
            "Max Nodes",
            self.default_max_nodes,
            MAX_NODES_MIN,
            u64::MAX,
        );
        write_spin(output, "MultiPV", self.multi_pv, MULTIPV_MIN, MULTIPV_MAX);
        write_check(output, "Ponder", self.ponder);
        #[cfg(feature = "full_endgames")]
        write_check(output, "UseFullEndgames", true);
        #[cfg(feature = "syzygy")]
        write_string(output, "SyzygyPath", &self.syzygy_path);
    }

    fn write_nnue_options(&self, output: &mut String, state: &SearchState) {
        write_check(output, "UseNNUE", self.use_nnue);
        write_string(output, "EvalFile", &self.eval_file);
        write_string(output, "StaticEvalFile", &self.static_eval_file);
        write_spin(
            output,
            "NnueEvalScale",
            state.nnue_eval_scale,
            NNUE_SCALE_MIN,
            NNUE_SCALE_MAX,
        );
        write_spin(
            output,
            "NnueHceBlend",
            state.nnue_hce_blend,
            NNUE_BLEND_MIN,
            NNUE_BLEND_MAX,
        );
        write_check(
            output,
            "NnuePureStaticEval",
            state.static_eval_options.nnue_pure,
        );
        write_check(output, "UseFullHCE", state.hce_options.use_full);
        write_check(output, "UseTunedHCE", state.hce_options.use_tuned);
        write_check(
            output,
            "UseFullHCEStaticEval",
            state.static_eval_options.use_full_hce,
        );
        write_spin(
            output,
            "NnueStaticEvalScale",
            state.nnue_static_eval_scale,
            NNUE_SCALE_MIN,
            NNUE_SCALE_MAX,
        );
        write_spin(
            output,
            "NnueStaticBlend",
            state.nnue_static_blend,
            NNUE_BLEND_MIN,
            NNUE_BLEND_MAX,
        );
    }

    fn write_search_options(output: &mut String, params: &SearchParams) {
        write_spin(
            output,
            "RFPMargin",
            params.rfp_margin,
            RFP_MARGIN_MIN,
            RFP_MARGIN_MAX,
        );
        write_spin(
            output,
            "NullMoveReduction",
            params.null_reduction,
            NULL_REDUCTION_MIN,
            NULL_REDUCTION_MAX,
        );
        write_spin(
            output,
            "FutilityMargin",
            params.futility_margin,
            FUTILITY_MARGIN_MIN,
            FUTILITY_MARGIN_MAX,
        );
        write_spin(
            output,
            "IIRMinDepth",
            params.iir_min_depth,
            IIR_MIN_DEPTH_MIN,
            IIR_MIN_DEPTH_MAX,
        );
        write_spin(
            output,
            "LMRMinDepth",
            params.lmr_min_depth,
            LMR_MIN_DEPTH_MIN,
            LMR_MIN_DEPTH_MAX,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        UciOptionAction, UciOptions, HASH_MAX_MB, HASH_MIN_MB, IIR_MIN_DEPTH_MIN,
        LMR_MIN_DEPTH_MAX, MOVE_OVERHEAD_MAX_MS, MOVE_OVERHEAD_MIN_MS, NULL_REDUCTION_MAX,
    };
    use crate::board::SearchState;

    #[test]
    fn evaluation_options_discard_scores_from_the_previous_evaluator() {
        use crate::board::{Board, Color};
        use crate::tt::BoundType;

        for (name, value) in [
            ("UseNNUE", "false"),
            ("NnueEvalScale", "200"),
            ("NnueHceBlend", "0"),
            ("NnuePureStaticEval", "true"),
            ("UseFullHCE", "false"),
            ("UseTunedHCE", "false"),
            ("UseFullHCEStaticEval", "true"),
            ("NnueStaticEvalScale", "200"),
            ("NnueStaticBlend", "0"),
        ] {
            let mut options = UciOptions::new(1);
            let mut state = SearchState::new(1);
            let board = Board::new();
            state
                .tables
                .tt
                .store(board.hash(), 10, 1234, BoundType::Exact, None, 0);
            state
                .tables
                .correction_history
                .update(123, Color::White, 0, 400, 8);

            options.apply_setoption(name, Some(value), &mut state);

            assert!(state.tables.tt.probe(board.hash()).is_none(), "{name}");
            assert_eq!(
                state.tables.correction_history.get(123, Color::White),
                0,
                "{name}"
            );
        }
    }

    #[test]
    fn changing_search_options_discards_previously_searched_scores() {
        use crate::board::{Board, Color};
        use crate::tt::BoundType;

        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);
        let board = Board::new();
        options.apply_setoption("RFPMargin", Some("185"), &mut state);
        state
            .tables
            .tt
            .store(board.hash(), 10, 1234, BoundType::Exact, None, 0);
        state
            .tables
            .correction_history
            .update(123, Color::White, 0, 400, 8);

        options.apply_setoption("RFPMargin", Some("185"), &mut state);
        assert!(state.tables.tt.probe(board.hash()).is_some());
        options.apply_setoption("RFPMargin", Some("187"), &mut state);
        assert_eq!(state.params().rfp_margin, 187);
        assert!(state.tables.tt.probe(board.hash()).is_none());
        assert_eq!(state.tables.correction_history.get(123, Color::White), 0);
    }

    #[test]
    fn setoption_hash_is_clamped_to_advertised_bounds() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        let action = options.apply_setoption("Hash", Some("0"), &mut state);
        assert_eq!(options.hash_mb, HASH_MIN_MB);
        assert!(matches!(
            action,
            Some(UciOptionAction::ReinitHash(HASH_MIN_MB))
        ));

        let action = options.apply_setoption("Hash", Some("999999"), &mut state);
        assert_eq!(options.hash_mb, HASH_MAX_MB);
        assert!(matches!(
            action,
            Some(UciOptionAction::ReinitHash(HASH_MAX_MB))
        ));
    }

    #[test]
    fn setoption_move_overhead_is_clamped_to_advertised_bounds() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("Move Overhead", Some("999999"), &mut state);
        assert_eq!(options.move_overhead_ms, MOVE_OVERHEAD_MAX_MS);

        options.apply_setoption("Move Overhead", Some("0"), &mut state);
        assert_eq!(options.move_overhead_ms, MOVE_OVERHEAD_MIN_MS);
    }

    #[test]
    fn setoption_hash_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        assert!(options
            .apply_setoption("Hash", Some("not-a-number"), &mut state)
            .is_none());
        assert_eq!(options.hash_mb, 16);

        assert!(options.apply_setoption("Hash", None, &mut state).is_none());
        assert_eq!(options.hash_mb, 16);
    }

    #[test]
    fn setoption_threads_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        assert!(options
            .apply_setoption("Threads", Some("not-a-number"), &mut state)
            .is_none());
        assert_eq!(options.threads, 1);

        assert!(options
            .apply_setoption("Threads", None, &mut state)
            .is_none());
        assert_eq!(options.threads, 1);
    }

    #[test]
    fn setoption_ponder_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("Ponder", Some("true"), &mut state);
        assert!(options.ponder);

        options.apply_setoption("Ponder", Some("maybe"), &mut state);
        assert!(options.ponder);

        options.apply_setoption("Ponder", None, &mut state);
        assert!(options.ponder);

        options.apply_setoption("Ponder", Some("false"), &mut state);
        assert!(!options.ponder);
    }

    #[test]
    fn setoption_use_nnue_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("UseNNUE", Some("false"), &mut state);
        assert!(!options.use_nnue);

        options.apply_setoption("UseNNUE", Some("maybe"), &mut state);
        assert!(!options.use_nnue);

        options.apply_setoption("UseNNUE", None, &mut state);
        assert!(!options.use_nnue);

        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/board/nnue/embedded.nnue");
        options.apply_setoption("EvalFile", path.to_str(), &mut state);
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        assert!(options.use_nnue);
    }

    #[test]
    fn setoption_use_nnue_stays_disabled_when_configured_eval_file_cannot_load() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);
        let missing = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/board/nnue/definitely-missing-test-network.nnue");
        assert!(!missing.exists());

        options.apply_setoption("EvalFile", missing.to_str(), &mut state);
        assert_eq!(options.eval_file, missing.to_str().unwrap());

        options.apply_setoption("UseNNUE", Some("true"), &mut state);

        assert!(!options.use_nnue);
        assert!(state.shared_nnue().is_none());
    }

    #[cfg(not(feature = "embedded_nnue"))]
    #[test]
    fn setoption_use_nnue_without_network_stays_disabled() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);

        assert_eq!(options.eval_file, "");
        options.apply_setoption("UseNNUE", Some("true"), &mut state);

        assert!(!options.use_nnue);
        assert!(state.shared_nnue().is_none());
    }

    #[cfg(feature = "embedded_nnue")]
    #[test]
    fn setoption_use_nnue_loads_embedded_network_without_eval_file() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);

        assert!(state.tables.nnue.is_none());
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        assert!(state.tables.nnue.is_some());

        options.apply_setoption("UseNNUE", Some("false"), &mut state);
        assert!(state.tables.nnue.is_none());

        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        assert!(state.tables.nnue.is_some());
    }

    #[cfg(feature = "embedded_nnue")]
    #[test]
    fn empty_eval_file_restores_embedded_network() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/board/nnue/embedded.nnue");

        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        options.apply_setoption("EvalFile", path.to_str(), &mut state);
        let loaded = state.shared_nnue().expect("file network should be loaded");

        options.apply_setoption("EvalFile", Some(""), &mut state);

        let reset = state
            .shared_nnue()
            .expect("embedded network should be restored");
        assert_eq!(options.eval_file, "");
        assert!(!std::sync::Arc::ptr_eq(&loaded, &reset));
    }

    #[cfg(not(feature = "embedded_nnue"))]
    #[test]
    fn empty_eval_file_keeps_loaded_network_without_default() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/board/nnue/embedded.nnue");

        options.apply_setoption("EvalFile", path.to_str(), &mut state);
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        let loaded = state.shared_nnue().expect("file network should be loaded");

        options.apply_setoption("EvalFile", Some(""), &mut state);

        assert!(options.use_nnue);
        assert_eq!(options.eval_file, path.to_str().unwrap());
        let after = state
            .shared_nnue()
            .expect("file network should remain loaded");
        assert!(std::sync::Arc::ptr_eq(&loaded, &after));
    }

    #[test]
    fn failed_eval_file_update_keeps_current_network_and_option() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = root.join("src/board/nnue/embedded.nnue");
        let missing = root.join("src/board/nnue/definitely-missing-test-network.nnue");
        assert!(!missing.exists());

        options.apply_setoption("EvalFile", path.to_str(), &mut state);
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        let loaded = state.shared_nnue().expect("file network should be loaded");

        options.apply_setoption("EvalFile", missing.to_str(), &mut state);

        assert_eq!(options.eval_file, path.to_str().unwrap());
        let after = state
            .shared_nnue()
            .expect("valid network should remain loaded");
        assert!(std::sync::Arc::ptr_eq(&loaded, &after));

        options.apply_setoption("UseNNUE", Some("false"), &mut state);
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        assert!(state.shared_nnue().is_some());
    }

    #[test]
    fn empty_static_eval_file_disables_the_static_network() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/board/nnue/embedded.nnue");

        options.apply_setoption("EvalFile", path.to_str(), &mut state);
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        options.apply_setoption("StaticEvalFile", path.to_str(), &mut state);
        assert!(state.shared_static_nnue().is_some());

        options.apply_setoption("StaticEvalFile", Some(""), &mut state);

        assert_eq!(options.static_eval_file, "");
        assert!(state.shared_static_nnue().is_none());
    }

    #[test]
    fn failed_static_eval_file_update_keeps_current_network_and_option() {
        let mut options = UciOptions::new(1);
        let mut state = SearchState::new(1);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = root.join("src/board/nnue/embedded.nnue");
        let missing = root.join("src/board/nnue/definitely-missing-test-network.nnue");
        assert!(!missing.exists());

        options.apply_setoption("EvalFile", path.to_str(), &mut state);
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        options.apply_setoption("StaticEvalFile", path.to_str(), &mut state);
        let loaded = state
            .shared_static_nnue()
            .expect("static file network should be loaded");

        options.apply_setoption("StaticEvalFile", missing.to_str(), &mut state);

        assert_eq!(options.static_eval_file, path.to_str().unwrap());
        let after = state
            .shared_static_nnue()
            .expect("valid static network should remain loaded");
        assert!(std::sync::Arc::ptr_eq(&loaded, &after));

        options.apply_setoption("UseNNUE", Some("false"), &mut state);
        options.apply_setoption("UseNNUE", Some("true"), &mut state);
        assert!(state.shared_static_nnue().is_some());
    }

    #[test]
    fn setoption_nnue_pure_static_eval_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("NnuePureStaticEval", Some("true"), &mut state);
        assert!(state.static_eval_options.nnue_pure);

        options.apply_setoption("NnuePureStaticEval", Some("maybe"), &mut state);
        assert!(state.static_eval_options.nnue_pure);

        options.apply_setoption("NnuePureStaticEval", None, &mut state);
        assert!(state.static_eval_options.nnue_pure);

        options.apply_setoption("NnuePureStaticEval", Some("false"), &mut state);
        assert!(!state.static_eval_options.nnue_pure);
    }

    #[test]
    fn setoption_use_full_hce_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("UseFullHCE", Some("true"), &mut state);
        assert!(state.hce_options.use_full);

        options.apply_setoption("UseFullHCE", Some("maybe"), &mut state);
        assert!(state.hce_options.use_full);

        options.apply_setoption("UseFullHCE", None, &mut state);
        assert!(state.hce_options.use_full);

        options.apply_setoption("UseFullHCE", Some("false"), &mut state);
        assert!(!state.hce_options.use_full);
    }

    #[test]
    fn setoption_use_tuned_hce_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("UseTunedHCE", Some("false"), &mut state);
        assert!(!state.hce_options.use_tuned);

        options.apply_setoption("UseTunedHCE", Some("maybe"), &mut state);
        assert!(!state.hce_options.use_tuned);

        options.apply_setoption("UseTunedHCE", None, &mut state);
        assert!(!state.hce_options.use_tuned);

        options.apply_setoption("UseTunedHCE", Some("true"), &mut state);
        assert!(state.hce_options.use_tuned);
    }

    #[test]
    fn setoption_use_full_hce_static_eval_ignores_missing_or_invalid_value() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("UseFullHCEStaticEval", Some("true"), &mut state);
        assert!(state.static_eval_options.use_full_hce);

        options.apply_setoption("UseFullHCEStaticEval", Some("maybe"), &mut state);
        assert!(state.static_eval_options.use_full_hce);

        options.apply_setoption("UseFullHCEStaticEval", None, &mut state);
        assert!(state.static_eval_options.use_full_hce);

        options.apply_setoption("UseFullHCEStaticEval", Some("false"), &mut state);
        assert!(!state.static_eval_options.use_full_hce);
    }

    #[test]
    fn setoption_search_thresholds_update_the_active_parameters() {
        let mut options = UciOptions::new(16);
        let mut state = SearchState::new(16);

        options.apply_setoption("NullMoveReduction", Some("99"), &mut state);
        options.apply_setoption("IIRMinDepth", Some("0"), &mut state);
        options.apply_setoption("LMRMinDepth", Some("99"), &mut state);

        assert_eq!(state.params.null_reduction, NULL_REDUCTION_MAX);
        assert_eq!(state.params.iir_min_depth, IIR_MIN_DEPTH_MIN);
        assert_eq!(state.params.lmr_min_depth, LMR_MIN_DEPTH_MAX);
    }
}
