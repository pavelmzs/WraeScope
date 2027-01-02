//! Sparse coordinates from one user-requested shot. No frame history or tracking thread.
use crate::exped_vision::{ExcludeRect, Frame, PlaqueGeom};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
struct Mark {
    x: i16,
    y: i16,
    blue: bool,
}
#[cfg_attr(feature = "wraemap", derive(Default))]
#[derive(Clone, Debug)]
pub struct Atlas {
    marks: Arc<[Mark]>,
    tab: bool,
    mini: Option<Arc<[u8]>>,
    wall: Option<Arc<WallMask>>,
    cwall: Option<Arc<CrossWall>>,
    tab_ink: usize,
    raw_blue: usize,
    raw_gold: usize,
    dropped_by_cap: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct MapShift {
    pub dx: f32,
    pub dy: f32,
    pub n_marks: usize,
    pub via_wall: bool,
    pub zoom_scale: f32,
    pub tab_pan_risk: bool,
    pub cross_mode: bool,
}

#[cfg_attr(feature = "wraemap", derive(Default))]
#[derive(Clone, Debug)]
pub struct Anchor {
    pub atlas: Atlas,
    pub x: f32,
    pub y: f32,
    pub slots: usize,
    terrain: Option<Arc<Terrain>>,
    pub grad: Option<Arc<GradientField>>,
    pub view_id: Option<u32>,
    pub component_id: Option<u32>,
    pub world_xy: Option<(f32, f32)>,
    pub master_xy: Option<(f32, f32)>,
}

/// Verified PoE2 `Mini -> Tab` map origin offset in 1440p map units (scale is exactly `1.000`).
/// Measured on `switch`: `(-0.6, -18.9)`, `fire_a`: `(-1.1, -18.2)`.
const TAB_MINI_BIAS_X: f32 = -0.8;
const TAB_MINI_BIAS_Y: f32 = -18.5;

/// Compact world-coordinate wall bitmask (`step = 6` map units) used to verify `Mini <-> Tab`
/// marker matches (even with only 3 dots!) without relying on heavily occluded ground pixels.
#[derive(Clone, Debug)]
pub struct CrossWall {
    bits: Box<[u64]>,
    w: usize,
    h: usize,
    rad_x: i32,
    rad_y: i32,
    active: usize,
}

const CW_STEP: i32 = 6;

impl CrossWall {
    pub fn build(f: &Frame, tab: bool, excludes: &[ExcludeRect]) -> Option<Self> {
        let fh = f.h as f32;
        let fw = f.w as f32;
        let (cx, cy, rad_x, rad_y) = if tab {
            (fw * 0.5, fh * 0.5, 564i32, 462i32)
        } else {
            (fw - fh * 0.132, fh * 0.132, 150i32, 150i32)
        };
        let gw = (2 * rad_x / CW_STEP) as usize;
        let gh = (2 * rad_y / CW_STEP) as usize;
        let scale = fh / 1440.0;
        let mut lum = vec![0i32; gw * gh];
        let mut hit = vec![0u8; gw * gh];
        for gy in 0..gh {
            let my = -rad_y + gy as i32 * CW_STEP;
            let py = (cy + my as f32 * scale).round() as i32;
            if py < 0 || py >= f.h as i32 {
                continue;
            }
            for gx in 0..gw {
                let mx = -rad_x + gx as i32 * CW_STEP;
                let px = (cx + mx as f32 * scale).round() as i32;
                if px < 0 || px >= f.w as i32 {
                    continue;
                }
                let mut sum = 0i32;
                let mut cnt = 0i32;
                let mut wall_px = false;
                for dy in -1i32..=1 {
                    let y = (py + dy).clamp(0, f.h as i32 - 1);
                    for dx in -1i32..=1 {
                        let x = (px + dx).clamp(0, f.w as i32 - 1);
                        if excludes.iter().any(|r| r.contains(x, y)) {
                            continue;
                        }
                        let (r, g, b) = f.rgb(x as usize, y as usize);
                        let l = (r as i32 + 2 * g as i32 + b as i32) / 4;
                        sum += l;
                        cnt += 1;
                        if tab {
                            if b >= 135
                                && b >= r.saturating_sub(6)
                                && (b.saturating_sub(g) >= 5
                                    || (r > 160 && g > 160 && r.abs_diff(g) < 20))
                            {
                                wall_px = true;
                            }
                        } else {
                            let sat = r.max(g).max(b) - r.min(g).min(b);
                            if l > 105 && sat < 42 {
                                wall_px = true;
                            }
                        }
                    }
                }
                let i = gy * gw + gx;
                if cnt > 0 {
                    lum[i] = sum / cnt;
                    hit[i] = u8::from(wall_px);
                }
            }
        }
        // Local 5×5 average keeps thin walls elevated above surrounding floor/cave.
        let mut wall = vec![0u8; gw * gh];
        for gy in 0..gh {
            let y0 = gy.saturating_sub(2);
            let y1 = (gy + 3).min(gh);
            for gx in 0..gw {
                let i = gy * gw + gx;
                if hit[i] == 0 {
                    continue;
                }
                let x0 = gx.saturating_sub(2);
                let x1 = (gx + 3).min(gw);
                let mut sum = 0i32;
                let mut cnt = 0i32;
                for yy in y0..y1 {
                    let row = yy * gw;
                    for xx in x0..x1 {
                        sum += lum[row + xx];
                        cnt += 1;
                    }
                }
                let loc = sum / cnt.max(1);
                if (tab && (lum[i] > loc + 12 || loc < 105)) || (!tab && lum[i] > loc + 18) {
                    wall[i] = 1;
                }
            }
        }
        let n_bits = gw * gh;
        let mut bits = vec![0u64; (n_bits + 63) / 64];
        let mut active = 0usize;
        for gy in 0..gh {
            for gx in 0..gw {
                let i = gy * gw + gx;
                let on = wall[i] != 0
                    || (gx > 0 && wall[i - 1] != 0)
                    || (gx + 1 < gw && wall[i + 1] != 0)
                    || (gy > 0 && wall[i - gw] != 0)
                    || (gy + 1 < gh && wall[i + gw] != 0);
                if on {
                    bits[i >> 6] |= 1u64 << (i & 63);
                    active += 1;
                }
            }
        }
        if active < 24 || active * 2 > n_bits {
            return None;
        }
        Some(Self {
            bits: bits.into_boxed_slice(),
            w: gw,
            h: gh,
            rad_x,
            rad_y,
            active,
        })
    }

    #[inline]
    fn get(&self, x: usize, y: usize) -> bool {
        let i = y * self.w + x;
        (self.bits[i >> 6] >> (i & 63)) & 1 != 0
    }

    fn iou_at(&self, tab: &CrossWall, dx_raw: f32, dy_raw: f32, jitter: i32) -> f32 {
        let base_ox = ((dx_raw - self.rad_x as f32 + tab.rad_x as f32) / CW_STEP as f32).round() as i32;
        let base_oy = ((dy_raw - self.rad_y as f32 + tab.rad_y as f32) / CW_STEP as f32).round() as i32;
        let mut best = 0.0f32;
        for jy in -jitter..=jitter {
            for jx in -jitter..=jitter {
                let ox = base_ox + jx;
                let oy = base_oy + jy;
                let x0 = 0i32.max(ox);
                let x1 = (tab.w as i32).min(ox + self.w as i32);
                let y0 = 0i32.max(oy);
                let y1 = (tab.h as i32).min(oy + self.h as i32);
                if x1 <= x0 + 12 || y1 <= y0 + 12 {
                    continue;
                }
                let mut inter = 0u32;
                let mut union = 0u32;
                for y in y0..y1 {
                    let my = (y - oy) as usize;
                    let ty = y as usize;
                    for x in x0..x1 {
                        let a = self.get((x - ox) as usize, my);
                        let b = tab.get(x as usize, ty);
                        if a && b {
                            inter += 1;
                            union += 1;
                        } else if a || b {
                            union += 1;
                        }
                    }
                }
                if union >= 40 {
                    best = best.max(inter as f32 / union as f32);
                }
            }
        }
        best
    }

    pub fn verify_mini_in_tab(&self, tab: &CrossWall, dx_raw: f32, dy_raw: f32) -> bool {
        if self.active < 24 || tab.active < 24 {
            return false;
        }
        let best = self.iou_at(tab, dx_raw, dy_raw, 1);
        if best < 0.14 {
            return false;
        }
        let probes = [
            self.iou_at(tab, dx_raw + 78., dy_raw - 60., 0),
            self.iou_at(tab, dx_raw - 78., dy_raw + 60., 0),
            self.iou_at(tab, dx_raw + 78., dy_raw + 60., 0),
            self.iou_at(tab, dx_raw - 78., dy_raw - 60., 0),
        ];
        let mut sum = 0.0f32;
        let mut cnt = 0.0f32;
        let mut max_p = 0.0f32;
        for p in probes {
            if p > 0.0 {
                sum += p;
                cnt += 1.0;
                max_p = max_p.max(p);
            }
        }
        let mean = if cnt > 0.0 { sum / cnt } else { 0.0 };
        best >= mean * 1.32 && best - mean >= 0.04 && best >= max_p * 1.12
    }
}

/// Accumulated world-frame map markers (`Tab`-centered coordinate system) for one expedition zone.
/// Lets scans recorded on `Mini` stay linked to later `Tab` scans (and vice versa) across the whole map.
#[derive(Clone, Debug, Default)]
pub struct MasterAtlas {
    marks: Vec<Mark>,
    tab_wall: Option<(Arc<CrossWall>, f32, f32)>,
    mini_wall: Option<(Arc<CrossWall>, f32, f32)>,
    seeded: bool,
}

impl MasterAtlas {
    pub fn clear(&mut self) {
        self.marks.clear();
        self.tab_wall = None;
        self.mini_wall = None;
        self.seeded = false;
    }

    pub fn is_empty(&self) -> bool {
        !self.seeded || self.marks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.marks.len()
    }

    fn normalized_marks(atlas: &Atlas) -> Vec<Mark> {
        if atlas.tab {
            atlas.marks.to_vec()
        } else {
            atlas
                .marks
                .iter()
                .map(|m| Mark {
                    x: (m.x as f32 + TAB_MINI_BIAS_X).round() as i16,
                    y: (m.y as f32 + TAB_MINI_BIAS_Y).round() as i16,
                    blue: m.blue,
                })
                .collect()
        }
    }

    /// Match a scan's `Atlas` against the accumulated `MasterAtlas`.
    /// Returns `(dx_world, dy_world, n_marks, pan_risk)` where `world_pt = scan_pt - (dx*13, dy*11)`.
    pub fn localize(&self, atlas: &Atlas) -> Option<(f32, f32, usize, bool)> {
        if !self.seeded || self.marks.len() < 2 || atlas.marks.len() < 2 {
            return None;
        }
        let cur = Self::normalized_marks(atlas);
        let wall_check = |dx_m: f32, dy_m: f32| -> bool {
            if atlas.tab {
                if let (Some(tw), Some((mw, ox, oy))) = (&atlas.cwall, &self.mini_wall) {
                    // `cur` (Tab) = master + (dx_m, dy_m). `mw` (raw Mini) lives at `(ox, oy)` in Master
                    // as bias-normalized coords: `master_pt = mini_raw + bias + (ox, oy)`.
                    // So `tab_pt = master_pt + (dx_m, dy_m) = mini_raw + (bias + ox + dx_m, bias + oy + dy_m)`.
                    let rx = dx_m + ox + TAB_MINI_BIAS_X;
                    let ry = dy_m + oy + TAB_MINI_BIAS_Y;
                    mw.verify_mini_in_tab(tw, rx, ry)
                } else {
                    false
                }
            } else if let (Some(mw), Some((tw, ox, oy))) = (&atlas.cwall, &self.tab_wall) {
                let rx = -dx_m - ox + TAB_MINI_BIAS_X;
                let ry = -dy_m - oy + TAB_MINI_BIAS_Y;
                mw.verify_mini_in_tab(tw, rx, ry)
            } else {
                false
            }
        };
        let (dx, dy, n, pan_risk) = match_mark_sets(&self.marks, &cur, atlas.tab, wall_check)?;
        Some((dx, dy, n, pan_risk))
    }

    /// Align `atlas` into the master frame, merge any new markers, and return `(dx_world, dy_world, pan_risk)`
    /// (where `master_xy = (anchor.x - dx*13, anchor.y - dy*11)`).
    pub fn absorb(&mut self, atlas: &Atlas) -> Option<(f32, f32, bool)> {
        if atlas.marks.is_empty() {
            return None;
        }
        let cur = Self::normalized_marks(atlas);
        if !self.seeded {
            self.seeded = true;
            for m in cur.into_iter().take(256) {
                self.marks.push(m);
            }
            if atlas.tab {
                if let Some(cw) = &atlas.cwall {
                    self.tab_wall = Some((cw.clone(), 0.0, 0.0));
                }
            } else if let Some(cw) = &atlas.cwall {
                self.mini_wall = Some((cw.clone(), 0.0, 0.0));
            }
            return Some((0.0, 0.0, false));
        }
        let (dx, dy, _n, pan_risk) = self.localize(atlas)?;
        // Merge new non-duplicate markers into master frame (subtracting shift `M -> cur`).
        if !pan_risk {
            for m in cur {
                let wx = (m.x as f32 - dx).round() as i16;
                let wy = (m.y as f32 - dy).round() as i16;
                if self.marks.len() >= 256 {
                    break;
                }
                if !self
                    .marks
                    .iter()
                    .any(|e| e.blue == m.blue && (e.x - wx).abs() <= 7 && (e.y - wy).abs() <= 7)
                {
                    self.marks.push(Mark {
                        x: wx,
                        y: wy,
                        blue: m.blue,
                    });
                }
            }
            if atlas.tab {
                if let Some(cw) = &atlas.cwall {
                    self.tab_wall = Some((cw.clone(), -dx, -dy));
                }
            } else if let Some(cw) = &atlas.cwall {
                self.mini_wall = Some((cw.clone(), -dx, -dy));
            }
        }
        Some((dx, dy, pan_risk))
    }
}

/// Rigid `1.0x` subset/overlap translation matcher between two bias-normalized mark sets.
/// Returns `(dx, dy, n_matched, tab_pan_risk)` where `b ≈ a + (dx, dy)`.
fn match_mark_sets(
    a_marks: &[Mark],
    b_marks: &[Mark],
    b_is_tab: bool,
    wall_ok: impl Fn(f32, f32) -> bool,
) -> Option<(f32, f32, usize, bool)> {
    if a_marks.len() < 2 || b_marks.len() < 2 {
        return None;
    }
    let (small, big, flip) = if a_marks.len() <= b_marks.len() {
        (a_marks, b_marks, false)
    } else {
        (b_marks, a_marks, true)
    };
    let mut peaks: Vec<(usize, f32, f32, f32)> = Vec::new(); // (n, dx, dy, mean_err)
    for p in small {
        for q in big.iter().filter(|q| q.blue == p.blue) {
            let (dx0, dy0) = ((q.x - p.x) as f32, (q.y - p.y) as f32);
            let mut used = vec![false; big.len()];
            let mut n = 0usize;
            let mut sx = 0.0f32;
            let mut sy = 0.0f32;
            let mut serr = 0.0f32;
            for u in small {
                let mut best_d = 6.0f32;
                let mut best_j: Option<usize> = None;
                let mut best_dd = (0.0f32, 0.0f32);
                for (j, v) in big.iter().enumerate() {
                    if used[j] || u.blue != v.blue {
                        continue;
                    }
                    let ddx = (v.x - u.x) as f32;
                    let ddy = (v.y - u.y) as f32;
                    let ex = ddx - dx0;
                    let ey = ddy - dy0;
                    if ex.abs() <= 5.5 && ey.abs() <= 5.5 {
                        let d = ex.hypot(ey);
                        if d < best_d {
                            best_d = d;
                            best_j = Some(j);
                            best_dd = (ddx, ddy);
                        }
                    }
                }
                if let Some(j) = best_j {
                    used[j] = true;
                    n += 1;
                    sx += best_dd.0;
                    sy += best_dd.1;
                    serr += best_d;
                }
            }
            if n < 3 {
                continue;
            }
            let (dx, dy) = (sx / n as f32, sy / n as f32);
            let err = serr / n as f32;
            if let Some(ex) = peaks
                .iter_mut()
                .find(|pk| (pk.1 - dx).abs() < 8.0 && (pk.2 - dy).abs() < 8.0)
            {
                if n > ex.0 || (n == ex.0 && err < ex.3) {
                    *ex = (n, dx, dy, err);
                }
            } else {
                peaks.push((n, dx, dy, err));
            }
        }
    }
    if peaks.is_empty() {
        return None;
    }
    peaks.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.3.total_cmp(&b.3)));
    let &(n1, dx_s, dy_s, _err) = peaks.first()?;
    let n2 = peaks.get(1).map_or(0, |p| p.0);
    let (dx, dy) = if flip { (-dx_s, -dy_s) } else { (dx_s, dy_s) };
    let ok = if n1 >= 4 {
        n1 > n2 + 1 || (n1 > n2 && wall_ok(dx, dy))
    } else if n1 == 3 {
        n2 < 3 && wall_ok(dx, dy)
    } else {
        false
    };
    if !ok {
        return None;
    }
    let pan_risk = b_is_tab && (dx.abs() > 160.0 || dy.abs() > 160.0);
    Some((dx, dy, n1, pan_risk))
}

/// Compact `96×54` masked gradient magnitude field (~5.8 KB) for wide-shift (`±40%`) matching.
#[derive(Clone, Debug)]
pub struct GradientField {
    grad: Box<[u8]>,   // GF_W * GF_H
    mask: Box<[u8]>,   // GF_W * GF_H (1 = valid, 0 = masked HUD/plaque/green/overlay)
    coarse_g: Box<[u8]>, // CG_W * CG_H
    coarse_m: Box<[u8]>, // CG_W * CG_H
    pub w: usize,
    pub h: usize,
    pub tab: bool,
}

const GF_W: usize = 96;
const GF_H: usize = 54;
const CG_W: usize = 48;
const CG_H: usize = 27;

#[derive(Clone, Copy, Debug)]
pub struct GradMatch {
    /// Shift of world features from `self` to `curr` in isotropic `1440p` units.
    pub dx_1440: f32,
    pub dy_1440: f32,
    pub score: f32,
    pub gap: f32,
    pub overlap: usize,
}

impl GradientField {
    pub fn build(
        f: &Frame,
        shapes: &[PlaqueGeom],
        excludes: &[ExcludeRect],
        tab: bool,
    ) -> Option<Self> {
        if f.w < GF_W * 4 || f.h < GF_H * 4 {
            return None;
        }
        let fh = f.h as f32;
        let fw = f.w as f32;
        let cw = fw / GF_W as f32;
        let ch = fh / GF_H as f32;
        let mut lum = vec![0u8; GF_W * GF_H];
        let mut mask = vec![1u8; GF_W * GF_H];
        let scale = fh / 1440.0;

        for gy in 0..GF_H {
            let y0 = (gy as f32 * ch).floor() as usize;
            let y1 = (((gy + 1) as f32 * ch).ceil() as usize).min(f.h);
            for gx in 0..GF_W {
                let x0 = (gx as f32 * cw).floor() as usize;
                let x1 = (((gx + 1) as f32 * cw).ceil() as usize).min(f.w);
                let cx = (x0 + x1) as f32 * 0.5;
                let cy = (y0 + y1) as f32 * 0.5;
                let idx = gy * GF_W + gx;

                // Mask fixed HUD: bottom bar, top-left portrait, right HUD (Latency/minimap/quests), center character.
                let is_hud = cy >= fh * 0.85
                    || (cx < fh * 0.21 && cy < fh * 0.08)
                    || (cx >= fw - fh * 0.30 && cy < fh * 0.50)
                    || ((cx - fw * 0.5).abs() < 95.0 * scale
                        && cy > fh * 0.32
                        && cy < fh * 0.52);
                let is_ex = excludes
                    .iter()
                    .any(|r| r.contains(cx as i32, cy as i32) || r.contains(x0 as i32, y0 as i32));
                let is_plaque = shapes.iter().any(|p| {
                    cx >= p.left as f32 - 14.0 * scale
                        && cx <= p.right as f32 + 14.0 * scale
                        && cy >= p.top as f32 - 16.0 * scale
                        && cy <= p.bottom as f32 + 20.0 * scale
                });
                if is_hud || is_ex || is_plaque {
                    mask[idx] = 0;
                    continue;
                }

                let sy = ((y1 - y0) / 4).max(1);
                let sx = ((x1 - x0) / 4).max(1);
                let mut sum = 0u32;
                let mut cnt = 0u32;
                let mut green = 0u32;
                let mut fire = 0u32;
                let mut y = y0;
                while y < y1 {
                    let mut x = x0;
                    while x < x1 {
                        let (r, g, b) = f.rgb(x, y);
                        sum += (r as u32 + 2 * g as u32 + b as u32) / 4;
                        if g as i32 - r.max(b) as i32 > 18 {
                            green += 1;
                        }
                        if r > 170 && r.saturating_sub(g) > 30 && g.saturating_sub(b) > 35 {
                            fire += 1;
                        }
                        cnt += 1;
                        x += sx;
                    }
                    y += sy;
                }
                if cnt == 0 || green * 20 > cnt || fire * 20 > cnt {
                    // > 5% green explosive circle/beam or flickering orange fire pixels: mask out.
                    mask[idx] = 0;
                } else {
                    lum[idx] = (sum / cnt) as u8;
                }
            }
        }

        // Compute local `7×7` high-pass luminance (biased to `u8` around 128, clamped to `±40`).
        // Strongly suppresses vignette and semi-transparent Tab-map haze while preserving terrain
        // hills/valleys across `Tab <-> Mini` (`fire_a`: 0.53 -> 0.64, `switch`: 0.63 -> 0.72,
        // negative max: 0.36 -> 0.22).
        let mut grad = vec![128u8; GF_W * GF_H];
        let mut gmask = vec![0u8; GF_W * GF_H];
        let mut pref_s = vec![0u32; (GF_W + 1) * (GF_H + 1)];
        let mut pref_c = vec![0u32; (GF_W + 1) * (GF_H + 1)];
        let pw = GF_W + 1;
        for gy in 0..GF_H {
            let mut rs = 0u32;
            let mut rc = 0u32;
            for gx in 0..GF_W {
                let i = gy * GF_W + gx;
                if mask[i] != 0 {
                    rs += lum[i] as u32;
                    rc += 1;
                }
                pref_s[(gy + 1) * pw + (gx + 1)] = pref_s[gy * pw + (gx + 1)] + rs;
                pref_c[(gy + 1) * pw + (gx + 1)] = pref_c[gy * pw + (gx + 1)] + rc;
            }
        }
        let rad = 3usize;
        for gy in 0..GF_H {
            let ly0 = gy.saturating_sub(rad);
            let ly1 = (gy + rad + 1).min(GF_H);
            for gx in 0..GF_W {
                let i = gy * GF_W + gx;
                if mask[i] == 0 {
                    continue;
                }
                let lx0 = gx.saturating_sub(rad);
                let lx1 = (gx + rad + 1).min(GF_W);
                let s = pref_s[ly1 * pw + lx1] + pref_s[ly0 * pw + lx0]
                    - pref_s[ly1 * pw + lx0]
                    - pref_s[ly0 * pw + lx1];
                let c = pref_c[ly1 * pw + lx1] + pref_c[ly0 * pw + lx0]
                    - pref_c[ly1 * pw + lx0]
                    - pref_c[ly0 * pw + lx1];
                if c >= 4 {
                    let mean = s as f32 / c as f32;
                    let hp = (lum[i] as f32 - mean).clamp(-40.0, 40.0);
                    grad[i] = (hp + 128.0).round() as u8;
                    gmask[i] = 1;
                }
            }
        }

        // Build `48×27` coarse pyramid.
        let mut coarse_g = vec![0u8; CG_W * CG_H];
        let mut coarse_m = vec![0u8; CG_W * CG_H];
        for cy in 0..CG_H {
            for cx in 0..CG_W {
                let mut sum = 0u32;
                let mut cnt = 0u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let i = (cy * 2 + dy) * GF_W + (cx * 2 + dx);
                        if gmask[i] != 0 {
                            sum += grad[i] as u32;
                            cnt += 1;
                        }
                    }
                }
                if cnt >= 2 {
                    coarse_g[cy * CG_W + cx] = (sum / cnt) as u8;
                    coarse_m[cy * CG_W + cx] = 1;
                }
            }
        }

        Some(Self {
            grad: grad.into_boxed_slice(),
            mask: gmask.into_boxed_slice(),
            coarse_g: coarse_g.into_boxed_slice(),
            coarse_m: coarse_m.into_boxed_slice(),
            w: f.w,
            h: f.h,
            tab,
        })
    }

    fn zncc_at(
        a_g: &[u8],
        a_m: &[u8],
        b_g: &[u8],
        b_m: &[u8],
        gw: usize,
        gh: usize,
        dx: i32,
        dy: i32,
        min_ov: usize,
    ) -> Option<(f32, usize)> {
        let x0 = 0i32.max(-dx);
        let x1 = (gw as i32).min(gw as i32 - dx);
        let y0 = 0i32.max(-dy);
        let y1 = (gh as i32).min(gh as i32 - dy);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (mut n, mut s, mut t, mut ss, mut tt, mut st) =
            (0i64, 0i64, 0i64, 0i64, 0i64, 0i64);
        for y in y0..y1 {
            let ay = y as usize * gw;
            let by = (y + dy) as usize * gw;
            for x in x0..x1 {
                let ai = ay + x as usize;
                let bi = by + (x + dx) as usize;
                if a_m[ai] == 0 || b_m[bi] == 0 {
                    continue;
                }
                let a = a_g[ai] as i64;
                let b = b_g[bi] as i64;
                n += 1;
                s += a;
                t += b;
                ss += a * a;
                tt += b * b;
                st += a * b;
            }
        }
        let nu = n as usize;
        if nu < min_ov {
            return None;
        }
        let n_f = n as f64;
        let va = n_f * ss as f64 - (s as f64).powi(2);
        let vb = n_f * tt as f64 - (t as f64).powi(2);
        // Variance floor (`std >= 4.0`) rejects blank caves/fog/snow.
        if va < 16.0 * n_f * n_f || vb < 16.0 * n_f * n_f {
            return None;
        }
        let score = ((n_f * st as f64 - s as f64 * t as f64) / (va * vb).sqrt()) as f32;
        Some((score, nu))
    }

    pub fn shift_to(&self, curr: &Self) -> Option<GradMatch> {
        let max_cdx = (CG_W as f32 * 0.40).round() as i32; // ±19
        let max_cdy = (CG_H as f32 * 0.40).round() as i32; // ±11
        let mut peaks: Vec<(f32, i32, i32)> = Vec::new();
        // Suppression radius `~0.08 * H` in coarse cells (aspect-aware).
        let sup_x = (0.08 * curr.h as f32 / (curr.w as f32 / CG_W as f32)).max(2.0);
        let sup_y = (0.08 * CG_H as f32).max(2.0);

        for dy in -max_cdy..=max_cdy {
            for dx in -max_cdx..=max_cdx {
                let Some((sc, _)) = Self::zncc_at(
                    &self.coarse_g,
                    &self.coarse_m,
                    &curr.coarse_g,
                    &curr.coarse_m,
                    CG_W,
                    CG_H,
                    dx,
                    dy,
                    115,
                ) else {
                    continue;
                };
                if sc < 0.25 {
                    continue;
                }
                if let Some(p) = peaks.iter_mut().find(|p| {
                    ((dx - p.1) as f32 / sup_x).hypot((dy - p.2) as f32 / sup_y) <= 1.0
                }) {
                    if sc > p.0 {
                        *p = (sc, dx, dy);
                    }
                } else {
                    peaks.push((sc, dx, dy));
                }
            }
        }
        peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
        if peaks.is_empty() {
            return None;
        }

        // Refine top 3 coarse peaks on `96×54`.
        let mut refined: Vec<(f32, i32, i32, usize)> = Vec::new();
        for &(_, cdx, cdy) in peaks.iter().take(3) {
            let (mut best_s, mut best_dx, mut best_dy, mut best_ov) = (-1.0f32, cdx * 2, cdy * 2, 0usize);
            for dy in (cdy * 2 - 3)..=(cdy * 2 + 3) {
                for dx in (cdx * 2 - 3)..=(cdx * 2 + 3) {
                    if let Some((sc, ov)) = Self::zncc_at(
                        &self.grad,
                        &self.mask,
                        &curr.grad,
                        &curr.mask,
                        GF_W,
                        GF_H,
                        dx,
                        dy,
                        480,
                    ) {
                        if sc > best_s {
                            best_s = sc;
                            best_dx = dx;
                            best_dy = dy;
                            best_ov = ov;
                        }
                    }
                }
            }
            if best_ov >= 480 {
                refined.push((best_s, best_dx, best_dy, best_ov));
            }
        }
        refined.sort_by(|a, b| b.0.total_cmp(&a.0));
        let &(best_s, best_dx, best_dy, ov) = refined.first()?;
        // Second-peak score from refined list or next distinct coarse peak.
        let second = refined
            .iter()
            .skip(1)
            .find(|p| {
                ((p.1 - best_dx) as f32 / (sup_x * 2.0))
                    .hypot((p.2 - best_dy) as f32 / (sup_y * 2.0))
                    > 1.0
            })
            .map(|p| p.0)
            .unwrap_or(0.0);
        let gap = best_s - second;
        let any_tab = self.tab || curr.tab;
        // On real PoE2 `Tab <-> Mini` pairs (verified on `switch_tab.png` vs `switch_mini.png`:
        // `zncc=0.626`, `second=0.318`, `gap=0.308`, `ov=3129`), the semi-transparent Tab blueprint
        // lowers peak ZNCC slightly while leaving a massive uniqueness gap and large overlap.
        let strong_tab_match = any_tab
            && ov >= 1200
            && best_s >= 0.50
            && gap >= 0.16
            && second <= best_s * 0.65;
        let tab_bump = if any_tab { 0.04 } else { 0.0 };
        let ok = strong_tab_match
            || if ov >= 750 {
                best_s >= 0.62 + tab_bump && gap >= 0.10 && second <= best_s * 0.84
            } else {
                best_s >= 0.70 + tab_bump && gap >= 0.14 && second <= best_s * 0.80
            };
        if !ok {
            return None;
        }

        // Parabolic sub-cell refinement around `(best_dx, best_dy)`.
        let f_at = |dx: i32, dy: i32| {
            Self::zncc_at(&self.grad, &self.mask, &curr.grad, &curr.mask, GF_W, GF_H, dx, dy, 480)
                .map_or(best_s, |v| v.0)
        };
        let para = |l: f32, c: f32, r: f32| -> f32 {
            let denom = l - 2.0 * c + r;
            if denom.abs() < 1e-4 {
                0.0
            } else {
                (0.5 * (l - r) / denom).clamp(-0.5, 0.5)
            }
        };
        let sub_x = para(f_at(best_dx - 1, best_dy), best_s, f_at(best_dx + 1, best_dy));
        let sub_y = para(f_at(best_dx, best_dy - 1), best_s, f_at(best_dx, best_dy + 1));

        let cell_w_1440 = (curr.w as f32 / GF_W as f32) * (1440.0 / curr.h as f32);
        let cell_h_1440 = (curr.h as f32 / GF_H as f32) * (1440.0 / curr.h as f32);
        Some(GradMatch {
            dx_1440: (best_dx as f32 + sub_x) * cell_w_1440,
            dy_1440: (best_dy as f32 + sub_y) * cell_h_1440,
            score: best_s,
            gap,
            overlap: ov,
        })
    }
}

/// Compact `128×128` max-pooled & dilated map-wall bitmask (2 KB).
/// Automatically discarded (`None`) when `active_bits > 25%` (bright rock/snow noise).
#[derive(Clone, Debug)]
pub struct WallMask {
    bits: Box<[u64]>, // 256 u64 = 16384 bits = 128×128
    pub active_bits: usize,
    pub tab: bool,
}

const WM_SZ: usize = 128;

impl WallMask {
    pub fn build(f: &Frame, tab: bool, excludes: &[ExcludeRect]) -> Option<Self> {
        let fh = f.h as f32;
        let fw = f.w as f32;
        let (x0, y0, x1, y1) = if tab {
            (
                (fw * 0.5 - fh * 0.39).max(0.0) as usize,
                (fh * 0.11).max(0.0) as usize,
                (fw * 0.5 + fh * 0.39).min(fw) as usize,
                (fh * 0.89).min(fh) as usize,
            )
        } else {
            (
                (fw - fh * 0.256).max(0.0) as usize,
                (fh * 0.008) as usize,
                fw as usize,
                (fh * 0.256) as usize,
            )
        };
        if x1 <= x0 + 64 || y1 <= y0 + 64 {
            return None;
        }
        // Build `128×128` mean luminance + local background average via box filter.
        let cw = (x1 - x0) as f32 / WM_SZ as f32;
        let ch = (y1 - y0) as f32 / WM_SZ as f32;
        let mut mean_l = vec![0u8; WM_SZ * WM_SZ];
        let mut raw_hit = vec![0u8; WM_SZ * WM_SZ];
        let step_px = (fh / 1124.0).round().max(1.0) as usize;
        for gy in 0..WM_SZ {
            let py0 = y0 + (gy as f32 * ch).floor() as usize;
            let py1 = (y0 + ((gy + 1) as f32 * ch).ceil() as usize).min(y1);
            for gx in 0..WM_SZ {
                let px0 = x0 + (gx as f32 * cw).floor() as usize;
                let px1 = (x0 + ((gx + 1) as f32 * cw).ceil() as usize).min(x1);
                let mut sum = 0u32;
                let mut cnt = 0u32;
                let mut bright_lowsat = false;
                let mut y = py0;
                while y < py1 {
                    let mut x = px0;
                    while x < px1 {
                        if !excludes.iter().any(|r| r.contains(x as i32, y as i32)) {
                            let (r, g, b) = f.rgb(x, y);
                            let l = (r as u32 + 2 * g as u32 + b as u32) / 4;
                            let sat = r.max(g).max(b) - r.min(g).min(b);
                            sum += l;
                            cnt += 1;
                            if tab {
                                // Strongly enhance PoE2's crisp lavender/cool-white Tab map outline lines
                                // (ignores brown/red/green terrain beneath!).
                                if b >= 140
                                    && b >= r.saturating_sub(4)
                                    && (b.saturating_sub(g) >= 5
                                        || (r > 165 && g > 165 && r.abs_diff(g) < 18))
                                {
                                    bright_lowsat = true;
                                }
                            } else if l > 110 && sat < 38 {
                                bright_lowsat = true;
                            }
                        }
                        x += step_px;
                    }
                    y += step_px;
                }
                let i = gy * WM_SZ + gx;
                if cnt > 0 {
                    mean_l[i] = (sum / cnt) as u8;
                    raw_hit[i] = u8::from(bright_lowsat);
                }
            }
        }
        // Keep only thin walls elevated above local `7×7` neighborhood (`~15×15` at lower res).
        let mut wall = vec![0u8; WM_SZ * WM_SZ];
        for gy in 0..WM_SZ {
            for gx in 0..WM_SZ {
                let i = gy * WM_SZ + gx;
                if raw_hit[i] == 0 {
                    continue;
                }
                let mut sum = 0u32;
                let mut cnt = 0u32;
                let ly0 = gy.saturating_sub(3);
                let ly1 = (gy + 4).min(WM_SZ);
                let lx0 = gx.saturating_sub(3);
                let lx1 = (gx + 4).min(WM_SZ);
                for yy in ly0..ly1 {
                    for xx in lx0..lx1 {
                        sum += mean_l[yy * WM_SZ + xx] as u32;
                        cnt += 1;
                    }
                }
                let loc = (sum / cnt.max(1)) as i32;
                if tab {
                    // Thin blueprint lines stand out clearly above their local 7×7 neighborhood.
                    if mean_l[i] as i32 > loc + 14 || loc < 105 {
                        wall[i] = 1;
                    }
                } else if mean_l[i] as i32 > loc + 22 {
                    wall[i] = 1;
                }
            }
        }
        // 1-cell cross dilation + pack into bitmask.
        let mut bits = vec![0u64; (WM_SZ * WM_SZ) / 64];
        let mut active = 0usize;
        for gy in 0..WM_SZ {
            for gx in 0..WM_SZ {
                let on = wall[gy * WM_SZ + gx] != 0
                    || (gx > 0 && wall[gy * WM_SZ + gx - 1] != 0)
                    || (gx + 1 < WM_SZ && wall[gy * WM_SZ + gx + 1] != 0)
                    || (gy > 0 && wall[(gy - 1) * WM_SZ + gx] != 0)
                    || (gy + 1 < WM_SZ && wall[(gy + 1) * WM_SZ + gx] != 0);
                if on {
                    let i = gy * WM_SZ + gx;
                    bits[i >> 6] |= 1u64 << (i & 63);
                    active += 1;
                }
            }
        }
        // Reject polluted masks (e.g. bright snow/rock giving ~36% bits on ss5.png).
        if active < 80 || active * 4 > WM_SZ * WM_SZ {
            return None;
        }
        Some(Self {
            bits: bits.into_boxed_slice(),
            active_bits: active,
            tab,
        })
    }

    #[inline]
    fn get(&self, x: usize, y: usize) -> bool {
        let i = y * WM_SZ + x;
        (self.bits[i >> 6] >> (i & 63)) & 1 != 0
    }

    /// Coarse-to-fine binary overlap search; returns `(dx_cells, dy_cells, scale, iou, gap)`.
    pub fn match_to(&self, next: &Self, try_zoom: bool) -> Option<(f32, f32, f32, f32)> {
        if self.tab != next.tab {
            return None;
        }
        let scales: &[f32] = if try_zoom { &[1.0, 0.85, 1.18] } else { &[1.0] };
        for &s in scales {
            let mut best = (0.0f32, 0i32, 0i32);
            let mut second = 0.0f32;
            let step = 4i32;
            let lim = 32i32;
            let mut dy = -lim;
            while dy <= lim {
                let mut dx = -lim;
                while dx <= lim {
                    let mut inter = 0u32;
                    let mut union = 0u32;
                    for y in (8..WM_SZ - 8).step_by(2) {
                        let ny = ((y as f32 - 64.0) * s + 64.0 + dy as f32).round() as i32;
                        if !(0..WM_SZ as i32).contains(&ny) {
                            continue;
                        }
                        for x in (8..WM_SZ - 8).step_by(2) {
                            let nx = ((x as f32 - 64.0) * s + 64.0 + dx as f32).round() as i32;
                            if !(0..WM_SZ as i32).contains(&nx) {
                                continue;
                            }
                            let a = self.get(x, y);
                            let b = next.get(nx as usize, ny as usize);
                            if a && b {
                                inter += 1;
                                union += 1;
                            } else if a || b {
                                union += 1;
                            }
                        }
                    }
                    let iou = if union >= 80 { inter as f32 / union as f32 } else { 0.0 };
                    if iou > best.0 {
                        if (dx - best.1).abs() > 8 || (dy - best.2).abs() > 8 {
                            second = best.0;
                        }
                        best = (iou, dx, dy);
                    } else if iou > second && ((dx - best.1).abs() > 8 || (dy - best.2).abs() > 8) {
                        second = iou;
                    }
                    dx += step;
                }
                dy += step;
            }
            if best.0 >= 0.42 && best.0 - second >= 0.09 {
                return Some((best.1 as f32, best.2 as f32, s, best.0));
            }
        }
        None
    }
}

impl Atlas {
    pub fn read(f: &Frame) -> Self {
        Self::read_ex(f, &[])
    }

    pub fn read_ex(f: &Frame, excludes: &[ExcludeRect]) -> Self {
        let h = f.h as f32;
        let w = f.w as f32;
        // Coordinates in units of a 1440p viewport. Ignore the character, HUD, and overlays.
        let mut marks = Vec::new();
        let excluded = |x: usize, y: usize| -> bool {
            let (xi, yi) = (x as i32, y as i32);
            excludes.iter().any(|r| r.contains(xi, yi))
        };
        // Verified Tab area label orange ink (0/26 errors across target/exped-shots:
        // Tab=651, max Mini=88, threshold=280*(h/1440)^2 ≈ 171 @ 1124p).
        let mut ink = 0;
        for y in ((h * 0.042) as usize..(h * 0.175) as usize).step_by(2) {
            for x in (f.w.saturating_sub((h * 0.146) as usize)..f.w).step_by(2) {
                if excluded(x, y) {
                    continue;
                }
                let (r, g, b) = f.rgb(x, y);
                let (ri, gi, bi) = (r as i32, g as i32, b as i32);
                ink += usize::from(
                    r >= 88
                        && b <= 72
                        && ri - bi >= 45
                        && gi * 100 >= ri * 52
                        && gi * 100 <= ri * 85,
                );
            }
        }
        let tab = ink as f32 > 280. * (h / 1440.).powi(2);
        let mini = (!tab).then(|| {
            let mut pixels = vec![0u8; 44 * 44];
            for (i, px) in pixels.iter_mut().enumerate() {
                let mut sum = 0;
                let mut cnt = 0;
                for dy in [1, 3, 5, 7] {
                    for dx in [1, 3, 5, 7] {
                        let x = f
                            .w
                            .saturating_sub(((366 - (i % 44) * 8 - dx) as f32 * h / 1440.) as usize)
                            .min(f.w - 1);
                        let y =
                            (((14 + (i / 44) * 8 + dy) as f32 * h / 1440.) as usize).min(f.h - 1);
                        if excluded(x, y) {
                            continue;
                        }
                        sum += f.rgb(x, y).1 as u32;
                        cnt += 1;
                    }
                }
                *px = if cnt > 0 { (sum / cnt) as u8 } else { 0 };
            }
            Arc::from(pixels)
        });
        {
            let (cx, cy, rx, ry) = if tab {
                (w / 2., h / 2., h * 0.48, h * 0.39)
            } else {
                (w - h * 0.132, h * 0.132, h * 0.124, h * 0.124)
            };
            let step = (h / 620.).round().max(1.) as usize;
            let mut clusters: Vec<(i32, i32, i32, bool)> = Vec::new();
            for y in ((cy - ry) as usize..((cy + ry) as usize).min(f.h)).step_by(step) {
                for x in ((cx - rx) as usize..((cx + rx) as usize).min(f.w)).step_by(step) {
                    if excluded(x, y) {
                        continue;
                    }
                    let (r, g, b) = f.rgb(x, y);
                    let blue =
                        b > 198 && g > 132 && b.saturating_sub(r) > 48 && g.saturating_sub(r) > 18;
                    let gold = r > 188
                        && (140..230).contains(&g)
                        && g.saturating_sub(b) > 54
                        && (13..=50).contains(&r.saturating_sub(g));
                    if !blue && !gold {
                        continue;
                    }
                    let x = ((x as f32 - cx) * 1440. / h).round() as i32;
                    let y = ((y as f32 - cy) * 1440. / h).round() as i32;
                    if x.abs() < 15 && y.abs() < 15 {
                        continue;
                    }
                    // The game pins off-screen markers to the edges. They do not move with terrain.
                    if !tab && (x.abs() >= 145 || y.abs() >= 145) {
                        continue;
                    }
                    if let Some(c) = clusters.iter_mut().rev().find(|c| {
                        c.3 == blue && (c.1 / c.2 - y).abs() <= 9 && (c.0 / c.2 - x).abs() <= 9
                    }) {
                        c.0 += x;
                        c.1 += y;
                        c.2 += 1;
                    } else if clusters.len() < 384 {
                        clusters.push((x, y, 1, blue));
                    }
                }
            }
            for (sx, sy, n, blue) in clusters {
                if (4..=65).contains(&n) {
                    marks.push(Mark {
                        x: (sx / n) as i16,
                        y: (sy / n) as i16,
                        blue,
                    });
                }
            }
        }
        let raw_blue = marks.iter().filter(|m| m.blue).count();
        let raw_gold = marks.len() - raw_blue;
        let dropped_by_cap = marks.len() > 160;
        if dropped_by_cap {
            marks.clear();
        }
        let wall = WallMask::build(f, tab, excludes).map(Arc::new);
        let cwall = CrossWall::build(f, tab, excludes).map(Arc::new);
        Self {
            marks: marks.into(),
            tab,
            mini,
            wall,
            cwall,
            tab_ink: ink,
            raw_blue,
            raw_gold,
            dropped_by_cap,
        }
    }

    /// `(tab_ink, raw_blue_before_cap, raw_gold_before_cap, dropped_by_cap)`
    pub fn diag(&self) -> (usize, usize, usize, bool) {
        (self.tab_ink, self.raw_blue, self.raw_gold, self.dropped_by_cap)
    }

    pub fn has_wall(&self) -> bool {
        self.wall.is_some()
    }

    pub fn wall_active_bits(&self) -> Option<usize> {
        self.wall.as_ref().map(|w| w.active_bits)
    }

    pub fn is_tab(&self) -> bool {
        self.tab
    }

    pub fn mark_counts(&self) -> (usize, usize) {
        let blue = self.marks.iter().filter(|m| m.blue).count();
        (blue, self.marks.len() - blue)
    }

    pub fn anchor(&self, f: &Frame, p: &PlaqueGeom) -> Anchor {
        self.anchor_excluding(f, p, &[])
    }

    pub fn anchor_excluding(&self, f: &Frame, p: &PlaqueGeom, excludes: &[ExcludeRect]) -> Anchor {
        self.anchor_with_grad(f, p, excludes, None)
    }

    pub fn anchor_with_grad(
        &self,
        f: &Frame,
        p: &PlaqueGeom,
        excludes: &[ExcludeRect],
        grad: Option<Arc<GradientField>>,
    ) -> Anchor {
        let scale = 720. / f.h as f32;
        Anchor {
            atlas: self.clone(),
            x: (p.left + p.right) as f32 * scale - f.w as f32 * scale,
            y: (p.top + p.bottom) as f32 * scale - 720.,
            slots: p.slot_count,
            terrain: Terrain::read(f, p, excludes).map(Arc::new),
            grad,
            view_id: None,
            component_id: None,
            world_xy: None,
            master_xy: None,
        }
    }

    /// Cross-mode (`Mini <-> Tab`) rigid `1.0x` marker alignment verified with `CrossWall` when `n <= 4`.
    pub(crate) fn shift_cross_mode(&self, next: &Atlas) -> Option<MapShift> {
        if self.tab == next.tab || self.marks.len() < 3 || next.marks.len() < 3 {
            return None;
        }
        let (mini, tab, rev) = if !self.tab {
            (self, next, false)
        } else {
            (next, self, true)
        };
        let norm_m = MasterAtlas::normalized_marks(mini);
        let wall_ok = |dx_w: f32, dy_w: f32| -> bool {
            let (Some(mw), Some(tw)) = (&mini.cwall, &tab.cwall) else {
                return false;
            };
            let rx = dx_w + TAB_MINI_BIAS_X;
            let ry = dy_w + TAB_MINI_BIAS_Y;
            mw.verify_mini_in_tab(tw, rx, ry)
        };
        let (dx_w, dy_w, n, _pan) = match_mark_sets(&norm_m, &tab.marks, true, wall_ok)?;
        let (dx, dy) = if rev { (-dx_w, -dy_w) } else { (dx_w, dy_w) };
        let tab_pan_risk = dx.abs() > 160.0 || dy.abs() > 160.0;
        Some(MapShift {
            dx,
            dy,
            n_marks: n,
            via_wall: false,
            zoom_scale: 1.0,
            tab_pan_risk,
            cross_mode: true,
        })
    }

    pub(crate) fn shift_checked(&self, next: &Atlas) -> Option<MapShift> {
        if self.tab != next.tab {
            return self.shift_cross_mode(next);
        }
        if let Some((dx, dy, n)) = self.shift_to_with_count(next) {
            let tab_pan_risk = self.tab && (dx.abs() > 80. || dy.abs() > 80. || n < 4);
            return Some(MapShift {
                dx,
                dy,
                n_marks: n,
                via_wall: false,
                zoom_scale: 1.0,
                tab_pan_risk,
                cross_mode: false,
            });
        }
        // Fallback: thin wall outline bitmask (always flagged `via_wall = true` so Tab pan never overwrites silently).
        if let (Some(wa), Some(wb)) = (&self.wall, &next.wall) {
            if let Some((cdx, cdy, s, _iou)) = wa.match_to(wb, self.tab) {
                let scale_base = if self.tab { 1123.0 / WM_SZ as f32 } else { 356.0 / WM_SZ as f32 };
                // `cdx/cdy` are in zoomed (`s`) map cell space; divide by `s` once when returning to baseline!
                let dx = cdx * scale_base / s;
                let dy = cdy * scale_base / s;
                return Some(MapShift {
                    dx,
                    dy,
                    n_marks: 0,
                    via_wall: true,
                    zoom_scale: s,
                    tab_pan_risk: true,
                    cross_mode: false,
                });
            }
        }
        None
    }

    // Require independent votes for a unique translation. Repeated icons alone are ambiguous.
    pub(crate) fn shift_to(&self, next: &Atlas) -> Option<(f32, f32)> {
        self.shift_to_with_count(next).map(|(x, y, _)| (x, y))
    }

    fn shift_to_with_count(&self, next: &Atlas) -> Option<(f32, f32, usize)> {
        if self.tab != next.tab || self.marks.len() < 2 || next.marks.len() < 2 {
            return None;
        }
        // Reject isolated offsets before looking for exact correspondences.
        // This bounds work on large Tab maps with many repeated icons.
        let mut votes = std::collections::BTreeMap::new();
        for a in self.marks.iter() {
            for b in next.marks.iter().filter(|b| a.blue == b.blue) {
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let bin = (dx.div_euclid(5), dy.div_euclid(5));
                *votes.entry(bin).or_insert(0usize) += 1;
            }
        }
        let mut views: Vec<(f32, f32, f32, usize)> = Vec::new();
        for a in self.marks.iter() {
            for b in next.marks.iter().filter(|b| a.blue == b.blue) {
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                if self.tab && (dx.abs() > 85 || dy.abs() > 85) {
                    continue;
                }
                let (bx, by) = (dx.div_euclid(5), dy.div_euclid(5));
                let mut nearby = 0;
                for i in bx - 1..=bx + 1 {
                    for j in by - 1..=by + 1 {
                        nearby += votes.get(&(i, j)).copied().unwrap_or(0);
                    }
                }
                if nearby
                    < if self.tab {
                        4.max(self.marks.len().min(next.marks.len()) / 3)
                    } else {
                        2
                    }
                {
                    continue;
                }
                let mut n = 0;
                let mut sx = 0;
                let mut sy = 0;
                for p in self.marks.iter() {
                    if let Some(q) = next.marks.iter().find(|q| {
                        p.blue == q.blue
                            && (q.x - p.x - dx).abs() <= 4
                            && (q.y - p.y - dy).abs() <= 4
                    }) {
                        n += 1;
                        sx += (q.x - p.x) as i32;
                        sy += (q.y - p.y) as i32;
                    }
                }
                if n < 2
                    || (self.tab
                        && (n < 4
                            || n * 3 < self.marks.len().min(next.marks.len()) as i32))
                {
                    continue;
                }
                let (x, y) = (sx as f32 / n as f32, sy as f32 / n as f32);
                if views.iter().any(|&(_, xx, yy, _)| {
                    (x - xx).abs() < 6. && (y - yy).abs() < 6.
                }) {
                    continue;
                }
                let score = if let (Some(l), Some(r)) = (&self.mini, &next.mini) {
                    let mut score = 0f32;
                    for u in [(x / 8.).floor(), (x / 8.).ceil()] {
                        for v in [(y / 8.).floor(), (y / 8.).ceil()] {
                            score = score.max(similarity(l, r, u as i32, v as i32));
                        }
                    }
                    if score < 0.48 {
                        continue;
                    }
                    score + n as f32 * 0.03
                } else {
                    n as f32
                };
                views.push((score, x, y, n as usize));
            }
        }
        views.sort_by(|a, b| b.0.total_cmp(&a.0));
        let &(s, x, y, n) = views.first()?;
        let uniq_ratio = if self.tab { 0.78 } else { 0.84 };
        if views.get(1).is_some_and(|v| v.0 > s * uniq_ratio) {
            return None;
        }
        Some((x, y, n))
    }
}

fn similarity(a: &[u8], b: &[u8], x: i32, y: i32) -> f32 {
    if x.abs() > 22 || y.abs() > 22 {
        return 0.;
    }
    let (mut n, mut s, mut t, mut ss, mut tt, mut st) = (0f64, 0., 0., 0., 0., 0.);
    for j in 2i32.max(2 - y)..42i32.min(42 - y) {
        for i in 2i32.max(2 - x)..42i32.min(42 - x) {
            let (l, r) = (
                a[(j * 44 + i) as usize] as f64,
                b[((j + y) * 44 + i + x) as usize] as f64,
            );
            n += 1.;
            s += l;
            t += r;
            ss += l * l;
            tt += r * r;
            st += l * r;
        }
    }
    ((n * st - s * t) / ((n * ss - s * s) * (n * tt - t * t)).sqrt().max(1.)) as f32
}

// Sample separate terrain patches around the changing rune plaque.
const TILE_W: usize = 20;
const TILE_H: usize = 14;
const TILES: usize = 16;
const STEP: f32 = 8.;
const MISSING: i16 = -1;

#[derive(Clone, Debug)]
struct Terrain(Arc<[i16]>);

impl Terrain {
    fn read(f: &Frame, p: &PlaqueGeom, excludes: &[ExcludeRect]) -> Option<Self> {
        let scale = f.h as f32 / 1440.;
        if scale < 0.25 {
            return None;
        }
        let cx = (p.left + p.right) as f32 * 0.5;
        let cy = (p.top + p.bottom) as f32 * 0.5;
        let mut pixels = vec![MISSING; TILES * TILE_W * TILE_H];
        let radius = (4. * scale).round().max(1.) as i32;
        let small = (2. * scale).round().max(1.) as i32;
        for (i, v) in pixels.iter_mut().enumerate() {
            let tile = i / (TILE_W * TILE_H);
            let col = i % TILE_W;
            let row = i / TILE_W % TILE_H;
            let ox = [-69.5, -34.5, 15.5, 50.5][tile % 4];
            let oy = [-35., -21., 7., 21.][tile / 4];
            let x = (cx + (ox + col as f32) * STEP * scale).round() as i32;
            let y = (cy + (oy + row as f32) * STEP * scale).round() as i32;
            // Mask the fixed HUD, the character and other WraeScope windows.
            if x < radius
                || y < radius
                || x + radius >= f.w as i32
                || y + radius >= (f.h as f32 * 0.85) as i32
                || (x as f32 > f.w as f32 - 365. * scale && (y as f32) < 780. * scale)
                || ((x as f32) < 300. * scale && (y as f32) < 100. * scale)
                || ((x as f32 - f.w as f32 * 0.5).abs() < 90. * scale
                    && (y as f32) > 460. * scale
                    && (y as f32) < 730. * scale)
                || excludes.iter().any(|r| r.contains(x, y))
            {
                continue;
            }
            // Low-pass sampling suppresses individual blades of grass and animation noise.
            let mut sum = 0;
            for dy in [-radius, -small, 0, small, radius] {
                for dx in [-radius, -small, 0, small, radius] {
                    let (r, g, b) = f.rgb((x + dx) as usize, (y + dy) as usize);
                    sum += (r as i32 + 2 * g as i32 + b as i32) / 4;
                }
            }
            *v = (sum / 25) as i16;
        }
        Some(Self(pixels.into()))
    }

    fn tile_similarity(&self, other: &Self, tile: usize, dx: i32, dy: i32) -> f32 {
        let (mut n, mut s, mut t, mut ss, mut tt, mut st) = (0i32, 0i32, 0i32, 0i32, 0i32, 0i32);
        let offset = tile * TILE_W * TILE_H;
        for y in 2..TILE_H - 2 {
            for x in 2..TILE_W - 2 {
                let a = self.0[offset + y * TILE_W + x] as i32;
                let b = other.0
                    [offset + ((y as i32 + dy) as usize) * TILE_W + (x as i32 + dx) as usize]
                    as i32;
                if a == MISSING as i32 || b == MISSING as i32 {
                    continue;
                }
                n += 1;
                s += a;
                t += b;
                ss += a * a;
                tt += b * b;
                st += a * b;
            }
        }
        // Textureless or heavily occluded patches cannot establish identity.
        let (var_a, var_b) = (
            n as f64 * ss as f64 - (s as f64).powi(2),
            n as f64 * tt as f64 - (t as f64).powi(2),
        );
        if n < 100 || var_a < 36. * (n as f64).powi(2) || var_b < 36. * (n as f64).powi(2) {
            return 0.;
        }
        ((n as f64 * st as f64 - s as f64 * t as f64) / (var_a * var_b).sqrt()) as f32
    }

    fn matches(&self, other: &Self) -> bool {
        for dy in [0, -1, 1, -2, 2] {
            for dx in [0, -1, 1, -2, 2] {
                let mut scores = [0f32; TILES];
                for (i, score) in scores.iter_mut().enumerate() {
                    *score = self.tile_similarity(other, i, dx, dy);
                }
                scores.sort_by(|a, b| b.total_cmp(a));
                // Require four separate highly correlated terrain patches, even if
                // map lines, objects or effects cover some of the remaining patches.
                if scores[3] >= 0.80 && scores[..4].iter().sum::<f32>() / 4. >= 0.88 {
                    return true;
                }
            }
        }
        false
    }
}

impl Anchor {
    pub fn same_map_mode(&self, now: &Anchor) -> bool {
        self.atlas.tab == now.atlas.tab
    }

    pub fn same_terrain(&self, now: &Anchor) -> bool {
        match (&self.terrain, &now.terrain) {
            (Some(a), Some(b)) => a.matches(b),
            _ => false,
        }
    }

    pub fn projected(&self, now: &Atlas) -> Option<(f32, f32)> {
        let (dx, dy) = self.atlas.shift_to(now)?;
        // A panned Tab map cannot reliably anchor a distant remnant.
        if self.atlas.tab && (dx.abs() > 80. || dy.abs() > 80.) {
            return None;
        }
        Some((self.x + dx * 13., self.y + dy * 11.))
    }

    pub fn projected_checked(&self, now: &Atlas) -> Option<(f32, f32, bool /*tab_pan_risk*/)> {
        let m = self.atlas.shift_checked(now)?;
        Some((self.x + m.dx * 13., self.y + m.dy * 11., m.tab_pan_risk))
    }

    pub fn projected_checked_ex(&self, now: &Atlas) -> Option<(f32, f32, bool /*tab_pan_risk*/, bool /*cross_mode*/)> {
        let m = self.atlas.shift_checked(now)?;
        Some((self.x + m.dx * 13., self.y + m.dy * 11., m.tab_pan_risk, m.cross_mode))
    }

    pub fn distance(&self, now: &Anchor) -> Option<f32> {
        let (x, y) = self.projected(&now.atlas)?;
        Some((x - now.x).hypot(y - now.y))
    }

    pub fn grad_shift_to(&self, now: &Anchor) -> Option<GradMatch> {
        let (a, b) = (self.grad.as_ref()?, now.grad.as_ref()?);
        a.shift_to(b)
    }

    #[cfg(feature = "wraemap")]
    pub(crate) fn plaque_only(f: &Frame, p: &PlaqueGeom, tab: bool) -> Self {
        let scale = 720. / f.h as f32;
        Self {
            x: (p.left + p.right) as f32 * scale - f.w as f32 * scale,
            y: (p.top + p.bottom) as f32 * scale - 720.,
            slots: p.slot_count,
            atlas: Atlas { tab, ..Default::default() },
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub fn fixture(x: f32, y: f32, slots: usize) -> Self {
        Self {
            x,
            y,
            slots,
            terrain: None,
            grad: None,
            view_id: None,
            component_id: None,
            world_xy: None,
            master_xy: None,
            atlas: Atlas {
                tab: false,
                mini: None,
                wall: None,
                cwall: None,
                tab_ink: 0,
                raw_blue: 0,
                raw_gold: 0,
                dropped_by_cap: false,
                marks: (0..8)
                    .map(|i| Mark {
                        x: i * 20,
                        y: i * i * 3,
                        blue: i % 2 == 0,
                    })
                    .collect(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(seed: u32) -> Terrain {
        let mut n = seed;
        Terrain(
            (0..TILES * TILE_W * TILE_H)
                .map(|_| {
                    n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                    (n >> 24) as i16
                })
                .collect(),
        )
    }

    #[test]
    fn terrain_match_survives_a_small_offset_and_partial_overlay() {
        let original = texture(12);
        let mut shifted = vec![MISSING; TILES * TILE_W * TILE_H];
        // Shift the scene by one cell, and simulate several obscured patches.
        for tile in 5..TILES {
            let offset = tile * TILE_W * TILE_H;
            for y in 0..TILE_H - 1 {
                for x in 0..TILE_W - 1 {
                    shifted[offset + (y + 1) * TILE_W + x + 1] =
                        original.0[offset + y * TILE_W + x] / 2 + 20;
                }
            }
        }
        assert!(original.matches(&Terrain(shifted.into())));
        assert!(!original.matches(&texture(133)));
        assert!(!original.matches(&Terrain(vec![MISSING; TILES * TILE_W * TILE_H].into())));
    }
}
