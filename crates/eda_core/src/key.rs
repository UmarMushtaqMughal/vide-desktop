use serde::{Deserialize, Serialize};
use std::fmt;

/// Content address of one compiled simulation (or netlist).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuildKey([u8; 32]);

impl BuildKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Directory name under `.sv-cache/builds`. 128 bits: far beyond accidental collision, and it
    /// leaves room for Verilator's long file names under Windows' 260 character limit.
    pub fn dir_name(&self) -> String {
        self.to_string()[..32].to_owned()
    }

    pub fn short(&self) -> String {
        self.to_string()[..12].to_owned()
    }
}

impl fmt::Display for BuildKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", blake3::Hash::from(self.0).to_hex())
    }
}

impl fmt::Debug for BuildKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BuildKey({})", self.short())
    }
}

impl Serialize for BuildKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for BuildKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        blake3::Hash::from_hex(text)
            .map(|hash| Self(*hash.as_bytes()))
            .map_err(serde::de::Error::custom)
    }
}

/// Blake3 over tagged, length-prefixed fields.
///
/// Plain concatenation is ambiguous: `["AB", "C"]` and `["A", "BC"]` would share a key and one
/// build would be served for the other.
pub struct FramedHasher(blake3::Hasher);

impl FramedHasher {
    pub fn new(schema: &str) -> Self {
        let mut hasher = Self(blake3::Hasher::new());
        hasher.field("schema", schema.as_bytes());
        hasher
    }

    pub fn field(&mut self, tag: &str, value: &[u8]) -> &mut Self {
        for part in [tag.as_bytes(), value] {
            self.0.update(&(part.len() as u64).to_le_bytes());
            self.0.update(part);
        }
        self
    }

    pub fn list<T: AsRef<[u8]>>(
        &mut self,
        tag: &str,
        values: impl IntoIterator<Item = T>,
    ) -> &mut Self {
        let mut count = 0u64;
        for value in values {
            self.field(tag, value.as_ref());
            count += 1;
        }
        self.field("count", &count.to_le_bytes())
    }

    pub fn finish(&self) -> BuildKey {
        BuildKey(*self.0.finalize().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_boundaries_are_part_of_the_key() {
        let key = |parts: &[&str]| FramedHasher::new("t").list("part", parts).finish();
        assert_ne!(key(&["AB", "C"]), key(&["A", "BC"]));
        assert_ne!(key(&["ABC"]), key(&["ABC", ""]));
        assert_eq!(key(&["A", "B"]), key(&["A", "B"]));
    }

    #[test]
    fn list_boundaries_are_part_of_the_key() {
        let mut left = FramedHasher::new("t");
        left.list("a", ["x", "y"]).list("a", ["z"]);
        let mut right = FramedHasher::new("t");
        right.list("a", ["x"]).list("a", ["y", "z"]);
        assert_ne!(left.finish(), right.finish());
    }
}
