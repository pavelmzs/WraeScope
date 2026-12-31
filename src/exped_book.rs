//! Read the dark recipe glyphs in the same frame as the price check.
use crate::exped::{SlotKind, SlotRune};
use crate::exped_db::{template_weight, ExpedDb};
use crate::exped_vision::{ExcludeRect, Frame};
use crate::scan;

#[derive(Debug, Clone)]
pub struct Row {
    pub bounds: [i32; 4],
    pub runes: Vec<SlotRune>,
}

impl Row {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let [l, t, r, b] = self.bounds;
        (l..r).contains(&x) && (t..b).contains(&y)
    }
}

#[inline]
fn sample_lum(f: &Frame, x: f32, y: f32) -> u8 {
    let xi = x.round().clamp(0.0, f.w.saturating_sub(1) as f32) as usize;
    let yi = y.round().clamp(0.0, f.h.saturating_sub(1) as f32) as usize;
    let (r, g, b) = f.rgb(xi, yi);
    // Weighted luminance `(r + 2g + b) / 4` preserves dark ink contrast on warm parchment.
    ((r as u32 + 2 * g as u32 + b as u32) / 4) as u8
}

fn glyph(f: &Frame, db: &ExpedDb, x: f32, y: f32, k: f32) -> Option<SlotRune> {
    if f.w == 0 || f.h == 0 {
        return None;
    }
    let mut best = (0., 0., 0);
    let mut patch = [0.; 576];
    for half in [23., 21., 24.] {
        for (dx, dy) in [(0., 0.), (-1.5, 0.), (1.5, 0.), (0., -1.5), (0., 1.5)] {
            for (i, a) in patch.iter_mut().enumerate() {
                let u = (i % 24) as f32 - 11.5;
                let v = (i / 24) as f32 - 11.5;
                *a = 255. - sample_lum(f, x + (dx + u * half / 12.) * k, y + (dy + v * half / 12.) * k) as f32;
            }
            let mut first = (-1., 0);
            let mut second = -1.;
            for r in &db.runes {
                let s = crate::icons::alike(&patch, |i| r.template_f32[i], template_weight);
                if s > first.0 {
                    second = first.0;
                    first = (s, r.code_hash);
                } else if s > second {
                    second = s;
                }
            }
            if first.0 > best.0 {
                best = (first.0, first.0 - second, first.1);
            }
            if best.0 >= 0.72 && best.1 >= 0.14 {
                break;
            }
        }
        if best.0 >= 0.72 && best.1 >= 0.14 {
            break;
        }
    }
    // Keep strict calibrated threshold (never drop to 0.42 on 2-slot recipes!).
    if best.0 < 0.49 || best.1 < 0.12 {
        return None;
    }
    let mut teeth = 0;
    let max_x = f.w.saturating_sub(1) as f32;
    let max_y = f.h.saturating_sub(1) as f32;
    for off in [-13., 0., 13.] {
        let mut bright = 0;
        for dy in 26..=30 {
            for dx in -2..=2 {
                let px = (x + (off + dx as f32) * k).round().clamp(0.0, max_x) as usize;
                let py = (y - dy as f32 * k).round().clamp(0.0, max_y) as usize;
                let (r, g, b) = f.rgb(px, py);
                if r > 174 && g > 155 && r.saturating_sub(b) > 32 {
                    bright += 1;
                }
            }
        }
        if bright >= 6 {
            teeth += 1;
        }
    }
    Some(SlotRune {
        kind: SlotKind::Known(best.2),
        has_crown: teeth >= 2,
    })
}

/// Detects the adaptive `(x0, pitch)` of the first `slots` glyph centers inside a band.
/// Falls back to the calibrated `(98.0 * k, 53.5 * k)` if the band profile is inconclusive.
fn adaptive_slot_grid(
    f: &Frame,
    x_start: usize,
    y0: usize,
    y1: usize,
    slots: usize,
    k: f32,
) -> (f32, f32) {
    let default_x0 = 98.0 * k;
    let default_pitch = 53.5 * k;
    if y1 <= y0 + 8 || f.w < 120 {
        return (default_x0, default_pitch);
    }
    let search_x0 = x_start.min(f.w.saturating_sub(1));
    let search_x1 = (search_x0 + ((slots as f32 * 64.0 + 36.0) * k) as usize).min(f.w);
    if search_x1 <= search_x0 + 40 {
        return (default_x0, default_pitch);
    }
    let w = search_x1 - search_x0;
    let mut col_dark = vec![0u32; w];
    let step_y = ((y1 - y0) / 14).max(1);
    for (i, slot) in col_dark.iter_mut().enumerate() {
        let x = search_x0 + i;
        let mut dark = 0u32;
        let mut y = y0;
        while y < y1 {
            let (r, g, b) = f.rgb(x, y);
            let lum = (r as u32 + 2 * g as u32 + b as u32) / 4;
            if lum < 95 {
                dark += 1;
            }
            y += step_y;
        }
        *slot = dark;
    }
    // Find leftmost strong ink/frame cluster center as candidate first slot.
    let thresh = col_dark.iter().copied().max().unwrap_or(0) / 3;
    if thresh < 2 {
        return (default_x0, default_pitch);
    }
    let mut centers: Vec<f32> = Vec::new();
    let mut i = 0usize;
    let min_gap = (38.0 * k).round() as usize;
    while i < w && centers.len() < slots {
        if col_dark[i] < thresh {
            i += 1;
            continue;
        }
        let s = i;
        while i < w && col_dark[i] >= thresh {
            i += 1;
        }
        let c = (s + i) as f32 * 0.5 + search_x0 as f32;
        if centers.last().is_none_or(|&prev| c - prev >= min_gap as f32) {
            centers.push(c);
        }
    }
    if centers.len() >= 2 {
        let pitch = (centers[centers.len() - 1] - centers[0]) / (centers.len() - 1) as f32;
        if (46.0 * k..=62.0 * k).contains(&pitch) && (centers[0] - default_x0).abs() <= 24.0 * k {
            return (centers[0], pitch);
        }
    }
    (default_x0, default_pitch)
}

/// Only complete, single-line recipes matching `locked` (when provided) are eligible.
/// Uses `layout.rune_bands` so both 1-tier and 2-tier cards sample the upper rune strip.
pub fn read(
    f: &Frame,
    db: &ExpedDb,
    slots: usize,
    locked: Option<(usize, u64)>,
    ex: &[ExcludeRect],
) -> Vec<Row> {
    if !(2..=10).contains(&slots) || f.h < 480 || f.w < f.h {
        return vec![];
    }
    let k = f.h as f32 / 1440.;
    let l = (0.035 * f.h as f32) as usize;
    let t = (0.08 * f.h as f32) as usize;
    let w = (0.532 * f.h as f32) as usize - l;
    let h = (0.72 * f.h as f32) as usize - t;
    if l + w > f.w || t + h > f.h {
        return vec![];
    }
    let crop: Vec<_> = (t..t + h)
        .flat_map(|y| &f.bgra[(y * f.w + l) * 4..(y * f.w + l + w) * 4])
        .copied()
        .collect();
    if !scan::looks_like_book(&crop, w, h) {
        return vec![];
    }
    let layout = scan::segment_book(&crop, w, h, f.h, l);
    let right = layout.card_right_game_x.unwrap_or((722. * k) as usize);
    layout
        .rects
        .iter()
        .enumerate()
        .take(20)
        .filter_map(|(idx, r)| {
            let band = layout.rune_bands.get(idx)?;
            let ry0 = t + band.y0_upper;
            let ry1 = t + band.y1_upper;
            let cy = (ry0 + ry1) as f32 * 0.5;
            let card_left = l + band.x0_part;
            // Skip bands obscured by visible WraeScope overlays (for `Alt+E` `ex` is empty).
            if ex.iter().any(|er| {
                er.x0 < right as i32
                    && er.x1 > card_left as i32
                    && er.y0 < (t + r.y1) as i32
                    && er.y1 > ry0 as i32
            }) {
                return None;
            }
            let (x0, pitch) = adaptive_slot_grid(f, card_left, ry0, ry1, slots, k);
            let runes: Vec<_> = (0..slots)
                .map(|i| glyph(f, db, x0 + pitch * i as f32, cy, k))
                .collect::<Option<_>>()?;
            if let Some((lj, lh)) = locked {
                if runes.get(lj)?.kind != SlotKind::Known(lh) {
                    return None;
                }
            }
            Some(Row {
                bounds: [
                    (71. * k) as i32,
                    ry0 as i32,
                    right as i32,
                    (t + r.y1) as i32,
                ],
                runes,
            })
        })
        .collect()
}
