//! Tables of terms. Their keys are small numbers that no input can choose, so a multiplication
//! mixes them well enough, and the verifier spends much of its time on looking them up.

use std::hash::{BuildHasherDefault, Hasher};

pub type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Mixer>>;
pub type HashSet<K> = std::collections::HashSet<K, BuildHasherDefault<Mixer>>;

#[derive(Clone, Copy, Default)]
pub struct Mixer(u64);

impl Mixer {
    fn mix(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

impl Hasher for Mixer {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.mix(u64::from_le_bytes(word));
        }
    }

    fn write_u8(&mut self, n: u8) {
        self.mix(n.into());
    }

    fn write_u32(&mut self, n: u32) {
        self.mix(n.into());
    }

    fn write_u64(&mut self, n: u64) {
        self.mix(n);
    }

    fn write_i64(&mut self, n: i64) {
        self.mix(n as u64);
    }

    fn write_usize(&mut self, n: usize) {
        self.mix(n as u64);
    }

    fn write_isize(&mut self, n: isize) {
        self.mix(n as u64);
    }

    /// The table takes the place from the low bits and a tag from the high ones.
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hash;

    #[test]
    fn neighbours_go_to_different_places() {
        let place = |key: (u32, u32)| {
            let mut mixer = Mixer::default();
            key.hash(&mut mixer);
            mixer.finish() & 0xffff
        };
        let keys = (0..200).flat_map(|a| (0..200).map(move |b| (a, b)));
        let places: std::collections::HashSet<u64> = keys.map(place).collect();
        // Of 65,536 places, chance would fill 29,900 with 40,000 keys.
        assert!(places.len() > 25_000, "{}", places.len());
    }
}
