//! Fallout 3's slide projector and loading icon as the cook bakes them out of the player's
//! own Fallout 3 (`nvv-f3menu`; `ui/menu/film.txt`, `ui/loading/icon.txt`).
//!
//! A slide is a film: it multiplies the lit glass behind it, which is where the menu's green
//! comes from. As one goes the next comes up under it, the dark strip of its film between
//! them, and three lights are added over all: a still glare, a swipe as a slide sets off and
//! arrives, a brightening on its way. Every place, blend and step is the file's.

use nvv_render::ui::Ui;
use nvv_render::Renderer;
use std::path::Path;

/// Steps a second in the files.
const RATE: f32 = 30.0;
/// The menu's system colour, which the icon is drawn in: `iSystemColorMainMenu` 199, 255, 165
/// [read off the game's `Fallout_default.ini`].
pub const MENU_COLOR: [f32; 4] = [199.0 / 255.0, 1.0, 165.0 / 255.0, 1.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picture {
    Going,
    Coming,
    File(usize),
}

#[derive(Clone, Debug)]
struct Part {
    picture: Picture,
    src: u8,
    dst: u8,
    /// x, y (the screen's pixels), u, v: three a triangle.
    corners: Vec<[f32; 4]>,
    top: f32,
    bottom: f32,
}

#[derive(Clone, Debug, Default)]
struct Run {
    name: String,
    seconds: f32,
    /// By part: how far it is from where it stands, a step every 1/30 s (none: it stays).
    moves: Vec<Vec<[f32; 2]>>,
}

impl Run {
    fn at(&self, part: usize, t: f32) -> [f32; 2] {
        let Some(m) = self.moves.get(part).filter(|m| !m.is_empty()) else { return [0.0; 2] };
        let x = (t * RATE).clamp(0.0, (m.len() - 1) as f32);
        let i = x as usize;
        let (a, b, k) = (m[i], m[(i + 1).min(m.len() - 1)], x - i as f32);
        [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k]
    }
}

/// How many slides the cook made (`ui/menu/slides.txt`); a card copied over keeps an older
/// cook's further ones, which are not shown. Without the file, as many as there are.
pub fn slides_made(menu: &Path) -> usize {
    std::fs::read_to_string(menu.join("slides.txt")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(99)
}

/// What the text of `film.txt` says, its pictures by name.
#[derive(Clone, Debug, Default)]
struct Script {
    parts: Vec<Part>,
    runs: Vec<Run>,
    files: Vec<String>,
}

impl Script {
    fn parse(text: &str) -> Option<Script> {
        let mut s = Script::default();
        let mut lines = text.lines();
        (lines.next()?.trim() == "film 1").then_some(())?;
        for l in lines {
            let mut w = l.split_ascii_whitespace();
            match w.next() {
                Some("part") => {
                    let (_who, name) = (w.next()?, w.next()?);
                    let picture = match name {
                        "@going" => Picture::Going,
                        "@coming" => Picture::Coming,
                        f => Picture::File(s.files.iter().position(|x| x == f).unwrap_or_else(|| {
                            s.files.push(f.to_string());
                            s.files.len() - 1
                        })),
                    };
                    s.parts.push(Part { picture, src: w.next()?.parse().ok()?, dst: w.next()?.parse().ok()?, corners: Vec::new(), top: f32::MAX, bottom: f32::MIN });
                }
                Some("v") => {
                    let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
                    let p = s.parts.last_mut()?;
                    let c: [f32; 4] = v.try_into().ok()?;
                    (p.top, p.bottom) = (p.top.min(c[1]), p.bottom.max(c[1]));
                    p.corners.push(c);
                }
                Some("run") => s.runs.push(Run { name: w.next()?.to_string(), seconds: w.next()?.parse().ok()?, moves: vec![Vec::new(); s.parts.len()] }),
                Some("m") => {
                    let k: usize = w.next()?.parse().ok()?;
                    let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
                    *s.runs.last_mut()?.moves.get_mut(k)? = v.chunks_exact(2).map(|c| [c[0], c[1]]).collect();
                }
                _ => {}
            }
        }
        let whole = s.parts.iter().any(|p| p.picture == Picture::Going) && s.parts.iter().any(|p| p.picture == Picture::Coming) && s.parts.iter().all(|p| !p.corners.is_empty() && p.corners.len() % 3 == 0) && s.run("Forward").is_some();
        whole.then_some(s)
    }

    fn run(&self, name: &str) -> Option<&Run> {
        self.runs.iter().find(|r| r.name == name)
    }
}

/// A slide: its texture, and whether it is a film (it multiplies the glass behind it) or a
/// finished picture of the player's own, which is shown in its own colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slide {
    pub texture: usize,
    pub finished: bool,
}

impl Slide {
    /// The names of the pictures that are finished ones (`ui/menu/finished.txt`, the cook's:
    /// the player's own out of `menu-art/`).
    pub fn finished(menu: &Path) -> Vec<String> {
        std::fs::read_to_string(menu.join("finished.txt")).unwrap_or_default().lines().map(|l| l.trim().to_ascii_lowercase()).filter(|l| !l.is_empty()).collect()
    }
}

/// What the projector does now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    /// The slide stands in its gate.
    Still,
    /// The first comes up, so many seconds in ([`Film::first_for`]).
    First(f32),
    /// It goes and the next comes, so many seconds in ([`Film::change_for`]).
    Change(f32),
}

pub struct Film {
    script: Script,
    textures: Vec<usize>,
}

impl Film {
    /// `None` without the file, or when it or a picture it names does not read.
    /// `kept`: the name its pictures are kept under (the menu's and the loading screens' come
    /// and go apart).
    pub fn load(r: &mut Renderer, menu: &Path, kept: &str) -> Option<Film> {
        let script = Script::parse(&std::fs::read_to_string(menu.join("film.txt")).ok()?)?;
        let mut film = Film { textures: Vec::new(), script };
        for f in &film.script.files {
            let t = std::fs::read(menu.join(f)).ok().and_then(|b| {
                let gl = &r.gl;
                r.textures.load_dds(gl, &format!("{kept}_{f}"), &b, 0)
            });
            match t {
                Some(t) => film.textures.push(t),
                None => {
                    film.free(r);
                    return None;
                }
            }
        }
        Some(film)
    }

    pub fn free(&mut self, r: &mut Renderer) {
        let gl = &r.gl;
        for t in self.textures.drain(..) {
            r.textures.free(gl, t);
        }
    }

    /// How long the first slide takes to come up, and a change from one to the next.
    pub fn first_for(&self) -> f32 {
        self.script.run("Left").map_or(0.0, |r| r.seconds)
    }

    pub fn change_for(&self) -> f32 {
        self.script.run("Forward").map_or(0.0, |r| r.seconds)
    }

    /// The projector over the whole screen: `going` in its gate, `coming` under it.
    pub fn draw(&self, ui: &mut Ui, turn: Turn, going: Option<Slide>, coming: Option<Slide>) {
        let (run, t) = match turn {
            Turn::Still => (None, 0.0),
            Turn::First(t) => (self.script.run("Left"), t),
            Turn::Change(t) => (self.script.run("Forward"), t),
        };
        // A finished picture is not dimmed or lit while it stands.
        let bare = run.is_none() && going.is_some_and(|s| s.finished);
        let mut verts: Vec<([f32; 4], [f32; 4])> = Vec::new();
        for (k, p) in self.script.parts.iter().enumerate() {
            let [dx, dy] = run.map_or([0.0; 2], |r| r.at(k, t));
            if p.bottom + dy <= 0.0 || p.top + dy >= 544.0 {
                continue;
            }
            // Only a change brings the second sheet; the first has not got one behind it.
            let (texture, src, dst) = match p.picture {
                Picture::Coming if !matches!(turn, Turn::Change(_)) => continue,
                Picture::Going | Picture::Coming => {
                    let Some(s) = (if p.picture == Picture::Going { going } else { coming }) else { continue };
                    if s.finished { (s.texture, 0, 1) } else { (s.texture, p.src, p.dst) }
                }
                Picture::File(i) if p.dst == 0 && bare => {
                    let _ = i;
                    continue;
                }
                Picture::File(i) => (self.textures[i], p.src, p.dst),
            };
            verts.clear();
            verts.extend(p.corners.iter().map(|c| ([c[0] + dx, c[1] + dy, c[2], c[3]], [1.0; 4])));
            ui.triangles(Some(texture), src, dst, &verts);
        }
    }
}

/// The loading icon: a dial, and a hand that ticks round it.
pub struct Icon {
    size: f32,
    /// By part: its texture, its corners about the hand's pivot, and its turns (degrees, a
    /// step every 1/30 s; none: it stands).
    parts: Vec<(usize, Vec<[f32; 4]>, Vec<f32>)>,
}

type IconPart = (String, Vec<[f32; 4]>, Vec<f32>);

fn parse_icon(text: &str) -> Option<(f32, Vec<IconPart>)> {
    let mut lines = text.lines();
    (lines.next()?.trim() == "icon 1").then_some(())?;
    let mut size = 0.0;
    let mut parts: Vec<IconPart> = Vec::new();
    for l in lines {
        let mut w = l.split_ascii_whitespace();
        match w.next() {
            Some("size") => size = w.next()?.parse().ok()?,
            Some("part") => parts.push((w.next()?.to_string(), Vec::new(), Vec::new())),
            Some("v") => {
                let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
                parts.last_mut()?.1.push(v.try_into().ok()?);
            }
            Some("turn") => parts.last_mut()?.2 = w.filter_map(|x| x.parse().ok()).collect(),
            _ => {}
        }
    }
    (size > 1.0 && !parts.is_empty()).then_some((size, parts))
}

impl Icon {
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Icon> {
        let (size, parts) = parse_icon(&std::fs::read_to_string(dir.join("icon.txt")).ok()?)?;
        let mut loaded: Vec<(String, usize)> = Vec::new();
        let mut out = Vec::new();
        for (file, corners, turns) in parts {
            let t = match loaded.iter().find(|l| l.0 == file) {
                Some(l) => l.1,
                None => {
                    let b = std::fs::read(dir.join(&file)).ok()?;
                    let gl = &r.gl;
                    let t = r.textures.load_dds_smooth(gl, &format!("loading_{file}"), &b)?;
                    loaded.push((file, t));
                    t
                }
            };
            out.push((t, corners, turns));
        }
        Some(Icon { size, parts: out })
    }

    /// Its hand's pivot at `cx, cy`, its dial `wide` pixels wide, `t` seconds in.
    pub fn draw(&self, ui: &mut Ui, cx: f32, cy: f32, wide: f32, t: f32, color: [f32; 4]) {
        let k = wide / self.size;
        for (tex, corners, turns) in &self.parts {
            let a = match turns.len() {
                0 | 1 => 0.0,
                n => {
                    let x = (t.max(0.0) * RATE) % (n - 1) as f32;
                    let i = x as usize;
                    turns[i] + (turns[i + 1] - turns[i]) * (x - i as f32)
                }
            };
            let (s, c) = a.to_radians().sin_cos();
            let verts: Vec<([f32; 4], [f32; 4])> = corners.iter().map(|v| ([cx + (v[0] * c - v[1] * s) * k, cy + (v[0] * s + v[1] * c) * k, v[2], v[3]], color)).collect();
            ui.triangles(Some(*tex), 6, 7, &verts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: &str = "film 1\npart - fx_background.dds 6 7\nv 0 0 0 0\nv 960 0 1 0\nv 0 544 0 1\npart Slide01 @going 1 2\nv 0 0 0 0\nv 960 0 1 0\nv 0 544 0 1\npart Slide02 @coming 1 2\nv 0 600 0 0\nv 960 600 1 0\nv 0 1144 0 1\nrun Left 0.1\nm 1 0 600 0 300 0 100 0 0\nrun Forward 0.0667\nm 1 0 0 0 -300 0 -600\nm 2 0 0 0 -200 0 -600\n";

    #[test]
    fn a_film_is_read_and_its_slides_move() {
        let s = Script::parse(FILM).unwrap();
        assert_eq!((s.parts.len(), s.runs.len(), s.files.len()), (3, 2, 1));
        let f = s.run("Forward").unwrap();
        assert_eq!(f.at(1, 0.0), [0.0, 0.0]);
        assert_eq!(f.at(1, 0.5 / 30.0), [0.0, -150.0]);
        assert_eq!(f.at(2, 9.0), [0.0, -600.0]);
        assert_eq!(f.at(0, 0.03), [0.0, 0.0]);
        // The next slide comes to stand where this one stood.
        assert_eq!(s.parts[2].top + f.at(2, 9.0)[1], 0.0);
    }

    #[test]
    fn a_film_that_lacks_something_is_refused() {
        assert!(Script::parse("").is_none());
        assert!(Script::parse("film 2\n").is_none());
        assert!(Script::parse(&FILM.replace("@coming", "x.dds")).is_none());
        assert!(Script::parse(&FILM.replace("run Forward", "run Onward")).is_none());
        assert!(Script::parse(&FILM.replace("v 960 0 1 0\n", "")).is_none());
    }

    #[test]
    fn an_icon_is_read() {
        let (size, parts) = parse_icon("icon 1\nsize 56.24\npart main_timer.dds\nv 0 0 0 0\nv 1 0 1 0\nv 0 1 0 1\npart main_timer.dds\nv 0 0 0 0\nv 1 0 1 0\nv 0 1 0 1\nturn 0 10 20\n").unwrap();
        assert_eq!((size, parts.len(), parts[0].2.len(), parts[1].2.len()), (56.24, 2, 0, 3));
        assert!(parse_icon("icon 1\nsize 0\n").is_none());
    }
}
