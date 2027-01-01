use crate::{CanonicalMap, Point, Pose, Terrain, ViewMode};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default)]
pub struct Hint {
    pub hint_pos: Option<Point>,
    pub hint_scale: Option<f32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackStatus {
    Locked,
    Uncertain,
    Lost,
}
#[derive(Debug, Default)]
pub struct Heatmap {
    pub width: usize,
    pub height: usize,
    pub origin: Point,
    pub step: f32,
    pub scores: Vec<f32>,
}
#[derive(Debug)]
pub struct Location {
    pub pose: Pose,
    pub score: f32,
    pub second_peak_score: f32,
    pub peak_margin: f32,
    pub peak_ratio: f32,
    pub overlap_ratio: f32,
    pub elapsed_ms: f64,
    pub status: TrackStatus,
    pub heatmap: Heatmap,
    pub local_search: bool,
}
impl Location {
    pub(crate) fn confident(&self) -> bool {
        self.score >= 0.46
            && (self.overlap_ratio >= 0.27
                || (self.overlap_ratio >= 0.20 && self.score >= 0.80 && self.peak_ratio >= 4.))
            && self.peak_margin >= 0.085
            && self.peak_ratio >= 1.16
    }
    fn empty(mode: ViewMode) -> Self {
        Self {
            pose: Pose::new(mode, (0., 0.), 1.),
            score: 0.,
            second_peak_score: 0.,
            peak_margin: 0.,
            peak_ratio: 1.,
            overlap_ratio: 0.,
            elapsed_ms: 0.,
            status: TrackStatus::Uncertain,
            heatmap: Heatmap::default(),
            local_search: false,
        }
    }
}

struct Grid {
    w: usize,
    h: usize,
    values: Vec<u8>,
    valid: Vec<u8>,
}
impl Grid {
    fn build(w: usize, h: usize, step: usize, get: impl Fn(usize) -> (u8, u8)) -> Self {
        let (nx, ny) = (w.div_ceil(step), h.div_ceil(step));
        let mut values = vec![0; nx * ny];
        let mut valid = vec![0; nx * ny];
        // At native pitch each bin has just one sample, with unit gain.
        if step == 1 {
            for (i, (v, m)) in values.iter_mut().zip(&mut valid).enumerate() {
                let (wall, mask) = get(i);
                *m = u8::from(mask != 0);
                *v = wall * *m;
            }
        } else {
            for y in 0..ny {
                for x in 0..nx {
                    let mut sum = 0;
                    let mut n = 0;
                    for j in y * step..((y + 1) * step).min(h) {
                        for i in x * step..((x + 1) * step).min(w) {
                            let (v, mask) = get(j * w + i);
                            if mask != 0 {
                                sum += v as usize;
                                n += 1
                            }
                        }
                    }
                    if n > 0 && n * 2 >= step * step {
                        valid[y * nx + x] = 1;
                        values[y * nx + x] = (sum * 2 / (step * 2 + step - 1)).min(255) as u8;
                    }
                }
            }
        }
        // Separable three-tap smoothing with zero contribution outside the mask.
        let mut tmp = vec![0; nx * ny];
        let center = if step == 1 { 2 } else { 6 };
        for ((row, mask), out) in values
            .chunks_exact(nx)
            .zip(valid.chunks_exact(nx))
            .zip(tmp.chunks_exact_mut(nx))
        {
            for i in 0..nx {
                if mask[i] == 0 {
                    continue;
                }
                let a = if i > 0 { row[i - 1] } else { 0 };
                let b = if i + 1 < nx { row[i + 1] } else { 0 };
                out[i] = ((center * row[i] as u16 + a as u16 + b as u16) / (center + 2)) as u8;
            }
        }
        for i in 0..values.len() {
            let a = if i >= nx { tmp[i - nx] } else { 0 };
            let b = tmp.get(i + nx).copied().unwrap_or(0);
            if valid[i] != 0 {
                values[i] = ((center * tmp[i] as u16 + a as u16 + b as u16) / (center + 2)) as u8
            }
        }
        Self {
            w: nx,
            h: ny,
            values,
            valid,
        }
    }
}

// Each row prefix packs 12 bits of observed count and 20 bits of energy.
// MAX_SIDE * 255 fits in 20 bits, so subtracting prefixes is exact.
struct Level {
    map: Grid,
    query: Grid,
    prefix: Vec<u32>,
    observed: usize,
    origin: Point,
}
fn energy(v: u8) -> u32 {
    (v as u32 * v as u32 + 127) / 255
}
impl Level {
    fn new(map: &CanonicalMap, t: &Terrain, step: usize) -> Self {
        let m = Grid::build(map.w, map.h, step, |i| {
            let c = map.cells[i];
            let wall = if c.observed >= 2 && c.hits < 2 {
                (c.wall as u16 * 3 / 4) as u8
            } else {
                c.wall
            };
            (wall, c.observed)
        });
        let query = Grid::build(t.width, t.height, step, |i| (t.walls[i], t.valid[i]));
        let mut prefix = vec![0; (m.w + 1) * m.h];
        let mut observed = 0;
        for y in 0..m.h {
            let mut sum = 0;
            for x in 0..m.w {
                let i = y * m.w + x;
                observed += m.valid[i] as usize;
                sum += ((m.valid[i] as u32) << 20) + energy(m.values[i]);
                prefix[y * (m.w + 1) + x + 1] = sum;
            }
        }
        Self {
            map: m,
            query,
            prefix,
            observed,
            origin: (t.origin.0 / step as f32, t.origin.1 / step as f32),
        }
    }
    // Warp the query once per zoom. Store only valid spans and their nonzero
    // samples. Both norms and the dot product use exactly the same intersection.
    fn warp(&self, s: f32) -> Template {
        let q = &self.query;
        let (ox, oy) = self.origin;
        let mut rows = Vec::new();
        let mut points = Vec::new();
        let mut area = 0;
        let mut mass = 0u64;
        let x0 = (ox / s - 0.5).ceil() as i32;
        let x1 = ((ox + q.w as f32) / s - 0.5).ceil() as i32;
        let y0 = (oy / s - 0.5).ceil() as i32;
        let y1 = ((oy + q.h as f32) / s - 0.5).ceil() as i32;
        let xs: Vec<_> = (x0..x1)
            .map(|x| {
                let u = ((x as f32 + 0.5) * s - ox - 0.5).clamp(0., (q.w - 1) as f32);
                (u.round() as usize, u as usize, u.fract())
            })
            .collect();
        for y in y0..y1 {
            let v = ((y as f32 + 0.5) * s - oy - 0.5).clamp(0., (q.h - 1) as f32);
            let j = v as usize;
            let v0 = &q.values[j * q.w..];
            let v1 = &q.values[(j + 1).min(q.h - 1) * q.w..];
            let mask = &q.valid[v.round() as usize * q.w..];
            let fy = v.fract();
            let mut start = None;
            for (k, &(nearest, i, fx)) in xs.iter().enumerate() {
                let x = x0 + k as i32;
                if mask[nearest] == 0 {
                    if let Some((l, begin)) = start.take() {
                        rows.push(Span {
                            y,
                            l,
                            r: x,
                            begin,
                            end: points.len(),
                        })
                    }
                    continue;
                }
                area += 1;
                start.get_or_insert((x, points.len()));
                let next = (i + 1).min(q.w - 1);
                if (v0[i] | v1[i] | v0[next] | v1[next]) == 0 {
                    continue;
                }
                let a = v0[i] as f32 * (1. - fx) + v0[next] as f32 * fx;
                let b = v1[i] as f32 * (1. - fx) + v1[next] as f32 * fx;
                let val = (a * (1. - fy) + b * fy + 0.5) as u8;
                let e = energy(val);
                if e > 0 {
                    points.push((x, val, e as u8));
                    mass += e as u64
                }
            }
            if let Some((l, begin)) = start {
                rows.push(Span {
                    y,
                    l,
                    r: x1,
                    begin,
                    end: points.len(),
                })
            }
        }
        Template {
            rows,
            points,
            area,
            mass,
        }
    }
    fn score(&self, q: &Template, x: i32, y: i32) -> Peak {
        let m = &self.map;
        let mut hits = 0usize;
        let (mut a, mut b, mut dot) = (0u64, 0u64, 0u64);
        // Rows are ordered. Large reverse templates can extend far outside
        // the canvas, in particular for low zooms.
        let start = if y + q.rows.first().map_or(0, |r| r.y) < 0 {
            q.rows.partition_point(|row| row.y < -y)
        } else {
            0
        };
        for row in &q.rows[start..] {
            let v = (y + row.y) as usize;
            if v >= m.h {
                break;
            }
            let l = (x + row.l).max(0) as usize;
            let r = (x + row.r).clamp(0, m.w as i32) as usize;
            if r <= l {
                continue;
            }
            let idx = v * (m.w + 1);
            let total = self.prefix[idx + r] - self.prefix[idx + l];
            if total == 0 {
                continue;
            }
            hits += (total >> 20) as usize;
            a += (total & 0xfffff) as u64;
            let base = v * m.w;
            let values = &m.values[base..base + m.w];
            let valid = &m.valid[base..base + m.w];
            for &(dx, val, e) in &q.points[row.begin..row.end] {
                let u = (x + dx) as usize;
                if u < m.w {
                    dot += values[u] as u64 * val as u64;
                    b += valid[u] as u64 * e as u64;
                }
            }
        }
        let overlap = hits as f32 / self.observed.min(q.area).max(1) as f32;
        let support = b as f32 / q.mass.max(1) as f32;
        let min_support = 0.19 * (self.observed as f32 / q.area.max(1) as f32).min(1.);
        let score = if overlap < 0.20 || support < min_support || a.min(b) < 400 {
            0.
        } else {
            (dot as f32 / (255. * (a as f32 * b as f32).sqrt())).min(1.)
        };
        Peak {
            x,
            y,
            score,
            overlap,
            ..Peak::default()
        }
    }
}
struct Span {
    y: i32,
    l: i32,
    r: i32,
    begin: usize,
    end: usize,
}
struct Template {
    rows: Vec<Span>,
    points: Vec<(i32, u8, u8)>,
    area: usize,
    mass: u64,
}
#[derive(Clone, Copy, Default, Debug)]
struct Peak {
    x: i32,
    y: i32,
    scale: f32,
    score: f32,
    overlap: f32,
}
impl Peak {
    fn apart(self, other: Self, r: i32) -> bool {
        (self.x - other.x).pow(2) + (self.y - other.y).pow(2) >= r * r
    }
}

// A fixed-zoom sweep shares one warped template across all peaks per level.
fn search(
    map: &CanonicalMap,
    t: &Terrain,
    zooms: &[f32],
    bounds: (f32, f32),
    pos: Option<Point>,
) -> Location {
    let mut result = Location::empty(t.mode);
    result.local_search = pos.is_some();
    let fixed = zooms.len() == 1;
    let level = Level::new(map, t, 8);
    let (mw, mh) = (level.map.w as i32, level.map.h as i32);
    // Positions index the query center in map cells. Include both directions:
    // query center on the map AND map center anywhere on the warped query.
    let min_s = zooms.iter().copied().fold(f32::INFINITY, f32::min);
    let range = |n: i32, origin: f32, len: usize, zoom: f32| {
        let start = (n / 2 - ((origin + len as f32) / zoom).ceil() as i32).min(0);
        let end = (n / 2 - (origin / zoom).floor() as i32 + 1).max(n);
        (start, (end - start) as usize)
    };
    let (left, w) = range(mw, level.origin.0, level.query.w, min_s);
    let (top, h) = range(mh, level.origin.1, level.query.h, min_s);
    let mut heat = Heatmap {
        width: w,
        height: h,
        origin: (
            (map.x + left * 8) as f32 * 2.,
            (map.y + top * 8) as f32 * 2.,
        ),
        step: 16.,
        scores: vec![0.; w * h],
    };
    let mut scales = vec![1.; w * h];
    let mut max_score = 0.0f32;
    for (index, &s) in zooms.iter().enumerate() {
        let template = level.warp(s);
        let (sx, nx) = range(mw, level.origin.0, level.query.w, s);
        let (sy, ny) = range(mh, level.origin.1, level.query.h, s);
        let (x0, y0) = ((sx - left) as usize, (sy - top) as usize);
        for y in y0..y0 + ny {
            if pos.is_some_and(|p| (heat.origin.1 + y as f32 * 16. - p.1).abs() > 128.) {
                continue;
            }
            // Offset alternate zooms by one cell. Every skipped center has
            // a sampled neighbor within the next level's refinement window.
            let stride = if fixed { 1 } else { 2 };
            let phase = (y + index) % stride;
            for x in (x0 + phase..x0 + nx).step_by(stride) {
                if pos.is_some_and(|p| (heat.origin.0 + x as f32 * 16. - p.0).abs() > 128.) {
                    continue;
                }
                let p = level.score(&template, x as i32 + left, y as i32 + top);
                let i = y * w + x;
                if p.score > heat.scores[i] {
                    heat.scores[i] = p.score;
                    scales[i] = s;
                    max_score = max_score.max(p.score);
                }
            }
        }
    }
    if pos.is_some() && max_score < 0.60 {
        return result;
    }
    drop(level);
    let mut coarse = Vec::new();
    for (i, &score) in heat.scores.iter().enumerate() {
        if score <= 0. {
            continue;
        }
        let (x, y) = (i % w, i / w);
        let maximum = (y.saturating_sub(1)..=(y + 1).min(h - 1)).all(|v| {
            (x.saturating_sub(1)..=(x + 1).min(w - 1)).all(|u| heat.scores[v * w + u] <= score)
        });
        if maximum {
            coarse.push(Peak {
                x: x as i32 + left,
                y: y as i32 + top,
                scale: scales[i],
                score,
                ..Peak::default()
            })
        }
    }
    result.heatmap = heat;
    coarse.sort_unstable_by(|a, b| b.score.total_cmp(&a.score));
    let mut peaks = Vec::<Peak>::new();
    for p in coarse {
        if peaks.iter().all(|&other| p.apart(other, 3)) {
            peaks.push(p)
        }
        if peaks.len() == 6 {
            break;
        }
    }
    if peaks.is_empty() {
        result.status = TrackStatus::Lost;
        return result;
    }
    refine(map, t, zooms, bounds, &mut peaks);
    let p = peaks[0];
    let second = peaks
        .iter()
        .find(|&&v| v.apart(p, 24))
        .map_or(0., |v| v.score);
    let center = (((map.x + p.x) * 2) as f32, ((map.y + p.y) * 2) as f32);
    result.pose = Pose::calibrated(t.mode, center, p.scale);
    result.score = p.score;
    result.second_peak_score = second;
    result.peak_margin = p.score - second;
    result.peak_ratio = (p.score + 1e-6) / (second + 1e-6);
    result.overlap_ratio = p.overlap;
    result.status = if result.confident() {
        TrackStatus::Locked
    } else if p.score < 0.20 {
        TrackStatus::Lost
    } else {
        TrackStatus::Uncertain
    };
    result
}

fn refine(
    map: &CanonicalMap,
    t: &Terrain,
    zooms: &[f32],
    (lo, hi): (f32, f32),
    peaks: &mut [Peak],
) {
    let fixed = zooms.len() == 1;
    for (step, ds) in [(4, 0.016), (2, 0.006), (1, 0.0025)] {
        let level = Level::new(map, t, step);
        let shared = fixed.then(|| level.warp(zooms[0]));
        for p in peaks.iter_mut() {
            let mut best = Peak {
                scale: p.scale,
                x: p.x * 2,
                y: p.y * 2,
                ..Peak::default()
            };
            let radius = if fixed { 0 } else { 2 };
            for k in -radius..=radius {
                let s = p.scale * (1. + ds * k as f32);
                if !(lo..=hi).contains(&s) {
                    continue;
                }
                let warped;
                let template = if let Some(q) = &shared {
                    q
                } else {
                    warped = level.warp(s);
                    &warped
                };
                for y in p.y * 2 - 2..=p.y * 2 + 2 {
                    for x in p.x * 2 - 2..=p.x * 2 + 2 {
                        let mut next = level.score(template, x, y);
                        next.scale = s;
                        if next.score > best.score {
                            best = next
                        }
                    }
                }
            }
            *p = best;
        }
        peaks.sort_unstable_by(|a, b| b.score.total_cmp(&a.score));
        // A high fixed-scale score can still hide a few percent of zoom,
        // especially on Mini. Refine only the winning peak on that fast path.
        if fixed && step == 1 && (0.46..0.98).contains(&peaks[0].score) {
            let mut best = peaks[0];
            for ds in [0.016, 0.008, 0.004] {
                let base = best;
                for scale in [base.scale * (1. - ds), base.scale * (1. + ds)] {
                    if !(lo..=hi).contains(&scale) {
                        continue;
                    }
                    let template = level.warp(scale);
                    // Keep the map center aligned when the query is larger.
                    let shift = |v: i32, n: usize, q: usize| {
                        if q as f32 > n as f32 * scale {
                            ((n as f32 * 0.5 - v as f32) * (1. - base.scale / scale)).round() as i32
                        } else {
                            0
                        }
                    };
                    let x = base.x + shift(base.x, level.map.w, level.query.w);
                    let y = base.y + shift(base.y, level.map.h, level.query.h);
                    for j in y - 1..=y + 1 {
                        for i in x - 1..=x + 1 {
                            let p = level.score(&template, i, j);
                            if p.score > best.score {
                                best = Peak { scale, ..p }
                            }
                        }
                    }
                }
            }
            peaks[0] = best;
        }
    }
}

fn locate(map: &CanonicalMap, t: &Terrain, hint: Hint) -> Location {
    if !t.usable() || map.cells.is_empty() {
        return Location::empty(t.mode);
    }
    let (lo, hi) = if t.mode == ViewMode::Minimap {
        (0.36, 1.30)
    } else {
        (0.60, 1.60)
    };
    let scale = hint
        .hint_scale
        .filter(|s| (lo..=hi).contains(s))
        .unwrap_or(1.);
    // A trusted previous zoom can differ from unity (e.g. Mini on a Tab
    // seed). Even a good spatial hint must clear the wide-zoom gate there.
    if hint.hint_pos.is_some() || scale != 1. {
        let local = search(map, t, &[scale], (lo, hi), hint.hint_pos);
        if local.status == TrackStatus::Locked
            && local.score >= 0.65
            && local.overlap_ratio >= 0.27
            && ((0.90..=1.12).contains(&local.pose.scale) || local.peak_ratio >= 1.35)
        {
            return local;
        }
    }
    let fast = search(map, t, &[1.], (lo, hi), None);
    if fast.status == TrackStatus::Locked && fast.score >= 0.55 {
        return fast;
    }
    let narrow = search(
        map,
        t,
        &[0.90, 0.95, 1., 1.05, 1.10, 1.12],
        (0.90, 1.12),
        None,
    );
    if narrow.status == TrackStatus::Locked {
        return narrow;
    }
    let mut zooms = vec![lo, hi, scale];
    for k in -22..=11 {
        let s = 1.05f32.powi(k);
        if (lo..=hi).contains(&s) && !(0.90..=1.12).contains(&s) {
            zooms.push(s);
        }
    }
    // Keep the narrow result for diagnostics if a low-confidence extreme
    // scale merely inflates the apparent overlap.
    let wide = search(map, t, &zooms, (lo, hi), None);
    if wide.status == TrackStatus::Locked
        && wide.score >= 0.60
        && wide.peak_ratio >= 1.35
        && wide.score >= narrow.score + 0.085
    {
        wide
    } else {
        narrow
    }
}

pub fn localize(map: &CanonicalMap, t: &Terrain, hint: Hint) -> Location {
    let start = Instant::now();
    let mut result = locate(map, t, hint);
    result.elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
    result
}
