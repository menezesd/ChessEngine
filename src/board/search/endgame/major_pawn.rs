//! Exact distance to a capture, a pawn move, or mate for a rook or queen against a pawn.
use std::collections::VecDeque;

use super::indexing::{
    major_index, pawn_index, MajorPairPosition, MajorPawnPosition as Position,
    CONVERSION_MATE_IN_ONE, MAJOR_PAWN_STATES_PER_RANK, NO_WIN, QUEEN_PAWN_POSITION_COUNT,
};
use super::{bishop_attacks, bit, rook_attacks, squares};

const PAWN: usize = 0;
const MAJOR: usize = 1;
impl Position {
    fn from_index(index: usize, queen: bool) -> Self {
        let pawn = index >> 19;
        Self {
            kings: [(index >> 13) & 63, (index >> 7) & 63],
            pawn: if queen {
                8 + 2 * pawn
            } else {
                (pawn / 4 + 1) * 8 + pawn % 4
            },
            major: (index >> 1) & 63,
            turn: index & 1,
        }
    }

    fn occupancy(self) -> u64 {
        bit(self.kings[0]) | bit(self.kings[1]) | bit(self.pawn) | bit(self.major)
    }
}

struct Attacks<'a> {
    king: &'a [u64; 64],
    queen: bool,
    pawn: [u64; 64],
}

impl<'a> Attacks<'a> {
    fn new(king: &'a [u64; 64], queen: bool) -> Self {
        Self {
            king,
            queen,
            pawn: std::array::from_fn(|sq| {
                if sq < 8 {
                    return 0;
                }
                let west = if sq % 8 > 0 { bit(sq - 9) } else { 0 };
                let east = if sq % 8 < 7 { bit(sq - 7) } else { 0 };
                west | east
            }),
        }
    }

    fn major_attacks(&self, square: usize, occupancy: u64) -> u64 {
        rook_attacks(square, occupancy)
            | if self.queen {
                bishop_attacks(square, occupancy)
            } else {
                0
            }
    }

    fn checked(&self, pos: Position, side: usize) -> bool {
        self.king[pos.kings[0]] & bit(pos.kings[1]) != 0
            || if side == PAWN {
                self.major_attacks(pos.kings[PAWN], pos.occupancy()) & bit(pos.major) != 0
            } else {
                self.pawn[pos.pawn] & bit(pos.kings[MAJOR]) != 0
            }
    }
}

pub(super) struct LowerTables<'a> {
    pub pawns: &'a [u8],
    pub rooks: &'a [u8],
    pub queens: &'a [u8],
    pub queen: bool,
    pub promotions: PromotionTables<'a>,
}

pub(super) struct PromotionTables<'a> {
    pub knight: &'a [i8],
    pub bishop: &'a [i8],
    pub matching_major: &'a [i8],
    /// The rook is side one in the shared rook-versus-queen table.
    pub rook_queen: &'a [i8],
}

impl LowerTables<'_> {
    fn capture_result(&self, child: Position, target: usize) -> i8 {
        // The mover captured the last opposing piece. The surviving
        // pawn or major piece is still on the board, or has just promoted.
        if child.turn == PAWN {
            let idx = major_index(child.kings[MAJOR], child.kings[PAWN], child.major, false);
            let major = if self.queen { self.queens } else { self.rooks };
            return i8::from(major[idx] != NO_WIN);
        }
        if target == child.pawn && target < 8 {
            let idx = major_index(child.kings[PAWN], child.kings[MAJOR], target, false);
            return i8::from(self.rooks[idx] != NO_WIN || self.queens[idx] != NO_WIN);
        }
        let idx = pawn_index(
            child.kings[PAWN] ^ 56,
            child.kings[MAJOR] ^ 56,
            child.pawn ^ 56,
            false,
        );
        i8::from(self.pawns[idx] != NO_WIN)
    }

    fn advance_result(&self, child: Position, distance: &[i8]) -> i8 {
        if child.pawn < 8 {
            return self.promotion_outcomes(child).into_iter().max().unwrap();
        }
        -distance[child.index()].signum()
    }

    fn promotion_outcomes(&self, child: Position) -> [i8; 4] {
        let pos = MajorPairPosition {
            kings: child.kings,
            pieces: [child.pawn, child.major],
            turn: MAJOR,
        };
        let index = pos.index();
        let same = self.promotions.matching_major[index / 2];
        let (rook, queen) = if self.queen {
            (self.promotions.rook_queen[pos.swap_sides().index()], same)
        } else {
            (same, self.promotions.rook_queen[index])
        };
        [
            self.promotions.knight[index],
            self.promotions.bishop[index],
            rook,
            queen,
        ]
        .map(|distance| -distance.signum())
    }
}

#[derive(Default)]
struct Replies {
    pending: u8,
    losing_exit: bool,
    winning_exit: bool,
}

impl Replies {
    fn zeroing(&mut self, outcome: i8) {
        match outcome {
            1 => self.winning_exit = true,
            -1 => self.losing_exit = true,
            _ => self.pending += 1, // A draw can never become a loss.
        }
    }
}

fn replies(
    pos: Position,
    attacks: &Attacks<'_>,
    lower: &LowerTables<'_>,
    distance: &[i8],
) -> Replies {
    let mover = pos.turn;
    let other = mover ^ 1;
    let occupied = pos.occupancy();
    let (own_piece, victim) = if mover == PAWN {
        (pos.pawn, pos.major)
    } else {
        (pos.major, pos.pawn)
    };
    let allowed = !(bit(own_piece) | bit(pos.kings[other]) | attacks.king[pos.kings[other]]);
    let mut counters = Replies::default();

    for target in squares(attacks.king[pos.kings[mover]] & allowed) {
        let mut child = pos;
        child.kings[mover] = target;
        child.turn = other;
        if target == victim {
            counters.zeroing(lower.capture_result(child, target));
        } else if !attacks.checked(child, mover) {
            counters.pending += 1;
        }
    }

    if mover == MAJOR {
        let targets = attacks.major_attacks(pos.major, occupied)
            & !(bit(pos.kings[MAJOR]) | bit(pos.kings[PAWN]));
        for target in squares(targets) {
            let child = Position {
                major: target,
                turn: other,
                ..pos
            };
            if target == victim {
                counters.zeroing(lower.capture_result(child, target));
            } else if !attacks.checked(child, mover) {
                counters.pending += 1;
            }
        }
    } else {
        if attacks.pawn[pos.pawn] & bit(pos.major) != 0 {
            let child = Position {
                pawn: pos.major,
                turn: other,
                ..pos
            };
            counters.zeroing(lower.capture_result(child, pos.major));
        }
        let single = pos.pawn - 8;
        if occupied & bit(single) == 0 {
            let child = Position {
                pawn: single,
                turn: other,
                ..pos
            };
            if !attacks.checked(child, mover) {
                counters.zeroing(lower.advance_result(child, distance));
            }
            if pos.pawn >= 48 && occupied & bit(single - 8) == 0 {
                let child = Position {
                    pawn: single - 8,
                    turn: other,
                    ..pos
                };
                if !attacks.checked(child, mover) {
                    counters.zeroing(lower.advance_result(child, distance));
                }
            }
        }
    }
    counters
}

pub(super) fn solve(king_attacks: &[u64; 64], lower: &LowerTables<'_>) -> Vec<i8> {
    let attacks = Attacks::new(king_attacks, lower.queen);
    let (ranks, states_per_rank) = if lower.queen {
        (1, QUEEN_PAWN_POSITION_COUNT)
    } else {
        (6, MAJOR_PAWN_STATES_PER_RANK)
    };
    let mut distance = vec![0i8; states_per_rank * ranks];
    let mut outdegree = vec![0u8; states_per_rank];
    let mut pending = VecDeque::new();
    let mut exits = Vec::new();
    let mut mates_in_one = Vec::new();

    // A black pawn only moves to a lower rank. A reset into that rank can
    // therefore use its solved result with a fresh halfmove clock.
    for rank in 0..ranks {
        let start = rank * states_per_rank;
        for (offset, degree) in outdegree.iter_mut().enumerate() {
            let index = start + offset;
            let pos = Position::from_index(index, lower.queen);
            *degree = 0;
            if pos.occupancy().count_ones() != 4 || attacks.checked(pos, pos.turn ^ 1) {
                continue;
            }
            let replies = replies(pos, &attacks, lower, &distance);
            *degree = replies.pending;
            if replies.winning_exit || (replies.pending == 0 && replies.losing_exit) {
                distance[index] = if replies.winning_exit { 2 } else { -2 };
                exits.push(index as u32);
            } else if replies.pending == 0 && attacks.checked(pos, pos.turn) {
                distance[index] = -1;
                pending.push_back(index as u32);
            }
        }

        // Mate has distance zero. Captures and pawn advances have distance
        // one, regardless of how long it takes to finish after resetting.
        pending.extend(exits.drain(..));
        while let Some(index) = pending.pop_front() {
            let pos = Position::from_index(index as usize, lower.queen);
            let value = distance[index as usize];
            let mover = pos.turn ^ 1;
            let occupied = pos.occupancy();
            let king_origins = attacks.king[pos.kings[mover]] & !occupied;
            let major_origins = if mover == MAJOR {
                attacks.major_attacks(pos.major, occupied) & !occupied
            } else {
                0
            };
            for (moves_king, origin) in squares(king_origins)
                .map(|sq| (true, sq))
                .chain(squares(major_origins).map(|sq| (false, sq)))
            {
                let mut parent = Position { turn: mover, ..pos };
                if moves_king {
                    parent.kings[mover] = origin;
                } else {
                    parent.major = origin;
                }
                if attacks.checked(parent, pos.turn) {
                    continue;
                }
                let index = if lower.queen {
                    parent.queen_index().expect("the pawn has not moved")
                } else {
                    parent.index()
                };
                if value == -1 {
                    mates_in_one.push(index);
                }
                if distance[index] != 0 {
                    continue;
                }
                if value < 0 {
                    distance[index] = 1 - value;
                } else {
                    let degree = &mut outdegree[index - start];
                    assert!(*degree > 0);
                    *degree -= 1;
                    if *degree != 0 {
                        continue;
                    }
                    distance[index] = -1 - value;
                }
                pending.push_back(index as u32);
            }
        }
    }
    assert!(!distance.contains(&CONVERSION_MATE_IN_ONE));
    for state in mates_in_one {
        debug_assert!(matches!(distance[state], 2 | CONVERSION_MATE_IN_ONE));
        distance[state] = CONVERSION_MATE_IN_ONE;
    }
    distance
}

/// Each valid quiet promotion stores four ternary outcomes, knight to queen.
pub(super) fn promotion_codes(king_attacks: &[u64; 64], lower: &LowerTables<'_>) -> Vec<i8> {
    let attacks = Attacks::new(king_attacks, true);
    let mut codes = vec![0; QUEEN_PAWN_POSITION_COUNT / 2];
    for (index, code) in codes.iter_mut().enumerate() {
        let pos = Position::from_index(index * 2, true);
        let target = pos.pawn - 8;
        let occupied = pos.occupancy();
        if occupied.count_ones() != 4 || attacks.checked(pos, MAJOR) || occupied & bit(target) != 0
        {
            continue;
        }
        let child = Position {
            pawn: target,
            turn: MAJOR,
            ..pos
        };
        if !attacks.checked(child, PAWN) {
            *code = lower
                .promotion_outcomes(child)
                .into_iter()
                .fold(0, |code, outcome| code * 3 + outcome + 1);
        }
    }
    codes
}
