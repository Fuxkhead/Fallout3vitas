//! Which textures are only ever on shapes seen from their front (`one_sided.bin`, `nvv-cook
//! --sides`).
//!
//! The game draws a shape from both sides only where its NiStencilProperty says so: 104 of
//! the 15,187 shapes in the part of Fallout 3's meshes looked at. A cooked batch is of one
//! texture and does not say, so everything was drawn from both sides: twice the triangles
//! kept for the tiles, and the GPU's memory for them (16 MiB) full at some 410 thousand
//! drawn, where it then crashed (dump of 2026-12-25). A batch whose texture is in this list
//! is drawn from the front alone. A texture that any two-sided shape has, or any that faces
//! the wrong way, or that no mesh names (a tree's picture, a face made for an NPC) is not in
//! it, and its batches stay as they were.
//!
//! The file: `NVS1`, a u32 count, then that many u64: the cooked names' hashes, sorted.

use std::path::Path;

pub const FILE: &str = "one_sided.bin";
const MAGIC: &[u8; 4] = b"NVS1";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OneSided(Vec<u64>);

/// The hash in a cooked texture's name (`0123456789abcdef.dds`).
fn hash_of(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".dds")?;
    (stem.len() == 16).then(|| u64::from_str_radix(stem, 16).ok()).flatten()
}

impl OneSided {
    /// From cooked texture names; others than hashed ones are left out.
    pub fn new<'a>(names: impl Iterator<Item = &'a str>) -> OneSided {
        let mut v: Vec<u64> = names.filter_map(hash_of).collect();
        v.sort_unstable();
        v.dedup();
        OneSided(v)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether cooked texture `name` is only on one-sided shapes.
    pub fn has(&self, name: &str) -> bool {
        hash_of(name).is_some_and(|h| self.0.binary_search(&h).is_ok())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + self.0.len() * 8);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        for h in &self.0 {
            out.extend_from_slice(&h.to_le_bytes());
        }
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<OneSided> {
        let n = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
        let body = b.get(8..)?;
        if &b[..4] != MAGIC || body.len() != n * 8 {
            return None;
        }
        let v: Vec<u64> = body.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
        v.windows(2).all(|w| w[0] < w[1]).then_some(OneSided(v))
    }

    /// The list of a cooked folder; None where it was not cooked (or is damaged).
    pub fn load(cooked: &Path) -> Option<OneSided> {
        OneSided::from_bytes(&std::fs::read(cooked.join(FILE)).ok()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_reads_back_and_knows_its_own() {
        let l = OneSided::new(["00000000000000ff.dds", "0000000000000002.dds", "00000000000000ff.dds", "wall.dds", "xyz"].into_iter());
        assert_eq!(l.len(), 2);
        assert_eq!(OneSided::from_bytes(&l.to_bytes()), Some(l.clone()));
        assert!(l.has("0000000000000002.dds") && l.has("00000000000000ff.dds"));
        assert!(!l.has("0000000000000003.dds") && !l.has("wall.dds") && !l.has(""));
        // Cut short, another file's, or out of order: none.
        let b = l.to_bytes();
        assert!(OneSided::from_bytes(&b[..b.len() - 1]).is_none() && OneSided::from_bytes(b"NVC1\0\0\0\0").is_none() && OneSided::from_bytes(&[]).is_none());
    }
}
