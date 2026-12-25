//! SHA-256, for fingerprints of policy, sources and output.

use sha2::{Digest as _, Sha256};

/// The digest of `bytes`, in hexadecimal.
#[must_use]
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The digest of a list of strings. Each is preceded by its length, so moving text between neighbours changes it.
#[must_use]
pub fn sha256_list<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.len().to_string());
        hasher.update(":");
        hasher.update(part);
    }
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 15])
        .filter_map(|digit| char::from_digit(digit.into(), 16))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_published_test_vector() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn list_boundaries_matter() {
        assert_ne!(sha256_list(["ab", "c"]), sha256_list(["a", "bc"]));
        assert_ne!(sha256_list(["ab"]), sha256_list(["ab", ""]));
    }
}
