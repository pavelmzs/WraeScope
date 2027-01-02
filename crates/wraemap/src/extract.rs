use crate::{Point, ViewMode};

pub struct Frame<'a> {
    pub width: usize,
    pub height: usize,
    /// Packed, row-major RGB8.
    pub rgb: &'a [u8],
}

pub trait TerrainExtractor {
    fn extract(&self, frame: Frame<'_>, hint: Option<ViewMode>) -> Result<Terrain, &'static str>;
}

#[derive(Default)]
pub struct Contours;

#[derive(Clone, Debug)]
pub struct Stats {
    pub luminance: [u32; 32],
    pub saturation: [u32; 32],
    pub contrast: [u32; 32],
    pub sobel: [u32; 32],
    pub auto_mode: ViewMode,
}

#[derive(Clone)]
pub struct Terrain {
    pub mode: ViewMode,
    pub stats: Stats,
    pub(crate) width: usize,
    pub(crate) height: usize,
    // Upper left edge relative to view center, in cells at H=720.
    pub(crate) origin: Point,
    pub(crate) walls: Vec<u8>,
    pub(crate) valid: Vec<u8>,
}

impl Terrain {
    /// Custom extractors provide 0..255 confidence and a nonzero validity mask.
    /// One grid cell spans frame_height / 720 screen pixels.
    pub fn new(
        mode: ViewMode,
        size: (usize, usize),
        origin: Point,
        mut walls: Vec<u8>,
        valid: Vec<u8>,
    ) -> Result<Self, &'static str> {
        let (width, height) = size;
        if width == 0
            || width > 2400
            || height == 0
            || height > 720
            || walls.len() != width * height
            || valid.len() != walls.len()
            || !(origin.0.abs() <= 2400. && origin.1.abs() <= 720.)
        {
            return Err("invalid grid");
        }
        for (w, &v) in walls.iter_mut().zip(&valid) {
            if v == 0 {
                *w = 0
            }
        }
        Ok(Self {
            mode,
            width,
            height,
            origin,
            walls,
            valid,
            stats: Stats {
                luminance: [0; 32],
                saturation: [0; 32],
                contrast: [0; 32],
                sobel: [0; 32],
                auto_mode: mode,
            },
        })
    }
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    pub fn origin(&self) -> Point {
        self.origin
    }
    pub fn walls(&self) -> &[u8] {
        &self.walls
    }
    pub fn valid(&self) -> &[u8] {
        &self.valid
    }
    pub fn density(&self) -> f32 {
        self.walls.iter().filter(|&&v| v >= 64).count() as f32
            / self.valid.iter().filter(|&&v| v != 0).count().max(1) as f32
    }
    pub(crate) fn usable(&self) -> bool {
        self.mode != ViewMode::Unknown
            && (0.00065..0.26).contains(&self.density())
            && self.walls.iter().filter(|&&v| v >= 64).take(90).count() >= 90
    }
}

pub(crate) fn tab_roi(x: f32, y: f32) -> bool {
    (0.07..0.86).contains(&x)
        && (0.08..0.97).contains(&y)
        // Buff tooltip and dialogue above, chat and flasks below.
        && !(x < 0.245 && !(0.26..0.48).contains(&y))
        && !(x < 0.33 && y >= 0.55)
        // Quest tracker on the right. Keep the islands immediately to its left.
        && !(x > 0.79 && y < 0.68)
        && !(x > 0.64 && y > 0.77)
        && !(x > 0.68 && y < 0.18)
}

fn quantile(hist: &[u32; 32], p: f32) -> f32 {
    let mut target = (hist.iter().sum::<u32>() as f32 * p) as i64;
    for (i, &n) in hist.iter().enumerate() {
        target -= n as i64;
        if target < 0 {
            return (8 * i + 4) as f32;
        }
    }
    252.
}

// A floating item panel can occupy the newly exposed left strip. Its
// straight border changes brightness across most of the strip at once.
fn left_panel(rgb: &[u8], w: usize, h: usize) -> bool {
    let delta = (h / 360).max(1);
    (h * 26 / 100..h * 48 / 100).any(|y| {
        let mut dark = 0;
        let mut light = 0;
        for n in 0..32 {
            let x = w * (14 + n) / 200;
            let i = 3 * (y * w + x) + 1;
            let d = rgb[i] as i16 - rgb[i + 3 * delta * w] as i16;
            dark += i32::from(d > 24);
            light += i32::from(d < -24);
        }
        dark.max(light) >= 26
    })
}

// Keep the forgiving two-cell neighbourhood for weak, broken coastlines.
fn prune(t: &mut Terrain) -> usize {
    let width = t.width;
    let tab = t.mode == ViewMode::TabMap;
    let count = filter_components(
        &mut t.walls,
        t.width,
        2,
        |&v| v > 0,
        |_, component, w, h| {
            let span = w + h;
            let horizontal_label = w > 40 && h * 6 < w && (h > 2 || component.len() <= w);
            span < 10
                || component.len() < 9
                || component.len() > span * 5
                || horizontal_label
                || (tab
                    && span < 16
                    && component.iter().all(|&i| {
                        (0.42..0.58).contains(&((i % width) as f32 / width as f32))
                            && (281..411).contains(&(i / width))
                    }))
        },
        |v| *v = 0,
    );
    if count == 0 {
        return 0;
    }
    if tab {
        filter_center(
            &mut t.walls,
            t.width,
            (t.origin, 1.),
            |&v| v != 0,
            |_, _| true,
            34,
            |v| *v = 0,
        );
    }
    polish(t)
}

// Inspect only foreground cells. Queue edits so a repair cannot seed another
// repair or turn a corner into a new endpoint in the same pass.
fn polish(t: &mut Terrain) -> usize {
    let p = &t.walls;
    let w = t.width;
    let mut edits = Vec::new();
    let mut count = 0;
    for (i, &v) in p.iter().enumerate() {
        if v == 0 {
            continue;
        }
        count += 1;
        if i < 4 * w || i >= p.len() - 4 * w || i % w < 4 || i % w + 4 >= w {
            continue;
        }
        let neighbours = [
            i - w - 1,
            i - w,
            i - w + 1,
            i - 1,
            i + 1,
            i + w - 1,
            i + w,
            i + w + 1,
        ];
        if neighbours.iter().all(|&j| p[j] == 0) {
            edits.push((i, 0));
            continue;
        }
        for (d, side) in [(1, w), (w, 1)] {
            // Three strong collinear samples on both sides, with clear
            // flanks. Do not join a pair of tips on neighbouring diamonds.
            if v >= 160
                && p[i + d] == 0
                && t.valid[i + d] != 0
                && [i - 2 * d, i - d, i + 2 * d, i + 3 * d, i + 4 * d]
                    .iter()
                    .all(|&j| p[j] >= 160)
                && [i, i + d, i + 2 * d]
                    .iter()
                    .all(|&j| p[j - side] == 0 && p[j + side] == 0)
            {
                edits.push((i + d, v.min(p[i + 2 * d])));
            }
            // Clip only a perpendicular spur on a through line. Both arms
            // must continue for two cells, so an L-shaped corner is safe.
            if [i - side, i + side, i - 2 * side, i + 2 * side]
                .iter()
                .any(|&j| p[j] == 0)
            {
                continue;
            }
            for (back, a, b, c) in [
                (i - d, i + d, i + 2 * d, i + 3 * d),
                (i + d, i - d, i - 2 * d, i - 3 * d),
            ] {
                if p[back] == 0
                    && p[a] != 0
                    && p[c] == 0
                    && [a, b, c]
                        .iter()
                        .all(|&j| p[j - side] == 0 && p[j + side] == 0)
                {
                    edits.push((a, 0));
                    if p[b] != 0 {
                        edits.push((b, 0));
                    }
                }
            }
        }
    }
    for (i, v) in edits {
        if t.walls[i] == 0 && v != 0 {
            count += 1;
        }
        if t.walls[i] != 0 && v == 0 {
            count -= 1;
        }
        t.walls[i] = v;
    }
    count
}

// Work in view coordinates even when the canonical canvas has grown or
// the view has moved. The one-cell rim protects lines leaving the box.
pub(crate) fn filter_center<T: Copy>(
    cells: &mut [T],
    width: usize,
    (origin, scale): (Point, f32),
    present: impl Fn(&T) -> bool,
    eligible: impl Fn(&[T], &[usize]) -> bool,
    min_span: usize,
    edit: impl Fn(&mut T),
) {
    let height = cells.len() / width;
    let bound = |v: f32, offset: f32, max: usize| ((v / scale - offset).round() as usize).min(max);
    // The effect is anchored to the character, with size proportional to
    // screen height. Use strict connectivity only in this smaller region.
    let l = bound(-54., origin.0, width);
    let r = bound(54., origin.0, width);
    let top = bound(-50., origin.1, height);
    let bottom = bound(19., origin.1, height);
    let w = r - l;
    let h = bottom - top;
    if w < 3 || h < 3 {
        return;
    }
    let mut patch = Vec::with_capacity(w * h);
    for y in top..bottom {
        patch.extend_from_slice(&cells[y * width + l..y * width + r]);
    }
    filter_components(
        &mut patch,
        w,
        1,
        present,
        |p, indices, dx, dy| {
            let span = dx + dy;
            // Preserve compact rings, including the island beside the left arc.
            (span as f32 * scale < min_span as f32)
                && !(dx.min(dy) as f32 * scale >= 8. && indices.len() >= span * 2)
                && indices
                    .iter()
                    .all(|&i| (1..w - 1).contains(&(i % w)) && (1..h - 1).contains(&(i / w)))
                && eligible(p, indices)
        },
        edit,
    );
    for (y, row) in (top..bottom).zip(patch.chunks_exact(w)) {
        cells[y * width + l..y * width + r].copy_from_slice(row);
    }
}

pub(crate) fn filter_components<T>(
    cells: &mut [T],
    width: usize,
    radius: usize,
    present: impl Fn(&T) -> bool,
    reject: impl Fn(&[T], &[usize], usize, usize) -> bool,
    clear: impl Fn(&mut T),
) -> usize {
    let height = cells.len() / width;
    let mut seen = vec![false; cells.len()];
    let mut component = Vec::new();
    let mut count = 0;
    for i in 0..cells.len() {
        if !present(&cells[i]) || seen[i] {
            continue;
        }
        component.clear();
        component.push(i);
        seen[i] = true;
        let mut j = 0;
        let (mut left, mut right, mut top, mut bottom) = (width, 0, height, 0);
        while j < component.len() {
            let k = component[j];
            j += 1;
            let (x, y) = (k % width, k / width);
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            for v in y.saturating_sub(radius)..=(y + radius).min(height - 1) {
                for u in x.saturating_sub(radius)..=(x + radius).min(width - 1) {
                    let a = v * width + u;
                    if !seen[a] && present(&cells[a]) {
                        seen[a] = true;
                        component.push(a)
                    }
                }
            }
        }
        if reject(cells, &component, right - left, bottom - top) {
            for &k in &component {
                clear(&mut cells[k])
            }
        } else {
            count += component.len()
        }
    }
    count
}

// The orange player cross is fixed at the Mini center, even in combat.
// Require a small patch of orange, not a single highlight or a solid fill.
fn minimap_marker(rgb: &[u8], w: usize, k: f32) -> bool {
    let offset = (95. * k).round() as usize;
    let radius = (3. * k).round() as usize;
    let mut orange = 0;
    for y in offset - radius..offset + radius {
        for x in w - offset - radius..w - offset + radius {
            let i = 3 * (y * w + x);
            let (r, g, b) = (rgb[i] as i16, rgb[i + 1] as i16, rgb[i + 2] as i16);
            if r > 150 && r - g > 35 && g - b > 35 {
                orange += 1;
            }
        }
    }
    let area = 4 * radius * radius;
    orange * 10 >= area && orange * 2 <= area
}

// A screenshot toolbar can cover the first 54 pixels at 1440p. Detect its
// uniform slate background so uncovered miniatures retain their upper walls.
fn toolbar(rgb: &[u8], w: usize, k: f32) -> bool {
    let mut slate = 0;
    for y in (5..27).step_by(2) {
        for x in (6..185).step_by(3) {
            let i = 3 * ((y as f32 * k) as usize * w + w - 1 - (x as f32 * k) as usize);
            let (r, g, b) = (rgb[i] as i16, rgb[i + 1] as i16, rgb[i + 2] as i16);
            if (21..50).contains(&r) && (3..10).contains(&(g - r)) && (6..=20).contains(&(b - g)) {
                slate += 1;
            }
        }
    }
    slate > 330
}

// Mark bright neutral strokes during extraction, then exclude only dense
// horizontal runs (captions such as the checkpoint name). A few gaps between
// letters are allowed. Short highlights remain valid.
const GLYPH: u8 = 1;
fn mask_captions(t: &mut Terrain) {
    for (row, walls) in t
        .valid
        .chunks_exact_mut(t.width)
        .zip(t.walls.chunks_exact_mut(t.width))
    {
        let mut x = 0;
        while x < row.len() {
            if row[x] != GLYPH {
                x += 1;
                continue;
            }
            let start = x;
            let mut end = x;
            let mut n = 0;
            while x < row.len() && x <= end + 4 {
                if row[x] == GLYPH {
                    end = x;
                    n += 1;
                }
                x += 1;
            }
            if n >= 20 && (24..=120).contains(&(end - start)) {
                row[start..=end].fill(0);
                walls[start..=end].fill(0);
            } else {
                for v in &mut row[start..=end] {
                    if *v == GLYPH {
                        *v = 255;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Pixel {
    l: i16,
    blue: i16,
}

impl TerrainExtractor for Contours {
    fn extract(&self, frame: Frame<'_>, hint: Option<ViewMode>) -> Result<Terrain, &'static str> {
        let Frame {
            width: w,
            height: h,
            rgb,
        } = frame;
        if !(360..=4320).contains(&h) || w < h || w > h * 3 || rgb.len() != w * h * 3 {
            return Err("invalid RGB8 frame or aspect ratio");
        }
        let k = h as f32 / 720.;
        let tw = (w as f32 / k / 2.).round() as usize * 2;
        let mut tab = Terrain::new(
            ViewMode::TabMap,
            (tw, 720),
            (-(tw as f32) * 0.5, -360.),
            vec![0; tw * 720],
            vec![0; tw * 720],
        )?;
        let mut mini = Terrain::new(
            ViewMode::Minimap,
            (180, 180),
            (-90., -90.),
            vec![0; 180 * 180],
            vec![255; 180 * 180],
        )?;
        let panel = left_panel(rgb, w, h);
        for (y, row) in tab.valid.chunks_exact_mut(tw).enumerate() {
            for (x, v) in row.iter_mut().enumerate() {
                let u = x as f32 / tw as f32;
                if (!panel || u >= 0.245) && tab_roi(u, y as f32 / 720.) {
                    *v = 255
                }
            }
        }
        let mut stats = tab.stats.clone();
        let rad = (1.65 * k).round().max(1.) as usize;
        let far = (3.2 * k).round() as usize;
        // Ring of rows keeps temporary memory independent of frame area.
        let rows = 2 * far + 1;
        let mut ring = vec![Pixel { l: 0, blue: 0 }; rows * w];
        let convert = |p: &[u8]| {
            let (r, g, b) = (p[0] as i16, p[1] as i16, p[2] as i16);
            Pixel {
                l: (r * 2 + g * 5 + b) / 8,
                blue: 2 * b - r - g,
            }
        };
        let mut gradients = [0u32; 32];
        for y in (far..h - far).step_by((k * 3.).round().max(1.) as usize) {
            for x in (far..w - far).step_by((k * 3.).round().max(1.) as usize) {
                let at = |x, y| convert(&rgb[3 * (y * w + x)..]).l;
                let d = (at(x + rad, y) - at(x - rad, y)).abs()
                    + (at(x, y + rad) - at(x, y - rad)).abs();
                gradients[(d as usize / 8).min(31)] += 1;
            }
        }
        let norm = quantile(&gradients, 0.85);
        // Both horizontal projections are invariant across scanlines.
        let stride = (2. * k).round().max(1.) as usize;
        let columns: Vec<_> = (far..w - far)
            .map(|x| {
                let tx = ((x as f32 + 0.5 - w as f32 * 0.5) / k + tw as f32 * 0.5).floor() as usize;
                let mx = ((x as f32 + 0.5 - w as f32) / k + 185.).floor() as i32;
                (tx, mx, x.is_multiple_of(stride))
            })
            .collect();
        for row in 0..h {
            for (out, p) in ring[(row % rows) * w..][..w]
                .iter_mut()
                .zip(rgb[row * w * 3..].as_chunks::<3>().0)
            {
                *out = convert(p)
            }
            if row < 2 * far {
                continue;
            }
            let y = row - far;
            let ty = ((y as f32 + 0.5 - h as f32 * 0.5) / k + 360.).floor() as usize;
            let my = ((y as f32 + 0.5) / k - 5.).floor() as i32;
            let at = |x: usize, y: usize| ring[(y % rows) * w + x];
            let sr = (k * 0.55).round().max(1.) as usize;
            for (x, &(tx, mx, sample_x)) in (far..w - far).zip(&columns) {
                let (t, idx) = if (0..180).contains(&mx) && (0..180).contains(&my) {
                    (&mut mini, my as usize * 180 + mx as usize)
                } else if tx < tw && ty < 720 && tab.valid[ty * tw + tx] != 0 {
                    (&mut tab, ty * tw + tx)
                } else {
                    continue;
                };
                let px = at(x, y);
                let p = &rgb[(y * w + x) * 3..];
                let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
                if px.l > 100 && p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) <= 6 {
                    t.valid[idx] = GLYPH;
                }
                let dest = &mut t.walls[idx];
                let l = px.l as f32;
                let sat = (r.max(g).max(b) - r.min(g).min(b)) / (1. + r.max(g).max(b));
                let sample = sample_x && y.is_multiple_of(stride);
                // Soft violet opponent response. Penalize unrelated blue/teal
                // light and highly saturated effects, allow luminance to drift.
                // Warm terrain bleeds more red than green into translucent walls.
                let chroma = (px.blue as f32 * 0.5 + 0.2 * (r - g).max(0.) - 1.3 * (g - r).max(0.))
                    / (l + 0.2 * norm + 12.);
                if !sample && chroma < 0.055 {
                    continue;
                }
                let sobel = |a: usize, b: usize, c: usize, d: usize| {
                    let line = |u, v| at(u + a, v + b).l + 2 * at(u, v).l + at(u - a, v - b).l;
                    (line(x + c, y + d) - line(x - c, y - d)).abs() as f32 * 0.25
                };
                let grad = sobel(sr, 0, 0, sr) + sobel(0, sr, sr, 0);
                let hat = |n: usize| {
                    let mut ridge = 0.;
                    let mut lum = 0.;
                    for (a, b) in [(at(x - n, y), at(x + n, y)), (at(x, y - n), at(x, y + n))] {
                        let v = (px.blue - a.blue.max(b.blue)) as f32 * 0.5;
                        if v > ridge {
                            ridge = v;
                            lum = (2 * px.l - a.l - b.l).abs() as f32 * 0.5
                        }
                    }
                    (ridge, lum)
                };
                let (a, c) = hat(rad);
                let (b2, d) = hat(far);
                let contrast = (a + b2) * 0.5;
                if sample {
                    stats.luminance[l as usize / 8] += 1;
                    stats.saturation[(sat * 32.) as usize] += 1;
                    stats.sobel[(grad as usize / 8).min(31)] += 1;
                    stats.contrast[(contrast as usize / 8).min(31)] += 1;
                }
                let thin = contrast / (norm * 0.18 + l * 0.055 + 4.);
                let edge = ((grad + 0.5 * (c + d)) / (norm + 1.)).min(1.);
                let response = (chroma * 6.).min(1.)
                    * (thin * 0.72).min(1.)
                    * (0.70 + 0.30 * edge)
                    * (1. - ((sat - 0.32) * 5.).clamp(0., 1.));
                if response > 0.34 {
                    *dest = (*dest).max((response * 255.) as u8)
                }
            }
        }
        mask_captions(&mut tab);
        mask_captions(&mut mini);
        if toolbar(rgb, w, k) {
            mini.valid[..23 * 180].fill(0);
            mini.walls[..23 * 180].fill(0);
        }
        let nt = prune(&mut tab);
        let nm = prune(&mut mini);
        stats.auto_mode = if nm >= 90 && minimap_marker(rgb, w, k) {
            ViewMode::Minimap
        } else if nt >= 500 && nt > nm * 2 {
            ViewMode::TabMap
        } else if nm >= 90 {
            ViewMode::Minimap
        } else {
            ViewMode::Unknown
        };
        let mode = hint
            .filter(|&m| m != ViewMode::Unknown)
            .unwrap_or(stats.auto_mode);
        let mut t = if mode == ViewMode::Minimap { mini } else { tab };
        t.mode = mode;
        t.stats = stats;
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_windows_avoid_hud() {
        for (x, y) in [(0.1, 0.35), (0.25, 0.45), (0.34, 0.95), (0.63, 0.96)] {
            assert!(tab_roi(x, y));
        }
        for (x, y) in [
            (0.2, 0.15),
            (0.3, 0.6),
            (0.29, 0.9),
            (0.5, 0.98),
            (0.65, 0.93),
            (0.83, 0.37),
            (0.74, 0.16),
            (0.9, 0.1),
        ] {
            assert!(!tab_roi(x, y));
        }
        let mut rgb = vec![0; 1280 * 720 * 3];
        assert!(!left_panel(&rgb, 1280, 720));
        rgb[3 * 240 * 1280..3 * (240 * 1280 + 310)].fill(120);
        assert!(left_panel(&rgb, 1280, 720));
    }

    #[test]
    fn central_dashes_are_separate_from_the_wall_and_ring() {
        let mut t = Terrain::new(
            ViewMode::TabMap,
            (1280, 720),
            (-640., -360.),
            vec![0; 1280 * 720],
            vec![255; 1280 * 720],
        )
        .unwrap();
        let at = |x: usize, y: usize| y * 1280 + x;
        t.walls[at(500, 360)..at(780, 360)].fill(255);
        t.walls[at(630, 365)..at(649, 365)].fill(255);
        t.walls[at(730, 300)..at(743, 300)].fill(255);
        t.walls[at(830, 500)..at(843, 500)].fill(255);
        for y in 320..344 {
            t.walls[at(598, y)] = 200;
        }
        for i in 0..=10 {
            for (x, y) in [
                (586 + i, 333),
                (586 + i, 343),
                (586, 333 + i),
                (596, 333 + i),
            ] {
                t.walls[at(x, y)] = 200;
            }
        }
        assert_eq!(prune(&mut t), 280 + 13 + 40);
        assert_eq!(t.walls[at(598, 338)], 0);
        assert_eq!(t.walls[at(596, 338)], 200);
        assert_eq!(t.walls[at(640, 360)], 255);
        assert_eq!(t.walls[at(835, 500)], 255);
    }

    #[test]
    fn repairs_respect_corners_gaps_and_invalid_cells() {
        let mut t = Terrain::new(
            ViewMode::Minimap,
            (64, 64),
            (-32., -32.),
            vec![0; 4096],
            vec![255; 4096],
        )
        .unwrap();
        let at = |x: usize, y: usize| y * 64 + x;
        t.walls[at(8, 15)..at(52, 15)].fill(210);
        for x in [15, 24] {
            t.walls[at(x, 15)] = 0;
        }
        t.valid[at(24, 15)] = 0;
        for (x, y) in [(8, 16), (8, 17), (32, 14), (40, 16), (40, 17), (15, 32)] {
            t.walls[at(x, y)] = 210;
        }
        for x in [28, 38] {
            for i in 0..=4 {
                for (u, v) in [
                    (x + i, 36 + i),
                    (x + i, 44 - i),
                    (x - i, 36 + i),
                    (x - i, 44 - i),
                ] {
                    t.walls[at(u, v)] = 210;
                }
            }
        }
        let n = polish(&mut t);
        assert_eq!(n, t.walls.iter().filter(|&&v| v != 0).count());
        for (x, y) in [(15, 15), (8, 17), (32, 40), (34, 40)] {
            assert_eq!(t.walls[at(x, y)], 210);
        }
        for (x, y) in [(24, 15), (32, 14), (40, 16), (40, 17), (15, 32), (33, 40)] {
            assert_eq!(t.walls[at(x, y)], 0);
        }
    }
}
