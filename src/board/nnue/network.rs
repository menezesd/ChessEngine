//! NNUE network structure and evaluation.
//!
//! Implements a 768 -> 256 -> 1 architecture with:
//! - Dual perspective accumulators (white/black view)
//! - Incremental updates for efficiency
//! - `SCReLU` activation

use super::simd;
use super::{QA, QB, SCALE};
use std::fs::File;
use std::io::{Error, ErrorKind, Read};
use std::path::Path;

const VERTICAL_FLIP_MASK: usize = 0b11_1000;
const BLACK_PERSPECTIVE: usize = 1;
const NETWORK_MAGIC: &[u8; 8] = b"RNQNNUE\0";
const NETWORK_VERSION: u32 = 1;

/// Base input feature size: 64 squares x 6 piece types x 2 colors.
pub const BASE_INPUT_SIZE: usize = 64 * 6 * 2;
pub const INPUT_SIZE: usize = BASE_INPUT_SIZE;

const NON_KING_PIECE_TYPES: usize = 5;
const COLOR_COUNT: usize = 2;
const SQUARE_COUNT: usize = 64;

const NON_KING_PIECE_SQUARE_FEATURES: usize = COLOR_COUNT * NON_KING_PIECE_TYPES * SQUARE_COUNT;
pub const NNUE_HANGING_OFFSET: usize = BASE_INPUT_SIZE;
pub const NNUE_PAWN_ATTACKED_OFFSET: usize = NNUE_HANGING_OFFSET + NON_KING_PIECE_SQUARE_FEATURES;
pub const NNUE_IN_CHECK_OFFSET: usize = NNUE_PAWN_ATTACKED_OFFSET + NON_KING_PIECE_SQUARE_FEATURES;
const IN_CHECK_FEATURES: usize = COLOR_COUNT;
pub const NNUE_KING_PRESSURE_OFFSET: usize = NNUE_IN_CHECK_OFFSET + IN_CHECK_FEATURES;
const KING_PRESSURE_BUCKETS: usize = 8;
const KING_PRESSURE_PIECE_TYPES: usize = 4;
const KING_PRESSURE_FEATURES: usize =
    COLOR_COUNT * KING_PRESSURE_PIECE_TYPES * KING_PRESSURE_BUCKETS;
pub const NNUE_PINNED_OFFSET: usize = NNUE_KING_PRESSURE_OFFSET + KING_PRESSURE_FEATURES;
pub const NNUE_MOBILITY_OFFSET: usize = NNUE_PINNED_OFFSET + NON_KING_PIECE_SQUARE_FEATURES;
const MOBILITY_BUCKETS: usize = 8;
const MOBILITY_PIECE_TYPES: usize = 4;
const MOBILITY_FEATURES: usize = COLOR_COUNT * MOBILITY_PIECE_TYPES * MOBILITY_BUCKETS;
pub const TACTICAL_INPUT_SIZE: usize = NNUE_MOBILITY_OFFSET + MOBILITY_FEATURES;

/// Hidden layer size (must match trained network)
pub const HIDDEN_SIZE: usize = 256;
const HEADER_BYTES: usize = NETWORK_MAGIC.len() + 4 + 4 + 4;

const fn raw_network_bytes(input_size: usize) -> usize {
    input_size * HIDDEN_SIZE * 2 + HIDDEN_SIZE * 2 + HIDDEN_SIZE * 2 + HIDDEN_SIZE * 2 + 2
}

/// NNUE accumulator storing hidden layer activations for both perspectives
#[derive(Clone)]
pub struct NnueAccumulator {
    /// White's perspective accumulator
    pub white: [i32; HIDDEN_SIZE],
    /// Black's perspective accumulator
    pub black: [i32; HIDDEN_SIZE],
}

impl Default for NnueAccumulator {
    fn default() -> Self {
        Self {
            white: [0; HIDDEN_SIZE],
            black: [0; HIDDEN_SIZE],
        }
    }
}

impl NnueAccumulator {
    /// Create a new accumulator initialized with biases
    #[must_use]
    pub fn new(biases: &[i16; HIDDEN_SIZE]) -> Self {
        Self {
            white: biases.map(i32::from),
            black: biases.map(i32::from),
        }
    }

    /// Refresh accumulator from scratch given active features
    pub fn refresh(
        &mut self,
        white_features: &[usize],
        black_features: &[usize],
        network: &NnueNetwork,
    ) {
        // Start with biases
        self.white = network.feature_bias.map(i32::from);
        self.black = network.feature_bias.map(i32::from);

        // Add active feature weights
        for &feat in white_features {
            simd::add_weights(&mut self.white, &network.feature_weights[feat]);
        }
        for &feat in black_features {
            simd::add_weights(&mut self.black, &network.feature_weights[feat]);
        }
    }

    /// Add a feature (piece placed on square)
    #[inline]
    pub fn add_feature(&mut self, white_feat: usize, black_feat: usize, network: &NnueNetwork) {
        simd::add_weights(&mut self.white, &network.feature_weights[white_feat]);
        simd::add_weights(&mut self.black, &network.feature_weights[black_feat]);
    }

    /// Remove a feature (piece removed from square)
    #[inline]
    pub fn sub_feature(&mut self, white_feat: usize, black_feat: usize, network: &NnueNetwork) {
        simd::sub_weights(&mut self.white, &network.feature_weights[white_feat]);
        simd::sub_weights(&mut self.black, &network.feature_weights[black_feat]);
    }

    pub(in crate::board) fn update_from_parent(
        &mut self,
        parent: &Self,
        from: (usize, usize),
        to: (usize, usize),
        captured: Option<(usize, usize)>,
        network: &NnueNetwork,
    ) {
        let weights = &network.feature_weights;
        simd::move_weights(
            &parent.white,
            &mut self.white,
            &weights[to.0],
            &weights[from.0],
            captured.map(|(white, _)| &weights[white]),
        );
        simd::move_weights(
            &parent.black,
            &mut self.black,
            &weights[to.1],
            &weights[from.1],
            captured.map(|(_, black)| &weights[black]),
        );
    }
}

#[derive(Clone)]
pub(in crate::board) struct CompactAccumulator {
    white: [i16; HIDDEN_SIZE],
    black: [i16; HIDDEN_SIZE],
}

impl CompactAccumulator {
    pub(in crate::board) fn from_wide(wide: &NnueAccumulator) -> Self {
        let narrow = |value| {
            debug_assert!(i16::try_from(value).is_ok());
            value as i16
        };
        Self {
            white: wide.white.map(narrow),
            black: wide.black.map(narrow),
        }
    }

    pub(in crate::board) fn update_from_parent(
        &mut self,
        parent: &Self,
        from: (usize, usize),
        to: (usize, usize),
        captured: Option<(usize, usize)>,
        network: &NnueNetwork,
    ) {
        let weights = &network.feature_weights;
        simd::move_compact_weights(
            &parent.white,
            &mut self.white,
            &weights[to.0],
            &weights[from.0],
            captured.map(|(white, _)| &weights[white]),
        );
        simd::move_compact_weights(
            &parent.black,
            &mut self.black,
            &weights[to.1],
            &weights[from.1],
            captured.map(|(_, black)| &weights[black]),
        );
    }

    pub(in crate::board) fn relocate_feature(
        &mut self,
        from: (usize, usize),
        to: (usize, usize),
        network: &NnueNetwork,
    ) {
        let weights = &network.feature_weights;
        for (acc, from, to) in [
            (&mut self.white, from.0, to.0),
            (&mut self.black, from.1, to.1),
        ] {
            for (index, lane) in acc.iter_mut().enumerate() {
                *lane = lane
                    .wrapping_add(weights[to][index])
                    .wrapping_sub(weights[from][index]);
            }
        }
    }

    #[cfg(all(test, feature = "embedded_nnue"))]
    pub(in crate::board) fn matches_wide(&self, wide: &NnueAccumulator) -> bool {
        self.white.map(i32::from) == wide.white && self.black.map(i32::from) == wide.black
    }
}

/// NNUE network weights
pub struct NnueNetwork {
    /// Number of input features this network was trained with.
    pub input_size: usize,
    /// Feature transformer weights `[INPUT_SIZE][HIDDEN_SIZE]`
    pub feature_weights: Vec<[i16; HIDDEN_SIZE]>,
    /// Feature transformer biases `[HIDDEN_SIZE]`
    pub feature_bias: [i16; HIDDEN_SIZE],
    /// Output weights for the side-to-move accumulator `[HIDDEN_SIZE]`.
    /// The historical field name is retained for the on-disk layout.
    pub output_weights_white: [i16; HIDDEN_SIZE],
    /// Output weights for the opponent accumulator `[HIDDEN_SIZE]`.
    pub output_weights_black: [i16; HIDDEN_SIZE],
    /// Output bias
    pub output_bias: i16,
}

impl NnueNetwork {
    /// Load network from a .nnue file
    pub fn load<P: AsRef<Path>>(path: P) -> std::io::Result<Self> {
        let mut file = File::open(path)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        Self::from_bytes(&data)
    }

    fn parse_payload(data: &[u8]) -> std::io::Result<(&[u8], usize)> {
        if data.starts_with(NETWORK_MAGIC) {
            // The magic alone does not guarantee a complete header; a
            // truncated file must fail cleanly, not panic on slicing.
            if data.len() < HEADER_BYTES {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "truncated NNUE file header",
                ));
            }
            let version = u32::from_le_bytes(data[8..12].try_into().unwrap());
            let input_size = u32::from_le_bytes(data[12..16].try_into().unwrap());
            let hidden_size = u32::from_le_bytes(data[16..20].try_into().unwrap());
            if version != NETWORK_VERSION {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "unsupported NNUE file version",
                ));
            }
            let input_size = input_size as usize;
            if !matches!(input_size, BASE_INPUT_SIZE | TACTICAL_INPUT_SIZE)
                || hidden_size as usize != HIDDEN_SIZE
            {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "NNUE architecture does not match engine",
                ));
            }
            if data.len() != HEADER_BYTES + raw_network_bytes(input_size) {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "headered NNUE file has incorrect size",
                ));
            }

            return Ok((&data[HEADER_BYTES..], input_size));
        }

        if data.len() == raw_network_bytes(BASE_INPUT_SIZE) {
            Ok((data, BASE_INPUT_SIZE))
        } else {
            Err(Error::new(
                ErrorKind::InvalidData,
                "raw NNUE file has incorrect size",
            ))
        }
    }

    /// Load network from raw or headered bytes.
    pub fn from_bytes(data: &[u8]) -> std::io::Result<Self> {
        fn read_i16(data: &[u8], offset: &mut usize) -> i16 {
            let value = i16::from_le_bytes(data[*offset..*offset + 2].try_into().unwrap());
            *offset += 2;
            value
        }

        let (payload, input_size) = Self::parse_payload(data)?;
        let mut offset = 0;

        // Read feature weights
        let mut feature_weights = vec![[0i16; HIDDEN_SIZE]; input_size];
        for row in feature_weights.iter_mut().take(input_size) {
            for weight in row.iter_mut().take(HIDDEN_SIZE) {
                *weight = read_i16(payload, &mut offset);
            }
        }

        // Read feature biases
        let mut feature_bias = [0i16; HIDDEN_SIZE];
        for elem in &mut feature_bias {
            *elem = read_i16(payload, &mut offset);
        }

        // Read output weights (white perspective)
        let mut output_weights_white = [0i16; HIDDEN_SIZE];
        for elem in &mut output_weights_white {
            *elem = read_i16(payload, &mut offset);
        }

        // Read output weights (black perspective)
        let mut output_weights_black = [0i16; HIDDEN_SIZE];
        for elem in &mut output_weights_black {
            *elem = read_i16(payload, &mut offset);
        }

        // Read output bias
        let output_bias = read_i16(payload, &mut offset);

        Ok(Self {
            input_size,
            feature_weights,
            feature_bias,
            output_weights_white,
            output_weights_black,
            output_bias,
        })
    }

    #[inline]
    #[must_use]
    pub fn supports_tactical_features(&self) -> bool {
        self.input_size >= TACTICAL_INPUT_SIZE
    }

    pub(in crate::board) fn output_fits_i32(&self) -> bool {
        // The absolute sum bounds every partial reduction, even when
        // activations and weights vary between lanes.
        const MAX_WEIGHT_SUM: i32 = i32::MAX / (QA * QA);
        [&self.output_weights_white, &self.output_weights_black]
            .into_iter()
            .all(|weights| {
                weights
                    .iter()
                    .map(|&weight| i32::from(weight).abs())
                    .sum::<i32>()
                    <= MAX_WEIGHT_SUM
            })
    }

    /// Evaluate position given accumulator and side to move
    /// Returns evaluation in centipawns from side-to-move perspective
    #[inline]
    #[must_use]
    pub fn evaluate(&self, acc: &NnueAccumulator, white_to_move: bool) -> i32 {
        self.evaluate_with_bounded_output(acc, white_to_move, false)
    }

    /// Search derives the bound once from the immutable weights it uses.
    #[inline]
    pub(in crate::board) fn evaluate_with_bounded_output(
        &self,
        acc: &NnueAccumulator,
        white_to_move: bool,
        output_fits_i32: bool,
    ) -> i32 {
        let (us_acc, them_acc) = if white_to_move {
            (&acc.white, &acc.black)
        } else {
            (&acc.black, &acc.white)
        };

        // Swapping the weights too would cancel the side-to-move selection.
        let (us_output, them_output) = if output_fits_i32 {
            (
                i64::from(simd::screlu_dot_i32(us_acc, &self.output_weights_white)),
                i64::from(simd::screlu_dot_i32(them_acc, &self.output_weights_black)),
            )
        } else {
            (
                simd::screlu_dot(us_acc, &self.output_weights_white),
                simd::screlu_dot(them_acc, &self.output_weights_black),
            )
        };

        self.scale_output(us_output, them_output)
    }

    #[inline]
    pub(in crate::board) fn evaluate_compact(
        &self,
        acc: &CompactAccumulator,
        white_to_move: bool,
    ) -> i32 {
        let (us, them) = if white_to_move {
            (&acc.white, &acc.black)
        } else {
            (&acc.black, &acc.white)
        };
        self.scale_output(
            i64::from(simd::screlu_dot_compact(us, &self.output_weights_white)),
            i64::from(simd::screlu_dot_compact(them, &self.output_weights_black)),
        )
    }

    #[inline]
    fn scale_output(&self, us_output: i64, them_output: i64) -> i32 {
        let output = us_output + them_output + i64::from(self.output_bias) * QA as i64;

        // Scale to centipawns
        (output * SCALE as i64 / (QA as i64 * QA as i64 * QB as i64)) as i32
    }
}

/// Compute feature index for a piece at a square from a perspective
#[inline]
#[must_use]
pub fn feature_index(
    piece_type: usize,
    piece_color: usize,
    square: usize,
    perspective: usize,
) -> usize {
    let (oriented_sq, oriented_color) = orient_piece_square(piece_color, square, perspective);
    oriented_color * 384 + piece_type * 64 + oriented_sq
}

#[inline]
fn orient_piece_square(piece_color: usize, square: usize, perspective: usize) -> (usize, usize) {
    if perspective == BLACK_PERSPECTIVE {
        // Black's perspective - flip board vertically
        (square ^ VERTICAL_FLIP_MASK, 1 - piece_color)
    } else {
        // White's perspective
        (square, piece_color)
    }
}

#[inline]
#[must_use]
pub fn tactical_piece_square_feature_index(
    offset: usize,
    piece_type: usize,
    piece_color: usize,
    square: usize,
    perspective: usize,
) -> usize {
    debug_assert!(piece_type < NON_KING_PIECE_TYPES);
    let (oriented_sq, oriented_color) = orient_piece_square(piece_color, square, perspective);
    offset
        + oriented_color * NON_KING_PIECE_TYPES * SQUARE_COUNT
        + piece_type * SQUARE_COUNT
        + oriented_sq
}

#[inline]
#[must_use]
pub fn in_check_feature_index(checked_color: usize, perspective: usize) -> usize {
    let oriented_color = if perspective == BLACK_PERSPECTIVE {
        1 - checked_color
    } else {
        checked_color
    };
    NNUE_IN_CHECK_OFFSET + oriented_color
}

#[inline]
#[must_use]
pub fn king_pressure_feature_index(
    attacked_color: usize,
    attacker_piece_idx: usize,
    bucket: usize,
    perspective: usize,
) -> usize {
    debug_assert!((1..=4).contains(&attacker_piece_idx));
    let oriented_color = if perspective == BLACK_PERSPECTIVE {
        1 - attacked_color
    } else {
        attacked_color
    };
    let piece_slot = attacker_piece_idx - 1;
    NNUE_KING_PRESSURE_OFFSET
        + oriented_color * KING_PRESSURE_PIECE_TYPES * KING_PRESSURE_BUCKETS
        + piece_slot * KING_PRESSURE_BUCKETS
        + bucket.min(KING_PRESSURE_BUCKETS - 1)
}

#[inline]
#[must_use]
pub fn mobility_feature_index(
    piece_color: usize,
    piece_idx: usize,
    bucket: usize,
    perspective: usize,
) -> usize {
    debug_assert!((1..=4).contains(&piece_idx));
    let oriented_color = if perspective == BLACK_PERSPECTIVE {
        1 - piece_color
    } else {
        piece_color
    };
    let piece_slot = piece_idx - 1;
    NNUE_MOBILITY_OFFSET
        + oriented_color * MOBILITY_PIECE_TYPES * MOBILITY_BUCKETS
        + piece_slot * MOBILITY_BUCKETS
        + bucket.min(MOBILITY_BUCKETS - 1)
}

/// Embedded default network (compiled into the binary)
#[cfg(feature = "embedded_nnue")]
pub static EMBEDDED_NETWORK: &[u8] = include_bytes!("nets/default.nnue");

#[cfg(feature = "embedded_nnue")]
static EMBEDDED_SHARED: std::sync::OnceLock<std::sync::Arc<NnueNetwork>> =
    std::sync::OnceLock::new();

#[cfg(feature = "embedded_nnue")]
impl NnueNetwork {
    /// Load network from embedded bytes
    #[must_use]
    pub fn from_embedded() -> Self {
        Self::from_bytes(EMBEDDED_NETWORK).expect("Embedded NNUE is invalid")
    }

    pub(crate) fn shared_embedded() -> std::sync::Arc<Self> {
        let network = EMBEDDED_SHARED.get_or_init(|| std::sync::Arc::new(Self::from_embedded()));
        std::sync::Arc::clone(network)
    }

    pub(in crate::board) fn supports_compact_accumulator(&self) -> bool {
        static EMBEDDED_FITS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        EMBEDDED_SHARED.get().is_some_and(|network| {
            std::ptr::eq(self, network.as_ref())
                && *EMBEDDED_FITS.get_or_init(|| self.compact_weights_fit())
        })
    }

    fn compact_weights_fit(&self) -> bool {
        if self.input_size != BASE_INPUT_SIZE || !self.output_fits_i32() {
            return false;
        }
        let mut min = self.feature_bias.map(i32::from);
        let mut max = min;
        // Each piece-square feature can be active at most once per
        // perspective. Include every row to bound all subsets, even those
        // that cannot occur on a legal board.
        for weights in &self.feature_weights {
            for (hidden, &weight) in weights.iter().enumerate() {
                min[hidden] += i32::from(weight.min(0));
                max[hidden] += i32::from(weight.max(0));
            }
        }
        min.into_iter()
            .chain(max)
            .all(|sum| i16::try_from(sum).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::{feature_index, raw_network_bytes, HIDDEN_SIZE, INPUT_SIZE, NETWORK_MAGIC};
    use super::{NnueNetwork, NETWORK_VERSION};
    use super::{BASE_INPUT_SIZE, TACTICAL_INPUT_SIZE};

    #[test]
    fn input_size_matches_feature_layout() {
        assert_eq!(INPUT_SIZE, 64 * 6 * 2);
    }

    #[test]
    fn output_weights_follow_us_and_them_when_black_moves() {
        let data = vec![0; raw_network_bytes(BASE_INPUT_SIZE)];
        let mut network = NnueNetwork::from_bytes(&data).unwrap();
        network.output_weights_white[0] = crate::board::nnue::QB as i16;
        network.output_weights_black[0] = -crate::board::nnue::QB as i16;
        let mut acc = super::NnueAccumulator::default();
        acc.white[0] = crate::board::nnue::QA;

        assert_eq!(network.evaluate(&acc, true), crate::board::nnue::SCALE);
        assert_eq!(network.evaluate(&acc, false), -crate::board::nnue::SCALE);
    }

    #[test]
    fn bounded_output_matches_wide_output_at_the_weight_limit() {
        use crate::board::nnue::QA;

        let data = vec![0; raw_network_bytes(BASE_INPUT_SIZE)];
        let mut network = NnueNetwork::from_bytes(&data).unwrap();
        let limit = i32::MAX / (QA * QA);
        network.output_weights_white[0] = i16::MAX;
        network.output_weights_white[1] = (limit - i32::from(i16::MAX)) as i16;
        network.output_weights_black[0] = i16::MIN;
        network.output_weights_black[1] = 1;
        let acc = super::NnueAccumulator {
            white: [QA; HIDDEN_SIZE],
            black: [QA / 2; HIDDEN_SIZE],
        };

        assert!(network.output_fits_i32());
        for white in [true, false] {
            assert_eq!(
                network.evaluate_with_bounded_output(&acc, white, true),
                network.evaluate(&acc, white),
            );
        }

        network.output_weights_white[1] += 1;
        assert!(!network.output_fits_i32());
    }

    #[test]
    fn accumulator_sums_do_not_depend_on_feature_order() {
        let data = vec![0; raw_network_bytes(BASE_INPUT_SIZE)];
        let mut network = NnueNetwork::from_bytes(&data).unwrap();
        for (feature, weight) in [32000, 32000, -32000, -31900].into_iter().enumerate() {
            network.feature_weights[feature][0] = weight;
        }
        let mut accumulator = super::NnueAccumulator::default();
        accumulator.refresh(&[0, 1, 2, 3], &[0, 2, 1, 3], &network);

        assert_eq!(accumulator.white[0], 100);
        assert_eq!(accumulator.black[0], 100);
        accumulator.sub_feature(3, 3, &network);
        accumulator.add_feature(3, 3, &network);
        assert_eq!(accumulator.white[0], 100);
        assert_eq!(accumulator.black[0], 100);
    }

    #[test]
    fn feature_index_uses_white_perspective_layout() {
        assert_eq!(feature_index(2, 1, 10, 0), 384 + 2 * 64 + 10);
    }

    #[test]
    fn feature_index_flips_square_and_color_for_black_perspective() {
        assert_eq!(feature_index(2, 1, 10, 1), 2 * 64 + (0b00_1010 ^ 0b11_1000));
    }

    #[test]
    fn exact_raw_network_size_loads_for_legacy_files() {
        let data = vec![0; raw_network_bytes(BASE_INPUT_SIZE)];
        assert!(NnueNetwork::from_bytes(&data).is_ok());
    }

    #[test]
    fn oversized_raw_network_is_rejected() {
        let data = vec![0; raw_network_bytes(BASE_INPUT_SIZE) + 2];
        assert!(NnueNetwork::from_bytes(&data).is_err());
    }

    #[test]
    fn truncated_headered_network_errors_instead_of_panicking() {
        assert!(NnueNetwork::from_bytes(NETWORK_MAGIC).is_err());

        let mut data = NETWORK_MAGIC.to_vec();
        data.extend_from_slice(&[0, 0, 0]);
        assert!(NnueNetwork::from_bytes(&data).is_err());
    }

    #[test]
    fn headered_network_rejects_wrong_architecture() {
        for input_size in [INPUT_SIZE - 1, INPUT_SIZE + 1, TACTICAL_INPUT_SIZE + 1] {
            let mut data = Vec::new();
            data.extend_from_slice(NETWORK_MAGIC);
            data.extend_from_slice(&NETWORK_VERSION.to_le_bytes());
            data.extend_from_slice(&(input_size as u32).to_le_bytes());
            data.extend_from_slice(&(HIDDEN_SIZE as u32).to_le_bytes());
            data.resize(data.len() + raw_network_bytes(input_size), 0);

            assert!(
                NnueNetwork::from_bytes(&data).is_err(),
                "accepted unknown layout: {input_size}"
            );
        }
    }

    #[test]
    fn headered_tactical_network_loads() {
        let mut data = Vec::new();
        data.extend_from_slice(NETWORK_MAGIC);
        data.extend_from_slice(&NETWORK_VERSION.to_le_bytes());
        data.extend_from_slice(&(TACTICAL_INPUT_SIZE as u32).to_le_bytes());
        data.extend_from_slice(&(HIDDEN_SIZE as u32).to_le_bytes());
        data.resize(data.len() + raw_network_bytes(TACTICAL_INPUT_SIZE), 0);

        let network = NnueNetwork::from_bytes(&data).expect("tactical net should load");
        assert_eq!(network.input_size, TACTICAL_INPUT_SIZE);
        assert!(network.supports_tactical_features());
    }
}
