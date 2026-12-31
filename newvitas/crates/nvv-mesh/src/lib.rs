//! NIF models and LAND terrain as flat meshes: every visible shape of a model in the model's
//! space (the root node's own transform left out, since a reference's transform replaces it),
//! with its diffuse texture path and alpha mode. Conventions from NVForever's
//! docs/spec-notes/nif.md §6 (row-major rotations, p' = R·p, child = parent ∘ child, uniform
//! scale, counter-clockwise front faces) and §3–4 (texture slots, alpha flags, editor markers).

pub mod actor;
pub mod terrain;

use fnv_nif::file::NifFile;
use fnv_nif::scene::{mesh_data, scene_objects, Decoded, SceneObject, Transform};
use fnv_nif::schema::Schema;
use fnv_nif::value::{Struct, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    Opaque,
    /// Alpha test, keeping texels with alpha above the threshold (0..255).
    Test(u8),
    Blend,
    /// Additive: the colour times its alpha added to the frame (NiAlphaProperty's blend
    /// with destination factor ONE: glows, a Securitron's screen noise and glass).
    Add,
}

impl Alpha {
    /// Drawn in the transparent pass, after the opaque world (blended or additive).
    pub fn blended(self) -> bool {
        matches!(self, Alpha::Blend | Alpha::Add)
    }
}

/// One drawable part: a shape's triangles with one texture and one alpha mode.
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// RGBA 0..255; empty when the shape has no vertex colours.
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    /// Archive path of the diffuse texture (`textures\...dds`).
    pub texture: Option<String>,
    pub alpha: Option<Alpha>,
    /// BSSegmentedTriShape segments as triangle ranges (object LOD blocks: one cell each).
    pub segments: Option<Vec<std::ops::Range<usize>>>,
    /// No light on it (`BSShaderNoLightingProperty`).
    pub unlit: bool,
    /// The colour it glows with (unlit shapes with an emissive colour).
    pub hue: Option<[f32; 3]>,
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub parts: Vec<Part>,
    /// Bounds in model space.
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Model {
    pub fn vertex_count(&self) -> usize {
        self.parts.iter().map(|p| p.positions.len()).sum()
    }
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|p| p.indices.len() / 3).sum()
    }
}

#[derive(Debug)]
pub enum MeshError {
    Parse(String),
}

impl std::fmt::Display for MeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MeshError::Parse(m) => write!(f, "{m}"),
        }
    }
}

/// Texture path as an archive path: lower case, backslashes, everything before `textures\`
/// cut [observed: spec-notes/nif.md §3, resolves 98.1% of authored paths].
pub fn normalize_texture(path: &str) -> Option<String> {
    let p = path.to_ascii_lowercase().replace('/', "\\");
    let p = p.trim();
    if p.is_empty() {
        return None;
    }
    Some(match p.find("textures\\") {
        Some(i) => p[i..].to_string(),
        None => format!("textures\\{}", p.trim_start_matches('\\')),
    })
}

pub(crate) fn compose(parent: &Transform, local: &Transform) -> Transform {
    let (p, l) = (&parent.rotation, &local.rotation);
    let mut r = [0f32; 9];
    for i in 0..3 {
        for j in 0..3 {
            r[i * 3 + j] = (0..3).map(|k| p[i * 3 + k] * l[k * 3 + j]).sum();
        }
    }
    let t = apply(parent, local.translation);
    Transform { translation: t, rotation: r, scale: parent.scale * local.scale }
}

/// p' = T + R·(s·p)
pub fn apply(t: &Transform, v: [f32; 3]) -> [f32; 3] {
    let r = &t.rotation;
    let s = [v[0] * t.scale, v[1] * t.scale, v[2] * t.scale];
    [
        t.translation[0] + r[0] * s[0] + r[1] * s[1] + r[2] * s[2],
        t.translation[1] + r[3] * s[0] + r[4] * s[1] + r[5] * s[2],
        t.translation[2] + r[6] * s[0] + r[7] * s[1] + r[8] * s[2],
    ]
}

pub(crate) fn rotate(t: &Transform, n: [f32; 3]) -> [f32; 3] {
    let r = &t.rotation;
    [r[0] * n[0] + r[1] * n[1] + r[2] * n[2], r[3] * n[0] + r[4] * n[1] + r[5] * n[2], r[6] * n[0] + r[7] * n[1] + r[8] * n[2]]
}

fn text_of(v: &Value) -> Option<&str> {
    match v {
        Value::Str { text: Some(t), .. } => Some(t.as_str()),
        _ => None,
    }
}

/// Whether a shape uses the hair shader: BSShaderFlags bit 18 "Hair" on its lighting
/// property [documented: nif.xml] (hair models, beards, brows).
/// The shape is skin: its shader property's type is 14 "SHADER_SKIN" [documented: nif.xml
/// BSShaderType].
pub(crate) fn skin_shader(dec: &Decoded, shape: &Struct) -> bool {
    shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.get(p).and_then(|s| s.int("shader_type")) == Some(14))
}

pub(crate) fn hair_shader(dec: &Decoded, shape: &Struct) -> bool {
    shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.is_a(p as usize, "BSShaderLightingProperty") && dec.get(p).and_then(|s| s.int("shader_flags")).is_some_and(|f| f & (1 << 18) != 0))
}

/// Diffuse texture and alpha mode from a shape's properties.
pub(crate) fn material(dec: &Decoded, shape: &Struct) -> (Option<String>, Option<Alpha>) {
    let (t, a, _) = material_lit(dec, shape);
    (t, a)
}

/// [`material`] and whether the shape is unlit: a `BSShaderNoLightingProperty` shows its
/// texture as it is, with no light on it (a Securitron's face on its screen, signs, glows)
/// [documented: nif.xml BSShaderNoLightingProperty, "Shader property for unlit objects"].
pub(crate) fn material_lit(dec: &Decoded, shape: &Struct) -> (Option<String>, Option<Alpha>, bool) {
    let mut texture = None;
    let mut alpha = None;
    let unlit = shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.is_a(p as usize, "BSShaderNoLightingProperty"));
    for &p in shape.refs("properties").unwrap_or(&[]) {
        let Some(prop) = dec.get(p) else { continue };
        let idx = p as usize;
        if dec.is_a(idx, "NiAlphaProperty") {
            let flags = prop.int("flags").unwrap_or(0);
            let threshold = prop.int("threshold").unwrap_or(0).clamp(0, 255) as u8;
            let blend = flags & 0x1 != 0;
            let test = flags & 0x200 != 0;
            // Blend + test: tested from a threshold of 64, blended below
            // [hypothesis kept by NVForever, spec-notes/nif.md §4].
            // The destination factor in bits 5-8: ONE (0) makes the blend additive, which
            // keeps ignoring its test [documented: nif.xml AlphaFlags; NVForever nif.md
            // "Additive blend"].
            let additive = blend && (flags >> 5) & 0xF == 0;
            alpha = Some(match (blend, test) {
                _ if additive => Alpha::Add,
                (_, true) if !blend || threshold >= 64 => Alpha::Test(threshold),
                (true, _) => Alpha::Blend,
                _ => Alpha::Opaque,
            });
        } else if dec.is_a(idx, "BSShaderLightingProperty") && texture.is_none() {
            if let Some(set) = prop.block_ref("texture_set").and_then(|s| dec.get(s)) {
                texture = set.list("textures").and_then(|l| l.first()).and_then(text_of).and_then(normalize_texture);
            }
            if texture.is_none() {
                // BSShaderNoLightingProperty names its texture directly.
                texture = prop.text("file_name").and_then(normalize_texture);
            }
        } else if dec.is_a(idx, "NiTexturingProperty") && texture.is_none() {
            texture = prop
                .strukt("base_texture")
                .and_then(|b| b.block_ref("source"))
                .and_then(|s| dec.get(s))
                .and_then(|src| src.text("file_name"))
                .and_then(normalize_texture);
        }
    }
    (texture, alpha, unlit)
}

/// Whether a shape is drawn from both sides: its own NiStencilProperty, or one on a node
/// above it, asks for draw mode 3 `DRAW_BOTH` (bits 10-11 of its flags from version
/// 20.1.0.3) [documented: nif.xml StencilDrawMode]. Any other shape shows its front alone.
fn two_sided(dec: &Decoded, shape: &Struct) -> bool {
    shape.refs("properties").unwrap_or(&[]).iter().any(|&p| {
        dec.is_a(p as usize, "NiStencilProperty")
            && dec.get(p).and_then(|s| s.int("draw_mode").or_else(|| s.int("flags").map(|f| (f >> 10) & 3))) == Some(3)
    })
}

/// A shape of a NIF as far as its two sides go (`nvv-actors --two-sided`).
#[derive(Clone, Debug)]
pub struct Sides {
    pub texture: Option<String>,
    /// Drawn from both sides ([`two_sided`]).
    pub both: bool,
    pub triangles: usize,
    /// Of its triangles' area, the share whose winding (counter-clockwise from outside)
    /// agrees with the vertex normals; None where it has no normals.
    pub outward: Option<f32>,
}

/// Every shape of a NIF, skinned ones and those in hidden nodes too.
pub fn sides(data: &[u8], schema: &Schema) -> Result<Vec<Sides>, MeshError> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let mut both = two_sided(&dec, shape);
        let mut up = o.parent;
        while let (false, Some(b)) = (both, up) {
            both = dec.get(b as i32).is_some_and(|s| two_sided(&dec, s));
            up = by_block.get(&b).and_then(|p| p.parent);
        }
        let mesh = shape.block_ref("data").and_then(|d| dec.get(d)).map(mesh_data);
        let (mut with, mut against, mut triangles) = (0f64, 0f64, 0);
        if let Some(m) = &mesh {
            triangles = m.triangles.len();
            for t in &m.triangles {
                let at = |v: &Vec<[f32; 3]>, i: u32| v.get(i as usize).copied();
                let (Some(a), Some(b), Some(c)) = (at(&m.positions, t[0]), at(&m.positions, t[1]), at(&m.positions, t[2])) else { continue };
                let (Some(na), Some(nb), Some(nc)) = (at(&m.normals, t[0]), at(&m.normals, t[1]), at(&m.normals, t[2])) else { continue };
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let area = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() as f64;
                let d = (0..3).map(|k| n[k] * (na[k] + nb[k] + nc[k])).sum::<f32>();
                if d >= 0.0 { with += area } else { against += area }
            }
        }
        out.push(Sides { texture: material(&dec, shape).0, both, triangles, outward: (with + against > 0.0).then(|| (with / (with + against)) as f32) });
    }
    Ok(out)
}

/// Helper geometry the game does not draw: a shape whose properties hold neither a shader
/// property nor a texture (bone display boxes, collision proxies, a Securitron screen's
/// root strip that stuck out of Victor's face) [observed: NVForever nif.md "Helper geometry
/// without a shader", 434 shapes with only a NiMaterialProperty].
pub(crate) fn helper_shape(dec: &Decoded, shape: &Struct) -> bool {
    let props = shape.refs("properties").unwrap_or(&[]);
    if props.is_empty() {
        return false;
    }
    let shaded = props.iter().any(|&p| dec.is_a(p as usize, "BSShaderProperty"));
    !shaded && material(dec, shape).0.is_none()
}

/// A shell of heat haze: refraction (shader flag bit 15) on plain white
/// (`effects\fxwhite.dds`). The game bends the picture behind it and draws nothing of its
/// own; drawn as a solid it is a white blob, which round Mister Handy's jets
/// (`fxmrhandyjetaddon.nif`, `##RefractCloudMesh`) hid the flames inside it.
pub(crate) fn heat_haze(dec: &Decoded, shape: &Struct) -> bool {
    let bends = shape.refs("properties").unwrap_or(&[]).iter().filter_map(|&p| dec.get(p)).any(|p| p.int("shader_flags").is_some_and(|f| f & 0x8000 != 0));
    bends && material(dec, shape).0.is_some_and(|t| t.to_ascii_lowercase().ends_with("fxwhite.dds"))
}

/// The colour a shape glows with, its brightest channel 1: its material's emissive colour
/// where it has no light on it (`BSShaderNoLightingProperty`), None where that is black
/// [NVForever nif.md "Emissive colour of unlit shapes"].
fn glow_hue(dec: &Decoded, shape: &Struct) -> Option<[f32; 3]> {
    let c = shape.refs("properties").unwrap_or(&[]).iter().filter_map(|&p| dec.get(p)).find_map(|p| p.floats("emissive_color").filter(|c| c.len() >= 3).map(|c| [c[0], c[1], c[2]]))?;
    let top = c[0].max(c[1]).max(c[2]);
    (top > 0.01).then(|| c.map(|x| (x / top).clamp(0.0, 1.0)))
}

/// Parses a NIF and flattens its visible, unskinned shapes into model space.
pub fn extract(data: &[u8], schema: &Schema) -> Result<Model, MeshError> {
    extract_posed(data, schema, &HashMap::new())
}

/// The names of the nodes in a NIF, lower case, each with its own scale (for posing).
pub fn node_names(data: &[u8], schema: &Schema) -> Result<Vec<String>, MeshError> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    Ok(scene_objects(&file, &dec).iter().filter(|o| o.is_node).filter_map(|o| o.name.as_ref().map(|n| n.to_ascii_lowercase())).collect())
}

/// [`extract`] with the nodes named in `pose` (lower case) put under their parents as it
/// says (translation, row-major rotation; their own scale kept): a jointed object drawn in
/// the pose its reference stores (`XRGD`: the cave's skeletons lying where the original
/// has them, not standing in the file's pose with their arms out).
pub fn extract_posed(data: &[u8], schema: &Schema, pose: &HashMap<String, ([f32; 3], [f32; 9])>) -> Result<Model, MeshError> {
    extract_blocks(data, schema, pose, &|_| false, false).map(|m| m.0)
}

/// [`extract`] of something that lies about on its own, and whether any of it is soft: a
/// shape that bends with bones (clothes and most armour as they lie, a teddy bear, a belt)
/// is laid out by the bones of its own file, where [`extract`] leaves it to an actor's
/// skeleton. Without it such an item was a model of no parts at all: dropped, it could not
/// be seen (the player's cook logs, 2026-12-28: 135 kinds of Fallout 3's items).
pub fn extract_lying(data: &[u8], schema: &Schema) -> Result<(Model, bool), MeshError> {
    let hard = extract(data, schema)?;
    let all = extract_blocks(data, schema, &HashMap::new(), &|_| false, true)?.0;
    let soft = all.parts.len() > hard.parts.len();
    Ok((if soft { all } else { hard }, soft))
}

/// Points and normals of a shape that bends with bones, where the bones put them: `to` takes
/// each bone's own space (its bind transform in it) to the model's [the rule actors are
/// posed by, `actor::extract_actor`].
fn lay(positions: &[[f32; 3]], normals: &[[f32; 3]], joints: &[[u16; 4]], weights: &[[f32; 4]], to: &[Transform]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let mut out = (Vec::with_capacity(positions.len()), Vec::with_capacity(normals.len()));
    for (v, &at) in positions.iter().enumerate() {
        let (mut p, mut n) = ([0f32; 3], [0f32; 3]);
        for k in 0..4 {
            let w = weights[v][k];
            let Some(t) = to.get(joints[v][k] as usize).filter(|_| w > 0.0) else { continue };
            let (q, m) = (apply(t, at), rotate(t, normals.get(v).copied().unwrap_or([0.0, 0.0, 1.0])));
            for c in 0..3 {
                p[c] += w * q[c];
                n[c] += w * m[c];
            }
        }
        out.0.push(p);
        out.1.push(n);
    }
    out
}

/// [`extract_posed`], with the block each part comes from; `soft`: with the shapes that
/// bend, laid out by the file's own bones.
fn extract_blocks(data: &[u8], schema: &Schema, pose: &HashMap<String, ([f32; 3], [f32; 9])>, unhide: &dyn Fn(&str) -> bool, soft: bool) -> Result<(Model, Vec<usize>), MeshError> {
    let mut blocks = Vec::new();
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();

    // World transform of each object inside the model; roots count as identity.
    let mut world: HashMap<usize, Transform> = HashMap::new();
    fn world_of(
        b: usize,
        by_block: &HashMap<usize, &SceneObject>,
        world: &mut HashMap<usize, Transform>,
        dec: &Decoded,
        pose: &HashMap<String, ([f32; 3], [f32; 9])>,
    ) -> Option<Transform> {
        if let Some(t) = world.get(&b) {
            return Some(*t);
        }
        let o = by_block.get(&b)?;
        let local = match o.name.as_ref().and_then(|n| pose.get(&n.to_ascii_lowercase())) {
            Some((t, r)) if o.is_node => Transform { translation: *t, rotation: *r, scale: o.transform.scale },
            _ => o.transform,
        };
        let t = match o.parent {
            None => Transform::IDENTITY, // replaced by the reference's transform
            Some(p) => compose(&world_of(p, by_block, world, dec, pose)?, &local),
        };
        world.insert(b, t);
        Some(t)
    }
    let hidden_or_marker = |o: &SceneObject| -> bool {
        // What a clip shows and hides (a rocket on its way into the launcher) is there, hidden
        // or not.
        let mut under = Some(o);
        while let Some(c) = under {
            if c.name.as_deref().is_some_and(unhide) {
                return false;
            }
            under = c.parent.and_then(|p| by_block.get(&p).copied());
        }
        let mut cur = Some(o);
        while let Some(c) = cur {
            let s = dec.get(c.block as i32);
            if s.and_then(|s| s.int("flags")).is_some_and(|f| f & 1 != 0) {
                return true; // hidden flag
            }
            if c.name.as_deref().is_some_and(|n| n.to_ascii_lowercase().starts_with("editormarker")) {
                return true;
            }
            cur = c.parent.and_then(|p| by_block.get(&p).copied());
        }
        false
    };

    let mut model = Model { parts: Vec::new(), min: [f32::MAX; 3], max: [f32::MIN; 3] };
    for o in objects.iter().filter(|o| !o.is_node) {
        if hidden_or_marker(o) {
            continue;
        }
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let skin = shape.block_ref("skin_instance").filter(|&s| s >= 0);
        if skin.is_some() && !soft {
            continue; // skinned: needs the skeleton (actors), not part of static scenery
        }
        let Some(data) = shape.block_ref("data").and_then(|d| dec.get(d)) else { continue };
        let mesh = mesh_data(data);
        if mesh.positions.is_empty() || mesh.triangles.is_empty() {
            continue;
        }
        if helper_shape(&dec, shape) || heat_haze(&dec, shape) {
            continue;
        }
        let Some(t) = world_of(o.block, &by_block, &mut world, &dec, pose) else { continue };
        let (texture, alpha, unlit) = material_lit(&dec, shape);
        let hue = if unlit { glow_hue(&dec, shape) } else { None };
        // By its bones, or whole where the file does not say how.
        let bent = skin.and_then(|s| {
            let si = dec.get(s)?;
            let sd = si.block_ref("data").and_then(|r| dec.get(r))?;
            let binds = sd.list("bone_list")?.iter().map(|b| match b {
                Value::Struct(b) => b.strukt("skin_transform").and_then(Transform::from_struct),
                _ => None,
            });
            let bones = si.refs("bones")?;
            let to: Vec<Transform> = bones.iter().zip(binds).map(|(&b, bind)| Some(compose(&world_of(usize::try_from(b).ok()?, &by_block, &mut world, &dec, pose)?, &bind?))).collect::<Option<_>>()?;
            if to.is_empty() || to.len() != bones.len() {
                return None;
            }
            let (joints, weights) = actor::weights(sd, mesh.positions.len())?;
            Some(lay(&mesh.positions, &mesh.normals, &joints, &weights, &to)).filter(|m| m.0.iter().flatten().all(|x| x.is_finite() && x.abs() < 1.0e4))
        });
        let (positions, normals) = bent.unwrap_or_else(|| (mesh.positions.iter().map(|&v| apply(&t, v)).collect(), mesh.normals.iter().map(|&n| rotate(&t, n)).collect()));
        for p in &positions {
            for k in 0..3 {
                model.min[k] = model.min[k].min(p[k]);
                model.max[k] = model.max[k].max(p[k]);
            }
        }
        let uvs = mesh.uv_sets.first().cloned().unwrap_or_default();
        let colors = mesh
            .colors
            .iter()
            .map(|c| c.map(|x| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
            .collect();
        let n = positions.len() as u32;
        let indices: Vec<u32> = mesh.triangles.iter().filter(|t| t.iter().all(|&i| i < n)).flatten().copied().collect();
        if indices.is_empty() {
            continue;
        }
        // Segment ranges count triangles of the stored list: only valid when none was dropped.
        let segments = if dec.is_a(o.block, "BSSegmentedTriShape") && indices.len() == mesh.triangles.len() * 3 {
            fnv_nif::scene::segment_triangles(shape, mesh.triangles.len())
        } else {
            None
        };
        model.parts.push(Part { positions, normals, uvs, colors, indices, texture, alpha, segments, unlit, hue });
        blocks.push(o.block);
    }
    if model.parts.is_empty() {
        model.min = [0.0; 3];
        model.max = [0.0; 3];
    }
    Ok((model, blocks))
}

/// A held weapon's model taken apart: what is drawn in the hand, what hangs from the holder's
/// own bones (the ammunition pack of a minigun or a Gatling laser, a Flamer's tank) and what a
/// clip moves (a minigun's barrels). Every part stays in the model's own space.
#[derive(Clone, Debug, Default)]
pub struct Split {
    pub gun: Model,
    /// By bone: a node's `UPB` string that names one hangs its shapes from it, their place in
    /// the model kept [NVForever animation.md §9.7: `Backpack`, `Bip01 Spine2`].
    pub hung: Vec<(String, Model)>,
    pub moving: Vec<Moving>,
    /// The names of the model's nodes, for the cook's log.
    pub nodes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Moving {
    pub node: String,
    /// Where the node's parent is in the model, and the node under it when nothing moves it.
    pub parent: Transform,
    pub rest: Transform,
    pub model: Model,
    /// Hidden as the gun lies: a clip shows it.
    pub hidden: bool,
    /// The node over it that moves too, taking it along (a rocket in the tube that swings
    /// open). It is in the list as well, with shapes of its own or none.
    pub under: Option<String>,
}

fn bounded(parts: Vec<Part>) -> Model {
    let mut m = Model { parts, min: [f32::MAX; 3], max: [f32::MIN; 3] };
    for p in m.parts.iter().flat_map(|p| &p.positions) {
        for k in 0..3 {
            m.min[k] = m.min[k].min(p[k]);
            m.max[k] = m.max[k].max(p[k]);
        }
    }
    if m.parts.is_empty() {
        (m.min, m.max) = ([0.0; 3], [0.0; 3]);
    }
    m
}

/// [`extract`] taken apart ([`Split`]); `moves` says which nodes a clip moves.
pub fn split(data: &[u8], schema: &Schema, moves: &dyn Fn(&str) -> bool) -> Result<Split, MeshError> {
    let (model, blocks) = extract_blocks(data, schema, &HashMap::new(), moves, false)?;
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    // Hidden in the file: the node itself, or its every shape.
    let hidden = |b: usize| dec.get(b as i32).and_then(|s| s.int("flags")).is_some_and(|f| f & 1 != 0);
    let mut all_hidden: HashMap<usize, bool> = HashMap::new();
    let hung_on = |o: &SceneObject| -> Option<String> {
        let node = dec.get(o.block as i32)?;
        node.refs("extra_data").unwrap_or_default().iter().filter_map(|&e| dec.get(e)).filter(|x| x.text("name").is_some_and(|n| n.eq_ignore_ascii_case("UPB"))).filter_map(|x| x.text("string_data")).find_map(bone_named)
    };
    // Where a node is in the model, its root's own transform left out.
    let place = |b: usize| {
        let mut chain = Vec::new();
        let mut cur = Some(b);
        while let Some(o) = cur.and_then(|b| by_block.get(&b)) {
            chain.push(o.transform);
            cur = o.parent;
        }
        chain.iter().rev().skip(1).fold(Transform::IDENTITY, |t, c| compose(&t, c))
    };
    // The next node up that moves.
    let outer = |b: usize| {
        let mut cur = by_block.get(&b).and_then(|o| o.parent);
        while let Some(o) = cur.and_then(|b| by_block.get(&b)) {
            if o.parent.is_some() && o.name.as_deref().is_some_and(moves) {
                return Some(o.block);
            }
            cur = o.parent;
        }
        None
    };
    let mut out = Split { nodes: objects.iter().filter(|o| o.is_node).filter_map(|o| o.name.clone()).collect(), ..Default::default() };
    let (mut gun, mut hung, mut moving): (Vec<Part>, Vec<(String, Vec<Part>)>, Vec<(usize, Vec<Part>)>) = Default::default();
    for (part, block) in model.parts.into_iter().zip(blocks) {
        // Up from the shape: the nearest node that moves, unless something above hangs it.
        let (mut bone, mut mover) = (None, None);
        let mut cur = by_block.get(&block).and_then(|o| o.parent);
        while let Some(o) = cur.and_then(|b| by_block.get(&b)) {
            if bone.is_none() {
                bone = hung_on(o);
            }
            if mover.is_none() && o.parent.is_some() && o.name.as_deref().is_some_and(moves) {
                mover = Some(o.block);
            }
            cur = o.parent;
        }
        // Those over it that move are parts as well, if only places.
        let mut over = mover.filter(|_| bone.is_none()).and_then(|m| outer(m));
        while let Some(m) = over {
            if !moving.iter().any(|x| x.0 == m) {
                moving.push((m, Vec::new()));
            }
            over = outer(m);
        }
        match (bone, mover) {
            (Some(b), _) => match hung.iter_mut().find(|h| h.0 == b) {
                Some(h) => h.1.push(part),
                None => hung.push((b, vec![part])),
            },
            (None, Some(m)) => {
                *all_hidden.entry(m).or_insert(true) &= hidden(block) || hidden(m);
                match moving.iter_mut().find(|x| x.0 == m) {
                    Some(x) => x.1.push(part),
                    None => moving.push((m, vec![part])),
                }
            }
            _ => gun.push(part),
        }
    }
    out.gun = bounded(gun);
    out.hung = hung.into_iter().map(|(b, p)| (b, bounded(p))).collect();
    out.moving = moving
        .into_iter()
        .filter_map(|(b, p)| {
            let o = by_block.get(&b)?;
            Some(Moving { node: o.name.clone()?, parent: place(o.parent?), rest: o.transform, hidden: all_hidden.get(&b).copied().unwrap_or(false), under: outer(b).and_then(|m| by_block.get(&m)?.name.clone()), model: bounded(p) })
        })
        .collect();
    Ok(out)
}

/// The skeleton bone a `UPB` string names on a line of its own (other lines are collision
/// properties: `ColGroupInfo = 720901`).
fn bone_named(s: &str) -> Option<String> {
    s.lines().map(str::trim).find(|l| l.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("bip01")) && !l.contains('=')).map(str::to_string)
}

#[cfg(test)]
mod split_tests {
    use super::*;

    #[derive(Default)]
    struct Bytes(Vec<u8>);
    impl Bytes {
        fn w(&mut self, v: &[u32]) -> &mut Self {
            self.0.extend(v.iter().flat_map(|v| v.to_le_bytes()));
            self
        }
        fn h(&mut self, v: &[u16]) -> &mut Self {
            self.0.extend(v.iter().flat_map(|v| v.to_le_bytes()));
            self
        }
        fn b(&mut self, v: &[u8]) -> &mut Self {
            self.0.extend(v);
            self
        }
        fn f(&mut self, v: &[f32]) -> &mut Self {
            self.0.extend(v.iter().flat_map(|v| v.to_le_bytes()));
            self
        }
        fn text(&mut self, s: &str) -> &mut Self {
            self.w(&[s.len() as u32]).b(s.as_bytes())
        }
    }

    /// The start every node and shape has: name, extra data, place, properties.
    fn object(name: u32, extra: &[u32], at: [f32; 3], properties: &[u32]) -> Bytes {
        let mut w = Bytes::default();
        w.w(&[name, extra.len() as u32]).w(extra).w(&[u32::MAX, 14]).f(&at).f(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0]);
        w.w(&[properties.len() as u32]).w(properties).w(&[u32::MAX]);
        w
    }
    fn node(name: u32, extra: &[u32], at: [f32; 3], children: &[u32]) -> Vec<u8> {
        let mut w = object(name, extra, at, &[]);
        w.w(&[children.len() as u32]).w(children).w(&[0]);
        w.0
    }
    fn shape(name: u32, data: u32, shader: u32) -> Vec<u8> {
        let mut w = object(name, &[], [0.0; 3], &[shader]);
        w.w(&[data, u32::MAX, 0, u32::MAX]).b(&[0]);
        w.0
    }
    fn square() -> Vec<u8> {
        let mut w = Bytes::default();
        w.w(&[0]).h(&[4]).b(&[0, 0, 1]).f(&[0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, 1.0, 0.0]);
        w.h(&[1]).b(&[0]).f(&[0.0, 0.0, 0.0, 4.0]).b(&[0]).f(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        w.h(&[0]).w(&[u32::MAX]).h(&[2, 1, 4]).b(&[1]).h(&[0, 1, 2, 3]);
        w.0
    }
    fn shader() -> Vec<u8> {
        let mut w = Bytes::default();
        w.w(&[u32::MAX, 0, u32::MAX]).h(&[1]).w(&[1, 0, 0]).f(&[1.0]).w(&[3, u32::MAX]).f(&[0.0]).w(&[0]).f(&[4.0, 1.0]);
        w.0
    }
    fn words(name: u32, text: u32) -> Vec<u8> {
        let mut w = Bytes::default();
        w.w(&[name, text]);
        w.0
    }
    /// A model file of its blocks (the layout of NVForever's own made test files).
    fn nif(blocks: &[(&str, Vec<u8>)], strings: &[&str]) -> Vec<u8> {
        let mut types: Vec<&str> = Vec::new();
        for (n, _) in blocks {
            if !types.contains(n) {
                types.push(n);
            }
        }
        let mut w = Bytes(b"Gamebryo File Format, Version 20.2.0.7\n".to_vec());
        w.w(&[0x1402_0007]).b(&[1]).w(&[11, blocks.len() as u32, 34]).b(&[1, 0, 1, 0, 1, 0]).h(&[types.len() as u16]);
        for t in &types {
            w.text(t);
        }
        for (n, _) in blocks {
            w.h(&[types.iter().position(|t| t == n).unwrap() as u16]);
        }
        w.w(&blocks.iter().map(|b| b.1.len() as u32).collect::<Vec<_>>());
        w.w(&[strings.len() as u32, strings.iter().map(|s| s.len()).max().unwrap() as u32]);
        for s in strings {
            w.text(s);
        }
        w.w(&[0]);
        for (_, b) in blocks {
            w.b(b);
        }
        w.w(&[1, 0]);
        w.0
    }

    /// Laid out as `minigun.nif`: the gun under its node, the barrels under a node in it, the
    /// pack under one that names a bone among its collision lines.
    /// A shape that bends stands where its bones have it, each point by its share of them
    /// (checked besides on a whole file against another tool's answer, 2026-12-28).
    #[test]
    fn what_bends_is_laid_out_by_its_bones() {
        let turned = Transform { translation: [10.0, 0.0, 0.0], rotation: [0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0], scale: 1.0 };
        let to = [Transform::IDENTITY, turned];
        let (p, n) = lay(&[[1.0, 0.0, 0.0]; 3], &[[1.0, 0.0, 0.0]; 3], &[[0, 1, 0, 0]; 3], &[[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.5, 0.5, 0.0, 0.0]], &to);
        assert_eq!(p, [[1.0, 0.0, 0.0], [10.0, 1.0, 0.0], [5.5, 0.5, 0.0]]);
        assert_eq!((n[0], n[1]), ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]));
    }

    #[test]
    fn a_minigun_comes_apart() {
        let names = ["Minigun", "##MinigunGun", "##MinigunBarrel", "Backpack", "body", "barrels", "pack", "UPB", "ColGroupInfo = 720901\r\nUnyielding = 0", "Bip01 Spine2", "##ProjectileNode"];
        let file = nif(
            &[
                ("BSFadeNode", node(0, &[], [9.0, 9.0, 9.0], &[1, 3])),
                ("NiNode", node(1, &[], [1.0, 0.0, 0.0], &[4, 2, 11])),
                ("NiNode", node(2, &[], [33.0, -14.0, 0.0], &[5])),
                ("NiNode", node(3, &[9, 10], [0.0, -5.0, 0.0], &[6])),
                ("NiTriStrips", shape(4, 7, 8)),
                ("NiTriStrips", shape(5, 7, 8)),
                ("NiTriStrips", shape(6, 7, 8)),
                ("NiTriStripsData", square()),
                ("BSShaderPPLightingProperty", shader()),
                ("NiStringExtraData", words(7, 8)),
                ("NiStringExtraData", words(7, 9)),
                ("NiNode", node(10, &[], [70.0, 0.0, 0.0], &[])),
            ],
            &names,
        );
        let schema = Schema::load_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nvforever/schemas/nif")).expect("schema");
        let whole = extract(&file, &schema).unwrap();
        assert_eq!(whole.parts.len(), 3);
        let s = split(&file, &schema, &|n| n.eq_ignore_ascii_case("##minigunbarrel")).unwrap();
        assert_eq!((s.gun.parts.len(), s.hung.len(), s.moving.len()), (1, 1, 1));
        assert_eq!(s.hung[0].0, "Bip01 Spine2");
        // Each part where it was in the whole, the root's own place left out.
        assert_eq!((s.gun.min, s.hung[0].1.min), ([1.0, 0.0, 0.0], [0.0, -5.0, 0.0]));
        let b = &s.moving[0];
        assert_eq!((b.node.as_str(), b.model.min, b.parent.translation, b.rest.translation), ("##MinigunBarrel", [34.0, -14.0, 0.0], [1.0, 0.0, 0.0], [33.0, -14.0, 0.0]));
        let (parent, own) = node_places(&file, &schema, "##projectilenode").unwrap();
        assert_eq!((parent.translation, own.translation), ([1.0, 0.0, 0.0], [70.0, 0.0, 0.0]));
        // Nothing known to move: the barrels stay in the gun.
        let still = split(&file, &schema, &|_| false).unwrap();
        assert_eq!((still.gun.parts.len(), still.moving.len()), (2, 0));
    }

    #[test]
    fn the_bone_is_found_among_the_properties() {
        assert_eq!(super::bone_named("Bip01 Spine2").as_deref(), Some("Bip01 Spine2"));
        assert_eq!(super::bone_named("ColGroupInfo = 720901\r\nUnyielding = 0\r\n"), None);
        assert_eq!(super::bone_named("Unyielding = 0\r\nBip01 Spine2\r\n").as_deref(), Some("Bip01 Spine2"));
    }
}

/// Where a model's node is, in the model space [`extract`] flattens shapes into (the root's
/// own transform left out): the first node whose name is one of `names` (without regard to
/// case). Used for a weapon's `##SightingNode` (true iron sights).
pub fn node_transform(data: &[u8], schema: &Schema, names: &[&str]) -> Option<Transform> {
    let file = NifFile::parse(data, Some(schema)).ok()?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let o = objects.iter().find(|o| o.name.as_deref().is_some_and(|n| names.iter().any(|w| n.eq_ignore_ascii_case(w))))?;
    // Up to the root, composing the transforms below it.
    let mut chain: Vec<&SceneObject> = vec![o];
    let mut cur = o.parent;
    while let Some(p) = cur {
        let po = by_block.get(&p)?;
        chain.push(*po);
        cur = po.parent;
    }
    let mut t = Transform::IDENTITY;
    // The last of the chain is the root (identity); compose down from the one below it.
    for c in chain.iter().rev().skip(1) {
        t = compose(&t, &c.transform);
    }
    Some(t)
}

/// The first node called `name` (without regard to case): where its parent is in the model
/// ([`node_transform`]'s space), and the node under it.
pub fn node_places(data: &[u8], schema: &Schema, name: &str) -> Option<(Transform, Transform)> {
    let file = NifFile::parse(data, Some(schema)).ok()?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let o = objects.iter().find(|o| o.is_node && o.parent.is_some() && o.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))?;
    let parent = objects.iter().find(|p| Some(p.block) == o.parent)?;
    let at = match (&parent.name, parent.parent) {
        (_, None) => Transform::IDENTITY,
        (Some(n), _) => node_transform(data, schema, &[n])?,
        _ => return None,
    };
    Some((at, o.transform))
}

/// One shape of a screen overlay model (a weapon's scope picture, MOD3): every visible
/// shape, the untextured ones too, with its NiAlphaProperty's raw flags (the source and
/// destination factors matter: multiply and additive filters) and its material's emissive
/// colour and alpha [NVForever weapon-scopes.md §3].
#[derive(Clone, Debug, Default)]
pub struct OverlayPart {
    pub name: String,
    /// The nearest object over it, or itself, that was posed ([`overlay_posed`]).
    pub mover: Option<String>,
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub texture: Option<String>,
    /// NiAlphaProperty flags and threshold; none for an opaque shape.
    pub alpha: Option<(u16, u8)>,
    /// NiMaterialProperty emissive colour and alpha (white, 1 without one).
    pub material: [f32; 4],
}

/// The shapes of an overlay model in the model's space, in the file's order.
pub fn extract_overlay(data: &[u8], schema: &Schema) -> Result<Vec<OverlayPart>, MeshError> {
    overlay_posed(data, schema, &|_| None)
}

/// [`extract_overlay`] with the objects `pose` knows put where it says under their parents, a
/// node or a shape itself (a menu's model moves its shapes by their own names).
pub fn overlay_posed(data: &[u8], schema: &Schema, pose: &dyn Fn(&str) -> Option<Transform>) -> Result<Vec<OverlayPart>, MeshError> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| MeshError::Parse(e.to_string()))?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    fn world_of(b: usize, by_block: &HashMap<usize, &SceneObject>, pose: &dyn Fn(&str) -> Option<Transform>) -> Option<Transform> {
        let o = by_block.get(&b)?;
        Some(match o.parent {
            None => Transform::IDENTITY,
            Some(p) => compose(&world_of(p, by_block, pose)?, &o.name.as_deref().and_then(pose).unwrap_or(o.transform)),
        })
    }
    let mover = |o: &SceneObject| -> Option<String> {
        let mut cur = Some(o);
        while let Some(c) = cur {
            if let Some(n) = c.name.as_deref().filter(|n| c.parent.is_some() && pose(n).is_some()) {
                return Some(n.to_string());
            }
            cur = c.parent.and_then(|p| by_block.get(&p).copied());
        }
        None
    };
    let hidden = |o: &SceneObject| -> bool {
        let mut cur = Some(o);
        while let Some(c) = cur {
            if dec.get(c.block as i32).and_then(|s| s.int("flags")).is_some_and(|f| f & 1 != 0) {
                return true;
            }
            cur = c.parent.and_then(|p| by_block.get(&p).copied());
        }
        false
    };
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        if hidden(o) {
            continue;
        }
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let Some(md) = shape.block_ref("data").and_then(|d| dec.get(d)) else { continue };
        let mesh = mesh_data(md);
        if mesh.positions.is_empty() || mesh.triangles.is_empty() {
            continue;
        }
        let Some(t) = world_of(o.block, &by_block, pose) else { continue };
        let (texture, _) = material(&dec, shape);
        let mut alpha = None;
        let mut mat = [1.0f32; 4];
        for &p in shape.refs("properties").unwrap_or(&[]) {
            let Some(prop) = dec.get(p) else { continue };
            if dec.is_a(p as usize, "NiAlphaProperty") {
                alpha = Some((prop.int("flags").unwrap_or(0) as u16, prop.int("threshold").unwrap_or(0).clamp(0, 255) as u8));
            } else if dec.is_a(p as usize, "NiMaterialProperty") {
                if let Some(c) = prop.floats("emissive_color").filter(|c| c.len() >= 3) {
                    mat = [c[0], c[1], c[2], mat[3]];
                }
                if let Some(a) = prop.float("alpha") {
                    mat[3] = a;
                }
            }
        }
        let positions: Vec<[f32; 3]> = mesh.positions.iter().map(|&v| apply(&t, v)).collect();
        let n = positions.len() as u32;
        let indices: Vec<u32> = mesh.triangles.iter().filter(|t| t.iter().all(|&i| i < n)).flatten().copied().collect();
        out.push(OverlayPart {
            name: o.name.clone().unwrap_or_default(),
            mover: mover(o),
            positions,
            uvs: mesh.uv_sets.first().cloned().unwrap_or_default(),
            colors: mesh.colors.iter().map(|c| c.map(|x| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect(),
            indices,
            texture,
            alpha,
            material: mat,
        });
    }
    Ok(out)
}
