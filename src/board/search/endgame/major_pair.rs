//! Build-time solver for a rook or queen versus another non-pawn piece.
//! The distance is measured in plies to a winning capture or checkmate.
use super::indexing::{
    major_index, on_diagonal, MajorPairPosition as Position, CONVERSION_MATE_IN_ONE,
    MAJOR_PAIR_POSITION_COUNT as STATES, NO_WIN,
};
use super::{bishop_attacks, bit, knight_attacks, rook_attacks, squares, KING_PAIRS};
use std::collections::VecDeque;

const OTHER: usize = 0;
const MAJOR: usize = 1;
const MAX_REPLIES: usize = 35;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Piece {
    Knight,
    Bishop,
    Rook,
    Queen,
}

impl Position {
    fn from_index<const SAME_MATERIAL: bool>(state: usize) -> Self {
        let index = if SAME_MATERIAL { state * 2 + 1 } else { state };
        Self {
            kings: KING_PAIRS[index >> 13],
            pieces: [(index >> 1) & 63, (index >> 7) & 63],
            turn: index & 1,
        }
    }

    fn solver_index<const SAME_MATERIAL: bool>(self) -> usize {
        if SAME_MATERIAL {
            self.same_material_index()
        } else {
            self.index()
        }
    }

    fn side_has_reflection(self, side: usize) -> bool {
        let (king, piece) = (self.kings[side], self.pieces[side]);
        (on_diagonal(king) && on_diagonal(piece))
            || (on_diagonal(king ^ 7) && on_diagonal(piece ^ 7))
    }

    fn occupancy(self) -> u64 {
        bit(self.kings[0]) | bit(self.kings[1]) | bit(self.pieces[0]) | bit(self.pieces[1])
    }

    fn relocate(&mut self, side: usize, king: bool, target: usize) -> usize {
        let square = if king {
            &mut self.kings[side]
        } else {
            &mut self.pieces[side]
        };
        std::mem::replace(square, target)
    }
}

struct Attacks<'a> {
    king: &'a [u64; 64],
    opponent: Piece,
    major: Piece,
    knight: [u64; 64],
}

impl<'a> Attacks<'a> {
    fn new(king: &'a [u64; 64], opponent: Piece, major: Piece) -> Self {
        Self {
            king,
            opponent,
            major,
            knight: std::array::from_fn(knight_attacks),
        }
    }

    fn piece(&self, side: usize, square: usize, occupancy: u64) -> u64 {
        match if side == MAJOR {
            self.major
        } else {
            self.opponent
        } {
            Piece::Knight => self.knight[square],
            Piece::Bishop => bishop_attacks(square, occupancy),
            Piece::Rook => rook_attacks(square, occupancy),
            Piece::Queen => rook_attacks(square, occupancy) | bishop_attacks(square, occupancy),
        }
    }

    fn checked(&self, pos: Position, side: usize, occupancy: u64) -> bool {
        let king = pos.kings[side];
        let enemy = side ^ 1;
        self.king[king] & bit(pos.kings[enemy]) != 0
            || self.piece(enemy, king, occupancy) & bit(pos.pieces[enemy]) != 0
    }
}

/// The capture leaves the losing side with a bare king. Its reply can
/// still draw by stalemate or by taking the rook.
fn winning_capture(child: Position, pieces: &Attacks<'_>, rook: &[u8], queen: &[u8]) -> bool {
    let mover = child.turn ^ 1;
    let piece = if mover == OTHER {
        pieces.opponent
    } else {
        pieces.major
    };
    let distances = match piece {
        Piece::Rook => rook,
        Piece::Queen => queen,
        _ => return false,
    };
    let index = major_index(
        child.kings[mover],
        child.kings[child.turn],
        child.pieces[mover],
        false,
    );
    distances[index] != NO_WIN
}

// Zero means unresolved or drawn. For decisive positions the sign gives
// the side-to-move result and the magnitude is one plus the distance.
// Mate in one has its own value in the exported table.
pub(super) fn solve(
    king_attacks: &[u64; 64],
    rook_distances: &[u8],
    queen_distances: &[u8],
    opponent: Piece,
    major: Piece,
) -> Vec<i8> {
    let attacks = Attacks::new(king_attacks, opponent, major);
    if opponent == major {
        solve_positions::<true>(&attacks, rook_distances, queen_distances)
    } else {
        solve_positions::<false>(&attacks, rook_distances, queen_distances)
    }
}

fn solve_positions<const SAME_MATERIAL: bool>(
    attacks: &Attacks<'_>,
    rook_distances: &[u8],
    queen_distances: &[u8],
) -> Vec<i8> {
    let states = if SAME_MATERIAL { STATES / 2 } else { STATES };
    let mut distance = vec![0i8; states];
    let mut outdegree = vec![0u8; states];
    let mut queue = VecDeque::new();
    let mut capture_wins = Vec::new();
    for state in 0..states {
        let pos = Position::from_index::<SAME_MATERIAL>(state);
        let occupied = pos.occupancy();
        let mover = pos.turn;
        let other = mover ^ 1;
        if occupied.count_ones() != 4
            || pos.solver_index::<SAME_MATERIAL>() != state
            || attacks.checked(pos, other, occupied)
        {
            continue;
        }

        // Only a reflection fixing both stationary enemy pieces can
        // identify two replies to the same position.
        let deduplicate = pos.side_has_reflection(other);
        let own = bit(pos.kings[mover]) | bit(pos.pieces[mover]);
        let targets = !own & !bit(pos.kings[other]);
        let captures = bit(pos.pieces[other]);
        let king = attacks.king[pos.kings[mover]] & targets;
        let piece = attacks.piece(mover, pos.pieces[mover], occupied) & targets;
        let mut seen = [states; MAX_REPLIES];
        let mut unique = 0;
        let mut draw_captures = 0;
        for (moving_king, target) in squares(king)
            .map(|sq| (true, sq))
            .chain(squares(piece).map(|sq| (false, sq)))
        {
            let mut child = pos;
            let from = child.relocate(mover, moving_king, target);
            child.turn = other;
            let after = (occupied & !bit(from)) | bit(target);
            if captures & bit(target) != 0 {
                if attacks.king[child.kings[mover]] & bit(pos.kings[other]) != 0 {
                    continue;
                }
                if winning_capture(child, attacks, rook_distances, queen_distances) {
                    distance[state] = 2;
                    capture_wins.push(state as u32);
                    break;
                }
                draw_captures += 1;
            } else if !attacks.checked(child, mover, after) {
                if !deduplicate {
                    unique += 1;
                    continue;
                }
                let index = child.solver_index::<SAME_MATERIAL>();
                if !seen[..unique].contains(&index) {
                    seen[unique] = index;
                    unique += 1;
                }
            }
        }

        let degree = unique + draw_captures;
        outdegree[state] = degree as u8;
        if distance[state] == 0 && degree == 0 && attacks.checked(pos, mover, occupied) {
            distance[state] = -1;
            queue.push_back(state as u32);
        }
    }
    // Process checkmates before the one-ply wins. The first proved win
    // gives the shortest conversion, and the last losing reply sets
    // the longest resistance.
    queue.extend(capture_wins);

    let mut mates_in_one = Vec::new();
    while let Some(state) = queue.pop_front() {
        let pos = Position::from_index::<SAME_MATERIAL>(state as usize);
        let value = distance[state as usize];
        let mover = pos.turn ^ 1;
        let deduplicate = pos.side_has_reflection(pos.turn);
        let occupied = pos.occupancy();
        let king = attacks.king[pos.kings[mover]] & !occupied;
        let piece = attacks.piece(mover, pos.pieces[mover], occupied) & !occupied;
        let mut seen = [states; MAX_REPLIES];
        let mut unique = 0;
        for (moving_king, target) in squares(king)
            .map(|sq| (true, sq))
            .chain(squares(piece).map(|sq| (false, sq)))
        {
            let mut previous = pos;
            let from = previous.relocate(mover, moving_king, target);
            if attacks.checked(previous, pos.turn, occupied ^ bit(from) ^ bit(target)) {
                continue;
            }
            previous.turn = mover;
            let index = previous.solver_index::<SAME_MATERIAL>();
            if value == -1 {
                mates_in_one.push(index);
            }
            if distance[index] != 0 {
                continue;
            }
            if deduplicate {
                if seen[..unique].contains(&index) {
                    continue;
                }
                seen[unique] = index;
                unique += 1;
            }
            if value < 0 {
                distance[index] = 1 - value;
            } else {
                assert!(outdegree[index] > 0);
                outdegree[index] -= 1;
                if outdegree[index] != 0 {
                    continue;
                }
                distance[index] = -1 - value;
            }
            queue.push_back(index as u32);
        }
    }
    assert!(!distance.contains(&CONVERSION_MATE_IN_ONE));
    for state in mates_in_one {
        debug_assert!(matches!(distance[state], 2 | CONVERSION_MATE_IN_ONE));
        distance[state] = CONVERSION_MATE_IN_ONE;
    }
    distance
}
