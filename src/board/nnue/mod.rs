//! NNUE (Efficiently Updatable Neural Network) evaluation.
//!
//! Provides neural network based position evaluation with:
//! - Incremental accumulator updates for efficiency
//! - Vectorizable inference with exact accumulators
//! - `SCReLU` activation function
//!
//! Architecture: king-mirrored (768 -> 256) x 2 perspectives -> 8 output
//! buckets (`bucketed`). Flat (768 -> 256) x 2 -> 1 files still load (`network`).

pub mod bucketed;
pub mod network;
pub mod simd;

pub use network::{NnueAccumulator, NnueNetwork, HIDDEN_SIZE};

/// Weight quantization factor for feature weights
pub const QA: i32 = 255;

/// Output weight quantization factor
pub const QB: i32 = 64;

/// Evaluation scale factor
pub const SCALE: i32 = 400;
