use super::index::complete::{Kind, Material, Position, BLOCK_SIZE, EP_TABLE, EP_UNAVAILABLE};
use super::{
    can_claim_repetition, conversion_outcome, packed_value, turn_grouped_index, Outcome,
    WINNING_SCORE,
};
use crate::board::search::MATE_SCORE;
use crate::board::{Bitboard, Board, Color, Piece};

const TABLES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/endgame-complete.bin"));
const SHORT_MATE_PLIES: u8 = 4;

fn table(id: usize) -> &'static [u8] {
    let offset = |entry: usize| {
        let start = entry * 4;
        u32::from_le_bytes(TABLES[start..start + 4].try_into().unwrap()) as usize
    };
    &TABLES[offset(id)..offset(id + 1)]
}

pub(super) fn probe(board: &Board) -> Option<Outcome> {
    if board.piece_count(Color::White, Piece::King) != 1
        || board.piece_count(Color::Black, Piece::King) != 1
        || board.is_in_check(board.side_to_move().opponent())
    {
        return None;
    }
    let non_kings = Bitboard(board.all_occupied.0 & !board.all_pieces_of_type(Piece::King).0);
    let mut squares = non_kings.iter();
    let a = squares.next()?;
    let b = squares.next()?;
    let (c0, p0) = board.piece_at(a)?;
    let (c1, p1) = board.piece_at(b)?;
    let mut pieces = [
        (Kind::ALL[p0.index()], a, c0),
        (Kind::ALL[p1.index()], b, c1),
    ];
    if pieces[0].0 > pieces[1].0 {
        pieces.swap(0, 1);
    }
    let [(a, first, side), (b, second, other)] = pieces;
    let material = Material {
        pieces: [a, b],
        split: side != other,
    };
    let data = table(material.id());
    if data.is_empty() {
        return None;
    }
    if (a == Kind::Pawn && !(1..=6).contains(&first.rank()))
        || (b == Kind::Pawn && !(1..=6).contains(&second.rank()))
    {
        return None;
    }
    let flip = if a == Kind::Pawn && side == Color::White {
        56
    } else {
        0
    };
    let position = Position {
        kings: [
            board.king_square_index(side) ^ flip,
            board.king_square_index(side.opponent()) ^ flip,
        ],
        pieces: [first.index() ^ flip, second.index() ^ flip],
        turn: usize::from(board.side_to_move() != side),
    };
    if b == Kind::Pawn && material.split {
        if let Some((target, index)) = board.en_passant_target.zip(position.ep_index()) {
            let victim = position.pieces[position.turn ^ 1];
            let expected = if position.turn == 0 {
                victim - 8
            } else {
                victim + 8
            };
            let value = packed_value(table(EP_TABLE), index, BLOCK_SIZE) as i8;
            if target.index() ^ flip == expected && value != EP_UNAVAILABLE {
                return Some(conversion_outcome(board, value));
            }
        }
    }
    let index = position.index(material);
    if material.sparse() {
        let entries = data.as_chunks::<4>().0;
        let distance = entries
            .binary_search_by_key(&(index as u32), |&entry| u32::from_le_bytes(entry) >> 8)
            .map_or(0, |offset| entries[offset][0] as i8);
        return Some(conversion_outcome(board, distance));
    }
    let index = if material.turns() == 1 {
        index
    } else {
        turn_grouped_index(index, material.count())
    };
    Some(conversion_outcome(
        board,
        packed_value(data, index, BLOCK_SIZE) as i8,
    ))
}

/// Distance to conversion bounds the earliest possible mate. Check short
/// mating lines when ranking exact root moves and following their replies.
pub(super) fn refine_mate_score(board: &mut Board, score: i32) -> i32 {
    if board.all_occupied.popcount() != 4
        || !(WINNING_SCORE - i32::from(SHORT_MATE_PLIES)..WINNING_SCORE).contains(&score.abs())
    {
        return score;
    }
    let turn = board.side_to_move();
    let winner = if score > 0 { turn.opponent() } else { turn };
    mate_within(board, winner, SHORT_MATE_PLIES).map_or(score, |plies| {
        score.signum() * (MATE_SCORE - 1 - i32::from(plies))
    })
}

fn mate_within(board: &mut Board, winner: Color, remaining: u8) -> Option<u8> {
    let result = super::probe(board, true)?;
    if matches!(result, Outcome::Win { side, mate_plies: 0 } if side == winner) {
        return Some(0);
    }
    let attacking = board.side_to_move() == winner;
    if board.is_theoretical_draw()
        || (!attacking
            && board.halfmove_clock() >= 3
            && board.repetition_counts.has_repeated_position()
            && can_claim_repetition(board))
    {
        return None;
    }
    match result {
        Outcome::Win { side, mate_plies } => {
            return (side == winner && mate_plies <= remaining).then_some(mate_plies);
        }
        Outcome::Conversion { side, plies } if side == winner && plies <= remaining => {}
        _ => return None,
    }
    let next = remaining.checked_sub(1)?;
    let mut best = None;
    for mv in board.generate_moves() {
        let undo = board.make_move(mv);
        let child = mate_within(board, winner, next).map(|plies| plies + 1);
        board.unmake_move(mv, undo);
        if attacking {
            if let Some(plies) = child {
                best = Some(best.map_or(plies, |old: u8| old.min(plies)));
                if plies == 1 {
                    break;
                }
            }
        } else {
            let plies = child?;
            best = Some(best.map_or(plies, |old: u8| old.max(plies)));
        }
    }
    best
}
