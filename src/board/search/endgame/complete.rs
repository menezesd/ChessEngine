//! Retrograde generator for all four-piece material classes.
//!
//! Reversible moves stay in one pawn layer. Pawn moves, captures and promotions
//! reset the clock and lead to a lower layer or material class.
use super::indexing::complete::{
    Kind, Material, Position, BLOCK_SIZE, EP_TABLE, EP_UNAVAILABLE, MATERIAL_COUNT,
};
use super::indexing::{
    king_pair_tables, major_index, pawn_index, CONVERSION_MATE_IN_ONE, KING_PAIR_COUNT, NO_WIN,
};
use super::{bishop_attacks, bit, knight_attacks, pack, rook_attacks, squares};
use std::ops::Range;

const TABLE_COUNT: usize = MATERIAL_COUNT + 1;
const EP_COUNT: usize = 7 * 64 * 64;
const ABSENT: usize = 64;
const CLOCK: usize = 100;
const MAX_MOVES: usize = 64;

impl Material {
    fn from_id(id: usize) -> Self {
        let slot = id / 2;
        let high = (0..5)
            .rfind(|&piece| piece * (piece + 1) / 2 <= slot)
            .unwrap();
        let low = slot - high * (high + 1) / 2;
        Self {
            pieces: [Kind::ALL[low], Kind::ALL[high]],
            split: id % 2 == 1,
        }
    }

    fn owner(self, slot: usize) -> usize {
        if self.split {
            slot
        } else {
            0
        }
    }

    fn in_core(self) -> bool {
        use Kind::{Bishop, Knight, Rook};
        let [a, b] = self.pieces;
        if self.split {
            a == Rook || b == Rook
        } else {
            matches!(
                (a, b),
                (Knight, Knight) | (Knight, Bishop) | (Bishop, Bishop)
            )
        }
    }
}

struct Attacks<'a> {
    king: &'a [u64; 64],
    knight: [u64; 64],
    pawn: [[u64; 64]; 2],
}

impl<'a> Attacks<'a> {
    fn new(king: &'a [u64; 64]) -> Self {
        Self {
            king,
            knight: std::array::from_fn(knight_attacks),
            pawn: [
                std::array::from_fn(|square| {
                    if square < 8 {
                        0
                    } else {
                        super::pawn_attacks(square ^ 56).swap_bytes()
                    }
                }),
                std::array::from_fn(|square| {
                    if square >= 56 {
                        0
                    } else {
                        super::pawn_attacks(square)
                    }
                }),
            ],
        }
    }

    fn piece(&self, piece: Kind, side: usize, square: usize, occupied: u64) -> u64 {
        match piece {
            Kind::Pawn => self.pawn[side][square],
            Kind::Knight => self.knight[square],
            Kind::Bishop => bishop_attacks(square, occupied),
            Kind::Rook => rook_attacks(square, occupied),
            Kind::Queen => bishop_attacks(square, occupied) | rook_attacks(square, occupied),
        }
    }

    fn in_check(&self, pos: Position, material: Material, side: usize) -> bool {
        let target = pos.kings[side];
        if self.king[target] & bit(pos.kings[side ^ 1]) != 0 {
            return true;
        }
        let occupied = pos.occupied();
        (0..2).any(|slot| {
            pos.pieces[slot] != ABSENT
                && material.owner(slot) != side
                && self.piece(material.pieces[slot], side ^ 1, pos.pieces[slot], occupied)
                    & bit(target)
                    != 0
        })
    }

    fn moves(&self, pos: Position, material: Material, mut visit: impl FnMut(Move) -> bool) {
        let mover = pos.turn;
        let enemy = mover ^ 1;
        let occupied = pos.occupied();
        let own = (0..2)
            .filter(|&slot| material.owner(slot) == mover)
            .fold(bit(pos.kings[mover]), |mask, slot| {
                mask | bit(pos.pieces[slot])
            });
        let enemy_king = bit(pos.kings[enemy]);
        let capturable = occupied & !(own | enemy_king);
        let mut send = |slot: Option<usize>, target: usize, double: bool| {
            let mut child = pos;
            if let Some(slot) = slot {
                child.pieces[slot] = target;
            } else {
                child.kings[mover] = target;
            }
            let capture = capturable & bit(target) != 0;
            if capture {
                let victim = pos
                    .pieces
                    .iter()
                    .enumerate()
                    .position(|(i, &square)| material.owner(i) == enemy && square == target)
                    .unwrap();
                child.pieces[victim] = ABSENT;
            }
            if self.in_check(child, material, mover) {
                return false;
            }
            child.turn = enemy;
            let pawn = slot.filter(|&i| material.pieces[i] == Kind::Pawn);
            let mut mv = Move {
                child,
                material,
                zeroing: capture || pawn.is_some(),
                double,
            };
            if let Some(slot) = pawn.filter(|_| target < 8 || target >= 56) {
                for piece in Kind::ALL.into_iter().skip(1) {
                    mv.material.pieces[slot] = piece;
                    if visit(mv) {
                        return true;
                    }
                }
                false
            } else {
                visit(mv)
            }
        };
        let king_targets =
            self.king[pos.kings[mover]] & !(own | enemy_king | self.king[pos.kings[enemy]]);
        for target in squares(king_targets) {
            if send(None, target, false) {
                return;
            }
        }
        for slot in 0..2 {
            if material.owner(slot) != mover {
                continue;
            }
            let square = pos.pieces[slot];
            let piece = material.pieces[slot];
            let targets = self.piece(piece, mover, square, occupied);
            if piece == Kind::Pawn {
                for target in squares(targets & capturable) {
                    if send(Some(slot), target, false) {
                        return;
                    }
                }
                let advance = if mover == 0 { square - 8 } else { square + 8 };
                if occupied & bit(advance) == 0 {
                    if send(Some(slot), advance, false) {
                        return;
                    }
                    if square / 8 == if mover == 0 { 6 } else { 1 } {
                        let double = if mover == 0 { advance - 8 } else { advance + 8 };
                        if occupied & bit(double) == 0 && send(Some(slot), double, true) {
                            return;
                        }
                    }
                }
            } else {
                for target in squares(targets & !(own | enemy_king)) {
                    if send(Some(slot), target, false) {
                        return;
                    }
                }
            }
        }
    }

    fn predecessors(&self, pos: Position, material: Material, mut visit: impl FnMut(Position)) {
        let mover = pos.turn ^ 1;
        let occupied = pos.occupied();
        let mut send = |slot: Option<usize>, origin: usize| {
            let mut parent = Position { turn: mover, ..pos };
            if let Some(slot) = slot {
                parent.pieces[slot] = origin;
            } else {
                parent.kings[mover] = origin;
            }
            if !self.in_check(parent, material, pos.turn) {
                visit(parent);
            }
        };
        for origin in squares(self.king[pos.kings[mover]] & !occupied) {
            send(None, origin);
        }
        for slot in 0..2 {
            let piece = material.pieces[slot];
            if piece != Kind::Pawn && material.owner(slot) == mover {
                let origins = self.piece(piece, mover, pos.pieces[slot], occupied);
                for origin in squares(origins & !occupied) {
                    send(Some(slot), origin);
                }
            }
        }
    }
}

impl Position {
    fn from_index(index: usize, material: Material) -> Self {
        const KINGS: [[usize; 2]; KING_PAIR_COUNT] = king_pair_tables().1;
        let turns = material.turns();
        let turn = index % turns;
        let index = index / turns;
        let (kings, pieces) = match material.pawn_count() {
            0 => (KINGS[index >> 12], [(index >> 6) & 63, index & 63]),
            count => {
                let slots = if count == 1 { 64 } else { 48 };
                let first = (index >> 12) / slots;
                let second = (index >> 12) % slots + if count == 1 { 0 } else { 8 };
                (
                    [(index >> 6) & 63, index & 63],
                    [(first / 4 + 1) * 8 + first % 4, second],
                )
            }
        };
        Self {
            kings,
            pieces,
            turn,
        }
    }

    fn occupied(self) -> u64 {
        self.kings
            .into_iter()
            .chain(self.pieces)
            .filter(|&square| square != ABSENT)
            .fold(0, |mask, square| mask | bit(square))
    }

    fn normalized(mut self, mut material: Material) -> (Self, Material) {
        if material.pieces[0] > material.pieces[1] {
            material.pieces.swap(0, 1);
            self.pieces.swap(0, 1);
            if material.split {
                self.kings.swap(0, 1);
                self.turn ^= 1;
                if material.pieces[0] == Kind::Pawn {
                    self.pieces = self.pieces.map(|square| square ^ 56);
                    self.kings = self.kings.map(|square| square ^ 56);
                }
            }
        }
        (self, material)
    }
}

#[derive(Clone, Copy)]
struct Move {
    child: Position,
    material: Material,
    zeroing: bool,
    double: bool,
}

struct Lower<'a> {
    pawns: &'a [u8],
    rooks: &'a [u8],
    queens: &'a [u8],
    tables: &'a [Vec<i8>; MATERIAL_COUNT],
}

impl Lower<'_> {
    fn three_piece(&self, pos: Position, material: Material) -> i8 {
        let slot = usize::from(pos.pieces[0] == ABSENT);
        let side = material.owner(slot);
        let [king, defender] = [pos.kings[side], pos.kings[side ^ 1]];
        let square = pos.pieces[slot];
        let attacking = pos.turn == side;
        let distance = match material.pieces[slot] {
            Kind::Knight | Kind::Bishop => NO_WIN,
            Kind::Pawn => {
                let flip = if side == 0 { 56 } else { 0 };
                self.pawns[pawn_index(king ^ flip, defender ^ flip, square ^ flip, attacking)]
            }
            major => {
                let data = if major == Kind::Rook {
                    self.rooks
                } else {
                    self.queens
                };
                data[major_index(king, defender, square, attacking)]
            }
        };
        if distance == NO_WIN {
            0
        } else if attacking {
            2
        } else if distance == 0 {
            -1
        } else {
            -2
        }
    }

    fn after_reset(
        &self,
        mv: Move,
        material: Material,
        current: &[i8],
        attacks: &Attacks<'_>,
    ) -> i8 {
        if mv.child.pieces.contains(&ABSENT) {
            return self.three_piece(mv.child, mv.material);
        }
        let (pos, target) = mv.child.normalized(mv.material);
        if target != material {
            return self.tables[target.id()][pos.index(target)];
        }
        let value = current[pos.index(material)];
        if mv.double && material.split && material.pawn_count() == 2 {
            self.en_passant(pos, material, value, attacks)
                .unwrap_or(value)
        } else {
            value
        }
    }

    /// The en passant right adds one legal reset to the ordinary move set.
    fn en_passant(
        &self,
        pos: Position,
        material: Material,
        ordinary: i8,
        attacks: &Attacks<'_>,
    ) -> Option<i8> {
        pos.ep_index()?;
        let mut child = pos;
        let pawn = pos.turn;
        let target = if pawn == 0 {
            pos.pieces[pawn ^ 1] - 8
        } else {
            pos.pieces[pawn ^ 1] + 8
        };
        if pos.occupied() & bit(target) != 0 {
            return None;
        }
        child.pieces[pawn] = target;
        child.pieces[pawn ^ 1] = ABSENT;
        if attacks.in_check(child, material, pawn) {
            return None;
        }
        child.turn ^= 1;
        let captured = self.three_piece(child, material);
        let capture = match captured {
            -1 => CONVERSION_MATE_IN_ONE,
            -2 => 2,
            0 => 0,
            _ => -2,
        };
        let mut other_moves = false;
        if ordinary == 0 {
            attacks.moves(pos, material, |_| {
                other_moves = true;
                true
            });
        }
        if ordinary == -1 || (ordinary == 0 && !other_moves) {
            Some(capture)
        } else {
            // A win overrides a draw, which overrides a loss. Within that
            // outcome, prefer the shortest win or the longest defense.
            let quality = |score: i8| match score {
                CONVERSION_MATE_IN_ONE => 256,
                1.. => 128 - i16::from(score),
                0 => 0,
                _ => -128 - i16::from(score),
            };
            Some(if quality(capture) > quality(ordinary) {
                capture
            } else {
                ordinary
            })
        }
    }
}

fn layers(material: Material) -> Vec<Vec<Range<usize>>> {
    let pawns = material.pawn_count();
    if pawns == 0 {
        return vec![std::iter::once(0..material.count()).collect()];
    }
    let row = 4096 * material.turns();
    let slots = if pawns == 1 { 64 } else { 48 };
    let mut layers: Vec<Vec<Range<usize>>> = vec![Vec::new(); if pawns == 1 { 6 } else { 11 }];
    for first in 0..24 {
        if pawns == 1 {
            let start = first * slots * row;
            layers[first / 4].push(start..start + slots * row);
        } else {
            for second in 0..6 {
                let progress = if material.split { 5 - second } else { second };
                let start = (first * slots + second * 8) * row;
                layers[first / 4 + progress].push(start..start + 8 * row);
            }
        }
    }
    layers
}

fn solve(material: Material, lower: &Lower<'_>, attacks: &Attacks<'_>) -> Vec<i8> {
    let mut distances = vec![0i8; material.count()];
    let mut degree = vec![0u8; distances.len()];
    for layer in layers(material) {
        let mut queue: [Vec<u32>; CLOCK + 1] = std::array::from_fn(|_| Vec::new());
        let mut mates = Vec::new();
        for index in layer.into_iter().flatten() {
            let pos = Position::from_index(index, material);
            if pos.occupied().count_ones() != 4
                || attacks.king[pos.kings[0]] & bit(pos.kings[1]) != 0
                || pos.index(material) != index
                || attacks.in_check(pos, material, pos.turn ^ 1)
            {
                continue;
            }
            let mut replies = [0u32; MAX_MOVES];
            let mut unique = 0;
            let mut exit = -2;
            attacks.moves(pos, material, |mv| {
                if mv.zeroing {
                    let child = lower.after_reset(mv, material, &distances, attacks);
                    if child == -1 {
                        mates.push(index as u32);
                    }
                    exit = exit.max(-child.signum());
                    child == -1
                } else {
                    let target = mv.child.index(material) as u32;
                    if !replies[..unique].contains(&target) {
                        replies[unique] = target;
                        unique += 1;
                    }
                    false
                }
            });
            degree[index] = unique as u8 + u8::from(exit == 0);
            let initial = if exit == 1 {
                2
            } else if degree[index] == 0 && exit == -1 {
                -2
            } else if degree[index] == 0 && attacks.in_check(pos, material, pos.turn) {
                -1
            } else {
                continue;
            };
            distances[index] = initial;
            queue[usize::from(initial.unsigned_abs()) - 1].push(index as u32);
        }
        for plies in 0..CLOCK {
            for index in std::mem::take(&mut queue[plies]) {
                let pos = Position::from_index(index as usize, material);
                let value = distances[index as usize];
                let next = (plies + 2) as i8;
                let mut seen = [0u32; MAX_MOVES];
                let mut unique = 0;
                attacks.predecessors(pos, material, |parent| {
                    let index = parent.index(material);
                    if plies == 0 {
                        mates.push(index as u32);
                    }
                    if distances[index] != 0 || seen[..unique].contains(&(index as u32)) {
                        return;
                    }
                    seen[unique] = index as u32;
                    unique += 1;
                    if value < 0 {
                        distances[index] = next;
                    } else {
                        assert!(degree[index] > 0, "{material:?} {parent:?}");
                        degree[index] -= 1;
                        if degree[index] != 0 {
                            return;
                        }
                        distances[index] = -next;
                    }
                    queue[plies + 1].push(index as u32);
                });
            }
        }
        for state in mates {
            let distance = &mut distances[state as usize];
            debug_assert!(matches!(*distance, 2 | CONVERSION_MATE_IN_ONE));
            *distance = CONVERSION_MATE_IN_ONE;
        }
    }
    distances
}

pub(super) fn generate(
    king_attacks: &[u64; 64],
    pawns: &[u8],
    rooks: &[u8],
    queens: &[u8],
) -> Vec<u8> {
    let attacks = Attacks::new(king_attacks);
    let mut tables: [Vec<i8>; MATERIAL_COUNT] = std::array::from_fn(|_| Vec::new());
    let mut encoded: [Vec<u8>; TABLE_COUNT] = std::array::from_fn(|_| Vec::new());
    for count in 0..=2 {
        for id in 0..MATERIAL_COUNT {
            let material = Material::from_id(id);
            if material.pawn_count() != count {
                continue;
            }
            let lower = Lower {
                pawns,
                rooks,
                queens,
                tables: &tables,
            };
            let data = solve(material, &lower, &attacks);
            if !material.in_core() {
                encoded[id] = if material.sparse() {
                    data.iter()
                        .enumerate()
                        .filter(|(_, value)| **value != 0)
                        .flat_map(|(index, &value)| {
                            (((index as u32) << 8) | u32::from(value as u8)).to_le_bytes()
                        })
                        .collect()
                } else if material.turns() == 1 {
                    pack::distances(&data, BLOCK_SIZE)
                } else {
                    pack::turn_grouped_distances(data.iter().copied(), BLOCK_SIZE)
                };
            }
            if material.split && count == 2 {
                let mut ep = vec![EP_UNAVAILABLE; EP_COUNT];
                for a in 24usize..28 {
                    for b in a - 1..=a + 1 {
                        if a == b || b < 24 {
                            continue;
                        }
                        for k0 in 0..64 {
                            for k1 in 0..64 {
                                let pos = Position {
                                    kings: [k0, k1],
                                    pieces: [a, b],
                                    turn: 0,
                                };
                                if pos.occupied().count_ones() != 4
                                    || attacks.in_check(pos, material, 1)
                                {
                                    continue;
                                }
                                let index = pos.ep_index().unwrap();
                                if let Some(value) = lower.en_passant(
                                    pos,
                                    material,
                                    data[pos.index(material)],
                                    &attacks,
                                ) {
                                    ep[index] = value;
                                }
                            }
                        }
                    }
                }
                encoded[EP_TABLE] = pack::distances(&ep, BLOCK_SIZE);
            }
            tables[id] = data;
        }
    }
    let mut output = vec![0; (TABLE_COUNT + 1) * 4];
    for (id, data) in encoded.into_iter().enumerate() {
        let start = output.len() as u32;
        output[id * 4..][..4].copy_from_slice(&start.to_le_bytes());
        output.extend(data);
    }
    let size = output.len() as u32;
    output[TABLE_COUNT * 4..][..4].copy_from_slice(&size.to_le_bytes());
    output
}
