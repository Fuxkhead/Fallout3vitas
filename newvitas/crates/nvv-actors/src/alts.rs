//! The textures a piece of armour puts on a model it shares with others (`MODS`, `MO2S`,
//! `MO3S`: shape name, texture set): every vault's jumpsuit is Vault 101's model, and without
//! them each showed 101 (the player, 2026-12-31).
use fnv_esm::LoadOrder;
use std::collections::HashMap;
use std::sync::OnceLock;

type Alts = HashMap<(u32, String), Vec<(String, String)>>;
static ALTS: OnceLock<Alts> = OnceLock::new();

fn text(d: &[u8]) -> String {
    d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>().trim().to_string()
}

fn path(root: &str, p: &str) -> String {
    let p = p.to_ascii_lowercase().replace('/', "\\");
    let p = p.trim_start_matches('\\').to_string();
    if p.starts_with(root) { p } else { format!("{root}{p}") }
}

/// The names and texture sets of one alternate texture list [documented: xEdit wbMODS]:
/// count, then name length, name, texture set, 3D index each.
fn list(d: &[u8]) -> Vec<(String, u32)> {
    let u = |at: usize| d.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (mut at, mut out) = (4, Vec::new());
    for _ in 0..u(0).unwrap_or(0).min(256) {
        let Some(n) = u(at).map(|n| n as usize) else { break };
        let (Some(name), Some(set)) = (d.get(at + 4..at + 4 + n), u(at + 4 + n)) else { break };
        out.push((text(name), set));
        at += 12 + n;
    }
    out
}

/// Reads them all from the load order, once.
pub fn read(lo: &LoadOrder) {
    ALTS.get_or_init(|| {
        let mut all = Alts::new();
        for &f in lo.index.keys() {
            let Some((pi, rec)) = fnv_world::fields::winner(lo, f) else { continue };
            if &rec.header.sig != b"ARMO" && &rec.header.sig != b"ARMA" {
                continue;
            }
            let Ok(subs) = rec.subrecords() else { continue };
            for (model, sets) in [(b"MODL", b"MODS"), (b"MOD2", b"MO2S"), (b"MOD3", b"MO3S")] {
                let find = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig);
                let (Some(m), Some(d)) = (find(model), find(sets)) else { continue };
                let got: Vec<(String, String)> = list(&d.data)
                    .into_iter()
                    .filter_map(|(name, set)| {
                        let (_, t) = fnv_world::fields::winner(lo, fnv_world::fields::global(lo, pi, set)?)?;
                        let subs = t.subrecords().ok()?;
                        let tex = text(&subs.iter().find(|s| &s.sig == b"TX00")?.data);
                        (!tex.is_empty()).then(|| (name, path("textures\\", &tex)))
                    })
                    .collect();
                if !got.is_empty() {
                    all.insert((f, path("meshes\\", &text(&m.data))), got);
                }
            }
        }
        println!("armour with textures of its own: {} models", all.len());
        all
    });
}

/// Those of armour `form` on `model`.
pub fn of(form: u32, model: &str) -> Option<&'static Vec<(String, String)>> {
    ALTS.get()?.get(&(form, path("meshes\\", model)))
}

/// The mark that stands for them in a part's `texture` ([`crate::PartSpec`]).
pub fn mark(pt: &fnv_actor::resolve::Part) -> Option<String> {
    pt.texture.clone().or_else(|| of(pt.form.0, &pt.model).map(|_| format!("alt:{:08X}", pt.form.0)))
}

/// What a mark stands for.
pub fn marked(texture: &str, model: &str) -> Option<&'static Vec<(String, String)>> {
    of(u32::from_str_radix(texture.strip_prefix("alt:")?, 16).ok()?, model)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_list_of_textures_is_read() {
        let mut d = 2u32.to_le_bytes().to_vec();
        for (n, set) in [("UpperBody", 0x0B73EFu32), ("Arms", 0x0B73EF)] {
            d.extend((n.len() as u32).to_le_bytes());
            d.extend(n.as_bytes());
            d.extend(set.to_le_bytes());
            d.extend(0u32.to_le_bytes());
        }
        assert_eq!(super::list(&d), [("UpperBody".to_string(), 0x0B73EF), ("Arms".to_string(), 0x0B73EF)]);
    }

    /// On the real plugins: `NVV_TEST_DATA=<folder of the ESMs>`.
    #[test]
    fn the_vaults_have_their_own() {
        let Ok(dir) = std::env::var("NVV_TEST_DATA") else { return };
        let plugins: Vec<fnv_esm::Plugin> = ["FalloutNV.esm", "DeadMoney.esm", "HonestHearts.esm", "OldWorldBlues.esm", "LonesomeRoad.esm", "GunRunnersArsenal.esm", "CaravanPack.esm", "ClassicPack.esm", "MercenaryPack.esm", "TribalPack.esm", "Fallout3.esm", "Anchorage.esm", "ThePitt.esm", "BrokenSteel.esm", "PointLookout.esm", "Zeta.esm", "TaleOfTwoWastelands.esm", "YUPTTW.esm"].iter().map(|n| fnv_esm::Plugin::open(std::path::Path::new(&dir).join(n)).unwrap()).collect();
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        super::read(&lo);
        for f in [0x0003_40EDu32, 0x0003_40EF, 0x0A03_40ED] {
            for m in ["Armor\\VaultSuit\\M\\Outfit.NIF", "Armor\\VaultSuit\\M\\GO.NIF"] {
                println!("{f:08X} {m} {:?}", super::of(f, m));
            }
        }
    }
}
