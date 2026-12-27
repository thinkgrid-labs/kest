//! Nodes that can be found by a name. A large project has hundreds of thousands, so each takes 16 bytes.

use tsrs_ast::Node;
use tsrs_core::P;

/// The digest of a name, the position in the order of the source, and the node.
type Entry = (u32, u32, P<Node>);

/// A list while nodes are added. [`ByName::sorted`] makes it ready for [`ByName::get`].
#[derive(Default)]
pub(super) struct ByName(Vec<Entry>);

impl ByName {
    pub(super) fn with_capacity(count: usize) -> Self {
        Self(Vec::with_capacity(count))
    }

    pub(super) fn add(&mut self, name: &str, node: P<Node>) {
        let position = u32::try_from(self.0.len()).unwrap_or(u32::MAX);
        self.0.push((digest(name), position, node));
    }

    pub(super) fn sorted(mut self) -> Self {
        // In place, so that it takes no more memory. No two entries have the same position.
        self.0.sort_unstable_by_key(|&(name, position, _)| (name, position));
        self
    }

    /// The nodes with this name in the order of the source. There can be others among them, whose name has the same
    /// digest: whoever asks compares the name.
    pub(super) fn get(&self, name: &str) -> impl Iterator<Item = P<Node>> {
        let name = digest(name);
        let start = self.0.partition_point(|&(one, ..)| one < name);
        self.0.iter().skip(start).take_while(move |&&(one, ..)| one == name).map(|&(.., node)| node)
    }
}

/// FNV-1a, which gives the same on every machine. Names made to collide only cost steps, which are counted.
fn digest(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5, |digest, byte| (digest ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

#[cfg(test)]
mod tests {
    use super::digest;

    #[test]
    fn the_digest_is_the_published_one() {
        assert_eq!((digest(""), digest("a"), digest("foobar")), (0x811c_9dc5, 0xe40c_292c, 0xbf9c_f968));
    }
}
