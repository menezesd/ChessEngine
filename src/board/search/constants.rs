//! Search constants and parameters.
//!
//! Contains all tuned constants used by the alpha-beta search.

// ============================================================================
// SEARCH LIMITS
// ============================================================================

/// Maximum quiescence search depth to prevent explosion
/// Higher values find more tactics but increase nodes searched
pub const MAX_QSEARCH_DEPTH: i32 = 12;
/// Extra plies at the quiescence horizon for positions in check.
pub const QSEARCH_CHECK_EXTENSION: i32 = 2;

/// Default full-width search depth when no explicit depth is supplied.
pub const DEFAULT_MAX_DEPTH: u32 = 64;

/// Stack space for recursive searches and their move lists.
pub(crate) const SEARCH_THREAD_STACK_SIZE: usize = 32 * 1024 * 1024;

/// Scores with absolute value >= this are considered checkmate scores
pub const MATE_THRESHOLD: i32 = 28000;

/// Maximum score bound for alpha-beta window
pub const SCORE_INFINITE: i32 = 30000;

/// Maximum static evaluation, including learned corrections. Mate scores
/// are reserved for positions whose terminal result was established by search.
pub const SCORE_SAFE_MAX: i32 = MATE_THRESHOLD - 1;

/// Threshold for considering a score "near mate" (skip certain pruning)
pub const SCORE_NEAR_MATE: i32 = 20000;

// ============================================================================
// MOVE ORDERING PRIORITIES
// ============================================================================
// Higher scores = tried earlier. Ordered: TT > captures > killers > counter > quiet

/// Hash move (from transposition table) - highest priority
pub const TT_MOVE_SCORE: i32 = 1 << 20;

/// Base score for captures (added to MVV-LVA to ensure captures > killers)
pub const CAPTURE_BASE_SCORE: i32 = 100000;

/// First killer move (quiet that caused beta cutoff at same ply)
pub const KILLER1_SCORE: i32 = 20000;

/// Second killer move (replaced killer)
pub const KILLER2_SCORE: i32 = 10000;

/// Third killer move
pub const KILLER3_SCORE: i32 = 7500;

/// Counter move (quiet that refuted opponent's previous move)
pub const COUNTER_SCORE: i32 = 5000;

/// Quiet-move history per ply of late-move reduction adjustment.
pub const LMR_HISTORY_DIVISOR: i32 = 6000;

// ========================================================================
// REDUCTIONS
// ========================================================================

/// Default null-move reduction increment.
pub const NULL_MOVE_BASE_REDUCTION: u32 = 2;

/// Moves searched at full depth before late-move reductions start
/// (one more in PV nodes).
pub const LMR_IDX_BASE: usize = 1;

/// LMR reduction table dimensions (depth x move index buckets)
pub const LMR_TABLE_MAX_DEPTH: usize = 32;
pub const LMR_TABLE_MAX_IDX: usize = 256;

// ============================================================================
// EXTENSIONS
// ============================================================================

/// Pre-promotion rank for white pawns (0-indexed: rank 7 = index 6)
pub const PAWN_EXTENSION_RANK_WHITE: usize = 6;

/// Pre-promotion rank for black pawns (0-indexed: rank 2 = index 1)
pub const PAWN_EXTENSION_RANK_BLACK: usize = 1;

// No pruning margins are currently used.

#[cfg(test)]
#[allow(clippy::assertions_on_constants)]
mod tests;
