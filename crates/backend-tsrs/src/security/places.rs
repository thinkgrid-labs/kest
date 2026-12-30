//! Maps with places in the source as keys. The hash of the standard library protects against keys that somebody chose, and
//! that takes many times longer. These keys are addresses and small numbers, which no source can choose.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

pub(super) type Places<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

pub(super) type Seen<K> = HashSet<K, BuildHasherDefault<Quick>>;

/// One turn and one multiplication for each number, as in the hash that the Rust compiler uses.
#[derive(Default)]
pub(super) struct Quick(u64);

impl Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u8(&mut self, number: u8) {
        self.write_u64(u64::from(number));
    }

    fn write_u32(&mut self, number: u32) {
        self.write_u64(u64::from(number));
    }

    fn write_u64(&mut self, number: u64) {
        self.0 = (self.0.rotate_left(5) ^ number).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write_usize(&mut self, number: usize) {
        self.write_u64(u64::try_from(number).unwrap_or(u64::MAX));
    }

    /// The multiplication mixes the high bits best, and a map looks at the low ones first.
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::hash::{Hash, Hasher};

    use super::Quick;

    /// Addresses of nodes are multiples of 8 and close to each other.
    #[test]
    fn addresses_are_spread() {
        let digest = |key: (usize, Option<usize>, u8)| {
            let mut hasher = Quick::default();
            key.hash(&mut hasher);
            hasher.finish()
        };
        let digests: Vec<u64> = (0..4096_usize).map(|at| digest((0x7f00_0000 + at * 8, Some(at % 7), 1))).collect();
        assert_eq!(digests.iter().collect::<BTreeSet<_>>().len(), 4096);
        // In 4096 places, good hashes fill about 63 % of them.
        assert!(digests.iter().map(|digest| digest % 4096).collect::<BTreeSet<_>>().len() > 2000);
        assert!(digests.iter().map(|digest| digest >> 57).collect::<BTreeSet<_>>().len() > 100);
    }
}
