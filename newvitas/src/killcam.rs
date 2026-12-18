//! The V.A.T.S. kill cameras' paths: `combat/vats_cameras.txt`, each camera model's
//! (`meshes\vatscameras\*.nif`) camera node sampled along its animation. Its layout (New
//! Vitas 0.6's `vatscams` step, the same models under Tale of Two Wastelands):
//!
//! ```text
//! cam <model> <seconds between samples> <samples>
//! <x> <y> <z> <qx> <qy> <qz> <qw>      (one line a sample)
//! ```
//!
//! Positions are in the model's units about the actor holding the camera (+Y ahead of it,
//! +Z up) [observed: `bulletflybycam01.nif` runs from y 171 to y -204, along the line to
//! the target]. The rotations are read but not used: the camera looks at the shot's focus,
//! which keeps the target in the frame whatever the models' axes are [design].

use glam::Vec3;
use std::collections::HashMap;
use std::path::Path;

pub struct CamPath {
    pub step: f32,
    pub points: Vec<Vec3>,
}

impl CamPath {
    /// The camera's place `t` seconds in (held at its last sample after the end).
    pub fn at(&self, t: f32) -> Vec3 {
        if self.points.is_empty() {
            return Vec3::ZERO;
        }
        let f = (t / self.step.max(1e-3)).max(0.0);
        let k = f.floor() as usize;
        if k + 1 >= self.points.len() {
            return *self.points.last().unwrap();
        }
        self.points[k].lerp(self.points[k + 1], f - k as f32)
    }
}

/// The paths by model, lower case with `\` and without `meshes\`.
pub struct CamPaths(HashMap<String, CamPath>);

impl CamPaths {
    pub fn load(cooked: &Path) -> Option<CamPaths> {
        let text = std::fs::read_to_string(cooked.join("combat").join("vats_cameras.txt")).ok()?;
        Some(CamPaths::parse(&text))
    }

    pub fn parse(text: &str) -> CamPaths {
        let mut out = HashMap::new();
        let mut lines = text.lines();
        while let Some(l) = lines.next() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.first() != Some(&"cam") || f.len() < 4 {
                continue;
            }
            let (Ok(step), Ok(n)) = (f[2].parse::<f32>(), f[3].parse::<usize>()) else { continue };
            let mut points = Vec::with_capacity(n);
            for _ in 0..n {
                let Some(p) = lines.next() else { break };
                let v: Vec<f32> = p.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
                if v.len() == 3 {
                    points.push(Vec3::new(v[0], v[1], v[2]));
                }
            }
            out.insert(key(f[1]), CamPath { step, points });
        }
        CamPaths(out)
    }

    pub fn get(&self, model: &str) -> Option<&CamPath> {
        self.0.get(&key(model))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

fn key(model: &str) -> String {
    let m = model.replace('/', "\\").to_ascii_lowercase();
    m.strip_prefix("meshes\\").map(str::to_string).unwrap_or(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_samples() {
        let p = CamPaths::parse("cam vatscameras\\a.nif 0.1 2\n0 0 0 0 0 0 1\n10 20 30 0 0 0 1\n");
        let c = p.get("VATSCameras\\A.NIF").unwrap();
        assert_eq!(c.at(0.05), Vec3::new(5.0, 10.0, 15.0));
        assert_eq!(c.at(9.0), Vec3::new(10.0, 20.0, 30.0));
        assert!(p.get("meshes\\vatscameras\\a.nif").is_some());
    }
}
