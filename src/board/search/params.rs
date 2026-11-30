use std::env;

use super::constants::{LMR_IDX_BASE, NULL_MOVE_BASE_REDUCTION};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchParams {
    pub null_min_depth: u32,
    pub null_reduction: u32,
    pub null_verification_depth: u32,
    pub iir_min_depth: u32,
    pub singular_margin: i32,
    pub rfp_margin: i32,
    /// Shallowest depth for reverse futility pruning (four directly below
    /// the root regardless).
    pub rfp_min_depth: u32,
    pub static_null_margin: i32,
    pub lmp_min_depth: u32,
    pub lmp_move_limit: usize,
    pub futility_margin: i32,
    pub lmr_min_depth: u32,
    pub lmr_min_move: usize,
    pub lmr_reduction: u32,
    pub delta_margin: i32,
}

impl SearchParams {
    /// Baseline (aggressive) search parameters
    fn baseline() -> Self {
        SearchParams {
            null_min_depth: 3,
            null_reduction: NULL_MOVE_BASE_REDUCTION,
            null_verification_depth: 8,
            iir_min_depth: 4,
            singular_margin: 50,
            rfp_margin: 70,
            rfp_min_depth: 1,
            static_null_margin: 100,
            lmp_min_depth: 2,
            lmp_move_limit: 8,
            futility_margin: 100,
            lmr_min_depth: 3,
            lmr_min_move: LMR_IDX_BASE,
            lmr_reduction: 1,
            delta_margin: 50,
        }
    }

    fn balanced() -> Self {
        Self {
            null_min_depth: 4,
            rfp_margin: 200,
            ..Self::baseline()
        }
    }

    /// Conservative search parameters (safer pruning thresholds)
    fn conservative() -> Self {
        let mut params = Self::baseline();
        params.null_min_depth = 4;
        params.iir_min_depth = 6;
        params.rfp_margin = 200;
        params.rfp_min_depth = 4;
        params.static_null_margin = 120;
        params.lmp_min_depth = 3;
        params.lmp_move_limit = 12;
        params.futility_margin = 170;
        params.lmr_min_depth = 4;
        params.lmr_min_move = 4;
        params.delta_margin = 60;
        params
    }
}

impl Default for SearchParams {
    fn default() -> Self {
        let style = env::var("SEARCH_STYLE")
            .unwrap_or_else(|_| String::new())
            .trim()
            .to_ascii_lowercase();
        // The baseline preset scored 66.9% at 5+0.05 and 62.6% at 10+0.1
        // against the conservative preset in 400-game color-paired matches.
        match style.as_str() {
            "conservative" => Self::conservative(),
            "balanced" => Self::balanced(),
            _ => Self::baseline(),
        }
    }
}

#[cfg(test)]
mod tests;
