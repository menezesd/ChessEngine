use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// The map keys are already 64-bit Zobrist hashes.
#[derive(Default)]
struct PositionHasher(u64);

impl Hasher for PositionHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        self.write_u64(u64::from_ne_bytes(
            bytes.try_into().expect("position keys are u64"),
        ));
    }

    fn write_u64(&mut self, key: u64) {
        self.0 = key;
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RepetitionTable {
    counts: HashMap<u64, u32, BuildHasherDefault<PositionHasher>>,
    repeated_positions: usize,
}

impl RepetitionTable {
    pub(crate) fn new() -> Self {
        RepetitionTable {
            counts: HashMap::default(),
            repeated_positions: 0,
        }
    }

    pub(crate) fn get(&self, hash: u64) -> u32 {
        self.counts.get(&hash).copied().unwrap_or(0)
    }

    pub(crate) fn has_repeated_position(&self) -> bool {
        self.repeated_positions != 0
    }

    pub(crate) fn set(&mut self, hash: u64, count: u32) {
        let previous = if count == 0 {
            self.counts.remove(&hash)
        } else {
            self.counts.insert(hash, count)
        };
        match (previous.is_some_and(|count| count > 1), count > 1) {
            (false, true) => self.repeated_positions += 1,
            (true, false) => self.repeated_positions -= 1,
            _ => {}
        }
    }

    /// Record the current position and return its old count for unmake.
    pub(crate) fn record(&mut self, hash: u64) -> u32 {
        let count = self.counts.entry(hash).or_insert(0);
        let previous = *count;
        *count = previous.saturating_add(1);
        self.repeated_positions += usize::from(previous == 1);
        previous
    }

    pub(crate) fn clear(&mut self) {
        self.counts.clear();
        self.repeated_positions = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::RepetitionTable;

    #[test]
    fn repeated_position_flag_tracks_record_restore_and_reset() {
        let mut table = RepetitionTable::new();
        assert_eq!(table.record(1), 0);
        assert_eq!(table.record(2), 0);
        assert!(!table.has_repeated_position());

        assert_eq!(table.record(1), 1);
        assert_eq!(table.record(1), 2);
        assert_eq!(table.record(2), 1);
        assert!(table.has_repeated_position());
        table.set(1, 2);
        table.set(1, 1);
        assert!(table.has_repeated_position());
        table.set(2, 1);
        assert!(!table.has_repeated_position());

        table.set(3, 2);
        assert!(table.has_repeated_position());
        table.set(3, 0);
        assert!(!table.has_repeated_position());
        table.record(1);
        table.clear();
        assert_eq!(table.get(1), 0);
        assert!(!table.has_repeated_position());
    }
}
