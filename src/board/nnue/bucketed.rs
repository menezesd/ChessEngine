//! King-mirrored, bucketed network: `(768 x king buckets -> H) x 2 -> output buckets`.
//!
//! Each side sees the board from its own king: ranks flip for Black and files
//! flip when that king stands on files e-h. The king's square then selects one
//! set of input weights, and the piece count selects one output neuron.

use std::io::{Error, ErrorKind};

use super::{QA, QB, SCALE};
use crate::board::{Bitboard, Color, Piece};

pub(super) const BUCKETED_VERSION: u32 = 2;
/// Magic, version, hidden size, king buckets, output buckets and the king map.
const HEADER_BYTES: usize = 8 + 4 * 4 + KING_MAP_SIZE;
const KING_MAP_SIZE: usize = 32;
const FEATURES: usize = 768;
const MAX_HIDDEN: usize = 2048;
/// Keeps `activation * weight` inside i16.
const OUTPUT_WEIGHT_LIMIT: i16 = 127;
/// Block size for accumulator updates and network width alignment.
const SUM_LANES: usize = 64;

type Pieces = [[Bitboard; 6]; 2];

pub struct BucketedNetwork {
    hidden: usize,
    king_buckets: usize,
    output_buckets: usize,
    king_map: [u8; KING_MAP_SIZE],
    weights: Vec<i16>,
    bias: Vec<i16>,
    /// Per output bucket: side to move, then the other side.
    output: Vec<i16>,
    output_bias: Vec<i32>,
}

/// How one side orients the board: king bucket, and square XOR.
#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    bucket: usize,
    flip: usize,
}

#[derive(Clone, Copy)]
struct Feature {
    piece: Piece,
    color: Color,
    square: usize,
}

/// Piece changes made by the move leading to a ply.
#[derive(Clone, Copy)]
struct Delta {
    added: [Option<Feature>; 2],
    removed: [Option<Feature>; 2],
}

struct Entry {
    /// White's view, then Black's.
    lanes: Box<[i16]>,
    ready: [bool; 2],
    view: [View; 2],
    delta: Delta,
}

/// Last accumulator built for a view, updated by difference on a king move.
struct CachedView {
    lanes: Box<[i16]>,
    pieces: Pieces,
}

pub(in crate::board) struct BucketedStack {
    entries: Vec<Entry>,
    /// Indexed by side, mirror and king bucket.
    cache: Vec<CachedView>,
}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}

impl BucketedNetwork {
    pub(super) fn from_bytes(data: &[u8]) -> std::io::Result<Self> {
        if data.len() < HEADER_BYTES {
            return Err(invalid("truncated NNUE file header"));
        }
        let word = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let (hidden, king_buckets, output_buckets) = (word(12), word(16), word(20));
        if hidden == 0
            || hidden % SUM_LANES != 0
            || hidden > MAX_HIDDEN
            || !(1..=KING_MAP_SIZE).contains(&king_buckets)
            || !(1..=32).contains(&output_buckets)
        {
            return Err(invalid("NNUE architecture does not match engine"));
        }
        let king_map: [u8; KING_MAP_SIZE] = data[24..HEADER_BYTES].try_into().unwrap();
        if king_map.iter().any(|&b| usize::from(b) >= king_buckets) {
            return Err(invalid("NNUE king bucket out of range"));
        }
        let counts = [
            king_buckets * FEATURES * hidden,
            hidden,
            output_buckets * 2 * hidden,
        ];
        let shorts: usize = counts.iter().sum();
        if data.len() != HEADER_BYTES + shorts * 2 + output_buckets * 4 {
            return Err(invalid("headered NNUE file has incorrect size"));
        }
        let (body, tail) = data[HEADER_BYTES..].split_at(shorts * 2);
        let mut values = body.as_chunks().0.iter().map(|&b| i16::from_le_bytes(b));
        let [weights, bias, output] = counts.map(|n| values.by_ref().take(n).collect::<Vec<_>>());
        let output_bias = tail
            .as_chunks()
            .0
            .iter()
            .map(|&b| i32::from_le_bytes(b))
            .collect();
        let network = Self {
            hidden,
            king_buckets,
            output_buckets,
            king_map,
            weights,
            bias,
            output,
            output_bias,
        };
        if !network.fits_compact_inference() {
            return Err(invalid("NNUE weights exceed the inference range"));
        }
        Ok(network)
    }

    /// Bound every accumulator lane by the best piece on each square.
    fn fits_compact_inference(&self) -> bool {
        if self
            .output
            .iter()
            .any(|w| !(-OUTPUT_WEIGHT_LIMIT..=OUTPUT_WEIGHT_LIMIT).contains(w))
        {
            return false;
        }
        for bucket in 0..self.king_buckets {
            let mut high: Vec<i32> = self.bias.iter().map(|&b| i32::from(b)).collect();
            let mut low = high.clone();
            for square in 0..64 {
                let mut best = vec![0i16; self.hidden];
                let mut worst = best.clone();
                for kind in 0..12 {
                    let row = self.row(bucket, kind * 64 + square);
                    for ((best, worst), &w) in best.iter_mut().zip(&mut worst).zip(row) {
                        *best = (*best).max(w);
                        *worst = (*worst).min(w);
                    }
                }
                for (sum, w) in high.iter_mut().zip(best) {
                    *sum += i32::from(w);
                }
                for (sum, w) in low.iter_mut().zip(worst) {
                    *sum += i32::from(w);
                }
            }
            if high.iter().chain(&low).any(|&v| i16::try_from(v).is_err()) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn row(&self, bucket: usize, feature: usize) -> &[i16] {
        let start = (bucket * FEATURES + feature) * self.hidden;
        &self.weights[start..start + self.hidden]
    }

    #[inline]
    fn feature_row(&self, side: usize, view: View, f: Feature) -> &[i16] {
        let color = f.color.index() ^ side;
        self.row(
            view.bucket,
            color * 384 + f.piece.index() * 64 + (f.square ^ view.flip),
        )
    }

    fn view(&self, side: usize, king: usize) -> View {
        let own = king ^ (side * 56);
        let mirror = if own % 8 > 3 { 7 } else { 0 };
        let square = own ^ mirror;
        View {
            bucket: usize::from(self.king_map[square / 8 * 4 + square % 8]),
            flip: (side * 56) ^ mirror,
        }
    }

    fn views(&self, pieces: &Pieces) -> [View; 2] {
        [0, 1].map(|side| {
            let king = pieces[side][Piece::King.index()].0.trailing_zeros() as usize;
            self.view(side, king % 64)
        })
    }

    #[inline]
    fn output(&self, own: &[i16], other: &[i16], piece_count: u32) -> i32 {
        let bucket = ((piece_count.saturating_sub(2) as usize) * self.output_buckets / 31)
            .min(self.output_buckets - 1);
        let weights = &self.output[bucket * 2 * self.hidden..][..2 * self.hidden];
        let (own_weights, other_weights) = weights.split_at(self.hidden);
        let sum = activated_dot(own, own_weights) + activated_dot(other, other_weights);
        let value = sum + i64::from(self.output_bias[bucket]) * i64::from(QA);
        (value * i64::from(SCALE) / (i64::from(QA) * i64::from(QA) * i64::from(QB))) as i32
    }

    /// Evaluate a position from scratch, from the side to move's view.
    pub(in crate::board) fn evaluate_fresh(&self, pieces: &Pieces, white_to_move: bool) -> i32 {
        let views = self.views(pieces);
        let [white, black] = [0, 1].map(|side| {
            let mut lanes = self.bias.clone();
            for_each_piece(pieces, |f| {
                add(&mut lanes, self.feature_row(side, views[side], f));
            });
            lanes
        });
        let (own, other) = if white_to_move {
            (white, black)
        } else {
            (black, white)
        };
        self.output(&own, &other, piece_count(pieces))
    }
}

fn piece_count(pieces: &Pieces) -> u32 {
    pieces.iter().flatten().map(|b| b.0.count_ones()).sum()
}

fn for_each_piece(pieces: &Pieces, mut f: impl FnMut(Feature)) {
    for color in Color::BOTH {
        for piece in Piece::ALL {
            for square in pieces[color.index()][piece.index()].iter() {
                f(Feature {
                    piece,
                    color,
                    square: square.index(),
                });
            }
        }
    }
}

#[inline]
fn add(lanes: &mut [i16], row: &[i16]) {
    for (lane, &w) in lanes.iter_mut().zip(row) {
        *lane = lane.wrapping_add(w);
    }
}

#[inline]
fn sub(lanes: &mut [i16], row: &[i16]) {
    for (lane, &w) in lanes.iter_mut().zip(row) {
        *lane = lane.wrapping_sub(w);
    }
}

/// Combine rows lane by lane. Fixed-size blocks let the compiler vectorize
/// without bounds or overlap checks inside the loop.
#[inline]
fn combine<const N: usize>(out: &mut [i16], rows: [&[i16]; N], f: impl Fn([i16; N]) -> i16) {
    let rows = rows.map(|row| row.as_chunks::<SUM_LANES>().0);
    for (block, out) in out.as_chunks_mut::<SUM_LANES>().0.iter_mut().enumerate() {
        let rows = rows.map(|row| &row[block]);
        *out = std::array::from_fn(|lane| f(rows.map(|row| row[lane])));
    }
}

/// `sum(clamp(lane)^2 * weight)`, multiplying the weight first to stay in i16.
#[inline]
fn activated_dot(lanes: &[i16], weights: &[i16]) -> i64 {
    // Keep independent partial sums across blocks so the vectorized loop
    // only needs a horizontal reduction at the end. Each lane receives at
    // most 2048 / 32 terms of magnitude 255 * 255 * 127, which fits i32.
    const LANES: usize = 32;
    const _: () = assert!(SUM_LANES.is_multiple_of(LANES) && MAX_HIDDEN / LANES <= 64);
    let mut sums = [0i32; LANES];
    for (block, weights) in lanes
        .as_chunks::<LANES>()
        .0
        .iter()
        .zip(weights.as_chunks::<LANES>().0)
    {
        for i in 0..LANES {
            let v = block[i].clamp(0, QA as i16);
            sums[i] += i32::from(v.wrapping_mul(weights[i])) * i32::from(v);
        }
    }
    sums.into_iter().map(i64::from).sum()
}

impl BucketedStack {
    pub(in crate::board) fn new(network: &BucketedNetwork, slots: usize) -> Self {
        let view = View { bucket: 0, flip: 0 };
        let entries = (0..slots)
            .map(|_| Entry {
                lanes: vec![0; 2 * network.hidden].into(),
                ready: [false; 2],
                view: [view; 2],
                delta: Delta {
                    added: [None; 2],
                    removed: [None; 2],
                },
            })
            .collect();
        let cache = (0..4 * network.king_buckets)
            .map(|_| CachedView {
                lanes: network.bias.clone().into(),
                pieces: [[Bitboard(0); 6]; 2],
            })
            .collect();
        Self { entries, cache }
    }

    pub(in crate::board) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(in crate::board) fn matches(&self, network: &BucketedNetwork) -> bool {
        self.cache.len() == 4 * network.king_buckets
            && self
                .entries
                .first()
                .is_some_and(|e| e.lanes.len() == 2 * network.hidden)
    }

    /// Forget cached views, which belong to whichever network filled them.
    pub(in crate::board) fn reset_cache(&mut self, network: &BucketedNetwork) {
        for cached in &mut self.cache {
            cached.lanes.copy_from_slice(&network.bias);
            cached.pieces = [[Bitboard(0); 6]; 2];
        }
    }

    /// Start a line at `ply`; both views are rebuilt when first needed.
    pub(in crate::board) fn start(
        &mut self,
        network: &BucketedNetwork,
        ply: usize,
        pieces: &Pieces,
    ) {
        let views = network.views(pieces);
        for (side, view) in views.into_iter().enumerate() {
            self.refresh(network, ply, side, view, pieces);
        }
    }

    /// Record a null move.
    pub(in crate::board) fn pass(&mut self, ply: usize) {
        self.push(ply, [None; 2], [None; 2], None);
    }

    /// Record a move from `ply` to its child without computing anything yet.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::board) fn record(
        &mut self,
        network: &BucketedNetwork,
        ply: usize,
        color: Color,
        moved: (Piece, usize),
        placed: (Piece, usize),
        captured: Option<(Color, Piece, usize)>,
        rook: Option<(usize, usize)>,
    ) {
        let feature = |piece, color, square| {
            Some(Feature {
                piece,
                color,
                square,
            })
        };
        let added = [
            feature(placed.0, color, placed.1),
            rook.and_then(|(_, to)| feature(Piece::Rook, color, to)),
        ];
        let second = match (captured, rook) {
            (Some((color, piece, square)), _) => feature(piece, color, square),
            (None, Some((from, _))) => feature(Piece::Rook, color, from),
            (None, None) => None,
        };
        let king = (moved.0 == Piece::King)
            .then(|| (color.index(), network.view(color.index(), placed.1)));
        self.push(ply, added, [feature(moved.0, color, moved.1), second], king);
    }

    fn push(
        &mut self,
        ply: usize,
        added: [Option<Feature>; 2],
        removed: [Option<Feature>; 2],
        king: Option<(usize, View)>,
    ) {
        if ply + 1 >= self.entries.len() {
            return;
        }
        let mut view = self.entries[ply].view;
        if let Some((side, new)) = king {
            view[side] = new;
        }
        let child = &mut self.entries[ply + 1];
        child.view = view;
        child.ready = [false; 2];
        child.delta = Delta { added, removed };
    }

    /// Evaluate the position at `ply`, bringing its accumulator up to date.
    pub(in crate::board) fn evaluate(
        &mut self,
        network: &BucketedNetwork,
        ply: usize,
        pieces: &Pieces,
        piece_count: u32,
        white_to_move: bool,
    ) -> i32 {
        for side in 0..2 {
            if !self.entries[ply].ready[side] {
                self.catch_up(network, ply, side, pieces);
            }
        }
        let (white, black) = self.entries[ply].lanes.split_at(network.hidden);
        let (own, other) = if white_to_move {
            (white, black)
        } else {
            (black, white)
        };
        let score = network.output(own, other, piece_count);
        debug_assert_eq!(score, network.evaluate_fresh(pieces, white_to_move));
        score
    }

    fn catch_up(&mut self, network: &BucketedNetwork, ply: usize, side: usize, pieces: &Pieces) {
        let view = self.entries[ply].view[side];
        // Find an up-to-date ancestor with the same orientation.
        let mut base = ply;
        while base > 0 && !self.entries[base].ready[side] {
            base -= 1;
            if self.entries[base].view[side] != view {
                break;
            }
        }
        if !self.entries[base].ready[side] || self.entries[base].view[side] != view {
            self.refresh(network, ply, side, view, pieces);
            return;
        }
        let hidden = network.hidden;
        for at in base + 1..=ply {
            let (before, after) = self.entries.split_at_mut(at);
            let parent = &before[at - 1].lanes[side * hidden..][..hidden];
            let entry = &mut after[0];
            let row = |f: Feature| network.feature_row(side, view, f);
            let child = &mut entry.lanes[side * hidden..][..hidden];
            let Delta { added, removed } = entry.delta;
            match (added[0], removed[0], added[1], removed[1]) {
                (Some(a), Some(r), None, None) => {
                    let (a, r) = (row(a), row(r));
                    combine(child, [parent, a, r], |[p, a, r]| {
                        p.wrapping_add(a).wrapping_sub(r)
                    });
                }
                (Some(a), Some(r), None, Some(x)) => {
                    let (a, r, x) = (row(a), row(r), row(x));
                    combine(child, [parent, a, r, x], |[p, a, r, x]| {
                        p.wrapping_add(a).wrapping_sub(r).wrapping_sub(x)
                    });
                }
                _ => {
                    child.copy_from_slice(parent);
                    for f in added.into_iter().flatten() {
                        add(child, row(f));
                    }
                    for f in removed.into_iter().flatten() {
                        sub(child, row(f));
                    }
                }
            }
            entry.ready[side] = true;
        }
    }

    fn refresh(
        &mut self,
        network: &BucketedNetwork,
        ply: usize,
        side: usize,
        view: View,
        pieces: &Pieces,
    ) {
        let mirrored = usize::from(view.flip & 7 != 0);
        let cached = &mut self.cache[(side * 2 + mirrored) * network.king_buckets + view.bucket];
        for color in Color::BOTH {
            for piece in Piece::ALL {
                let new = pieces[color.index()][piece.index()].0;
                let old = cached.pieces[color.index()][piece.index()].0;
                for square in Bitboard(new & !old).iter() {
                    let f = Feature {
                        piece,
                        color,
                        square: square.index(),
                    };
                    add(&mut cached.lanes, network.feature_row(side, view, f));
                }
                for square in Bitboard(old & !new).iter() {
                    let f = Feature {
                        piece,
                        color,
                        square: square.index(),
                    };
                    sub(&mut cached.lanes, network.feature_row(side, view, f));
                }
            }
        }
        cached.pieces = *pieces;
        let entry = &mut self.entries[ply];
        entry.lanes[side * network.hidden..][..network.hidden].copy_from_slice(&cached.lanes);
        entry.view[side] = view;
        entry.ready[side] = true;
    }
}

#[cfg(test)]
pub(in crate::board) mod tests {
    use super::*;
    use crate::board::nnue::NnueNetwork;
    use crate::board::Board;
    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};

    pub(in crate::board) fn random_network(king_buckets: usize) -> Vec<u8> {
        const HIDDEN: usize = 64;
        const OUTPUTS: usize = 8;
        let mut rng = StdRng::seed_from_u64(7);
        let mut data = b"RNQNNUE\0".to_vec();
        for value in [BUCKETED_VERSION as usize, HIDDEN, king_buckets, OUTPUTS] {
            data.extend((value as u32).to_le_bytes());
        }
        data.extend((0..KING_MAP_SIZE).map(|square| (square * king_buckets / 32) as u8));
        for _ in 0..(king_buckets * FEATURES + 1) * HIDDEN {
            data.extend(rng.gen_range(-90i16..=90).to_le_bytes());
        }
        for _ in 0..OUTPUTS * 2 * HIDDEN {
            data.extend(rng.gen_range(-127i16..=127).to_le_bytes());
        }
        for _ in 0..OUTPUTS {
            data.extend(rng.gen_range(-9000i32..=9000).to_le_bytes());
        }
        data
    }

    #[test]
    fn activated_dot_matches_wide_arithmetic() {
        for w in [-127i16, 127] {
            assert_eq!(
                activated_dot(&[255; MAX_HIDDEN], &[w; MAX_HIDDEN]),
                MAX_HIDDEN as i64 * 255 * 255 * i64::from(w)
            );
        }
        let mut rng = StdRng::seed_from_u64(3);
        let lanes: Vec<i16> = (0..256).map(|_| rng.gen_range(-600..=600)).collect();
        for weights in [
            vec![127i16; 256],
            vec![-127; 256],
            (0..256).map(|_| rng.gen_range(-127..=127)).collect(),
        ] {
            let expected: i64 = lanes
                .iter()
                .zip(&weights)
                .map(|(&v, &w)| i64::from(v).clamp(0, 255).pow(2) * i64::from(w))
                .sum();
            assert_eq!(activated_dot(&lanes, &weights), expected);
        }
    }

    #[test]
    fn malformed_files_are_rejected() {
        let good = random_network(4);
        assert!(NnueNetwork::from_bytes(&good).is_ok());
        assert!(NnueNetwork::from_bytes(&good[..good.len() - 1]).is_err());
        assert!(NnueNetwork::from_bytes(&good[..30]).is_err());
        let mut bucket = good.clone();
        bucket[24] = 4;
        assert!(NnueNetwork::from_bytes(&bucket).is_err());
        let mut weight = good.clone();
        let at = HEADER_BYTES + (4 * FEATURES + 1) * 64 * 2;
        weight[at..at + 2].copy_from_slice(&128i16.to_le_bytes());
        assert!(NnueNetwork::from_bytes(&weight).is_err());
        let mut overflow = good;
        overflow[HEADER_BYTES..HEADER_BYTES + 2].copy_from_slice(&i16::MAX.to_le_bytes());
        assert!(NnueNetwork::from_bytes(&overflow).is_err());
    }

    #[test]
    fn color_and_file_mirrors_evaluate_alike() {
        let network = NnueNetwork::from_bytes(&random_network(4)).unwrap();
        let white = Board::from_fen("r4k2/1pp2p2/3b4/8/2P5/1N3Q2/PP3P2/2K4R w - - 0 1");
        for other in [
            "2k4r/pp3p2/1n3q2/2p5/8/3B4/1PP2P2/R4K2 b - - 0 1",
            "2k4r/2p2pp1/4b3/8/5P2/2Q3N1/2P3PP/R4K2 w - - 0 1",
        ] {
            let other = Board::from_fen(other);
            assert_eq!(white.evaluate_nnue(&network), other.evaluate_nnue(&network));
        }
    }
}
