//! The terminals' screen as Fallout 3 shows it (`menus\computers_menu.xml`,
//! `menus\hacking_menu.xml`): the words in the terminal's own font on the green glass of the
//! monitor `meshes\terminals\terminalinterface01.nif`, over the dimmed room [NVForever
//! docs/spec-notes/hacking.md §2, §6, §7: the places, words' order and colours].
//!
//! The original draws the words into a picture on the model's glass. Here they are drawn on
//! the screen where the glass is, and the monitor, cooked without its glass
//! (`nvv-actors --terminal`), over them: its case hides the glass's edges and its glare lies
//! on the words, for one pass less and words as sharp as the Vita's screen has them.
//!
//! What stands where is worked out once ([`menu`], [`dump_at`]) for the drawing and for the
//! finger.

use glam::{Mat4, Vec3};
use nvv_render::actors::PosedView;
use nvv_render::ui::{Align, Ui};
use nvv_render::{Lighting, Renderer};

/// The camera [NVForever hacking.md §7, from the game's `[RenderedTerminal]`: a field of view
/// of 0.15 radians, a little under the model's middle], nearer than the original's so that
/// the words are read on a hand's screen: the case's top and foot are just out of the picture.
const FOV: f32 = 0.15;
const EYE: Vec3 = Vec3::new(0.0, -36.5, -0.42);
/// Where the glass shows through the case, on the screen (x, y, width, height), a little past
/// what the case hides, and the words' box within it.
const GLASS: [f32; 4] = [172.0, 21.0, 616.0, 437.0];
const BOX: [f32; 4] = [200.0, 39.0, 559.0, 398.0];
/// The characters across and the lines down the box holds: the original's 54 of 17 units in
/// 920, and the hacking screen's header, 17 rows and a little.
pub const COLUMNS: usize = 54;
const LINES: f32 = 23.0;
/// The words, a lit cell and the words on it [observed there: strokes 88, 255, 160, blocks
/// 63, 255, 152], the glass in its middle and at its corners (20, 43, 27 and 8, 10, 4 with the
/// glare's own light over them).
const INK: [f32; 4] = [0.345, 1.0, 0.627, 1.0];
const DIM: [f32; 4] = [0.345, 1.0, 0.627, 0.6];
const LIT: [f32; 4] = [0.247, 1.0, 0.596, 1.0];
const ON_LIT: [f32; 4] = [0.02, 0.10, 0.05, 1.0];
/// The words over the menu [observed there: hacking.md §6].
const HEADER: [&str; 2] = ["ROBCO INDUSTRIES UNIFIED OPERATING SYSTEM", "COPYRIGHT 2075-2077 ROBCO INDUSTRIES"];
/// The rows under the header (its three lines and an empty one).
const HEAD: f32 = 4.0;
/// Items shown at once, at most [documented: computers_menu.xml].
const ITEMS: usize = 12;
/// The room is dimmed this much behind the monitor.
const DIMMED: f32 = 0.5;
/// The finger's place to go back: the strip right of the case, where its button is named.
const BACK: [f32; 4] = [840.0, 380.0, 120.0, 164.0];

/// The monitor's model.
pub struct Monitor {
    model: PosedView,
    bones: Vec<Mat4>,
}

impl Monitor {
    /// Reads `actors/terminal.txt` (nvv-actors --terminal) and its model.
    pub fn load(r: &mut Renderer, dir: &std::path::Path) -> Result<Monitor, String> {
        let text = std::fs::read_to_string(dir.join(nvv_cooked::actors::ACTOR_DIR).join("terminal.txt")).map_err(|e| format!("actors/terminal.txt: {e}"))?;
        let set = nvv_cooked::objects::Objects::read(&text);
        let m = set.models.first().ok_or("actors/terminal.txt: no model")?;
        let model = PosedView::load(r, dir, &m.skeleton, &m.model, &[])?;
        let bones = model.pose(None, 0.0, &[]);
        Ok(Monitor { model, bones })
    }

    fn draw(&self, r: &mut Renderer) {
        let viewproj = viewproj();
        // A key light from the upper left in front, the rest ambient, as the lock's.
        let light = Lighting {
            sun_dir: Vec3::new(-40.0, -60.0, 50.0).normalize(),
            sun_col: Vec3::new(0.95, 0.93, 0.88),
            ambient: Vec3::new(0.42, 0.42, 0.44),
            fog_near: 1.0e6,
            fog_far: 2.0e6,
            ..Lighting::default()
        };
        self.model.draw(r, &viewproj, &Mat4::IDENTITY, EYE, &light, &self.bones, true);
    }
}

fn viewproj() -> Mat4 {
    Mat4::perspective_rh_gl(FOV, 960.0 / 544.0, 1.0, 200.0) * Mat4::look_at_rh(EYE, EYE + Vec3::Y, Vec3::Z)
}

/// The font and its cells: the terminals' own (`Fixedsys_Comp_uniform_width`, font 5), else
/// the monospaced one of the menus (3), sized so that the columns and lines fill the box.
#[derive(Clone, Copy, Debug)]
struct Face {
    font: u32,
    scale: f32,
    cell: f32,
    line: f32,
}

impl Face {
    fn of(ui: &Ui) -> Face {
        let font = if ui.measure(5, 1.0, "W") > 0.0 { 5 } else { 3 };
        let (w, size) = (ui.measure(font, 1.0, "W").max(1.0), (ui.baseline(font, 1.0) / 0.8).max(1.0));
        let line = BOX[3] / LINES;
        let scale = (BOX[2] / COLUMNS as f32 / w).min(line * 1.1 / size);
        Face { font, scale, cell: w * scale, line }
    }

    fn y(&self, row: f32) -> f32 {
        BOX[1] + row * self.line
    }

    fn wrap(&self, ui: &Ui, columns: usize, text: &str) -> Vec<String> {
        // Every character of the font is as wide (another script's are not).
        nvv_cooked::text::wrap(text, columns as f32 * self.cell + 0.5, |s| if s.is_ascii() { s.len() as f32 * self.cell } else { ui.measure(self.font, self.scale, s) })
    }
}

/// What a terminal's menu shows.
pub struct Menu<'a> {
    /// "-Server 1-".
    pub server: &'a str,
    pub text: &'a str,
    pub items: &'a [String],
    pub sel: usize,
    /// The last choice's words, at the foot.
    pub result: &'a str,
    /// A note read, in the list's place: its name, its text, the first line shown.
    pub note: Option<(&'a str, &'a str, usize)>,
}

/// The menu laid out: each thing with the row it starts on (in lines from the box's top).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub text: Vec<(f32, String)>,
    /// The line under the welcome text, and how many characters long.
    pub rule: Option<(f32, usize)>,
    /// The items shown: which, their row, their height in rows.
    pub items: Vec<(usize, f32, f32)>,
    /// Whether there are items, or lines of the note, over and under those shown.
    pub more: (bool, bool),
    pub foot: Vec<(f32, String)>,
    /// Lines of the note shown at once and in all.
    pub lines: (usize, usize),
}

/// Lays a menu out; `wrap` splits a text into lines of so many characters.
fn lay(m: &Menu, wrap: &dyn Fn(usize, &str) -> Vec<String>) -> Page {
    let mut p = Page::default();
    if let Some((name, text, from)) = m.note {
        let name = name.trim();
        let all: Vec<String> = (!name.is_empty()).then(|| [name.to_uppercase(), String::new()]).into_iter().flatten().chain(wrap(COLUMNS, text)).collect();
        // The foot: one line for whether it goes on, and one empty over it.
        let shown = (LINES - HEAD) as usize - 2;
        let from = from.min(all.len().saturating_sub(shown));
        p.lines = (shown, all.len());
        p.more = (from > 0, from + shown < all.len());
        p.text = all.into_iter().skip(from).take(shown).enumerate().map(|(k, l)| (HEAD + k as f32, l)).collect();
        return p;
    }
    let mut foot = if m.result.trim().is_empty() { vec![String::new()] } else { wrap(COLUMNS - 2, m.result) };
    foot.truncate(4);
    let bottom = LINES - foot.len() as f32;
    p.foot = foot.into_iter().enumerate().map(|(k, l)| (bottom + k as f32, l)).collect();
    // The welcome text as long as it leaves the list five rows (or as many as it has).
    let mut text = wrap(COLUMNS, m.text);
    while text.last().is_some_and(|l| l.trim().is_empty()) {
        text.pop();
    }
    let least = m.items.len().min(5) as f32;
    text.truncate((bottom - HEAD - 1.5 - least).max(1.0) as usize);
    let mut row = HEAD + text.len() as f32;
    if !text.is_empty() {
        p.rule = Some((row + 0.35, text.iter().map(|l| l.chars().count()).max().unwrap_or(0)));
        row += 0.9;
    }
    p.text = text.into_iter().enumerate().map(|(k, l)| (HEAD + k as f32, l)).collect();
    // The list: its rows wider apart when there is room, for the finger.
    let room = bottom - 0.5 - row;
    let n = m.items.len().min(ITEMS);
    if n == 0 {
        return p;
    }
    let high = (room / n as f32).clamp(1.0, 1.6);
    let shown = ((room / high + 0.01) as usize).clamp(1, n);
    let first = (m.sel.min(m.items.len() - 1) + 1).saturating_sub(shown);
    p.items = (first..first + shown).map(|k| (k, row + (k - first) as f32 * high, high)).collect();
    p.more = (first > 0, first + shown < m.items.len());
    p
}

/// Where everything of a menu stands.
pub fn menu(ui: &Ui, m: &Menu) -> Page {
    let f = Face::of(ui);
    lay(m, &|columns, text| f.wrap(ui, columns, text))
}

/// The item of `p` under a finger.
pub fn item_at(ui: &Ui, p: &Page, x: f32, y: f32) -> Option<usize> {
    let f = Face::of(ui);
    if !(BOX[0] - 24.0..=BOX[0] + BOX[2] + 24.0).contains(&x) {
        return None;
    }
    p.items.iter().find(|(_, row, high)| (f.y(*row)..f.y(row + high)).contains(&y)).map(|i| i.0)
}

/// Whether a finger is on the place to go back.
pub fn back_at(x: f32, y: f32) -> bool {
    x >= BACK[0] && y >= BACK[1]
}

/// The hacking screen's rows: the title and prompt, the attempts, the dump under them; its
/// columns: an address (`0xF650 `) and 12 characters, twice, and the log.
const DUMP: f32 = 5.5;
const ADDRESS: usize = 7;
/// The dump as NVForever's puzzle has it (`fnv_game::hacking`; the caller checks that they
/// are the same): one run of characters, column after column.
pub const DUMP_COLUMNS: usize = 2;
pub const ROWS: usize = 17;
pub const ROW_CHARS: usize = 12;
fn index(c: usize, row: usize, col: usize) -> usize {
    (c * ROWS + row) * ROW_CHARS + col
}
fn column(c: usize) -> usize {
    c * (ADDRESS + ROW_CHARS + 1)
}

/// The dump character under a finger, if any.
pub fn dump_at(ui: &Ui, x: f32, y: f32) -> Option<usize> {
    let f = Face::of(ui);
    cell_at((x - BOX[0]) / f.cell, (y - BOX[1]) / f.line)
}

fn cell_at(x: f32, y: f32) -> Option<usize> {
    let row = (y - DUMP).floor();
    if row < 0.0 || row >= ROWS as f32 {
        return None;
    }
    (0..DUMP_COLUMNS).find_map(|c| {
        let col = (x - (column(c) + ADDRESS) as f32).floor();
        (col >= 0.0 && col < ROW_CHARS as f32).then(|| index(c, row as usize, col as usize))
    })
}

/// The room dimmed and the lit glass, before the words. Without the monitor a plain case.
fn glass(ui: &mut Ui, monitor: bool) {
    let [x, y, w, h] = GLASS;
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, DIMMED]);
    if !monitor {
        for (out, c) in [(34.0, [0.20, 0.21, 0.18]), (30.0, [0.29, 0.30, 0.26]), (8.0, [0.10, 0.11, 0.09])] {
            ui.rect(x - out, y - out, w + 2.0 * out, h + 2.0 * out, [c[0], c[1], c[2], 1.0]);
        }
    }
    // Dark at its edges, lighter inwards.
    ui.rect(x, y, w, h, [0.012, 0.035, 0.012, 1.0]);
    const STEPS: usize = 12;
    for k in 0..STEPS {
        let (dx, dy) = (w * 0.022 * (k + 1) as f32, h * 0.022 * (k + 1) as f32);
        ui.rect(x + dx, y + dy, w - 2.0 * dx, h - 2.0 * dy, [0.055, 0.155, 0.085, 0.16]);
    }
}

/// The screen's lines over the words, then the monitor over it all.
fn finish(ui: &mut Ui, r: &mut Renderer, monitor: Option<&Monitor>) {
    let [x, y, w, h] = GLASS;
    for k in 0..(h / 3.0) as usize {
        ui.rect(x, y + (k * 3) as f32, w, 1.0, [0.0, 0.0, 0.0, 0.22]);
    }
    if let Some(m) = monitor {
        ui.draw(r);
        m.draw(r);
    }
}

/// The buttons, right of the case.
fn hints(ui: &mut Ui, lines: &[&str]) {
    for (k, l) in lines.iter().rev().enumerate() {
        ui.text(3, 902.0, 504.0 - k as f32 * 34.0, 0.8, [0.75, 0.85, 0.78, 0.9], Align::Center, l);
    }
}

/// Draws a terminal's menu; `now` seconds of any clock (the cursor blinks).
pub fn draw_menu(ui: &mut Ui, r: &mut Renderer, monitor: Option<&Monitor>, m: &Menu, now: f32) {
    let (f, p) = (Face::of(ui), menu(ui, m));
    glass(ui, monitor.is_some());
    let middle = BOX[0] + BOX[2] * 0.5;
    for (k, l) in HEADER.iter().copied().chain([m.server]).enumerate() {
        ui.text_plain(f.font, middle, f.y(k as f32), f.scale, INK, Align::Center, l);
    }
    for (row, l) in &p.text {
        ui.text_plain(f.font, BOX[0], f.y(*row), f.scale, INK, Align::Left, l);
    }
    if let Some((row, n)) = p.rule {
        ui.rect(BOX[0], f.y(row), (n as f32 * f.cell).min(BOX[2]), 2.0, INK);
    }
    for &(k, row, high) in &p.items {
        // A row's words in the middle of its height.
        let (top, at) = (f.y(row), f.y(row + (high - 1.0) * 0.5));
        let on = k == m.sel;
        if on {
            ui.rect(BOX[0] - 4.0, top, BOX[2] + 8.0, high * f.line - 1.0, LIT);
        }
        let label = format!("> {}", m.items[k]);
        let label = if label.chars().count() > COLUMNS { label.chars().take(COLUMNS - 3).chain("...".chars()).collect() } else { label };
        ui.text_plain(f.font, BOX[0], at, f.scale, if on { ON_LIT } else { INK }, Align::Left, &label);
    }
    if let (true, Some(first)) = (p.more.0, p.items.first()) {
        ui.text_plain(f.font, BOX[0] + BOX[2], f.y(first.1), f.scale, DIM, Align::Right, "^");
    }
    if let (true, Some(last)) = (p.more.1, p.items.last()) {
        ui.text_plain(f.font, BOX[0] + BOX[2], f.y(last.1), f.scale, DIM, Align::Right, "v");
    }
    if m.note.is_some() {
        let row = LINES - 1.0;
        ui.text_plain(f.font, BOX[0], f.y(row), f.scale, INK, Align::Left, if p.more.1 { "> More..." } else { ">" });
        if !p.more.1 {
            cursor(ui, &f, 2.0, row, now);
        }
    } else {
        for (k, (row, l)) in p.foot.iter().enumerate() {
            if k == 0 {
                ui.text_plain(f.font, BOX[0], f.y(*row), f.scale, INK, Align::Left, ">");
            }
            ui.text_plain(f.font, BOX[0] + 2.0 * f.cell, f.y(*row), f.scale, INK, Align::Left, l);
        }
        if let Some((row, l)) = p.foot.last() {
            cursor(ui, &f, 2.0 + l.chars().count() as f32, *row, now);
        }
    }
    finish(ui, r, monitor);
    match (m.note.is_some(), p.more.1) {
        (true, true) => hints(ui, &["X) More", "O) Back"]),
        (true, false) => hints(ui, &["O) Back"]),
        _ => hints(ui, &["X) Select", "O) Back"]),
    }
    ui.draw(r);
}

/// The block that blinks after the prompt [documented: every 400 ms].
fn cursor(ui: &mut Ui, f: &Face, column: f32, row: f32, now: f32) {
    if (now / 0.4) as i64 % 2 == 0 && column < COLUMNS as f32 {
        ui.rect(BOX[0] + column * f.cell, f.y(row) + 1.0, f.cell, f.line - 3.0, LIT);
    }
}

/// The hacking game as it stands.
pub struct Hack<'a> {
    /// The line under the title.
    pub state: &'a str,
    pub attempts: usize,
    pub chars: &'a [char],
    /// The address of the first row; twelve more a row.
    pub address: u16,
    /// The characters lit (the word or symbol under the cursor) and its words.
    pub lit: std::ops::Range<usize>,
    pub word: &'a str,
    pub log: &'a [String],
}

/// Draws the hacking game as the original lays it out: the header, the attempts left as
/// blocks, two columns of 17 rows (address, 12 characters), the word or symbol under the
/// cursor lit, the log at the right, newest at the foot over the prompt.
pub fn draw_hacking(ui: &mut Ui, r: &mut Renderer, monitor: Option<&Monitor>, h: &Hack, now: f32) {
    let f = Face::of(ui);
    glass(ui, monitor.is_some());
    let line = |ui: &mut Ui, column: usize, row: f32, c: [f32; 4], t: &str| ui.text_plain(f.font, BOX[0] + column as f32 * f.cell, f.y(row), f.scale, c, Align::Left, t);
    line(ui, 0, 0.0, INK, "ROBCO INDUSTRIES (TM) TERMLINK PROTOCOL");
    line(ui, 0, 1.2, INK, h.state);
    let left = format!("{} ATTEMPT(S) LEFT:", h.attempts);
    line(ui, 0, 3.6, INK, &left);
    for k in 0..h.attempts {
        ui.rect(BOX[0] + (left.chars().count() + 1 + 2 * k) as f32 * f.cell, f.y(3.6) + 1.0, f.cell, f.line - 3.0, LIT);
    }
    for c in 0..DUMP_COLUMNS {
        let x0 = column(c);
        for row in 0..ROWS {
            let y = DUMP + row as f32;
            line(ui, x0, y, INK, &format!("0x{:04X}", h.address.wrapping_add(index(c, row, 0) as u16)));
            // Runs of cells lit and not: a line in a few draws, not twelve.
            let at = |col: usize| index(c, row, col);
            let mut col = 0;
            while col < ROW_CHARS {
                let on = h.lit.contains(&at(col));
                let end = (col..ROW_CHARS).find(|&k| h.lit.contains(&at(k)) != on).unwrap_or(ROW_CHARS);
                let text: String = (col..end).filter_map(|k| h.chars.get(at(k))).collect();
                if on {
                    ui.rect(BOX[0] + (x0 + ADDRESS + col) as f32 * f.cell, f.y(y), (end - col) as f32 * f.cell, f.line - 1.0, LIT);
                }
                line(ui, x0 + ADDRESS + col, y, if on { ON_LIT } else { INK }, &text);
                col = end;
            }
        }
    }
    // The log, one row left empty over the prompt.
    let (x, foot) = (column(DUMP_COLUMNS), DUMP + ROWS as f32 - 1.0);
    line(ui, x, foot, INK, &format!(">{}", h.word));
    cursor(ui, &f, (x + 1 + h.word.chars().count()) as f32, foot, now);
    for (k, l) in h.log.iter().rev().take(ROWS - 2).enumerate() {
        line(ui, x, foot - 2.0 - k as f32, INK, l);
    }
    finish(ui, r, monitor);
    hints(ui, &["L/R Column", "X) Enter", "O) Leave"]);
    ui.draw(r);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(columns: usize, text: &str) -> Vec<String> {
        nvv_cooked::text::wrap(text, columns as f32, |s| s.chars().count() as f32)
    }

    fn page(text: &str, items: usize, sel: usize, result: &str, note: Option<(&str, &str, usize)>) -> Page {
        let items: Vec<String> = (0..items).map(|k| format!("Entry {k}")).collect();
        lay(&Menu { server: "-Server 1-", text, items: &items, sel, result, note }, &wrap)
    }

    /// Everything within the box, nothing over anything else.
    fn sound(p: &Page) {
        let mut at = HEAD;
        for (row, l) in &p.text {
            assert!(*row >= at - 0.01 && l.chars().count() <= COLUMNS, "{p:?}");
            at = row + 1.0;
        }
        if let Some((row, _)) = p.rule {
            assert!(row > at && row < p.items.first().map_or(LINES, |i| i.1), "{p:?}");
        }
        for (_, row, high) in &p.items {
            assert!(*row >= at - 0.01, "{p:?}");
            at = row + high;
        }
        for (row, _) in &p.foot {
            assert!(*row >= at - 0.01, "{p:?}");
            at = row + 1.0;
        }
        assert!(at <= LINES + 0.01, "{p:?}");
    }

    #[test]
    fn a_menu_fits_the_glass_and_keeps_the_picked_item_in_sight() {
        let long = "Welcome to the Vault-Tec overseer's system. ".repeat(40);
        for text in ["", "Welcome, Overseer.", "One.\n\nTwo.\n\n", long.as_str()] {
            for items in 0..20 {
                for result in ["", "Door opened.", long.as_str()] {
                    for sel in 0..items.max(1) {
                        let p = page(text, items, sel, result, None);
                        sound(&p);
                        assert!(items == 0 || p.items.iter().any(|i| i.0 == sel), "{sel} of {items}: {p:?}");
                        assert!(p.items.len() >= items.min(5));
                    }
                }
            }
        }
        let p = page("Welcome, Overseer.", 3, 0, "", None);
        assert_eq!((p.items.len(), p.more, p.items[0].2), (3, (false, false), 1.6));
        assert_eq!(page("", 20, 19, "", None).items.len(), ITEMS);
    }

    #[test]
    fn a_note_is_read_to_its_end() {
        let words: Vec<String> = (0..600).map(|k| format!("word{k}")).collect();
        let text = words.join(" ");
        let (mut from, mut read) = (0, String::new());
        for _ in 0..40 {
            let p = page("", 4, 0, "", Some(("Log 7", &text, from)));
            sound(&p);
            assert!(p.items.is_empty());
            read += &p.text.iter().map(|l| l.1.clone()).collect::<Vec<_>>().join(" ");
            read.push(' ');
            if !p.more.1 {
                break;
            }
            from += p.lines.0;
        }
        assert!(words.iter().all(|w| read.contains(&format!("{w} "))), "every word shown");
        assert!(read.starts_with("LOG 7"));
        assert!(!page("", 4, 0, "", Some(("", "Short.", 9))).more.0, "never past its end");
    }

    #[test]
    fn a_finger_finds_the_dump_character_it_is_on() {
        assert_eq!(cell_at(7.5, DUMP + 0.5), Some(index(0, 0, 0)));
        assert_eq!(cell_at(7.0 + 11.5, DUMP + ROWS as f32 - 0.5), Some(index(0, ROWS - 1, ROW_CHARS - 1)));
        assert_eq!(cell_at(20.0 + 7.5, DUMP + 2.5), Some(index(1, 2, 0)));
        for (x, y) in [(3.0, 10.0), (19.5, 10.0), (45.0, 10.0), (10.0, 4.0), (10.0, 30.0)] {
            assert_eq!(cell_at(x, y), None, "{x} {y}");
        }
        // Address, dump twice and the log's 14 characters fit across.
        assert_eq!(column(2) + 14, COLUMNS);
        assert!(DUMP + ROWS as f32 <= LINES);
    }

    /// The glass drawn is behind the case: the model's own glass (x -3.10 to 3.10, z -2.33 to
    /// 2.13) through the camera, and the words' box within it.
    #[test]
    fn the_words_stand_on_the_monitors_glass() {
        let at = |x: f32, y: f32, z: f32| {
            let p = viewproj().project_point3(Vec3::new(x, y, z));
            ((p.x * 0.5 + 0.5) * 960.0, (0.5 - p.y * 0.5) * 544.0)
        };
        let ((l, t), (r, b)) = (at(-3.10, 0.2, 2.13), at(3.10, 0.2, -2.33));
        assert!(l <= GLASS[0] + 12.0 && r >= GLASS[0] + GLASS[2] - 12.0 && t <= GLASS[1] + 8.0 && b >= GLASS[1] + GLASS[3] - 8.0, "{l} {t} {r} {b}");
        assert!(BOX[0] > GLASS[0] + 20.0 && BOX[0] + BOX[2] < GLASS[0] + GLASS[2] - 20.0 && BOX[1] > GLASS[1] + 12.0 && BOX[1] + BOX[3] < GLASS[1] + GLASS[3] - 12.0);
        // The case covers what is drawn past it.
        let ((cl, _), (cr, _)) = (at(-3.63, -0.3, 0.0), at(3.63, -0.3, 0.0));
        assert!(cl < GLASS[0] && cr > GLASS[0] + GLASS[2] && cr < BACK[0] + 4.0, "{cl} {cr}");
    }
}
