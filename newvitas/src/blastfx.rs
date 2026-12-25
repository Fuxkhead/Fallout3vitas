use glam::{Mat4, Vec3};
use nvv_cooked::blastfx::{Catalog, FILE, TEXTURES};
use nvv_game::blastfx::Player;
use nvv_render::{blastfx::{Billboards, Sprite}, Renderer};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

pub struct BlastFx {
    sim: Player,
    draw: Option<Billboards>,
    textures: HashMap<String, usize>,
    /// The wisps of the gas clouds (`nvv_game::gas::picture`).
    haze: Option<usize>,
}

impl BlastFx {
    pub fn load(r: &mut Renderer, dir: &Path) -> Self {
        let mut defs = match std::fs::File::open(dir.join(FILE)).map(Catalog::read) {
            Ok(Ok(defs)) => defs,
            Ok(Err(e)) => { crate::warn!("Explosion particles data: {e}"); Catalog::default() }
            Err(_) => Catalog::default(),
        };
        let mut textures = HashMap::new();
        let names: BTreeSet<_> = defs.models.iter().flatten().map(|s| s.texture.as_str()).collect();
        const TEXTURE_BUDGET: usize = 3 * 1024 * 1024;
        let mut bytes_on_gpu = 0usize;
        for name in names {
            // The cooker writes only hashed DDS file names.
            if name.len() != 20 || !name.ends_with(".dds") || !name[..16].bytes().all(|b| b.is_ascii_hexdigit()) { continue; }
            let Ok(data) = std::fs::read(dir.join(TEXTURES).join(name)) else { continue };
            if bytes_on_gpu + data.len() > TEXTURE_BUDGET { continue; }
            if let Some(id) = r.textures.load_dds(&r.gl, name, &data, 0) {
                bytes_on_gpu += data.len();
                textures.insert(name.to_string(), id);
            }
        }
        for systems in &mut defs.models {
            systems.retain(|s| textures.contains_key(&s.texture) && !s.frames.is_empty() && s.max > 0);
        }
        let visible = defs.explosions.values().filter(|index| index.and_then(|i| defs.models.get(i)).is_some_and(|s| !s.is_empty())).count();
        let draw = match Billboards::new(r) {
            Ok(draw) => Some(draw),
            Err(e) => { crate::warn!("Explosion particles: {e}"); None }
        };
        let n = nvv_game::gas::PICTURE;
        let haze = r.textures.load_rgba(&r.gl, "the gas clouds' haze", n, n, &nvv_game::gas::picture());
        crate::info!("Explosion particles: {} effects, {} textures ({} KiB), {} sprite limit",
            if draw.is_some() { visible } else { 0 }, textures.len(), bytes_on_gpu/1024, nvv_game::blastfx::MAX_PARTICLES);
        Self { sim: Player::new(defs), draw, textures, haze }
    }

    pub fn play(&mut self, effect: u32, at: Vec3) -> bool {
        if self.sim.defs.explosions.get(&effect) == Some(&None) { return false; }
        self.draw.is_some() && self.sim.play(effect, at)
    }

    pub fn jet(&mut self, effect: u32, at: Vec3, dir: Vec3, reach: f32, seconds: f32) -> bool {
        self.draw.is_some() && self.sim.jet(effect, at, dir, reach, seconds)
    }

    /// See [`Player::carry`].
    pub fn carry(&mut self, shot: u32, effect: u32, at: Vec3, dir: Vec3) -> bool {
        self.draw.is_some() && self.sim.carry(shot, effect, at, dir)
    }

    pub fn step(&mut self, dt: f32) {
        self.sim.step(dt);
    }

    pub fn clear(&mut self) {
        self.sim.clear();
    }

    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, focal: f32, wisps: &[nvv_game::gas::Wisp]) {
        if let Some(draw) = &mut self.draw {
            let textures = &self.textures;
            let haze = wisps.iter().zip(self.haze.into_iter().cycle()).map(|(w, texture)|
                Sprite { at: w.at, size: w.size, angle: w.angle, color: w.color, uv: [0.0, 0.0, 1.0, 1.0], texture, blend: [6, 7] });
            draw.draw(r, viewproj, focal, haze.chain(self.sim.sprites().filter_map(|s|
                Some(Sprite { at: s.at, size: s.size, angle: s.angle, color: s.color, uv: s.uv, texture: *textures.get(s.texture)?, blend: s.blend }))));
        }
    }

    pub fn totals(&self) -> (usize, usize) {
        (self.sim.peak, self.sim.dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitterless_explosion_falls_back_to_billboard() {
        let defs = Catalog { explosions: [(0x0010_9A0F, None)].into(), models: Vec::new() };
        let mut fx = BlastFx { sim: Player::new(defs), draw: None, textures: HashMap::new(), haze: None };
        assert!(!fx.play(0x0010_9A0F, Vec3::ZERO));
    }
}
