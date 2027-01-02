use crate::{Location, Pose, Terrain, TrackStatus, Transform, ViewMode};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};

const MAX_SIDE: usize = 3584;
const MAX_CELLS: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Cell {
    pub wall: u8,
    pub hits: u8,
    pub observed: u8,
}

#[derive(Default, PartialEq, Eq, Debug)]
pub struct CanonicalMap {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) cells: Vec<Cell>,
}

impl CanonicalMap {
    pub fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }
    /// World coordinates of the upper left edge. Cell pitch is two world units.
    pub fn origin(&self) -> (i32, i32) {
        (self.x * 2, self.y * 2)
    }
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }
    pub fn heap_bytes(&self) -> usize {
        self.cells.capacity() * std::mem::size_of::<Cell>()
    }
    pub fn seed(t: &Terrain) -> Result<Self, &'static str> {
        if !t.usable() {
            return Err("insufficient wall evidence in reference");
        }
        let mut map = Self::default();
        if !map.fuse(t, Pose::new(t.mode, (0., 0.), 1.)) {
            return Err("reference exceeds map limit");
        }
        Ok(map)
    }
    pub fn integrate(&mut self, t: &Terrain, result: &Location) -> bool {
        if self.cells.is_empty()
            || result.status != TrackStatus::Locked
            || !result.confident()
            || result.pose.mode != t.mode
            || !t.usable()
        {
            return false;
        }
        self.fuse(t, result.pose)
    }
    fn fuse(&mut self, t: &Terrain, pose: Pose) -> bool {
        let (cx, cy) = pose.view_center_world;
        let s = pose.scale;
        if !(0.25..=3.).contains(&s)
            || !(cx.abs() < 1e7 && cy.abs() < 1e7)
            || pose.mode == ViewMode::Unknown
        {
            return false;
        }
        let (ox, oy) = (cx * 0.5 + t.origin.0 / s, cy * 0.5 + t.origin.1 / s);
        // Use only the bounding box of valid cells when expanding the canvas.
        let (mut l, mut r, mut a, mut b) = (t.width, 0, t.height, 0);
        for (y, row) in t.valid.chunks_exact(t.width).enumerate() {
            if let Some(i) = row.iter().position(|&v| v != 0) {
                l = l.min(i);
                r = r.max(row.iter().rposition(|&v| v != 0).unwrap() + 1);
                a = a.min(y);
                b = y + 1;
            }
        }
        let left = (ox + l as f32 / s).floor() as i32;
        let top = (oy + a as f32 / s).floor() as i32;
        let right = (ox + r as f32 / s).ceil() as i32;
        let bottom = (oy + b as f32 / s).ceil() as i32;
        if !self.expand(left, top, right, bottom) {
            return false;
        }
        let (x, y, w) = (self.x, self.y, self.w);
        // Inverse projection visits each world cell at most once per frame.
        for j in top..bottom {
            let v = ((j as f32 + 0.5 - oy) * s).floor() as i32;
            if v < 0 || v >= t.height as i32 {
                continue;
            }
            for i in left..right {
                let u = ((i as f32 + 0.5 - ox) * s).floor() as i32;
                if u < 0 || u >= t.width as i32 {
                    continue;
                }
                let idx = v as usize * t.width + u as usize;
                if t.valid[idx] == 0 {
                    continue;
                }
                let c = &mut self.cells[(j - y) as usize * w + (i - x) as usize];
                let value = t.walls[idx];
                let weight = c.observed.min(5) as u16;
                c.wall =
                    ((weight * c.wall as u16 + value as u16 + weight / 2) / (weight + 1)) as u8;
                c.observed = c.observed.saturating_add(1);
                if value >= 64 {
                    c.hits = c.hits.saturating_add(1)
                }
            }
        }
        if t.mode == ViewMode::TabMap {
            // Cap the confidence used for matching at the actual projected
            // position. The cap is idempotent and leaves hit counts intact.
            crate::extract::filter_center(
                &mut self.cells,
                w,
                ((x as f32 - cx * 0.5, y as f32 - cy * 0.5), s),
                |c| c.wall != 0,
                |p, indices| indices.iter().all(|&i| p[i].hits == 1),
                42,
                |c| c.wall = c.wall.min(96),
            );
        }
        self.clean();
        true
    }

    fn clean(&mut self) {
        let width = self.w;
        crate::extract::filter_components(
            &mut self.cells,
            width,
            4,
            |c| c.wall != 0,
            |cells, indices, w, h| {
                if indices.iter().any(|&i| cells[i].hits >= 2) {
                    return false;
                }
                if w + h <= 6 || (w + h <= 15 && w.min(h) >= 3 && indices.len() < 16) {
                    return true;
                }
                // An isolated round icon on a long broken stem. Plain narrow
                // lines and components attached to confirmed walls survive.
                if !(14..=28).contains(&w) || !(42..=72).contains(&h) {
                    return false;
                }
                let top = indices[0] / width;
                let mut low = width;
                let mut high = 0;
                let mut head = 0;
                for &i in indices {
                    if i / width - top < h * 2 / 5 {
                        head += 1;
                    } else {
                        low = low.min(i % width);
                        high = high.max(i % width);
                    }
                }
                head >= 50 && high - low <= w / 2
            },
            |c| c.wall = 0,
        );
    }
    fn expand(&mut self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        let (mut x, mut y, mut end_x, mut end_y) = (
            left & !31,
            top & !31,
            (right + 31) & !31,
            (bottom + 31) & !31,
        );
        if !self.cells.is_empty() {
            x = x.min(self.x);
            y = y.min(self.y);
            end_x = end_x.max(self.x + self.w as i32);
            end_y = end_y.max(self.y + self.h as i32);
        }
        let (w, h) = ((end_x - x) as usize, (end_y - y) as usize);
        if w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_CELLS {
            return false;
        }
        if w != self.w || h != self.h {
            let mut cells = vec![Cell::default(); w * h];
            for j in 0..self.h {
                let idx = (j + (self.y - y) as usize) * w + (self.x - x) as usize;
                cells[idx..idx + self.w].copy_from_slice(&self.cells[j * self.w..(j + 1) * self.w]);
            }
            *self = Self { x, y, w, h, cells };
        }
        true
    }

    pub(crate) fn merge(&mut self, src: &Self, tr: Transform) -> bool {
        if !(0.1..=10.).contains(&tr.scale) || !(tr.dx.abs() < 1e7 && tr.dy.abs() < 1e7) {
            return false;
        }
        let (ox, oy) = (
            tr.dx * 0.5 + tr.scale * src.x as f32,
            tr.dy * 0.5 + tr.scale * src.y as f32,
        );
        let (left, top) = (ox.floor() as i32, oy.floor() as i32);
        let right = (ox + tr.scale * src.w as f32).ceil() as i32;
        let bottom = (oy + tr.scale * src.h as f32).ceil() as i32;
        if !self.expand(left, top, right, bottom) {
            return false;
        }
        // Inverse sample the source once, preserving its accumulated evidence.
        for y in top..bottom {
            let v = ((y as f32 + 0.5 - oy) / tr.scale).floor() as i32;
            if !(0..src.h as i32).contains(&v) {
                continue;
            }
            for x in left..right {
                let u = ((x as f32 + 0.5 - ox) / tr.scale).floor() as i32;
                if !(0..src.w as i32).contains(&u) {
                    continue;
                }
                let b = src.cells[v as usize * src.w + u as usize];
                if b.observed == 0 {
                    continue;
                }
                let a = &mut self.cells[(y - self.y) as usize * self.w + (x - self.x) as usize];
                let (na, nb) = (a.observed as u32, b.observed as u32);
                a.wall =
                    ((na * a.wall as u32 + nb * b.wall as u32 + (na + nb) / 2) / (na + nb)) as u8;
                a.hits = a.hits.saturating_add(b.hits);
                a.observed = a.observed.saturating_add(b.observed);
            }
        }
        self.clean();
        true
    }
    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let mut out = BufWriter::new(File::create(path)?);
        self.write_to(&mut out)?;
        out.flush()
    }
    pub(crate) fn write_to(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(b"WRM1")?;
        for n in [self.x, self.y, self.w as i32, self.h as i32] {
            out.write_all(&n.to_le_bytes())?
        }
        for c in &self.cells {
            out.write_all(&[c.wall, c.hits, c.observed])?
        }
        Ok(())
    }
    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut input = BufReader::new(File::open(path)?);
        let map = Self::read_from(&mut input)?;
        if input.read(&mut [0])? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "trailing map data",
            ));
        }
        Ok(map)
    }
    pub(crate) fn read_from(input: &mut impl Read) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid WRM1 snapshot");
        let mut buf = [0; 4];
        input.read_exact(&mut buf)?;
        if &buf != b"WRM1" {
            return Err(invalid());
        }
        let mut num = || -> io::Result<i32> {
            input.read_exact(&mut buf)?;
            Ok(i32::from_le_bytes(buf))
        };
        let (x, y, w, h) = (num()?, num()?, num()? as usize, num()? as usize);
        if w > MAX_SIDE
            || h > MAX_SIDE
            || w * h > MAX_CELLS
            || (w == 0) != (h == 0)
            || x.unsigned_abs() > 6_000_000
            || y.unsigned_abs() > 6_000_000
        {
            return Err(invalid());
        }
        let mut cells = Vec::with_capacity(w * h);
        for _ in 0..w * h {
            let mut b = [0; 3];
            input.read_exact(&mut b)?;
            if b[1] > b[2] || (b[2] == 0 && b[0] != 0) {
                return Err(invalid());
            }
            cells.push(Cell {
                wall: b[0],
                hits: b[1],
                observed: b[2],
            })
        }
        Ok(Self { x, y, w, h, cells })
    }
}
