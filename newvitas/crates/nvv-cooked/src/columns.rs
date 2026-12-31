//! Cooked geometry packed by its columns, exactly as small again (`crate::pack`).
//!
//! A cooked cell is thousands of vertices of 24 bytes each: a place, a normal, a texture
//! place and a colour. Written one after another and compressed as they stand (`NVZ1`) they
//! took 42% of their size, for the bytes that are alike are 24 apart and the same wall stands
//! forty times in a room, too far apart for zlib to see. So before zlib:
//! - places, normals and colours are told from the vertex before, the numbers of a triangle
//!   from the one before;
//! - a run of vertices that was there already, up to [`HISTORY`] back, is told as that;
//! - what is left is written column by column: every first byte, every second one...
//!
//! What comes out again is the file's very bytes (`unpack(pack(x)) == x`), so nothing that
//! reads one knows of it. Half the size of before on Fallout 3's rooms, and quicker to open:
//! there is half as much for the card to read and for zlib to do (2026-12-27).
//!
//! The file: `NVZ2`, the unpacked length (u32), then a zlib stream of sections, each a byte:
//! - 0: the end;
//! - 1: plain bytes: their number (u32), the bytes;
//! - 2 and on: records of [`LAYOUTS`]`[that - 2]`: their number (u32), then for each of the
//!   layout's groups of columns: the runs' length in bytes (u32), the runs (three numbers of 7
//!   bits a byte each: so many new records, so many from before, from how far back), and the
//!   new records' columns.

use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 4] = b"NVZ2";

/// What is done to a column's numbers: nothing, or told from the record before (bytes; 16
/// bits, small ones of either sign small).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    Plain,
    Bytes,
    Words,
}

/// Columns kept together: where in the record they start, how many bytes, and how told.
#[derive(Clone, Copy, Debug)]
struct Group {
    at: usize,
    width: usize,
    told: Told,
    /// The fewest records worth telling as from before.
    least: usize,
}

const fn group(at: usize, width: usize, told: Told, least: usize) -> Group {
    Group { at, width, told, least }
}

struct Layout {
    /// Bytes of a record.
    size: usize,
    groups: &'static [Group],
}

/// A cell's vertex (`crate::pack_vertex`), a triangle's three numbers one by one, an actor
/// model's vertex (`crate::actors::pack_vertex`) and a collision triangle's corner.
const LAYOUTS: &[Layout] = &[
    Layout { size: 24, groups: &[group(0, 8, Told::Words, 4), group(8, 4, Told::Bytes, 6), group(12, 8, Told::Plain, 3), group(20, 4, Told::Bytes, 8)] },
    Layout { size: 2, groups: &[group(0, 2, Told::Words, 24)] },
    Layout { size: 36, groups: &[group(0, 12, Told::Plain, 2), group(12, 4, Told::Bytes, 10), group(16, 8, Told::Plain, 4), group(24, 4, Told::Plain, 16), group(28, 8, Told::Plain, 8)] },
    Layout { size: 12, groups: &[group(0, 12, Told::Plain, 1)] },
];
const CELL_VERTEX: usize = 0;
const INDEX: usize = 1;
const MODEL_VERTEX: usize = 2;
const CORNER: usize = 3;

/// Records a run may be told from how far back: what the reader keeps of them.
const HISTORY: usize = 1 << 16;
/// Records in one section at most: what the reader holds at once.
const SECTION: usize = 1 << 14;

// ---- Writing -------------------------------------------------------------------------------

/// Where the records are in a cooked file's bytes: layout, start, how many. Empty for a file
/// of another kind, or one that is not as it should be.
fn records(raw: &[u8]) -> Vec<(usize, usize, usize)> {
    let u16_at = |o: usize| raw.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |o: usize| raw.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let of = || -> Option<Vec<(usize, usize, usize)>> {
        let mut out = Vec::new();
        match raw.get(..4)? {
            b"NVC1" => {
                let mut o = 32;
                let textures = u32_at(o)?;
                o += 4;
                for _ in 0..textures {
                    o += 2 + u16_at(o)?;
                }
                o += if *raw.get(o)? == 1 { 1 + crate::LAND_VERTS * 4 } else { 1 };
                let batches = u32_at(o)?;
                o += 4;
                for _ in 0..batches {
                    let (nv, ni) = (u32_at(o + 24)?, u32_at(o + 28)?);
                    out.push((CELL_VERTEX, o + 32, nv));
                    out.push((INDEX, o + 32 + nv * crate::VERTEX_BYTES, ni));
                    o += 32 + nv * crate::VERTEX_BYTES + ni * 2;
                }
                (o <= raw.len()).then_some(())?;
            }
            b"NVM1" => {
                let mut o = 6 + u16_at(4)? * 2;
                let textures = u16_at(o)?;
                o += 2;
                for _ in 0..textures {
                    o += 2 + u16_at(o)?;
                }
                o += 24;
                let batches = u32_at(o)?;
                o += 4;
                for _ in 0..batches {
                    let (nv, ni) = (u32_at(o + 4)?, u32_at(o + 8)?);
                    out.push((MODEL_VERTEX, o + 12, nv));
                    out.push((INDEX, o + 12 + nv * crate::actors::VERTEX_BYTES, ni));
                    o += 12 + nv * crate::actors::VERTEX_BYTES + ni * 2;
                }
                (o <= raw.len()).then_some(())?;
            }
            b"NVX2" => {
                let n = u32_at(16)?;
                (24 + n * 36 <= raw.len()).then_some(())?;
                out.push((CORNER, 24, n * 3));
            }
            _ => return None,
        }
        Some(out)
    };
    of().unwrap_or_default()
}

fn number(out: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        out.push((v & 0x7F) as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// One layout's records so far, as its groups tell them, and where each run of a few began.
struct Seen {
    told: Vec<Vec<u8>>,
    /// By a run's hash, the last record it began at (one past it; 0: none).
    began: Vec<Vec<u32>>,
}

const BUCKETS: usize = 1 << 17;

fn hash(b: &[u8]) -> usize {
    let h = b.chunks(8).fold(0xcbf2_9ce4_8422_2325u64, |h, c| {
        let mut x = [0u8; 8];
        x[..c.len()].copy_from_slice(c);
        (h.rotate_left(23) ^ u64::from_le_bytes(x)).wrapping_mul(0x9E37_79B9_7F4A_7C15)
    });
    (h >> 47) as usize
}

fn section(out: &mut Vec<u8>, layout: usize, rows: &[u8], seen: &mut Option<Seen>) {
    let l = &LAYOUTS[layout];
    let n = rows.len() / l.size;
    out.push(layout as u8 + 2);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    let seen = seen.get_or_insert_with(|| Seen { told: vec![Vec::new(); l.groups.len()], began: l.groups.iter().map(|_| vec![0; BUCKETS]).collect() });
    for (k, g) in l.groups.iter().enumerate() {
        let (told, began) = (&mut seen.told[k], &mut seen.began[k]);
        let first = told.len() / g.width;
        let mut before = [0u8; 16];
        for row in rows.chunks_exact(l.size) {
            let r = &row[g.at..g.at + g.width];
            match g.told {
                Told::Plain => told.extend_from_slice(r),
                Told::Bytes => told.extend(r.iter().zip(&before).map(|(a, b)| a.wrapping_sub(*b))),
                Told::Words => {
                    for (a, b) in r.chunks_exact(2).zip(before.chunks_exact(2)) {
                        let d = i16::from_le_bytes([a[0], a[1]]).wrapping_sub(i16::from_le_bytes([b[0], b[1]]));
                        told.extend_from_slice(&(((d << 1) ^ (d >> 15)) as u16).to_le_bytes());
                    }
                }
            }
            before[..g.width].copy_from_slice(r);
        }
        let told = &told[..];
        let w = g.width;
        let end = told.len() / w;
        let at = |i: usize| &told[i * w..(i + 1) * w];
        let mut runs: Vec<u8> = Vec::new();
        let mut fresh: Vec<usize> = Vec::new();
        let (mut i, mut from) = (first, first);
        // A run counts from the `least` records' hash on.
        let key = |i: usize| (i + g.least <= end).then(|| hash(&told[i * w..(i + g.least) * w]));
        while i < end {
            let Some(h) = key(i) else { break };
            let was = began[h] as usize;
            began[h] = i as u32 + 1;
            if was == 0 || i + 1 - was > HISTORY {
                i += 1;
                continue;
            }
            let was = was - 1;
            let long = (0..end - i).take_while(|&j| at(was + j) == at(i + j)).count();
            if long < g.least {
                i += 1;
                continue;
            }
            number(&mut runs, i - from);
            number(&mut runs, long);
            number(&mut runs, i - was);
            fresh.extend(from..i);
            for j in 1..long {
                if let Some(h) = key(i + j) {
                    began[h] = (i + j) as u32 + 1;
                }
            }
            i += long;
            from = i;
        }
        if from < end {
            number(&mut runs, end - from);
            number(&mut runs, 0);
            fresh.extend(from..end);
        }
        out.extend_from_slice(&(runs.len() as u32).to_le_bytes());
        out.extend_from_slice(&runs);
        for b in 0..w {
            out.extend(fresh.iter().map(|&i| told[i * w + b]));
        }
    }
}

/// A cooked file's bytes packed by their columns; None for a kind of file that has none.
pub fn pack(raw: &[u8]) -> Option<Vec<u8>> {
    let records = records(raw);
    if records.is_empty() || raw.len() > u32::MAX as usize {
        return None;
    }
    let mut body: Vec<u8> = Vec::with_capacity(raw.len() / 2);
    let plain = |body: &mut Vec<u8>, b: &[u8]| {
        if !b.is_empty() {
            body.push(1);
            body.extend_from_slice(&(b.len() as u32).to_le_bytes());
            body.extend_from_slice(b);
        }
    };
    let mut seen: Vec<Option<Seen>> = LAYOUTS.iter().map(|_| None).collect();
    let mut o = 0;
    for (layout, at, n) in records {
        plain(&mut body, &raw[o..at]);
        let size = LAYOUTS[layout].size;
        o = at + n * size;
        let most = SECTION * if size < 8 { 4 } else { 1 };
        for rows in raw[at..o].chunks(most * size) {
            section(&mut body, layout, rows, &mut seen[layout]);
        }
    }
    plain(&mut body, &raw[o..]);
    body.push(0);
    let mut out = Vec::with_capacity(body.len() / 2 + 16);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    let mut z = flate2::write::ZlibEncoder::new(out, flate2::Compression::new(9));
    z.write_all(&body).ok()?;
    z.finish().ok()
}

// ---- Reading -------------------------------------------------------------------------------

/// What the reader keeps of one group's records: the last of them, round and round.
#[derive(Default)]
struct Ring {
    b: Vec<u8>,
    /// Records it holds, a power of two, and how many there were in all.
    holds: usize,
    n: usize,
}

impl Ring {
    /// Room for `more` records of `w` bytes beside those a run may reach back to.
    fn room(&mut self, more: usize, w: usize) {
        while self.holds < HISTORY && self.n + more > self.holds {
            // (Nothing has gone round yet: what is there stays where it is.)
            self.holds = (self.holds * 2).max(4096);
            self.b.resize(self.holds * w, 0);
        }
    }
}

/// Reads a file packed by its columns as the bytes it was made of.
pub struct Reader<R: Read> {
    from: R,
    rings: Vec<Vec<Ring>>,
    /// Bytes ready to be read, and how far they are.
    ready: Vec<u8>,
    at: usize,
    /// Plain bytes still to come straight from the stream.
    plain: usize,
    done: bool,
    columns: Vec<u8>,
    runs: Vec<u8>,
}

fn bad(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("packed file: {m}"))
}

impl<R: Read> Reader<R> {
    /// `from`: the unpacked sections.
    pub fn new(from: R) -> Reader<R> {
        Reader { from, rings: LAYOUTS.iter().map(|_| Vec::new()).collect(), ready: Vec::new(), at: 0, plain: 0, done: false, columns: Vec::new(), runs: Vec::new() }
    }

    fn u32(&mut self) -> io::Result<usize> {
        let mut b = [0u8; 4];
        self.from.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b) as usize)
    }

    fn next(&mut self) -> io::Result<()> {
        let mut kind = [0u8; 1];
        self.from.read_exact(&mut kind)?;
        match kind[0] {
            0 => self.done = true,
            1 => self.plain = self.u32()?,
            k => {
                let layout = k as usize - 2;
                let n = self.u32()?;
                if layout >= LAYOUTS.len() || n > SECTION * 4 {
                    return Err(bad("a section of no known kind"));
                }
                self.rows(layout, n)?;
            }
        }
        Ok(())
    }

    fn rows(&mut self, layout: usize, n: usize) -> io::Result<()> {
        let l = &LAYOUTS[layout];
        self.ready.clear();
        self.ready.resize(n * l.size, 0);
        self.at = 0;
        if self.rings[layout].is_empty() {
            self.rings[layout].resize_with(l.groups.len(), Ring::default);
        }
        for (k, g) in l.groups.iter().enumerate() {
            let long = self.u32()?;
            if long > n * 16 + 16 {
                return Err(bad("runs"));
            }
            self.runs.resize(long, 0);
            self.from.read_exact(&mut self.runs)?;
            // The runs, and how many records are new.
            let (mut o, mut total, mut fresh) = (0, 0usize, 0usize);
            let number = |runs: &[u8], o: &mut usize| -> io::Result<usize> {
                let (mut v, mut shift) = (0usize, 0);
                loop {
                    let b = *runs.get(*o).ok_or_else(|| bad("runs"))?;
                    *o += 1;
                    v |= ((b & 0x7F) as usize) << shift;
                    if b < 0x80 {
                        return Ok(v);
                    }
                    shift += 7;
                    if shift > 21 {
                        return Err(bad("runs"));
                    }
                }
            };
            while o < long {
                let new = number(&self.runs, &mut o)?;
                let again = number(&self.runs, &mut o)?;
                if again > 0 {
                    number(&self.runs, &mut o)?;
                }
                (total, fresh) = (total + new + again, fresh + new);
            }
            if total != n {
                return Err(bad("runs"));
            }
            let w = g.width;
            self.columns.resize(fresh * w, 0);
            self.from.read_exact(&mut self.columns)?;
            let ring = &mut self.rings[layout][k];
            ring.room(n, w);
            let mask = ring.holds - 1;
            let start = ring.n;
            let (mut o, mut at, mut new_at) = (0, start, 0);
            while o < long {
                let new = number(&self.runs, &mut o)?;
                let again = number(&self.runs, &mut o)?;
                match w {
                    2 => gather::<2>(&self.columns, fresh, new_at, &mut ring.b, at, mask, new),
                    4 => gather::<4>(&self.columns, fresh, new_at, &mut ring.b, at, mask, new),
                    8 => gather::<8>(&self.columns, fresh, new_at, &mut ring.b, at, mask, new),
                    _ => gather::<12>(&self.columns, fresh, new_at, &mut ring.b, at, mask, new),
                }
                (at, new_at) = (at + new, new_at + new);
                if again > 0 {
                    let back = number(&self.runs, &mut o)?;
                    if back == 0 || back > at || back > ring.holds {
                        return Err(bad("a run from before its beginning"));
                    }
                    let (mut to, mut from, mut left) = (at & mask, (at - back) & mask, again);
                    while left > 0 {
                        // As many at once as neither goes round nor runs into the other.
                        let some = left.min(ring.holds - to).min(ring.holds - from).min(back);
                        ring.b.copy_within(from * w..(from + some) * w, to * w);
                        (to, from, left) = ((to + some) & mask, (from + some) & mask, left - some);
                    }
                    at += again;
                }
            }
            ring.n = at;
            // Into the records, no longer told from the one before.
            let mut out = &mut self.ready[..];
            let mut before = [0u8; 16];
            let mut p = start & mask;
            let mut left = n;
            while left > 0 {
                let some = left.min(ring.holds - p);
                let (now, rest) = out.split_at_mut(some * l.size);
                let told = &ring.b[p * w..(p + some) * w];
                match (g.told, w) {
                    (Told::Plain, 4) => plain::<4>(told, now, l.size, g.at),
                    (Told::Plain, 8) => plain::<8>(told, now, l.size, g.at),
                    (Told::Plain, _) => plain::<12>(told, now, l.size, g.at),
                    (Told::Bytes, _) => {
                        for (r, row) in told.chunks_exact(4).zip(now.chunks_exact_mut(l.size)) {
                            // Four sums at once, each keeping its carry to itself.
                            let (a, b) = (u32::from_le_bytes([r[0], r[1], r[2], r[3]]), u32::from_le_bytes([before[0], before[1], before[2], before[3]]));
                            let s = ((a & 0x7F7F_7F7F) + (b & 0x7F7F_7F7F)) ^ ((a ^ b) & 0x8080_8080);
                            let s = s.to_le_bytes();
                            row[g.at..g.at + 4].copy_from_slice(&s);
                            before[..4].copy_from_slice(&s);
                        }
                    }
                    (Told::Words, 2) => words::<2, 1>(told, now, l.size, g.at, &mut before),
                    (Told::Words, _) => words::<8, 4>(told, now, l.size, g.at, &mut before),
                }
                out = rest;
                p = (p + some) & mask;
                left -= some;
            }
        }
        Ok(())
    }
}

/// `n` new records of `W` columns into the ring: `all` records to a column, from `first` on.
fn gather<const W: usize>(columns: &[u8], all: usize, first: usize, ring: &mut [u8], at: usize, mask: usize, n: usize) {
    let mut done = 0;
    while done < n {
        let to = (at + done) & mask;
        let some = (n - done).min(mask + 1 - to);
        let rows = &mut ring[to * W..(to + some) * W];
        for c in 0..W {
            let col = &columns[c * all + first + done..][..some];
            for (row, b) in rows.chunks_exact_mut(W).zip(col) {
                row[c] = *b;
            }
        }
        done += some;
    }
}

fn plain<const W: usize>(told: &[u8], rows: &mut [u8], size: usize, at: usize) {
    for (r, row) in told.chunks_exact(W).zip(rows.chunks_exact_mut(size)) {
        row[at..at + W].copy_from_slice(r);
    }
}

fn words<const W: usize, const N: usize>(told: &[u8], rows: &mut [u8], size: usize, at: usize, before: &mut [u8; 16]) {
    let mut last: [u16; N] = std::array::from_fn(|k| u16::from_le_bytes([before[k * 2], before[k * 2 + 1]]));
    for (r, row) in told.chunks_exact(W).zip(rows.chunks_exact_mut(size)) {
        let to = &mut row[at..at + W];
        for k in 0..N {
            let z = u16::from_le_bytes([r[k * 2], r[k * 2 + 1]]);
            last[k] = last[k].wrapping_add((z >> 1) ^ (z & 1).wrapping_neg());
            to[k * 2..k * 2 + 2].copy_from_slice(&last[k].to_le_bytes());
        }
    }
    for k in 0..N {
        before[k * 2..k * 2 + 2].copy_from_slice(&last[k].to_le_bytes());
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.at < self.ready.len() {
                let n = buf.len().min(self.ready.len() - self.at);
                buf[..n].copy_from_slice(&self.ready[self.at..self.at + n]);
                self.at += n;
                return Ok(n);
            }
            if self.plain > 0 {
                let n = buf.len().min(self.plain);
                let got = self.from.read(&mut buf[..n])?;
                if got == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.plain -= got;
                return Ok(got);
            }
            if self.done {
                return Ok(0);
            }
            self.next()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AlphaKind, Batch, CookedCell, Tier, NO_CELL};

    /// Numbers with no order to them.
    fn dice(seed: &mut u32) -> u32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        *seed
    }

    /// A room of the same wall over and over, turned and moved, with a crumpled thing between.
    fn room(walls: usize) -> CookedCell {
        let mut seed = 7;
        let wall: Vec<([f32; 3], [f32; 2])> = (0..700).map(|_| ([(dice(&mut seed) % 512) as f32, (dice(&mut seed) % 16) as f32, (dice(&mut seed) % 400) as f32], [dice(&mut seed) as f32 / 1.0e9, dice(&mut seed) as f32 / 3.0e9])).collect();
        let batches = (0..3)
            .map(|b| {
                let (mut vertices, mut indices) = (Vec::new(), Vec::new());
                for k in 0..walls {
                    let first = (vertices.len() / crate::VERTEX_BYTES) as u16;
                    for (p, uv) in &wall {
                        let at = [p[0] + (k % 20) as f32 * 512.0, p[1] + (k / 20) as f32 * 512.0, p[2]];
                        let c = dice(&mut seed) as u8;
                        crate::pack_vertex(&mut vertices, at, [0.0, 1.0, 0.0], *uv, [c, c, c / 2, 255]);
                    }
                    indices.extend((0..698u16).flat_map(|i| [first + i, first + i + 1, first + i + 2]));
                }
                Batch { texture: b, alpha: AlphaKind::Opaque, alpha_ref: 0, tier: Tier::Large, cell: NO_CELL, center: [0.0; 3], radius: 9.0, vertices, indices }
            })
            .collect();
        CookedCell { world: 0x3C, grid: (-4, 7), origin: [1.0, 2.0, 3.0], textures: vec!["a.dds".into(), "b.dds".into(), "c.dds".into()], heights: Some((0..crate::LAND_VERTS).map(|i| i as f32).collect()), batches }
    }

    fn bytes(c: &CookedCell) -> Vec<u8> {
        let mut raw = Vec::new();
        c.write(&mut raw).unwrap();
        raw
    }

    #[test]
    fn a_room_comes_out_byte_for_byte_and_much_smaller() {
        // 63,000 vertices a batch: runs reach back over sections and batches, and round the ring.
        let raw = bytes(&room(90));
        let packed = crate::pack(&raw);
        assert_eq!(&packed[..4], MAGIC);
        assert!(crate::unpack(&packed).unwrap()[..] == raw[..]);
        let plain = crate::pack_plain(&raw);
        assert!(packed.len() * 10 < plain.len() * 6, "{} against {}", packed.len(), plain.len());
        // Read bit by bit, as the Vita does from the card.
        let mut r = Reader::new(flate2::read::ZlibDecoder::new(&packed[8..]));
        let cell = CookedCell::read(&mut r).unwrap();
        assert!(bytes(&cell) == raw);
        assert_eq!(r.read(&mut [0; 9]).unwrap(), 0);
    }

    #[test]
    fn a_file_on_the_card_of_either_kind() {
        let dir = std::env::temp_dir().join(format!("nvv_columns_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw = bytes(&room(4));
        for (name, b) in [("new", crate::pack(&raw)), ("old", crate::pack_plain(&raw)), ("bare", raw.clone())] {
            let path = dir.join(name);
            std::fs::write(&path, &b).unwrap();
            let (cell, size) = CookedCell::from_file(&path).unwrap();
            assert!(size == b.len() && bytes(&cell) == raw, "{name}");
            // One cut short is no cell, and no panic.
            for cut in [8, 9, 40, b.len() / 2, b.len() * 9 / 10] {
                std::fs::write(&path, &b[..cut]).unwrap();
                assert!(CookedCell::from_file(&path).is_err(), "{name} cut at {cut}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn models_collision_and_everything_else() {
        let mut seed = 99;
        let mut batches = Vec::new();
        for n in [0usize, 1, 3, 5000, 20_000] {
            let mut vertices = Vec::new();
            for _ in 0..n {
                let f = |s: &mut u32| dice(s) as f32 / 1.0e8;
                let p = [f(&mut seed), f(&mut seed), f(&mut seed)];
                crate::actors::pack_vertex(&mut vertices, p, [0.0, 0.6, 0.8], [p[0], p[1]], [1, 2, 3, 4], [5, 6, 7, 0], [0.5, 0.25, 0.25, 0.0]);
            }
            let indices = (0..n * 3).map(|_| if n == 0 { 0 } else { (dice(&mut seed) % n as u32) as u16 }).collect();
            batches.push(crate::actors::ActorBatch { texture: 0, alpha: 0, alpha_ref: 0, vertices, indices });
        }
        let m = crate::actors::ModelFile { palette: vec![1, 2, 3], textures: vec!["x.dds".into()], min: [0.0; 3], max: [1.0; 3], batches, ..Default::default() };
        let packed = m.to_packed();
        assert_eq!(&packed[..4], MAGIC);
        assert!(crate::actors::ModelFile::from_bytes(&packed).unwrap() == m);
        let corners: Vec<[f32; 3]> = (0..900).map(|_| [(dice(&mut seed) % 4000) as f32 * 0.37, 1.5, (dice(&mut seed) % 99) as f32]).collect();
        let c = crate::collision::CollisionFile { origin: [4.0; 3], triangles: (0..30_000).map(|_| std::array::from_fn(|_| corners[(dice(&mut seed) % 900) as usize])).collect(), see_through: 5 };
        assert_eq!(&c.to_packed()[..4], MAGIC);
        assert!(crate::collision::CollisionFile::from_bytes(&c.to_packed()).unwrap() == c);
        // Other files as before; those that only look like one as they stand.
        assert!(pack(b"NVK1 a clip").is_none() && pack(b"").is_none() && pack(b"NVC1").is_none() && pack(b"NVM1\xFF\xFF\xFF\xFF").is_none());
        for b in [&b"NVK1 a clip"[..], b"NVC1\x01\0\0\0 and no more", b"NVX2\0\0\0\0\0\0\0\0\0\0\0\0\xFF\xFF\xFF\xFF\0\0\0\0"] {
            assert_eq!(&crate::unpack(&crate::pack(b)).unwrap()[..], b);
        }
    }

    /// Whatever is in the file, it is refused, never a panic nor memory without end.
    #[test]
    fn a_damaged_file_is_refused() {
        let raw = bytes(&room(3));
        let mut body = Vec::new();
        flate2::read::ZlibDecoder::new(&crate::pack(&raw)[8..]).read_to_end(&mut body).unwrap();
        let mut seed = 5;
        for _ in 0..400 {
            let mut b = body.clone();
            for _ in 0..1 + dice(&mut seed) % 4 {
                let k = dice(&mut seed) as usize % b.len().min(if dice(&mut seed) % 2 == 0 { 9000 } else { usize::MAX });
                b[k] = dice(&mut seed) as u8;
            }
            let _ = Reader::new(&b[..]).take(raw.len() as u64 * 2).read_to_end(&mut Vec::new());
        }
    }
}
