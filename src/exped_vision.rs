//! Компьютерное зрение для режима «Большая экспедиция» (чистый модуль без Win32).
//!
//! Вход — сырой `BGRA`-буфер (формат `BitBlt`/`GetDIBits`). Все размеры и пороги выражены
//! в долях высоты окна игры `H` (калибровка на реальных кадрах `2000×1124` и `2000×1125`).
//!
//! Поддерживает:
//! - триаду `CounterRoi` (цифры `0..=99`, синяя кнопка `↩`, голубая рамка динамита);
//! - поиск табличек ремнантов по внешним металлическим рамкам (синие, фиолетовые `7+`, пустые);
//! - детекцию бледно-золотой короны строго ниже иконки дропа;
//! - распознавание рун по `max(R, G, B)` + zero-mean NCC (`icons::alike`);
//! - проверку сдвига камеры по playfield-патчам (без HUD-углов);
//! - RANSAC-подгонку зелёного эллипса (`ΔGreen` с `15×15` fill-density и empty-flank scoring);
//! - выбор задетых камней (включая камни, ушедшие за нижний HUD, и доминантный синий кластер `F2`).

use crate::exped_db::{template_weight, ExpedDb, TEMPLATE_LEN, TEMPLATE_SIZE};
use crate::icons::alike;
use std::collections::VecDeque;

/// Калибровочная высота эталонных скриншотов.
const REF_H: f32 = 1124.0;
/// Единый калибровочный шаг слотов рун на табличке (`0.0518 * H`) для `2..=10` слотов.
const PLAQUE_SLOT_PITCH: f32 = 0.0518;

/// Заимствованный кадр BGRA (без копирования).
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub w: usize,
    pub h: usize,
    pub bgra: &'a [u8],
}

impl<'a> Frame<'a> {
    #[inline(always)]
    pub fn rgb(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let o = (y * self.w + x) * 4;
        (self.bgra[o + 2], self.bgra[o + 1], self.bgra[o])
    }

    #[inline(always)]
    pub fn green_exc(&self, x: usize, y: usize) -> i32 {
        let (r, g, b) = self.rgb(x, y);
        (g as i32 - r.max(b) as i32).max(0)
    }

    #[inline(always)]
    pub fn lum(&self, x: usize, y: usize) -> u8 {
        let (r, g, b) = self.rgb(x, y);
        ((30 * r as u32 + 59 * g as u32 + 11 * b as u32 + 50) / 100) as u8
    }

    #[inline(always)]
    pub fn max_rgb(&self, x: usize, y: usize) -> u8 {
        let (r, g, b) = self.rgb(x, y);
        r.max(g).max(b)
    }
}

/// Прямоугольник маскировки (видимые окна оверлея, исключаются из CV).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExcludeRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl ExcludeRect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

#[inline]
fn is_excluded(x: usize, y: usize, excludes: &[ExcludeRect]) -> bool {
    let (xi, yi) = (x as i32, y as i32);
    excludes.iter().any(|r| r.contains(xi, yi))
}

#[inline]
fn scale2(h: usize) -> f32 {
    let k = h as f32 / REF_H;
    k * k
}

/// Закешированный якорь виджета взрывчатки относительно окна игры.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudAnchor {
    pub digit_cx: usize,
    pub digit_cy: usize,
    pub game_w: usize,
    pub game_h: usize,
    pub centered: bool,
}

/// Результат чтения триады взрывчатки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterRead {
    Ok {
        charges: u8,
        undo_active: bool,
        aiming_cyan: bool,
        anchor: HudAnchor,
    },
    Missing,
}

/// Эталонные `5×7` шаблоны цифр `0..=9`, снятые напрямую со шрифта счётчика PoE2 (`0..=5` с реальных скринов).
const DIGIT_PATTERNS: [&[&str; 7]; 10] = [
    // 0
    &[
        ".###.",
        "##.##",
        "##..#",
        "#...#",
        "##..#",
        "##.##",
        ".###.",
    ],
    // 1
    &[
        "..###",
        "#####",
        "..###",
        "..###",
        "..###",
        "..###",
        "..###",
    ],
    // 2
    &[
        ".###.",
        "...#.",
        "...#.",
        "..##.",
        "..#..",
        "###..",
        "#####",
    ],
    // 3
    &[
        ".###.",
        "...#.",
        "..##.",
        "..##.",
        "...##",
        "...##",
        "###..",
    ],
    // 4
    &[
        "...#.",
        "..##.",
        ".###.",
        ".#.#.",
        "#####",
        "...#.",
        "...#.",
    ],
    // 5
    &[
        ".###.",
        ".#...",
        "##...",
        "..##.",
        "...##",
        "...#.",
        "###..",
    ],
    // 6
    &[
        ".###.",
        "##...",
        "####.",
        "##.##",
        "#...#",
        "##.##",
        ".###.",
    ],
    // 7
    &[
        "#####",
        "...#.",
        "..##.",
        "..#..",
        ".##..",
        ".#...",
        ".#...",
    ],
    // 8
    &[
        ".###.",
        "##.##",
        "##.##",
        ".###.",
        "##.##",
        "##.##",
        ".###.",
    ],
    // 9
    &[
        ".###.",
        "##.##",
        "##.##",
        ".####",
        "...#.",
        "...#.",
        ".###.",
    ],
];

fn match_digit(mask: &[bool], mw: usize, mh: usize, x0: usize, x1: usize, y0: usize, y1: usize) -> Option<(u8, f32)> {
    let cw = x1.saturating_sub(x0) as f32;
    let ch = y1.saturating_sub(y0) as f32;
    if cw < 1.0 || ch < 1.0 {
        return None;
    }
    let mut grid = [0.0f32; 35];
    for gy in 0..7 {
        let ya = y0 as f32 + gy as f32 * ch / 7.0;
        let yb = y0 as f32 + (gy + 1) as f32 * ch / 7.0;
        let iy0 = ya.floor() as usize;
        let iy1 = (yb.ceil() as usize).min(mh);
        for gx in 0..5 {
            let xa = x0 as f32 + gx as f32 * cw / 5.0;
            let xb = x0 as f32 + (gx + 1) as f32 * cw / 5.0;
            let ix0 = xa.floor() as usize;
            let ix1 = (xb.ceil() as usize).min(mw);
            let mut hit = 0.0f32;
            let mut tot = 0.0f32;
            for y in iy0..iy1 {
                let oy = (yb.min((y + 1) as f32) - ya.max(y as f32)).max(0.0);
                for x in ix0..ix1 {
                    let ox = (xb.min((x + 1) as f32) - xa.max(x as f32)).max(0.0);
                    let w = ox * oy;
                    tot += w;
                    if mask[y * mw + x] {
                        hit += w;
                    }
                }
            }
            grid[gy * 5 + gx] = if tot > 0.0 { hit / tot } else { 0.0 };
        }
    }

    let mut best = (0u8, f32::NEG_INFINITY);
    for (d, pat) in DIGIT_PATTERNS.iter().enumerate() {
        let mut ma = 0.0f32;
        let mut mb = 0.0f32;
        for gy in 0..7 {
            let row = pat[gy].as_bytes();
            for gx in 0..5 {
                ma += grid[gy * 5 + gx];
                mb += if row[gx] == b'#' { 1.0 } else { 0.0 };
            }
        }
        ma /= 35.0;
        mb /= 35.0;
        let mut dot = 0.0f32;
        let mut na = 0.0f32;
        let mut nb = 0.0f32;
        for gy in 0..7 {
            let row = pat[gy].as_bytes();
            for gx in 0..5 {
                let a = grid[gy * 5 + gx] - ma;
                let b = (if row[gx] == b'#' { 1.0 } else { 0.0 }) - mb;
                dot += a * b;
                na += a * a;
                nb += b * b;
            }
        }
        let score = if na > 1e-4 && nb > 1e-4 { dot / (na * nb).sqrt() } else { 0.0 };
        if score > best.1 {
            best = (d as u8, score);
        }
    }
    (best.1 >= 0.48).then_some(best)
}

/// Читает число `0..=99` внутри чёрной ячейки счётчика (относительный порог работает и на тусклом `0`).
fn read_digits_in_box(frame: &Frame, x0: usize, y0: usize, x1: usize, y1: usize) -> Option<u8> {
    if x1 <= x0 + 4 || y1 <= y0 + 4 || x1 > frame.w || y1 > frame.h {
        return None;
    }
    let mw = x1 - x0;
    let mh = y1 - y0;
    let mut lums = Vec::with_capacity(mw * mh);
    let mut max_lum = 0u8;
    let mut dark_cnt = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let l = frame.lum(x, y);
            lums.push(l);
            if l > max_lum {
                max_lum = l;
            }
            if l < 35 {
                dark_cnt += 1;
            }
        }
    }
    // Ячейка должна быть преимущественно чёрной
    if dark_cnt * 100 < lums.len() * 65 || max_lum < 60 {
        return None;
    }
    let thr = (max_lum as f32 * 0.48).max(40.0) as u8;
    let mask: Vec<bool> = lums.iter().map(|&l| l > thr).collect();

    // Находим вертикальные границы цифр (игнорируем рамку, если случайно задела край)
    let mut y_top = None;
    let mut y_bot = 0usize;
    for y in 0..mh {
        if (0..mw).any(|x| mask[y * mw + x]) {
            if y_top.is_none() {
                y_top = Some(y);
            }
            y_bot = y + 1;
        }
    }
    let y_top = y_top?;
    if y_bot <= y_top + 4 {
        return None;
    }

    // Сегментируем горизонтальные связные прогоны (1 или 2 цифры)
    let mut spans = Vec::with_capacity(3);
    let mut x = 0usize;
    while x < mw {
        if (y_top..y_bot).any(|y| mask[y * mw + x]) {
            let sx = x;
            while x < mw && (y_top..y_bot).any(|y| mask[y * mw + x]) {
                x += 1;
            }
            if x - sx >= 2 {
                spans.push((sx, x));
            }
        } else {
            x += 1;
        }
    }
    if spans.is_empty() || spans.len() > 2 {
        return None;
    }
    // Цифры не должны касаться левой/правой границы ячейки (защита от обрезки `15` -> `1` при сдвиге пробы)
    if spans[0].0 == 0 || spans[spans.len() - 1].1 == mw {
        return None;
    }

    let mut val = 0u8;
    for (sx, ex) in spans {
        let mut sy0 = y_top;
        while sy0 < y_bot && !(sx..ex).any(|xx| mask[sy0 * mw + xx]) {
            sy0 += 1;
        }
        let mut sy1 = y_bot;
        while sy1 > sy0 && !(sx..ex).any(|xx| mask[(sy1 - 1) * mw + xx]) {
            sy1 -= 1;
        }
        let (d, _) = match_digit(&mask, mw, mh, sx, ex, sy0, sy1)?;
        val = val.checked_mul(10)?.checked_add(d)?;
    }
    Some(val)
}

/// Читает триаду вокруг предполагаемого центра ячейки цифр `(dcx, dcy)`.
pub fn read_counter_at(frame: &Frame, dcx: usize, dcy: usize, game_h: usize, centered: bool) -> CounterRead {
    let k = game_h as f32 / REF_H;
    let sc2 = scale2(game_h);

    // Чёрная ячейка цифр (при H=1124 центр ~(1347, 976), внутренняя область ~x=[1332..1362], y=[966..987])
    let dx_half = (15.0 * k).round() as isize;
    let dy_up = (10.0 * k).round() as isize;
    let dy_dn = (11.0 * k).round() as isize;
    let (bx0, bx1) = ((dcx as isize - dx_half).max(0) as usize, (dcx as isize + dx_half).min(frame.w as isize) as usize);
    let (by0, by1) = ((dcy as isize - dy_up).max(0) as usize, (dcy as isize + dy_dn).min(frame.h as isize) as usize);

    let Some(charges) = read_digits_in_box(frame, bx0, by0, bx1, by1) else {
        return CounterRead::Missing;
    };

    // Кнопка отката `↩` справа от ячейки цифр (при H=1124: x=[1364..=1394], y=[958..=992])
    let ux0 = (dcx as f32 + 17.0 * k).round().max(0.0) as usize;
    let ux1 = (dcx as f32 + 48.0 * k).round().min(frame.w as f32) as usize;
    let uy0 = (dcy as f32 - 18.0 * k).round().max(0.0) as usize;
    let uy1 = (dcy as f32 + 17.0 * k).round().min(frame.h as f32) as usize;
    if ux1 <= ux0 + 6 || uy1 <= uy0 + 6 {
        return CounterRead::Missing;
    }
    let mut undo_blue = 0usize;
    let mut undo_white = 0usize;
    let mut undo_dark = 0usize;
    for y in uy0..uy1 {
        for x in ux0..ux1 {
            let (r, g, b) = frame.rgb(x, y);
            let lum = frame.lum(x, y);
            if b as i32 - r as i32 > 20 && b > 100 {
                undo_blue += 1;
            }
            if r > 150 && g > 150 && b > 150 {
                undo_white += 1;
            }
            if lum < 45 && g < 55 {
                undo_dark += 1;
            }
        }
    }
    let undo_area = (ux1 - ux0) * (uy1 - uy0);
    let undo_active = undo_blue as f32 >= 120.0 * sc2 && undo_white as f32 >= 60.0 * sc2;
    // Либо активная синяя кнопка, либо тёмная неактивная рамка (защита от случайных чёрных пятен)
    let undo_present = undo_active || undo_dark * 100 >= undo_area * 55;
    if !undo_present {
        return CounterRead::Missing;
    }

    // Cyan/blue рамка кнопки динамита под ячейкой цифр (при H=1124: [1322..=1403, 998..=1089] минус [1338..=1386, 1014..=1072])
    let rx0 = (dcx as f32 - 25.0 * k).round().max(0.0) as usize;
    let rx1 = (dcx as f32 + 57.0 * k).round().min(frame.w as f32) as usize;
    let ry0 = (dcy as f32 + 22.0 * k).round().max(0.0) as usize;
    let ry1 = (dcy as f32 + 114.0 * k).round().min(frame.h as f32) as usize;
    let ix0 = (dcx as f32 - 9.0 * k).round().max(0.0) as usize;
    let ix1 = (dcx as f32 + 40.0 * k).round().min(frame.w as f32) as usize;
    let iy0 = (dcy as f32 + 38.0 * k).round().max(0.0) as usize;
    let iy1 = (dcy as f32 + 97.0 * k).round().min(frame.h as f32) as usize;
    if rx1 <= rx0 + 16 || ry1 <= ry0 + 16 {
        return CounterRead::Missing;
    }
    let mut cyan = 0usize;
    let mut dyn_dark = 0usize;
    let mut dyn_tot = 0usize;
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            let in_inner = x >= ix0 && x < ix1 && y >= iy0 && y < iy1;
            let (r, _, b) = frame.rgb(x, y);
            let l = frame.lum(x, y);
            if !in_inner && b as i32 - r as i32 > 20 && b > 80 {
                cyan += 1;
            }
            if in_inner {
                dyn_tot += 1;
                if l < 90 {
                    dyn_dark += 1;
                }
            }
        }
    }
    if dyn_tot == 0 || dyn_dark * 100 < dyn_tot * 45 {
        return CounterRead::Missing;
    }
    let aiming_cyan = cyan as f32 > 900.0 * sc2;

    CounterRead::Ok {
        charges,
        undo_active,
        aiming_cyan,
        anchor: HudAnchor {
            digit_cx: dcx,
            digit_cy: dcy,
            game_w: frame.w,
            game_h,
            centered,
        },
    }
}

/// Ищет триаду `CounterRoi` на полном кадре (кеш → `right_edge` → `Centered UI`).
pub fn find_counter_roi(frame: &Frame, cached: Option<HudAnchor>) -> CounterRead {
    let k = frame.h as f32 / REF_H;
    let dcy = (976.0 * k).round() as usize;

    if let Some(a) = cached {
        if a.game_w == frame.w && a.game_h == frame.h {
            let r = read_counter_at(frame, a.digit_cx, a.digit_cy, frame.h, a.centered);
            if !matches!(r, CounterRead::Missing) {
                return r;
            }
        }
    }

    let probes = [
        (frame.w as f32 - 0.581 * frame.h as f32, false),
        (frame.w as f32 * 0.5 + 0.302 * frame.h as f32, true),
    ];
    for (base_x, centered) in probes {
        for dy in [0isize, -4, 4, -8, 8] {
            for dx in [0isize, -4, 4, -8, 8, -12, 12] {
                let x = (base_x + dx as f32 * k).round();
                let y = (dcy as f32 + dy as f32 * k).round();
                if x < 0.0 || y < 0.0 || x >= frame.w as f32 || y >= frame.h as f32 {
                    continue;
                }
                let r = read_counter_at(frame, x as usize, y as usize, frame.h, centered);
                if !matches!(r, CounterRead::Missing) {
                    return r;
                }
            }
        }
    }
    CounterRead::Missing
}

/// Результат распознавания одного слота руны.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RuneMatch {
    Known {
        code_hash: u64,
        score: f32,
        gap: f32,
    },
    /// Пустой слот на ещё не настроенном Verisium Remnant.
    Empty,
    Unknown {
        score: f32,
    },
}

/// Один найденный слот руны на табличке.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetectedSlot {
    pub cx: usize,
    pub cy: usize,
    pub has_crown: bool,
    pub rune: RuneMatch,
}

/// Одна найденная табличка ремнанта на экране.
#[derive(Clone, Debug, PartialEq)]
pub struct DetectedPlaque {
    pub left: usize,
    pub right: usize,
    pub top: usize,
    pub bottom: usize,
    pub powered: bool,
    pub slots: Vec<DetectedSlot>,
}

/// Является ли пиксель частью бледно-золотой короны над слотом.
#[inline]
fn is_crown_gold_px(r: u8, g: u8, b: u8) -> bool {
    r > 160 && g > 130 && (r as i32 - b as i32) > 65 && r as i32 >= g as i32 - 5
}

/// Проверка бледно-золотой короны в точном окне `[top - 0.004*H .. top + 0.010*H, cx ± 0.011*H]`.
/// (Калибровка `H=1124`: `SS1 #2=90`, `SS2 #2=91`, `SS5R #2=84`, `SS5L #1=76`, все остальные `0`.)
pub fn detect_crown(frame: &Frame, slot_cx: usize, plaque_top: usize, game_h: usize) -> bool {
    let k = game_h as f32 / REF_H;
    let sc2 = scale2(game_h);
    let y0 = (plaque_top as f32 - 0.004 * game_h as f32).floor().max(0.0) as usize;
    let y1 = (plaque_top as f32 + 0.010 * game_h as f32).ceil().min(frame.h as f32) as usize;
    let half_x = (0.011 * game_h as f32).round().max(3.0 * k) as usize;
    let x0 = slot_cx.saturating_sub(half_x);
    let x1 = (slot_cx + half_x + 1).min(frame.w);
    if y1 <= y0 || x1 <= x0 {
        return false;
    }
    let mut gold = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let (r, g, b) = frame.rgb(x, y);
            if is_crown_gold_px(r, g, b) {
                gold += 1;
            }
        }
    }
    gold as f32 >= 42.0 * sc2
}

/// Вырезает квадрат `[cx±half, cy±half]` по `max(R, G, B)` (или `max - chroma_k * min` при `chroma_k > 0`) и усредняет в `24×24`.
fn sample_slot_ex(frame: &Frame, cx: f32, cy: f32, half: f32, chroma_k: f32, out: &mut [f32; TEMPLATE_LEN]) {
    let side = half * 2.0;
    for ty in 0..TEMPLATE_SIZE {
        let sy0 = (cy - half + ty as f32 * side / TEMPLATE_SIZE as f32).round().max(0.0) as usize;
        let sy1 = (cy - half + (ty + 1) as f32 * side / TEMPLATE_SIZE as f32)
            .round()
            .max((sy0 + 1) as f32)
            .min(frame.h as f32) as usize;
        for tx in 0..TEMPLATE_SIZE {
            let sx0 = (cx - half + tx as f32 * side / TEMPLATE_SIZE as f32).round().max(0.0) as usize;
            let sx1 = (cx - half + (tx + 1) as f32 * side / TEMPLATE_SIZE as f32)
                .round()
                .max((sx0 + 1) as f32)
                .min(frame.w as f32) as usize;
            let mut sum = 0.0f32;
            let mut cnt = 0u32;
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    if chroma_k > 0.0 {
                        let (r, g, b) = frame.rgb(x, y);
                        let mx = r.max(g).max(b) as f32;
                        let mn = r.min(g).min(b) as f32;
                        sum += (mx - chroma_k * mn).max(0.0);
                    } else {
                        sum += frame.max_rgb(x, y) as f32;
                    }
                    cnt += 1;
                }
            }
            out[ty * TEMPLATE_SIZE + tx] = if cnt > 0 { sum / cnt as f32 } else { 0.0 };
        }
    }
}

/// Вырезает квадрат `[cx±half, cy±half]` по `max(R, G, B)` и усредняет в `24×24`.
#[inline]
fn sample_slot_maxrgb(frame: &Frame, cx: f32, cy: f32, half: f32, out: &mut [f32; TEMPLATE_LEN]) {
    sample_slot_ex(frame, cx, cy, half, 0.0, out);
}

/// Проверяет, пуст ли слот (тёмный центральный диск без светящейся руны — работает и с фиолетовым 7+ ореолом!).
fn is_empty_slot(buf: &[f32; TEMPLATE_LEN]) -> bool {
    let mut sum = 0.0f32;
    let mut cnt = 0.0f32;
    let mut max_in = 0.0f32;
    let mut bright_in = 0usize;
    for (i, &v) in buf.iter().enumerate() {
        let x = (i % TEMPLATE_SIZE) as f32 - 11.5;
        let y = (i / TEMPLATE_SIZE) as f32 - 11.5;
        if x * x + y * y <= 7.0 * 7.0 {
            sum += v;
            cnt += 1.0;
            if v > max_in {
                max_in = v;
            }
            if v > 115.0 {
                bright_in += 1;
            }
        }
    }
    let mean = if cnt > 0.0 { sum / cnt } else { 0.0 };
    mean < 58.0 && (max_in < 118.0 || bright_in <= 2 || (mean < 50.0 && bright_in <= 4))
}

/// Классифицирует один слот руны по базе `ExpedDb` (`max(R, G, B)` + `icons::alike`).
/// Быстрый путь: сначала проверяем центрированный `half=20*k` — ~90% рун дают score >= 0.78
/// и отрыв >= 0.15 с первого раза (в 36× быстрее полного перебора).
pub fn match_rune_slot(frame: &Frame, cx: usize, cy: usize, game_h: usize, db: &ExpedDb) -> RuneMatch {
    match_rune_slot_ex(frame, cx, cy, game_h, db).0
}

#[inline]
fn score_runes(patch: &[f32; TEMPLATE_LEN], db: &ExpedDb) -> (usize, f32, f32) {
    let mut first = (0usize, f32::NEG_INFINITY);
    let mut second = f32::NEG_INFINITY;
    for (ri, r) in db.runes.iter().enumerate() {
        let s = alike(patch, |i| r.template_f32[i], template_weight);
        if s > first.1 {
            second = first.1;
            first = (ri, s);
        } else if s > second {
            second = s;
        }
    }
    (first.0, first.1, first.1 - second.max(-1.0))
}

#[inline]
fn accept_rune_score(score: f32, gap: f32) -> bool {
    (score >= 0.76 && gap >= 0.08) || (score >= 0.65 && gap >= 0.11)
}

/// Уточняющий проход только для редких `?`-слотов: учитывает сдвиг `dx` до `±9` (на `1080p`
/// левый край ряда бывает смещён на `-7 px`) и подавление белого/золотого ореола (`chroma_k = 0.35`)
/// на плотных фиолетовых глифах (`Руна клятвы`, `Руна силы`).
fn match_rune_slot_retry(
    frame: &Frame,
    cx: f32,
    cy: f32,
    game_h: usize,
    db: &ExpedDb,
    dxs: &[f32],
    dys: &[f32],
    hbs: &[f32],
    chroma_k: f32,
) -> (RuneMatch, f32, f32) {
    let k = game_h as f32 / REF_H;
    let mut patch = [0.0f32; TEMPLATE_LEN];
    let (mut best_ri, mut best_first, mut best_gap) = (0usize, f32::NEG_INFINITY, 0.0f32);
    let (mut best_dx, mut best_dy) = (0.0f32, 0.0f32);
    for &hb in hbs {
        let half = hb * k;
        for &dy in dys {
            for &dx in dxs {
                sample_slot_ex(frame, cx + dx * k, cy + dy * k, half, chroma_k, &mut patch);
                let (ri, first, gap) = score_runes(&patch, db);
                if first > best_first {
                    best_ri = ri;
                    best_first = first;
                    best_gap = gap;
                    best_dx = dx;
                    best_dy = dy;
                }
            }
        }
    }
    let m = if accept_rune_score(best_first, best_gap) {
        RuneMatch::Known {
            code_hash: db.runes[best_ri].code_hash,
            score: best_first,
            gap: best_gap,
        }
    } else {
        RuneMatch::Unknown { score: best_first }
    };
    (m, best_dx, best_dy)
}

fn match_rune_slot_ex(frame: &Frame, cx: usize, cy: usize, game_h: usize, db: &ExpedDb) -> (RuneMatch, f32, f32) {
    let k = game_h as f32 / REF_H;
    let mut probe = [0.0f32; TEMPLATE_LEN];
    sample_slot_maxrgb(frame, cx as f32, cy as f32, 18.0 * k, &mut probe);
    if is_empty_slot(&probe) {
        return (RuneMatch::Empty, 0.0, 0.0);
    }

    let mut patch = [0.0f32; TEMPLATE_LEN];
    sample_slot_maxrgb(frame, cx as f32, cy as f32, 20.0 * k, &mut patch);
    let (f_ri, f_first, f_gap) = score_runes(&patch, db);
    if f_first >= 0.78 && f_gap >= 0.15 {
        return (
            RuneMatch::Known {
                code_hash: db.runes[f_ri].code_hash,
                score: f_first,
                gap: f_gap,
            },
            0.0,
            0.0,
        );
    }

    // Уточняющий перебор для сложных/слегка смещённых иконок (включая крайние слоты #0 и #last).
    // ВАЖНО: gap считаем между 1-й и 2-й руной В ОДНОМ И ТОМ ЖЕ выравнивании (dx, dy, half),
    // иначе 2-я руна «дотягивает» скор сдвигом на ±5 px и ложно занижает отрыв на 0.80+ матчах!
    let (mut best_ri, mut best_first, mut best_gap) = (0usize, f32::NEG_INFINITY, 0.0f32);
    let (mut best_dx, mut best_dy) = (0.0f32, 0.0f32);
    for half_base in [19.0f32, 20.0, 21.0, 22.0] {
        let half = half_base * k;
        for dy in [-2.0f32, 0.0, 2.0] {
            for dx in [-5.0f32, -2.5, 0.0, 2.5, 5.0] {
                sample_slot_maxrgb(frame, cx as f32 + dx * k, cy as f32 + dy * k, half, &mut patch);
                let (ri, first, gap) = score_runes(&patch, db);
                if first > best_first {
                    best_ri = ri;
                    best_first = first;
                    best_gap = gap;
                    best_dx = dx;
                    best_dy = dy;
                }
            }
        }
    }

    if accept_rune_score(best_first, best_gap) {
        return (
            RuneMatch::Known {
                code_hash: db.runes[best_ri].code_hash,
                score: best_first,
                gap: best_gap,
            },
            best_dx,
            best_dy,
        );
    }

    // Расширенный проход только для оставшихся `?`: добираем смещение краёв (`1080p` до `±9 px`)
    // и при необходимости гасим ореол/дымку (`chroma_k = 0.35`) на плотных фиолетовых глифах.
    let (wide, wdx, wdy) = match_rune_slot_retry(
        frame,
        cx as f32,
        cy as f32,
        game_h,
        db,
        &[-9.0, -6.5, 6.5, 9.0],
        &[-2.0, 0.0, 2.0],
        &[20.0, 21.0, 22.0],
        0.0,
    );
    if matches!(wide, RuneMatch::Known { .. }) {
        return (wide, wdx, wdy);
    }
    let (chroma, cdx, cdy) = match_rune_slot_retry(
        frame,
        cx as f32,
        cy as f32,
        game_h,
        db,
        &[-9.0, -6.5, -4.0, -2.0, 0.0, 2.0, 4.0, 6.5, 9.0],
        &[-3.0, -1.5, 0.0, 1.5, 3.0],
        &[19.0, 20.0, 21.0, 22.0, 23.0],
        0.35,
    );
    if matches!(chroma, RuneMatch::Known { .. }) {
        return (chroma, cdx, cdy);
    }
    let final_best = match (wide, chroma) {
        (RuneMatch::Unknown { score: ws }, RuneMatch::Unknown { score: cs }) => {
            best_first.max(ws).max(cs)
        }
        _ => best_first,
    };
    (RuneMatch::Unknown { score: final_best }, best_dx, best_dy)
}

/// Является ли пиксель частью металлической/бронзовой горизонтальной кромки таблички.
#[inline]
fn is_plaque_border_px(frame: &Frame, x: usize, y: usize) -> bool {
    let (r, g, b) = frame.rgb(x, y);
    let lum = (r as i32 + g as i32 + b as i32) / 3;
    (75..=225).contains(&lum) && r as i32 >= b as i32 - 8 && (r as i32 - b as i32) <= 75 && (r as i32 - g as i32).abs() <= 45
}

/// Fallback-вариант для сильно тонированных карт (холодный синий, ядовитый зелёный, красный разлом).
/// Вызывается ТОЛЬКО если основной нейтрально-металлический проход нашёл 0 табличек под курсором!
#[inline]
fn is_plaque_border_px_tinted(frame: &Frame, x: usize, y: usize) -> bool {
    let (r, g, b) = frame.rgb(x, y);
    let lum = (r as i32 + g as i32 + b as i32) / 3;
    (70..=230).contains(&lum) && (r as i32 - b as i32).abs() <= 115 && (r as i32 - g as i32).abs() <= 85
}

/// Разбирает одну горизонтальную полосу таблички в список слотов (если известны внешние рамки).
pub fn parse_plaque_slots(
    frame: &Frame,
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    game_h: usize,
    db: &ExpedDb,
) -> Option<DetectedPlaque> {
    let pitch = PLAQUE_SLOT_PITCH * game_h as f32;
    let width = right.saturating_sub(left) as f32;
    if width < pitch * 0.8 {
        return None;
    }
    let k = ((width / pitch).round() as usize).clamp(1, 10);
    let actual_pitch = width / k as f32;
    if (actual_pitch - pitch).abs() > pitch * 0.16 {
        return None;
    }
    let cy = ((top as f32 + bottom as f32) * 0.5).round() as usize;
    // Центрируем ряд слотов относительно середины таблички фиксированным шагом `0.0518 * H` —
    // исключает накопленный сдвиг крайних слотов `#0` и `#last`!
    let mut cx_mid = (left as f32 + right as f32) * 0.5;
    let build_slots = |mid: f32| -> (Vec<DetectedSlot>, Vec<(f32, f32)>) {
        let mut out = Vec::with_capacity(k);
        let mut shifts = Vec::with_capacity(k);
        for i in 0..k {
            let cx = (mid + (i as f32 - (k as f32 - 1.0) * 0.5) * pitch).round().clamp(0.0, (frame.w - 1) as f32) as usize;
            let has_crown = detect_crown(frame, cx, top, game_h);
            let (rune, dx_r, dy_r) = match_rune_slot_ex(frame, cx, cy, game_h, db);
            out.push(DetectedSlot { cx, cy, has_crown, rune });
            shifts.push((dx_r, dy_r));
        }
        (out, shifts)
    };
    let (mut slots, shifts) = build_slots(cx_mid);

    // Если хотя бы 1 слот остался `?`, но в ряду есть >= 2 уверенных соседей со смещением
    // (например, на `1080p` весь ряд уезжает на `-6..-8 px`), перепроверяем `?` в медианном центре!
    let mut unk_cnt = slots.iter().filter(|s| matches!(s.rune, RuneMatch::Unknown { .. })).count();
    if unk_cnt >= 1 {
        let mut dxs: Vec<f32> = Vec::with_capacity(k);
        let mut dys: Vec<f32> = Vec::with_capacity(k);
        for (sl, &(dx_r, dy_r)) in slots.iter().zip(&shifts) {
            if matches!(sl.rune, RuneMatch::Known { score, .. } if score >= 0.72) {
                dxs.push(dx_r);
                dys.push(dy_r);
            }
        }
        if dxs.len() >= 2 {
            dxs.sort_by(|a, b| a.total_cmp(b));
            dys.sort_by(|a, b| a.total_cmp(b));
            let med_dx = dxs[dxs.len() / 2];
            let med_dy = dys[dys.len() / 2];
            if med_dx.abs() >= 1.5 || med_dy.abs() >= 1.5 {
                let scale = game_h as f32 / REF_H;
                let mut empty_probe = [0.0f32; TEMPLATE_LEN];
                for sl in &mut slots {
                    let shifted_cx_f = (sl.cx as f32 + med_dx * scale).clamp(0.0, (frame.w - 1) as f32);
                    let shifted_cy_f = (sl.cy as f32 + med_dy * scale).clamp(0.0, (frame.h - 1) as f32);
                    let shifted_cx = shifted_cx_f.round() as usize;
                    if matches!(sl.rune, RuneMatch::Empty) {
                        if med_dx.abs() >= 2.0 {
                            sl.has_crown |= detect_crown(frame, shifted_cx, top, game_h);
                        }
                        continue;
                    }
                    if !matches!(sl.rune, RuneMatch::Unknown { .. }) {
                        continue;
                    }
                    sl.has_crown |= detect_crown(frame, shifted_cx, top, game_h);
                    sample_slot_maxrgb(frame, shifted_cx_f, shifted_cy_f, 18.0 * scale, &mut empty_probe);
                    if is_empty_slot(&empty_probe) {
                        sl.cx = shifted_cx;
                        sl.rune = RuneMatch::Empty;
                        continue;
                    }
                    let (retry_m, _, _) = match_rune_slot_retry(
                        frame,
                        shifted_cx_f,
                        shifted_cy_f,
                        game_h,
                        db,
                        &[-4.5, -2.25, 0.0, 2.25, 4.5],
                        &[-3.0, -1.5, 0.0, 1.5, 3.0],
                        &[19.0, 20.0, 21.0, 22.0, 23.0],
                        0.35,
                    );
                    if matches!(retry_m, RuneMatch::Known { .. }) {
                        sl.cx = shifted_cx;
                        sl.rune = retry_m;
                    }
                }
                unk_cnt = slots.iter().filter(|s| matches!(s.rune, RuneMatch::Unknown { .. })).count();
            }
        }
    }

    // Если сбоку к табличке впритык наложилась карточка («Звериная шкура») или песок и сдвинула `cx_mid`
    // на ±10..20 px (из-за чего >= 2 слотов вышли `?`), быстро привязываем `cx_mid` по среднему слоту!
    if unk_cnt >= 2 {
        let scale = game_h as f32 / REF_H;
        let probe_i = k / 2;
        let mut best_shift = 0.0f32;
        let mut best_sc = 0.0f32;
        for sh in [-18.0f32, -12.0, -6.0, 6.0, 12.0, 18.0] {
            let cand_mid = cx_mid + sh * scale;
            let cx = (cand_mid + (probe_i as f32 - (k as f32 - 1.0) * 0.5) * pitch)
                .round()
                .clamp(0.0, (frame.w - 1) as f32) as usize;
            if let RuneMatch::Known { score, .. } = match_rune_slot(frame, cx, cy, game_h, db) {
                if score > best_sc {
                    best_sc = score;
                    best_shift = sh * scale;
                }
            }
        }
        if best_sc >= 0.70 {
            let (alt_slots, _) = build_slots(cx_mid + best_shift);
            let alt_unk = alt_slots.iter().filter(|s| matches!(s.rune, RuneMatch::Unknown { .. })).count();
            let alt_known = alt_slots.iter().filter(|s| matches!(s.rune, RuneMatch::Known { .. })).count();
            let cur_known = slots.iter().filter(|s| matches!(s.rune, RuneMatch::Known { .. })).count();
            if alt_known > cur_known || alt_unk < unk_cnt {
                cx_mid += best_shift;
                let _ = cx_mid;
                slots = alt_slots;
            }
        }
    }
    Some(DetectedPlaque {
        left,
        right,
        top,
        bottom,
        powered: k >= 7,
        slots,
    })
}

/// Геометрия одной таблички до дорогого NCC-распознавания рун.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaqueGeom {
    pub left: usize,
    pub right: usize,
    pub top: usize,
    pub bottom: usize,
    pub slot_count: usize,
}

/// Быстрый (`< 2 мс`) и строгий поиск **только геометрии** табличек ремнантов на кадре `F1`.
/// Тройной 2D-UI инвариант (исключает землю, скалы, палки и траву — **0 ложных срабатываний**!):
/// 1. Яркая ровная верхняя металлическая кромка (`y=top`, `>= 68%` пикселей `is_plaque_border_px`).
/// 2. Тёмная внутренняя канавка прямо под верхней рамкой (`dy ≈ 5 px`, `>= 60%` пикселей `lum <= 40`).
/// 3. Почти чёрная нижняя внутренняя канавка (`dy ≈ 51..53 px`, `>= 68%` пикселей `lum <= 32`)
///    + нижний металлический буртик (`dy + 2`).
pub fn find_plaques_geom(frame: &Frame, excludes: &[ExcludeRect]) -> Vec<PlaqueGeom> {
    let h = frame.h;
    let k = h as f32 / REF_H;
    let y_start = (0.008 * h as f32) as usize;
    let y_end = (0.86 * h as f32).min(h.saturating_sub((62.0 * k) as usize + 2) as f32) as usize;
    find_plaques_geom_inner(frame, excludes, y_start, y_end, is_plaque_border_px)
}

/// Локальный fallback-поиск цвето-тонированных табличек в полосе `target_y ± 0.12*H`.
/// Сохраняет все яркостные инварианты (`row_bright`, `tg_ok`, `bg_ok`, `dy=49..53*k`, `thick>=2 px`).
pub fn find_plaques_geom_fallback_at(
    frame: &Frame,
    excludes: &[ExcludeRect],
    target_y: usize,
) -> Vec<PlaqueGeom> {
    let h = frame.h;
    let k = h as f32 / REF_H;
    let band = (0.12 * h as f32) as usize;
    let y_min = (0.015 * h as f32) as usize;
    let y_max = (0.86 * h as f32).min(h.saturating_sub((62.0 * k) as usize + 2) as f32) as usize;
    let y_start = target_y.saturating_sub(band).max(y_min);
    let y_end = (target_y + band).min(y_max);
    if y_end <= y_start {
        return Vec::new();
    }
    find_plaques_geom_inner(frame, excludes, y_start, y_end, is_plaque_border_px_tinted)
}

fn find_plaques_geom_inner(
    frame: &Frame,
    excludes: &[ExcludeRect],
    y_start: usize,
    y_end: usize,
    border_px: fn(&Frame, usize, usize) -> bool,
) -> Vec<PlaqueGeom> {
    let h = frame.h;
    let k = h as f32 / REF_H;
    let pitch = PLAQUE_SLOT_PITCH * h as f32;
    let min_run = (pitch * 1.6) as usize;
    let max_run = (pitch * 11.2) as usize;
    let dy50 = (50.0 * k).round() as usize;
    let dy52 = (52.0 * k).round() as usize;
    let dy54 = (54.0 * k).round() as usize;
    // Колонка принадлежит табличке, только если верхняя кромка светлая И нижняя канавка (dy≈50..54) тёмная:
    // это полностью исключает «прилипание» светлого песка/снега (как на two_f1!) И тёмной земли сбоку!
    let is_plaque_col = |xx: usize, yy: usize| -> bool {
        if !border_px(frame, xx, yy) {
            let (r, g, b) = frame.rgb(xx, yy);
            if !is_crown_gold_px(r, g, b) {
                return false;
            }
        }
        let y0 = (yy + dy50).min(h - 1);
        let y1 = (yy + dy52).min(h - 1);
        let y2 = (yy + dy54).min(h - 1);
        frame.lum(xx, y0) <= 38 || frame.lum(xx, y1) <= 38 || frame.lum(xx, y2) <= 38
    };

    let mut found: Vec<PlaqueGeom> = Vec::new();
    let mut y = y_start;
    while y < y_end {
        let mut x = 0usize;
        while x < frame.w {
            if is_excluded(x, y, excludes) || !is_plaque_col(x, y) {
                x += 1;
                continue;
            }
            let sx = x;
            let mut gap = 0usize;
            while x < frame.w && !is_excluded(x, y, excludes) {
                if is_plaque_col(x, y) {
                    gap = 0;
                    x += 1;
                } else {
                    gap += 1;
                    // Пропускаем только узкую корону/блик на верхней рамке
                    if gap > (0.018 * h as f32) as usize {
                        x -= gap;
                        break;
                    }
                    x += 1;
                }
            }
            let ex = x;
            let run = ex.saturating_sub(sx);
            if run >= min_run && run <= max_run + (pitch * 5.0) as usize {
                // Сначала ищем самый длинный связный отрезок нижней канавки + буртика внутри `[sx..ex]`:
                // это сразу отрезает и солнечный песок слева, и наложившуюся карточку («Звериная шкура») справа
                // ЕЩЁ ДО проверки `top_ok` / `tg_ok` / `bg_ok`!
                let dy_min = (49.0 * k).round() as usize;
                let dy_max = (53.0 * k).round() as usize;
                let bev_off = (2.0 * k).round().max(1.0) as usize;
                let max_gap = (5.0 * k).round() as usize;
                let mut best_trim: Option<(usize, usize, usize, f32)> = None; // (gy, l, r, score)
                for dy in dy_min..=dy_max {
                    let gy = y + dy;
                    if gy + bev_off >= h {
                        break;
                    }
                    let is_groove = |xx: usize| frame.lum(xx, gy) <= 32;
                    let (mut best_l, mut best_r) = (sx, sx);
                    let mut cur = sx;
                    while cur < ex {
                        if !is_groove(cur) {
                            cur += 1;
                            continue;
                        }
                        let cl = cur;
                        let mut g = 0usize;
                        let mut end = cur;
                        while cur < ex {
                            if is_groove(cur) {
                                g = 0;
                                cur += 1;
                                end = cur;
                            } else {
                                g += 1;
                                cur += 1;
                                if g > max_gap {
                                    break;
                                }
                            }
                        }
                        if end - cl > best_r - best_l {
                            best_l = cl;
                            best_r = end;
                        }
                    }
                    let seg_len = best_r.saturating_sub(best_l);
                    if seg_len >= min_run && seg_len <= max_run {
                        let s0 = best_l + (8.0 * k) as usize;
                        let s1 = best_r.saturating_sub((8.0 * k) as usize);
                        if s1 > s0 + 20 && !is_excluded((s0 + s1) / 2, gy, excludes) {
                            let (mut sum_g, mut sum_b, mut cnt) = (0f32, 0f32, 0usize);
                            for xx in (s0..s1).step_by(3) {
                                sum_g += frame.lum(xx, gy) as f32;
                                sum_b += frame.lum(xx, (gy + bev_off).min(h - 1)) as f32;
                                cnt += 1;
                            }
                            let avg_g = sum_g / cnt.max(1) as f32;
                            let avg_b = sum_b / cnt.max(1) as f32;
                            // Приоритет — максимальная длина канавки + чёткий нижний буртик под ней,
                            // чтобы короткая тёмная тень ниже таблички (`dy=56`) не вытесняла реальную канавку (`dy=51`).
                            let trim_score = seg_len as f32
                                + (avg_b - avg_g).clamp(0.0, 25.0) * 1.5
                                - avg_g * 2.0;
                            if avg_g <= 28.0 && best_trim.is_none_or(|(_, _, _, bs)| trim_score > bs) {
                                best_trim = Some((gy, best_l, best_r, trim_score));
                            }
                        }
                    }
                }

                if let Some((best_gy, t_sx, t_ex, _)) = best_trim {
                    let sample_x0 = t_sx + (10.0 * k) as usize;
                    let sample_x1 = t_ex.saturating_sub((10.0 * k) as usize);
                    if sample_x1 > sample_x0 + 24 {
                        // 1. Проверка прямолинейности, яркости и толщины верхней рамки (>= 2 px,
                        //    отсекает 1-пиксельные оси графиков Latency/FPS!) + привязка к самой яркой строке.
                        let row_bright = |ry: usize| -> (usize, usize, f32) {
                            let (mut hi, mut sum, mut cnt) = (0usize, 0f32, 0usize);
                            for xx in (sample_x0..sample_x1).step_by(2) {
                                let l = frame.lum(xx, ry);
                                sum += l as f32;
                                if (65..=230).contains(&l) {
                                    hi += 1;
                                }
                                cnt += 1;
                            }
                            (hi, cnt, sum / cnt.max(1) as f32)
                        };
                        let (top_hi, top_cnt, mut top_avg) = row_bright(y);
                        let mut top_y = y;
                        let mut thick_ok = false;
                        let mut top_ok = top_cnt >= 16 && top_hi * 100 >= top_cnt * 68 && top_avg >= 68.0;
                        if top_ok {
                            for adj in [y.saturating_sub(1), (y + 1).min(h - 1)] {
                                if adj == y {
                                    continue;
                                }
                                let (ahi, acnt, aavg) = row_bright(adj);
                                if acnt >= 16 && ahi * 100 >= acnt * 55 && aavg >= 62.0 {
                                    thick_ok = true;
                                    if aavg > top_avg {
                                        top_avg = aavg;
                                        top_y = adj;
                                    }
                                }
                            }
                            top_ok = thick_ok;
                        }

                        // 2. Тёмная верхняя канавка (`dy = 4..7 px` при H=1124), считаем по медиане из-за свечения корон
                        let mut tg_ok = false;
                        if top_ok {
                            let dy_lo = (4.0 * k).round() as usize;
                            let dy_hi = (7.0 * k).round() as usize;
                            let mut lums: Vec<u8> = Vec::with_capacity(128);
                            for dy in dy_lo..=dy_hi {
                                let yy = top_y + dy;
                                if yy >= h {
                                    continue;
                                }
                                lums.clear();
                                let mut dark = 0usize;
                                for xx in (sample_x0..sample_x1).step_by(3) {
                                    let l = frame.lum(xx, yy);
                                    lums.push(l);
                                    if l <= 44 {
                                        dark += 1;
                                    }
                                }
                                let cnt = lums.len();
                                if cnt >= 10 && dark * 100 >= cnt * 45 {
                                    lums.sort_unstable();
                                    let med = lums[cnt / 2] as f32;
                                    if med <= 42.0 && top_avg - med >= 32.0 {
                                        tg_ok = true;
                                        break;
                                    }
                                }
                            }
                        }

                        // 3. Проверка качества нижней канавки `best_gy` + буртика на обрезанном отрезке `[t_sx..t_ex]`
                        let mut bg_ok = false;
                        if tg_ok && best_gy >= top_y + dy_min.saturating_sub(1) && best_gy <= top_y + dy_max + 1 {
                            let (mut dark, mut sum_g, mut sum_b, mut cnt) = (0usize, 0f32, 0f32, 0usize);
                            for xx in (sample_x0..sample_x1).step_by(3) {
                                let lg = frame.lum(xx, best_gy);
                                let lb = frame.lum(xx, (best_gy + bev_off).min(h - 1));
                                sum_g += lg as f32;
                                sum_b += lb as f32;
                                if lg <= 32 {
                                    dark += 1;
                                }
                                cnt += 1;
                            }
                            let avg_g = sum_g / cnt.max(1) as f32;
                            let avg_b = sum_b / cnt.max(1) as f32;
                            if cnt >= 10
                                && dark * 100 >= cnt * 68
                                && avg_g <= 28.0
                                && top_avg - avg_g >= 48.0
                                && (avg_b - avg_g >= 5.0 || dark * 100 >= cnt * 85)
                            {
                                bg_ok = true;
                            }
                        }

                        if bg_ok {
                            let side_trim = (0.008 * h as f32).round() as usize;
                            let inner_l = (t_sx + side_trim).min(t_ex);
                            let inner_r = t_ex.saturating_sub(side_trim).max(inner_l);
                            let width = inner_r.saturating_sub(inner_l) as f32;
                            let slot_count = ((width / pitch).round() as usize).clamp(1, 10);
                            let actual_pitch = width / slot_count as f32;
                            if (actual_pitch - pitch).abs() <= pitch * 0.16 {
                                let slot_bot = (top_y as f32 + 0.0516 * h as f32).round() as usize;
                                let cand = PlaqueGeom {
                                    left: inner_l,
                                    right: inner_r,
                                    top: top_y,
                                    bottom: slot_bot,
                                    slot_count,
                                };
                                // При пересечении по вертикали (напр., иконка дропа над табличкой) оставляем более широкую!
                                if let Some(prev) = found.iter_mut().find(|p| {
                                    let y_close = (p.top as isize - top_y as isize).abs() < (0.056 * h as f32) as isize;
                                    let x_ov = p.left.max(inner_l) < p.right.min(inner_r);
                                    y_close && x_ov
                                }) {
                                    if (cand.right - cand.left) > (prev.right - prev.left) + (0.02 * h as f32) as usize {
                                        *prev = cand;
                                    }
                                } else {
                                    found.push(cand);
                                }
                            }
                        }
                    }
                }
            }
            x += 2;
        }
        y += 2;
    }
    found
}

/// Запускает детекцию корон и NCC-матчинг рун только для выбранной таблички.
pub fn fill_plaque_slots(frame: &Frame, geom: &PlaqueGeom, db: &ExpedDb) -> Option<DetectedPlaque> {
    parse_plaque_slots(frame, geom.left, geom.right, geom.top, geom.bottom, frame.h, db)
}

/// Находит все таблички ремнантов вместе с рунами (для тестов и удобства).
pub fn find_plaques(frame: &Frame, excludes: &[ExcludeRect], db: &ExpedDb) -> Vec<DetectedPlaque> {
    find_plaques_geom(frame, excludes)
        .iter()
        .filter_map(|g| fill_plaque_slots(frame, g, db))
        .collect()
}

/// Проверка сдвига камеры по 6 playfield-патчам (строго вне HUD-углов, графа FPS и миникарты).
pub fn camera_shifted(f1: &Frame, f2: &Frame, plaques: &[PlaqueGeom], excludes: &[ExcludeRect]) -> bool {
    if f1.w != f2.w || f1.h != f2.h {
        return true;
    }
    let (w, h) = (f1.w, f1.h);
    let pw = (0.06 * h as f32).round() as usize;
    let ph = pw;
    let anchors: [(f32, f32); 6] = [
        (0.10, 0.22),
        (0.10, 0.56),
        (0.32, 0.18),
        (0.62, 0.18),
        (0.64, 0.58),
        (0.36, 0.66),
    ];
    let mut mads = Vec::with_capacity(6);
    for (fx, fy) in anchors {
        let x0 = (fx * w as f32) as usize;
        let y0 = (fy * h as f32) as usize;
        let x1 = (x0 + pw).min(w);
        let y1 = (y0 + ph).min(h);
        let mut sum = 0u64;
        let mut cnt = 0u64;
        for y in (y0..y1).step_by(3) {
            for x in (x0..x1).step_by(3) {
                if is_excluded(x, y, excludes) {
                    continue;
                }
                let in_plaque = plaques.iter().any(|p| x >= p.left && x <= p.right && y >= p.top && y <= p.bottom);
                if in_plaque {
                    continue;
                }
                let d = (f1.lum(x, y) as i32 - f2.lum(x, y) as i32).unsigned_abs() as u64;
                sum += d;
                cnt += 1;
            }
        }
        if cnt >= 25 {
            mads.push(sum as f32 / cnt as f32);
        }
    }
    if mads.len() < 3 {
        return false;
    }
    mads.sort_by(|a, b| a.total_cmp(b));
    let med = mads[mads.len() / 2];
    med > 10.0
}

/// Подогнанный эллипс зелёного круга взрыва на экране.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlastEllipse {
    pub cx: f32,
    pub cy: f32,
    pub rx: f32,
    pub ry: f32,
}

impl BlastEllipse {
    #[inline]
    pub fn norm_dist(&self, x: f32, y: f32) -> f32 {
        let dx = (x - self.cx) / self.rx;
        let dy = (y - self.cy) / self.ry;
        (dx * dx + dy * dy).sqrt()
    }
}

/// Результат глобального поиска взрывчатки на `F1`:
/// - `Ellipse(e)` — точный эллипс зелёного круга (поддерживает любой кастомный радиус `0.20..1.05 * H`
///   и любое смещение/клампинг мины на весь экран, не привязан к позиции курсора!).
/// - `FullScreenBeam { cx, cy }` — найден яркий зелёный луч установки, но кольцо взрыва ушло за края экрана (`> 1.05 * H`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlastFit {
    Ellipse(BlastEllipse),
    FullScreenBeam { cx: f32, cy: f32 },
}

/// Глобально ищет реальный центр (по вертикальному зелёному лучу установки) и любой кастомный радиус
/// (`0.20..1.05 * H`, вплоть до полного экрана) взрывчатки на `F1` (или `ΔGreen(F1 - F2)`).
/// НЕ привязывается к `cursor_prior` при клампинге мины далеко от мышки и НИКОГДА не выдумывает
/// фиктивный круг на пустом кадре без луча/кольца.
pub fn fit_blast_area(
    f1: &Frame,
    f2: Option<&Frame>,
    cursor_prior: Option<(f32, f32)>,
    hint_rx_ratio: Option<f32>,
    excludes: &[ExcludeRect],
) -> Option<BlastFit> {
    let step = 4usize;
    let gw = f1.w / step;
    let gh = f1.h / step;
    if gw < 30 || gh < 30 {
        return None;
    }
    let h = f1.h as f32;
    let y_hud = (0.86 * gh as f32) as usize;
    let dg_thresh = if f2.is_some() { 20 } else { 18 };

    let mut raw = vec![0u8; gw * gh];
    let mut tint_grid = vec![0i16; gw * y_hud];
    let mut beam_ps = vec![0u32; (y_hud + 1) * gw];
    for gy in 0..y_hud {
        let y = gy * step;
        let prev_off = gy * gw;
        let cur_off = (gy + 1) * gw;
        for gx in 0..gw {
            let x = gx * step;
            let mut bval = 0u32;
            if !is_excluded(x, y, excludes) {
                let (_, g1_ch, _) = f1.rgb(x, y);
                let g1 = f1.green_exc(x, y);
                let signed_tint = if let Some(f2) = f2 {
                    g1 - f2.green_exc(x, y)
                } else {
                    g1
                };
                tint_grid[prev_off + gx] = signed_tint as i16;
                let dg = if f2.is_some() { signed_tint.max(0) } else { g1 };
                if dg > dg_thresh {
                    raw[prev_off + gx] = 1;
                }
                if f2.is_some() {
                    if g1_ch > 120 && dg > 20 {
                        bval = (g1_ch as i32 + dg) as u32;
                    }
                } else if g1_ch > 125 && g1 > 22 {
                    bval = (g1_ch as i32 + g1) as u32;
                }
            }
            beam_ps[cur_off + gx] = beam_ps[prev_off + gx] + bval;
        }
    }

    // 1. Глобальный поиск вертикального зелёного луча установки по всему игровому полю (`< 0.4 мс`).
    //    Показывает ТОЧНОЕ место закладки заряда, даже если игра зажата радиусом цепи в 800 px от курсора!
    let bw = ((0.007 * h) / step as f32).round().max(2.0) as usize;
    let bh = ((0.058 * h) / step as f32).round().max(12.0) as usize;
    let cell_area = ((2 * bw + 1) * (2 * bh)).max(1) as f32;
    let mut best_beam = (0u32, 0usize, 0usize);
    if y_hud > 2 * bh + 1 && gw > 2 * bw + 1 {
        for gy in bh..(y_hud - bh) {
            let top_off = (gy - bh) * gw;
            let bot_off = (gy + bh) * gw;
            for gx in bw..(gw - bw) {
                let mut s = 0u32;
                for dx in (gx - bw)..=(gx + bw) {
                    s += beam_ps[bot_off + dx] - beam_ps[top_off + dx];
                }
                if s > best_beam.0 {
                    best_beam = (s, gx, gy);
                }
            }
        }
    }
    let beam_mean = best_beam.0 as f32 / cell_area;
    let beam_center = (beam_mean >= 75.0).then(|| {
        (
            (best_beam.1 * step) as f32,
            (best_beam.2 * step) as f32 + 0.065 * h,
        )
    });

    // 2. Фильтр локальной плотности 5×5 -> очищенная маска тонкого зелёного кольца `ring_mask`
    let mut ring_mask = vec![0u8; gw * gh];
    let mut ring_pts: Vec<(f32, f32)> = Vec::new();
    for gy in 2..y_hud.saturating_sub(2) {
        for gx in 2..gw.saturating_sub(2) {
            if raw[gy * gw + gx] == 0 {
                continue;
            }
            let mut cnt = 0u32;
            for ny in (gy - 2)..=(gy + 2) {
                let off = ny * gw;
                for nx in (gx - 2)..=(gx + 2) {
                    cnt += raw[off + nx] as u32;
                }
            }
            if (2..=10).contains(&cnt) {
                ring_mask[gy * gw + gx] = 1;
                ring_pts.push(((gx * step) as f32, (gy * step) as f32));
            }
        }
    }

    let ratio = 0.74f32;
    let sample_ring = |x: f32, y: f32| -> bool {
        let gx = (x / step as f32).round() as isize;
        let gy = (y / step as f32).round() as isize;
        if gx < 0 || gy < 0 || gx >= gw as isize || gy >= y_hud as isize {
            return false;
        }
        let (gx, gy) = (gx as usize, gy as usize);
        for ny in gy.saturating_sub(1)..=(gy + 1).min(y_hud - 1) {
            let off = ny * gw;
            for nx in gx.saturating_sub(1)..=(gx + 1).min(gw - 1) {
                if ring_mask[off + nx] != 0 {
                    return true;
                }
            }
        }
        false
    };
    let sample_raw = |x: f32, y: f32| -> bool {
        let gx = (x / step as f32).round() as isize;
        let gy = (y / step as f32).round() as isize;
        if gx < 0 || gy < 0 || gx >= gw as isize || gy >= y_hud as isize {
            return false;
        }
        raw[gy as usize * gw + gx as usize] != 0
    };

    // Оценка эллипса по 48 точкам с ограниченной нормировкой на видимую долю дуги (<= 2.2×,
    // чтобы случайный гигантский радиус с 9 точками не перебивал реальное кольцо!)
    let score_cand = |cx: f32, cy: f32, rx: f32, ry: f32| -> (f32, usize, usize) {
        let mut s = 0.0f32;
        let mut vis = 0usize;
        let mut hits = 0usize;
        for i in 0..48 {
            let ang = i as f32 * (std::f32::consts::TAU / 48.0);
            let (ca, sa) = (ang.cos(), ang.sin());
            let (px, py) = (cx + rx * ca, cy + ry * sa);
            if px < 0.0 || py < 0.0 || px >= f1.w as f32 || py >= 0.86 * h {
                continue;
            }
            vis += 1;
            if sample_ring(px, py) {
                hits += 1;
                s += 1.0;
                let fl_in = sample_raw(cx + (rx - 12.0) * ca, cy + (ry - 12.0) * sa);
                let fl_out = sample_raw(cx + (rx + 12.0) * ca, cy + (ry + 12.0) * sa);
                if !fl_in {
                    s += 0.35;
                }
                if !fl_out {
                    s += 0.35;
                }
            }
        }
        if vis < 10 {
            return (0.0, 0, vis);
        }
        let scale = (48.0 / vis as f32).min(2.2);
        let mut norm_s = s * scale;
        // Мягкий приоритет радиуса текущей карты (гасит случайные скачки rx=298/1008, не мешая кастомным!)
        if let Some(hr) = hint_rx_ratio {
            if ((rx / h) - hr).abs() <= 0.055 {
                norm_s *= 1.12;
            }
        }
        (norm_s, hits, vis)
    };

    // Карта зелёной заливки внутри круга vs снаружи (`F1 - F2` или чистый `green_exc(F1)`):
    // подтверждает реальную зону взрыва (внутри чуть зеленее, снаружи нет) и отсекает случайный шум/траву.
    let tint_contrast = |e: BlastEllipse| -> (f32, f32) {
        let rx = e.rx.max(1.0);
        let ry = e.ry.max(1.0);
        let gx0 = (((e.cx - 1.32 * rx) / step as f32).floor() as isize).clamp(0, gw as isize) as usize;
        let gx1 = (((e.cx + 1.32 * rx) / step as f32).ceil() as isize).clamp(0, gw as isize) as usize;
        let gy0 = (((e.cy - 1.32 * ry) / step as f32).floor() as isize).clamp(0, y_hud as isize) as usize;
        let gy1 = (((e.cy + 1.32 * ry) / step as f32).ceil() as isize).clamp(0, y_hud as isize) as usize;
        let (mut in_sum, mut in_cnt, mut in_pos) = (0i64, 0u32, 0u32);
        let (mut out_sum, mut out_cnt, mut out_pos) = (0i64, 0u32, 0u32);
        for gy in (gy0..gy1).step_by(2) {
            let y = gy * step;
            let dy = (y as f32 - e.cy) / ry;
            let dy2 = dy * dy;
            if dy2 > 1.30 * 1.30 {
                continue;
            }
            let row_off = gy * gw;
            for gx in (gx0..gx1).step_by(2) {
                let x = gx * step;
                if is_excluded(x, y, excludes) {
                    continue;
                }
                let dx = (x as f32 - e.cx) / rx;
                let d2 = dx * dx + dy2;
                let ge = tint_grid[row_off + gx];
                if d2 < 0.85 * 0.85 {
                    in_sum += ge as i64;
                    in_cnt += 1;
                    if ge >= 4 {
                        in_pos += 1;
                    }
                } else if (1.08 * 1.08..=1.30 * 1.30).contains(&d2) {
                    out_sum += ge as i64;
                    out_cnt += 1;
                    if ge >= 4 {
                        out_pos += 1;
                    }
                }
            }
        }
        if in_cnt < 25 || out_cnt < 25 {
            return (0.0, 0.0);
        }
        let mean_diff = (in_sum as f32 / in_cnt as f32) - (out_sum as f32 / out_cnt as f32);
        let pos_diff = (in_pos as f32 / in_cnt as f32) - (out_pos as f32 / out_cnt as f32);
        (mean_diff, pos_diff)
    };

    let refine_ellipse = |seed: BlastEllipse, coarse: bool| -> (BlastEllipse, (f32, usize, usize)) {
        let mut best = seed;
        let mut best_sc = score_cand(seed.cx, seed.cy, seed.rx, seed.ry);
        if coarse {
            let step_xy = (0.018 * h).max(8.0);
            for &rat in &[0.71f32, 0.75, 0.79] {
                for dyi in -2..=2 {
                    for dxi in -2..=2 {
                        for dr in [-0.015 * h, 0.0, 0.015 * h] {
                            let rx = (seed.rx + dr).clamp(0.20 * h, 1.05 * h);
                            let cx = seed.cx + dxi as f32 * step_xy;
                            let cy = seed.cy + dyi as f32 * step_xy;
                            let sc = score_cand(cx, cy, rx, rx * rat);
                            if sc.0 > best_sc.0 {
                                best_sc = sc;
                                best = BlastEllipse { cx, cy, rx, ry: rx * rat };
                            }
                        }
                    }
                }
            }
        }
        let (bcx, bcy, brx, brat) = (best.cx, best.cy, best.rx, best.ry / best.rx.max(1.0));
        let f_step = (0.008 * h).max(4.0);
        for &rat in &[(brat - 0.02).clamp(0.69, 0.82), brat, (brat + 0.02).clamp(0.69, 0.82)] {
            for dyi in -2..=2 {
                for dxi in -2..=2 {
                    for dr in [-0.008 * h, 0.0, 0.008 * h] {
                        let rx = (brx + dr).clamp(0.20 * h, 1.05 * h);
                        let sc = score_cand(bcx + dxi as f32 * f_step, bcy + dyi as f32 * f_step, rx, rx * rat);
                        if sc.0 > best_sc.0 {
                            best_sc = sc;
                            best = BlastEllipse {
                                cx: bcx + dxi as f32 * f_step,
                                cy: bcy + dyi as f32 * f_step,
                                rx,
                                ry: rx * rat,
                            };
                        }
                    }
                }
            }
        }
        (best, best_sc)
    };

    // 3. Способ A (основной): вертикальный зелёный луч -> 1D-радиальная гистограмма по `0.20..1.05 * H`
    let mut beam_res: Option<(BlastEllipse, (f32, usize, usize))> = None;
    let mut full_screen_beam: Option<(f32, f32)> = None;
    if let Some((bx, by)) = beam_center {
        let mut bins = [0u32; 86]; // 0.20*H .. 1.05*H шаг 0.01*H
        for &(px, py) in &ring_pts {
            let dx = px - bx;
            let dy = (py - by) / ratio;
            let rn = (dx * dx + dy * dy).sqrt() / h;
            let bi = ((rn - 0.20) * 100.0).floor() as isize;
            if (0..86).contains(&bi) {
                bins[bi as usize] += 1;
            }
        }
        let mut cand_r: Vec<f32> = Vec::with_capacity(4);
        let mut peak1 = (0u32, 14usize);
        for i in 1..85 {
            let sm = bins[i - 1] + bins[i] + bins[i + 1];
            if sm > peak1.0 {
                peak1 = (sm, i);
            }
        }
        if peak1.0 >= 12 {
            cand_r.push((0.20 + peak1.1 as f32 * 0.01) * h);
        }
        let mut peak2 = (0u32, 14usize);
        for i in 1..85 {
            if (i as isize - peak1.1 as isize).abs() < 6 {
                continue;
            }
            let sm = bins[i - 1] + bins[i] + bins[i + 1];
            if sm > peak2.0 {
                peak2 = (sm, i);
            }
        }
        if peak2.0 >= 12 {
            cand_r.push((0.20 + peak2.1 as f32 * 0.01) * h);
        }
        if let Some(hr) = hint_rx_ratio {
            cand_r.push(hr.clamp(0.20, 1.05) * h);
        }
        if cand_r.is_empty() {
            cand_r.push(0.33 * h);
        }

        let mut best_a = BlastEllipse { cx: bx, cy: by, rx: cand_r[0], ry: cand_r[0] * ratio };
        let mut best_sc_a = (0.0f32, 0usize, 0usize);
        for &rx0 in &cand_r {
            let (e, sc) = refine_ellipse(BlastEllipse { cx: bx, cy: by, rx: rx0, ry: rx0 * ratio }, true);
            if sc.0 > best_sc_a.0 {
                best_a = e;
                best_sc_a = sc;
            }
        }

        let min_norm = if f2.is_some() { 11.0 } else { 9.0 };
        if best_sc_a.0 >= min_norm && best_sc_a.1 >= 6 {
            beam_res = Some((best_a, best_sc_a));
        } else if beam_mean >= 115.0 {
            full_screen_beam = Some((bx, by));
        }
    }

    // 4. Способ B (глобальный, не зависит ни от луча, ни от мышки!):
    //    3-точечный circumcenter RANSAC по тонкому зелёному кольцу + проверка карты зелёной заливки внутри круга.
    //    Срабатывает, если луч закрыт табличкой/камнем/персонажем, либо сверяет слабый луч.
    let need_global_ring = beam_res.is_none()
        || beam_mean < 120.0
        || beam_res.is_some_and(|(_, sc)| sc.1 < 18);
    let mut ring_res: Option<(BlastEllipse, (f32, usize, usize), (f32, f32))> = None;
    if need_global_ring && ring_pts.len() >= 20 {
        let mut seeds: Vec<(BlastEllipse, f32)> = Vec::with_capacity(4);
        let push_seed = |seeds: &mut Vec<(BlastEllipse, f32)>, e: BlastEllipse, sc: f32| {
            if sc <= 0.0 {
                return;
            }
            if let Some(prev) = seeds.iter_mut().find(|(pe, _)| {
                (pe.cx - e.cx).hypot(pe.cy - e.cy) <= 0.12 * h && (pe.rx - e.rx).abs() <= 0.08 * h
            }) {
                if sc > prev.1 {
                    *prev = (e, sc);
                }
            } else if seeds.len() < 3 {
                seeds.push((e, sc));
            } else if let Some((mi, _)) = seeds.iter().enumerate().min_by(|a, b| a.1 .1.total_cmp(&b.1 .1)) {
                if sc > seeds[mi].1 {
                    seeds[mi] = (e, sc);
                }
            }
        };

        // 4a. Глобальный детерминированный 3-point RANSAC по всем точкам кольца (работает в любой точке экрана!)
        let n = ring_pts.len();
        let m = n.min(280);
        let min_pair_d2 = (0.09 * h) * (0.09 * h);
        for t in 0..320usize {
            let p1 = ring_pts[((t * 17) % m) * n / m];
            let p2 = ring_pts[((t * 53 + 11) % m) * n / m];
            let p3 = ring_pts[((t * 97 + 29) % m) * n / m];
            let d12 = (p1.0 - p2.0).powi(2) + (p1.1 - p2.1).powi(2);
            let d23 = (p2.0 - p3.0).powi(2) + (p2.1 - p3.1).powi(2);
            let d31 = (p3.0 - p1.0).powi(2) + (p3.1 - p1.1).powi(2);
            if d12 < min_pair_d2 || d23 < min_pair_d2 || d31 < min_pair_d2 {
                continue;
            }
            let (x1, y1) = (p1.0, p1.1 / ratio);
            let (x2, y2) = (p2.0, p2.1 / ratio);
            let (x3, y3) = (p3.0, p3.1 / ratio);
            let det = 2.0 * (x1 * (y2 - y3) + x2 * (y3 - y1) + x3 * (y1 - y2));
            if det.abs() < 1e3 {
                continue;
            }
            let u1 = x1 * x1 + y1 * y1;
            let u2 = x2 * x2 + y2 * y2;
            let u3 = x3 * x3 + y3 * y3;
            let cx = (u1 * (y2 - y3) + u2 * (y3 - y1) + u3 * (y1 - y2)) / det;
            let cy_s = (u1 * (x3 - x2) + u2 * (x1 - x3) + u3 * (x2 - x1)) / det;
            let rx = (x1 - cx).hypot(y1 - cy_s);
            let cy = cy_s * ratio;
            if !(0.20 * h..=1.05 * h).contains(&rx)
                || cx < -0.3 * f1.w as f32
                || cx > 1.3 * f1.w as f32
                || cy < -0.2 * h
                || cy > 1.1 * h
            {
                continue;
            }
            let sc = score_cand(cx, cy, rx, rx * ratio);
            if sc.1 >= 8 {
                push_seed(&mut seeds, BlastEllipse { cx, cy, rx, ry: rx * ratio }, sc.0);
            }
        }

        // 4b. Дополнительный seed около курсора (помогает только для короткой дуги у края экрана)
        if let Some((p_cx, p_cy)) = cursor_prior {
            let mut rx_vals = vec![0.32 * h, 0.37 * h, 0.44 * h];
            if let Some(hr) = hint_rx_ratio {
                rx_vals.push(hr.clamp(0.20, 1.05) * h);
            }
            let mut best_p = (BlastEllipse { cx: p_cx, cy: p_cy, rx: rx_vals[0], ry: rx_vals[0] * ratio }, 0.0f32);
            let c_step = (0.05 * h).max(20.0);
            for dyi in -2..=2 {
                for dxi in -2..=2 {
                    for &rx in &rx_vals {
                        let cx = p_cx + dxi as f32 * c_step;
                        let cy = p_cy + dyi as f32 * c_step;
                        let sc = score_cand(cx, cy, rx, rx * ratio);
                        if sc.0 > best_p.1 {
                            best_p = (BlastEllipse { cx, cy, rx, ry: rx * ratio }, sc.0);
                        }
                    }
                }
            }
            push_seed(&mut seeds, best_p.0, best_p.1);
        }

        // 4c. Доводка лучших глобальных кандидатов и проверка по карте зелёной заливки внутри круга
        let mut best_b: Option<(BlastEllipse, (f32, usize, usize), (f32, f32))> = None;
        for (seed, _) in seeds {
            let (e, sc) = refine_ellipse(seed, true);
            if sc.2 < 10 {
                continue;
            }
            let cov = sc.1 as f32 / sc.2 as f32;
            let tc = tint_contrast(e);
            let tint_ok = tc.0 >= 0.8 || tc.1 >= 0.04;
            let accepted = (sc.1 >= 11 && cov >= 0.30 && sc.0 >= 15.0 && tint_ok)
                || (sc.1 >= 18 && cov >= 0.44 && sc.0 >= 24.0);
            if accepted && best_b.is_none_or(|(_, bsc, _)| sc.0 > bsc.0) {
                best_b = Some((e, sc, tc));
            }
        }
        ring_res = best_b;
    }

    // 5. Сверка двух независимых способов (Луч vs Глобальное кольцо + Зелёная заливка)
    match (beam_res, ring_res) {
        (Some((ea, sca)), Some((eb, scb, tcb))) => {
            let same = (ea.cx - eb.cx).hypot(ea.cy - eb.cy) <= 0.10 * h
                && (ea.rx - eb.rx).abs() <= 0.08 * h;
            if same {
                // Оба способа сошлись — берём более точное наложение кольца!
                Some(BlastFit::Ellipse(if scb.0 > sca.0 { eb } else { ea }))
            } else {
                let tca = tint_contrast(ea);
                let qa = sca.0
                    + tca.0.clamp(-4.0, 10.0) * 1.5
                    + tca.1.clamp(-0.2, 0.5) * 20.0
                    + if beam_mean >= 130.0 { 4.0 } else { 0.0 };
                let qb = scb.0
                    + tcb.0.clamp(-4.0, 10.0) * 1.5
                    + tcb.1.clamp(-0.2, 0.5) * 20.0;
                Some(BlastFit::Ellipse(if qb > qa { eb } else { ea }))
            }
        }
        (Some((ea, _)), None) => Some(BlastFit::Ellipse(ea)),
        (None, Some((eb, _, _))) => Some(BlastFit::Ellipse(eb)),
        (None, None) => full_screen_beam.map(|(cx, cy)| BlastFit::FullScreenBeam { cx, cy }),
    }
}

/// Упрощённая обёртка для тестов и совместимости — возвращает `Option<BlastEllipse>`.
pub fn fit_blast_ellipse(
    f1: &Frame,
    f2: Option<&Frame>,
    cursor_prior: Option<(f32, f32)>,
    excludes: &[ExcludeRect],
) -> Option<BlastEllipse> {
    match fit_blast_area(f1, f2, cursor_prior, None, excludes) {
        Some(BlastFit::Ellipse(e)) => Some(e),
        _ => None,
    }
}

/// Результат проверки попадания таблички в круг текущей мины.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitResult {
    pub plaque_idx: usize,
    pub stone_x: f32,
    pub stone_y: f32,
    pub by_ellipse_fallback: bool,
}

/// Ищет доминантный компактный связный кластер синих точек рун камня на `F2`
/// в окне `[bar_cx ± 0.07*H, bar_bottom .. bar_bottom + 0.165*H]`.
/// Размер/компактность строго доминируют; близость к ожидаемой высоте — только tie-breaker.
pub fn find_stone_blue_cluster(frame: &Frame, bar_cx: usize, bar_bottom: usize, game_h: usize) -> Option<(f32, f32)> {
    let half_x = (0.07 * game_h as f32).round() as usize;
    let x0 = bar_cx.saturating_sub(half_x);
    let x1 = (bar_cx + half_x).min(frame.w);
    let y0 = bar_bottom.min(frame.h);
    let y1 = (bar_bottom as f32 + 0.165 * game_h as f32).round().min(frame.h as f32) as usize;
    let (rw, rh) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    if rw < 10 || rh < 10 {
        return None;
    }

    let mut mask = vec![false; rw * rh];
    for y in 0..rh {
        for x in 0..rw {
            let (r, _, b) = frame.rgb(x0 + x, y0 + y);
            if b as i32 - r as i32 > 35 && b > 125 {
                mask[y * rw + x] = true;
            }
        }
    }

    let exp_x = bar_cx as f32;
    let exp_y = bar_bottom as f32 + 0.085 * game_h as f32;
    let link_r = (0.014 * game_h as f32).round().max(4.0) as usize;
    let mut visited = vec![false; rw * rh];
    let mut queue = VecDeque::new();
    let mut clusters: Vec<(usize, f32, f32, f32)> = Vec::new(); // (area, cx, cy, dist_to_exp)

    for sy in 0..rh {
        for sx in 0..rw {
            let si = sy * rw + sx;
            if !mask[si] || visited[si] {
                continue;
            }
            visited[si] = true;
            queue.push_back((sx, sy));
            let (mut sum_x, mut sum_y, mut area) = (0f32, 0f32, 0usize);
            while let Some((cx, cy)) = queue.pop_front() {
                area += 1;
                sum_x += (x0 + cx) as f32;
                sum_y += (y0 + cy) as f32;
                for ny in cy.saturating_sub(link_r)..=(cy + link_r).min(rh - 1) {
                    for nx in cx.saturating_sub(link_r)..=(cx + link_r).min(rw - 1) {
                        let ni = ny * rw + nx;
                        if mask[ni] && !visited[ni] {
                            visited[ni] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            if area >= 15 {
                let cx = sum_x / area as f32;
                let cy = sum_y / area as f32;
                let d = ((cx - exp_x).powi(2) + (cy - exp_y).powi(2)).sqrt();
                clusters.push((area, cx, cy, d));
            }
        }
    }

    if clusters.is_empty() {
        return None;
    }
    // Размер строго доминирует; близость к ожидаемой высоте — только tie-breaker между сопоставимыми
    clusters.sort_by(|a, b| {
        let max_a = a.0.max(b.0) as f32;
        if (a.0 as f32 - b.0 as f32).abs() > max_a * 0.25 {
            b.0.cmp(&a.0)
        } else {
            a.3.total_cmp(&b.3)
        }
    });
    Some((clusters[0].1, clusters[0].2))
}

/// Отбирает таблички, чей камень попал внутрь `ellipse`.
pub fn select_hit_plaques(
    f2: Option<&Frame>,
    plaques: &[PlaqueGeom],
    ellipse: &BlastEllipse,
    game_h: usize,
    cam_shifted: bool,
) -> Vec<HitResult> {
    let mut hits = Vec::new();
    for (idx, p) in plaques.iter().enumerate() {
        let bar_cx = (p.left + p.right) / 2;
        let cluster = if let Some(f2) = f2 {
            if !cam_shifted { find_stone_blue_cluster(f2, bar_cx, p.bottom, game_h) } else { None }
        } else {
            None
        };
        let (sx, sy, fallback, hit) = if let Some((cx, cy)) = cluster {
            // Тело камня (`cy`) и его основание с учётом реальной ширины валуна (`±0.046*H`, `cy + 0.038*H`)
            let hw = 0.046 * game_h as f32;
            let yb = cy + 0.038 * game_h as f32;
            let d = ellipse
                .norm_dist(cx, cy)
                .min(ellipse.norm_dist(cx - hw, cy))
                .min(ellipse.norm_dist(cx + hw, cy))
                .min(ellipse.norm_dist(cx, yb))
                .min(ellipse.norm_dist(cx - hw, yb))
                .min(ellipse.norm_dist(cx + hw, yb));
            (cx, cy, false, d <= 1.08)
        } else {
            // Реальный 3D-футпринт валуна под табличкой (ловит даже касание «на один пиксель» сбоку!)
            let cx = bar_cx as f32;
            let hw = 0.048 * game_h as f32;
            let y_mid = p.bottom as f32 + 0.088 * game_h as f32;
            let y_base = p.bottom as f32 + 0.140 * game_h as f32;
            let d = ellipse
                .norm_dist(cx, y_mid)
                .min(ellipse.norm_dist(cx - hw, y_mid))
                .min(ellipse.norm_dist(cx + hw, y_mid))
                .min(ellipse.norm_dist(cx, y_base))
                .min(ellipse.norm_dist(cx - hw, y_base))
                .min(ellipse.norm_dist(cx + hw, y_base));
            (cx, y_base, true, d <= 1.08)
        };
        if hit {
            hits.push(HitResult {
                plaque_idx: idx,
                stone_x: sx,
                stone_y: sy,
                by_ellipse_fallback: fallback,
            });
        }
    }
    hits
}

/// Проверяет, подсвечен ли камень под табличкой зелёным контуром (выбран миной).
pub fn stone_has_green_selection(frame: &Frame, p: &PlaqueGeom) -> bool {
    let h = frame.h as f32;
    let bar_cx = (p.left + p.right) / 2;
    let half_x = (0.055 * h).round() as usize;
    let x0 = bar_cx.saturating_sub(half_x);
    let x1 = (bar_cx + half_x).min(frame.w);
    let y0 = p.bottom.min(frame.h);
    let y1 = (p.bottom as f32 + 0.155 * h).round().min(h) as usize;
    if x1 <= x0 + 6 || y1 <= y0 + 6 {
        return false;
    }
    let mut green_px = 0usize;
    for y in (y0..y1).step_by(2) {
        for x in (x0..x1).step_by(2) {
            let (_, g, _) = frame.rgb(x, y);
            if g > 55 && frame.green_exc(x, y) > 18 {
                green_px += 1;
            }
        }
    }
    let sc2 = (h / REF_H) * (h / REF_H);
    green_px as f32 >= 24.0 * sc2
}

/// Уменьшенный в ~16× (около `160×90`) яркостный кадр для мгновенной оценки вектора движения камеры (`< 1 мс`).
#[derive(Clone)]
pub struct GrayDs {
    pub w: usize,
    pub h: usize,
    pub stride_px: usize,
    pub lum: Vec<u8>,
}

/// Строит антиалиасный `GrayDs` с шагом `stride = (frame.w / 160).max(1)` (`< 0.25 мс` на 1440p).
pub fn downsample_gray(frame: &Frame) -> GrayDs {
    let stride = (frame.w / 160).max(1);
    let w = frame.w / stride;
    let h = frame.h / stride;
    let half = (stride / 2).min(frame.w.saturating_sub(1));
    let mut lum = Vec::with_capacity(w * h);
    for gy in 0..h {
        let sy0 = gy * stride;
        let sy1 = (sy0 + half).min(frame.h - 1);
        for gx in 0..w {
            let sx0 = gx * stride;
            let sx1 = (sx0 + half).min(frame.w - 1);
            let sum = frame.lum(sx0, sy0) as u32
                + frame.lum(sx1, sy0) as u32
                + frame.lum(sx0, sy1) as u32
                + frame.lum(sx1, sy1) as u32;
            lum.push((sum >> 2) as u8);
        }
    }
    GrayDs { w, h, stride_px: stride, lum }
}

/// Оценивает вектор экранного сдвига неподвижного мира `(dx_px, dy_px)` между `prev` и `curr`:
/// точка мира, бывшая в `prev` в `(x, y)`, в `curr` смещается в `(x + dx_px, y + dy_px)`.
/// Маскирует HUD по краям и центральную зону персонажа, использует полный перебор `-12..=12`
/// по `step=4` + уточнение и параболическую субпиксельную интерполяцию (`< 0.6 мс`).
pub fn estimate_camera_shift(prev: &GrayDs, curr: &GrayDs) -> Option<(f32, f32)> {
    if prev.w != curr.w || prev.h != curr.h || prev.w < 48 || prev.h < 32 {
        return None;
    }
    let (w, h) = (prev.w as isize, prev.h as isize);
    let max_shift: isize = 12; // ±192 px за тик (~1500+ px/с при 8 Гц)
    let x0 = ((w as f32 * 0.14) as isize).max(max_shift);
    let x1 = ((w as f32 * 0.86) as isize).min(w - max_shift);
    let y0 = ((h as f32 * 0.18) as isize).max(max_shift);
    let y1 = ((h as f32 * 0.78) as isize).min(h - max_shift);
    // Центральная зона персонажа неподвижна относительно камеры — исключаем её из сдвига фона
    let cx0 = (w as f32 * 0.43) as isize;
    let cx1 = (w as f32 * 0.57) as isize;
    let cy0 = (h as f32 * 0.36) as isize;
    let cy1 = (h as f32 * 0.64) as isize;
    if x1 <= x0 + 16 || y1 <= y0 + 12 {
        return None;
    }

    let sad = |dx: isize, dy: isize, step: usize| -> f32 {
        let mut sum = 0u64;
        let mut cnt = 0u64;
        let mut y = y0;
        while y < y1 {
            let py_off = (y as usize) * prev.w;
            let cy_off = ((y + dy) as usize) * curr.w;
            let in_cy = y >= cy0 && y <= cy1;
            let mut x = x0;
            while x < x1 {
                if !(in_cy && x >= cx0 && x <= cx1) {
                    let a = prev.lum[py_off + x as usize] as i32;
                    let b = curr.lum[cy_off + (x + dx) as usize] as i32;
                    sum += (a - b).unsigned_abs() as u64;
                    cnt += 1;
                }
                x += step as isize;
            }
            y += step as isize;
        }
        if cnt == 0 { f32::INFINITY } else { sum as f32 / cnt as f32 }
    };

    // 1. Полный перебор всех (dx, dy) в -12..=12 с шагом сэмпла 4 (не пропускаем нечётные сдвиги!)
    let mut best1 = (0isize, 0isize, f32::INFINITY);
    let mut best2 = (0isize, 0isize, f32::INFINITY);
    for dy in -max_shift..=max_shift {
        for dx in -max_shift..=max_shift {
            let s = sad(dx, dy, 4);
            if s < best1.2 {
                best2 = best1;
                best1 = (dx, dy, s);
            } else if s < best2.2 {
                best2 = (dx, dy, s);
            }
        }
    }

    // 2. Точная проверка ±1 вокруг двух лучших кандидатов с плотным сэмплированием (step=2)
    let mut f_best = (0isize, 0isize, f32::INFINITY);
    for &(cdx, cdy, _) in &[best1, best2] {
        for ddy in -1..=1 {
            let ndy = (cdy + ddy).clamp(-max_shift, max_shift);
            for ddx in -1..=1 {
                let ndx = (cdx + ddx).clamp(-max_shift, max_shift);
                let s = sad(ndx, ndy, 2);
                if s < f_best.2 {
                    f_best = (ndx, ndy, s);
                }
            }
        }
    }

    // Проверка качества: при телепорте / полноэкранном меню SAD резко подскакивает
    if f_best.2 > 24.0 {
        return None;
    }
    let zero_sad = sad(0, 0, 2);
    // Если сдвиг почти нулевой и нулевой SAD уже отличный — не накапливаем шум
    if f_best.0 == 0 && f_best.1 == 0 && zero_sad <= 3.0 {
        return Some((0.0, 0.0));
    }

    // 3. Параболическое субпиксельное уточнение по X и Y
    let refine_1d = |sm: f32, s0: f32, sp: f32| -> f32 {
        let denom = 2.0 * (sm - 2.0 * s0 + sp);
        if denom.abs() < 1e-4 {
            0.0
        } else {
            ((sm - sp) / denom).clamp(-0.5, 0.5)
        }
    };
    let s0 = f_best.2;
    let sub_x = if f_best.0 > -max_shift && f_best.0 < max_shift {
        refine_1d(sad(f_best.0 - 1, f_best.1, 2), s0, sad(f_best.0 + 1, f_best.1, 2))
    } else {
        0.0
    };
    let sub_y = if f_best.1 > -max_shift && f_best.1 < max_shift {
        refine_1d(sad(f_best.0, f_best.1 - 1, 2), s0, sad(f_best.0, f_best.1 + 1, 2))
    } else {
        0.0
    };

    let scale = prev.stride_px as f32;
    Some(((f_best.0 as f32 + sub_x) * scale, (f_best.1 as f32 + sub_y) * scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exped_db::load_bytes;
    use crate::png::decode;

    fn rgba_to_bgra(img: &crate::png::Img) -> Vec<u8> {
        let mut out = Vec::with_capacity(img.px.len());
        for c in img.px.chunks_exact(4) {
            out.extend_from_slice(&[c[2], c[1], c[0], c[3]]);
        }
        out
    }

    fn load_fixture(rel: &str) -> (usize, usize, Vec<u8>) {
        let path = format!("{}/src/shots/exped/{rel}", env!("CARGO_MANIFEST_DIR"));
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("не прочитана фикстура {path}: {e}"));
        let img = decode(&bytes).unwrap_or_else(|| panic!("не декодирован PNG {path}"));
        (img.w, img.h, rgba_to_bgra(&img))
    }

    #[test]
    fn counter_fixtures_read_all_digits_undo_and_cyan() {
        // Каждый ROI вырезан с (1300, 945) из кадра 2000x1124 -> digit center (47, 31)
        let cases = [
            ("counter_ss1_15.png", 15u8, false, false),
            ("counter_ss2_15.png", 15, false, false),
            ("counter_ss3_15.png", 15, false, true),
            ("counter_ss4_14.png", 14, true, false),
            ("counter_ss5_12.png", 12, true, true),
            ("counter_ss6_11.png", 11, true, false),
            ("counter_ss7_12.png", 12, true, false),
            ("counter_new3_red_13.png", 13, true, true),
            ("counter_new8_0.png", 0, true, false),
            ("counter_new12_map_13.png", 13, true, true),
        ];
        for (file, exp_n, exp_undo, exp_cyan) in cases {
            let (w, h, bgra) = load_fixture(file);
            let f = Frame { w, h, bgra: &bgra };
            let got = read_counter_at(&f, 47, 31, 1124, false);
            assert_eq!(
                got,
                CounterRead::Ok {
                    charges: exp_n,
                    undo_active: exp_undo,
                    aiming_cyan: exp_cyan,
                    anchor: HudAnchor { digit_cx: 47, digit_cy: 31, game_w: w, game_h: 1124, centered: false },
                },
                "несовпадение для {file}"
            );
        }
    }

    #[test]
    fn plaque_crowns_and_runes_match_real_fixtures() {
        let (db, _) = load_bytes(None);

        // SS5L: 7 рун, фиолетовый, корона только на #1 (индекс 0)
        let (w, h, bgra) = load_fixture("plaque_ss5l.png");
        let f5l = Frame { w, h, bgra: &bgra };
        let l_cxs = [87usize, 146, 205, 264, 323, 382, 441]; // относительно x0=245
        for (i, &cx) in l_cxs.iter().enumerate() {
            assert_eq!(detect_crown(&f5l, cx, 24, 1124), i == 0, "SS5L crown #{i}");
        }
        let l_matches: Vec<_> = l_cxs.iter().map(|&cx| match_rune_slot(&f5l, cx, 53, 1124, &db)).collect();
        let l_expect = [
            "RemnantRuneWisdom",
            "RemnantRuneVision",
            "RemnantRuneRebirth",
            "RemnantRuneEnrage",
            "RemnantRareRunePower",
            "RemnantRuneArcane",
            "RemnantRuneAdaptive",
        ];
        for (i, exp) in l_expect.iter().enumerate() {
            match l_matches[i] {
                RuneMatch::Known { code_hash, .. } => {
                    assert_eq!(code_hash, db.get_by_code(exp).unwrap().code_hash, "SS5L #{i}");
                }
                other => panic!("SS5L #{i} expected {exp}, got {other:?}"),
            }
        }

        // SS5R: 3 руны, синий, корона только на #2 (индекс 1)
        let (w, h, bgra) = load_fixture("plaque_ss5r.png");
        let f5r = Frame { w, h, bgra: &bgra };
        let r_cxs = [86usize, 147, 205]; // относительно x0=1145
        for (i, &cx) in r_cxs.iter().enumerate() {
            assert_eq!(detect_crown(&f5r, cx, 25, 1124), i == 1, "SS5R crown #{i}");
        }
        let r_matches: Vec<_> = r_cxs.iter().map(|&cx| match_rune_slot(&f5r, cx, 54, 1124, &db)).collect();
        let r_expect = ["RemnantRuneAdaptive", "RemnantRuneTidal", "RemnantRuneBloodletting"];
        for (i, exp) in r_expect.iter().enumerate() {
            match r_matches[i] {
                RuneMatch::Known { code_hash, .. } => {
                    assert_eq!(code_hash, db.get_by_code(exp).unwrap().code_hash, "SS5R #{i}");
                }
                other => panic!("SS5R #{i} expected {exp}, got {other:?}"),
            }
        }
        // Повтор между фиолетовой SS5L #7 и синей SS5R #1
        assert_eq!(
            match l_matches[6] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 0 },
            match r_matches[0] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 1 },
        );

        // SS1: корона только на #2 (индекс 1), проверка совпадений с SS5L и SS5R
        let (w, h, bgra) = load_fixture("plaque_ss1.png");
        let f1 = Frame { w, h, bgra: &bgra };
        let s1_cxs = [91usize, 150, 209, 268]; // относительно x0=1240 (1331, 1390, 1449, 1508)
        for (i, &cx) in s1_cxs.iter().enumerate() {
            assert_eq!(detect_crown(&f1, cx, 20, 1124), i == 1, "SS1 crown #{i}");
        }
        let s1_m: Vec<_> = s1_cxs.iter().map(|&cx| match_rune_slot(&f1, cx, 49, 1124, &db)).collect();
        assert_eq!(
            match s1_m[0] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 0 },
            match l_matches[3] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 1 },
            "SS1 #1 == SS5L #4 (Enrage)"
        );
        assert_eq!(
            match s1_m[1] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 0 },
            match l_matches[2] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 1 },
            "SS1 #2 == SS5L #3 (Rebirth)"
        );
        assert_eq!(
            match s1_m[2] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 0 },
            match r_matches[1] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 1 },
            "SS1 #3 == SS5R #2 (Tidal)"
        );

        // SS2: тот же камень у нижнего HUD (сдвинут по X на +83 px), корона на #2
        let (w, h, bgra) = load_fixture("plaque_ss2.png");
        let f2 = Frame { w, h, bgra: &bgra };
        let s2_cxs = [174usize, 233, 292, 351]; // относительно x0=1240 (1414, 1473, 1532, 1591)
        for (i, &cx) in s2_cxs.iter().enumerate() {
            assert_eq!(detect_crown(&f2, cx, 20, 1124), i == 1, "SS2 crown #{i}");
        }
        let s2_m2 = match_rune_slot(&f2, s2_cxs[2], 49, 1124, &db);
        assert_eq!(
            match s2_m2 { RuneMatch::Known { code_hash, .. } => code_hash, _ => 0 },
            match s1_m[2] { RuneMatch::Known { code_hash, .. } => code_hash, _ => 1 },
            "SS1 #3 == SS2 #3 (Tidal)"
        );
    }

    #[test]
    fn full_frame_local_regression_if_present() {
        let dir = format!("{}/target/exped-shots", env!("CARGO_MANIFEST_DIR"));
        if !std::path::Path::new(&dir).exists() {
            return;
        }
        let load_full = |name: &str| -> (usize, usize, Vec<u8>) {
            let b = std::fs::read(format!("{dir}/{name}.png")).unwrap();
            let img = decode(&b).unwrap();
            (img.w, img.h, rgba_to_bgra(&img))
        };
        let (db, _) = load_bytes(None);
        let (w5, h5, b5) = load_full("ss5");
        let (w6, h6, b6) = load_full("ss6");
        let f5 = Frame { w: w5, h: h5, bgra: &b5 };
        let f6 = Frame { w: w6, h: h6, bgra: &b6 };
        // Строгая проверка ТОЧНОГО количества табличек (0 ложных срабатываний на камнях/земле!)
        let plaques_geom = find_plaques_geom(&f5, &[]);
        assert_eq!(plaques_geom.len(), 2, "SS5 ожидалось ровно 2 таблички, найдено {}: {plaques_geom:?}", plaques_geom.len());
        assert!(!camera_shifted(&f5, &f6, &plaques_geom, &[]), "SS5->SS6 не должна считаться сдвинутой");
        let el = fit_blast_ellipse(&f5, Some(&f6), Some((w5 as f32 * 0.48, h5 as f32 * 0.56)), &[])
            .expect("SS5 ellipse must be fitted");
        assert!(el.rx > 0.28 * h5 as f32 && el.rx < 0.42 * h5 as f32, "rx={}", el.rx);
        let c = find_stone_blue_cluster(&f6, 1292, 318, h6).expect("SS6_R cluster");
        assert!(c.1 < 460.0, "SS6_R cluster pulled toward floor VFX: y={}", c.1);

        // Проверяем все живые таблички (маскируем окно WraeScopeExped в правой части экрана, как делает рабочий поток!)
        let ov_ex = [ExcludeRect { x0: 1540, y0: 300, x1: 2000, y1: 680 }];
        for (name, exact, exp_slots) in [
            ("live1", 1usize, 5usize),
            ("live3", 1usize, 6usize),
            ("live4", 1usize, 7usize),
            ("new2221", 1usize, 4usize),
            ("shot1_8mines", 1usize, 4usize),
            ("shot2_4mines", 1usize, 4usize),
            ("shot3_2mines", 1usize, 4usize),
        ] {
            let p = format!("{dir}/{name}.png");
            if std::path::Path::new(&p).exists() {
                let (w, h, b) = load_full(name);
                let f = Frame { w, h, bgra: &b };
                let pls = find_plaques_geom(&f, &ov_ex);
                assert_eq!(pls.len(), exact, "{name}: ожидалось {exact} табличек, найдено {}: {pls:?}", pls.len());
                eprintln!("{name} geom={:?}", pls[0]);
                assert_eq!(pls[0].slot_count, exp_slots, "{name}: слотов {}, ожидалось {exp_slots}", pls[0].slot_count);
                let filled = fill_plaque_slots(&f, &pls[0], &db).expect("fill_plaque_slots");
                let names: Vec<String> = filled
                    .slots
                    .iter()
                    .map(|sl| match sl.rune {
                        RuneMatch::Known { code_hash, .. } => format!(
                            "{}{}",
                            db.get_by_hash(code_hash).unwrap().name_ru.replace("Руна ", ""),
                            if sl.has_crown { "*" } else { "" }
                        ),
                        RuneMatch::Empty => "_".into(),
                        RuneMatch::Unknown { score } => format!("?({score:.2})"),
                    })
                    .collect();
                eprintln!("{name} ({} slots, powered={}): {:?}", filled.slots.len(), filled.powered, names);
            }
        }

        // Реальный живой F1+F2 двойного попадания по краям круга (`two_f1` -> `two_f2`)
        if std::path::Path::new(&format!("{dir}/two_f1.png")).exists() {
            let (w1, h1, b1) = load_full("two_f1");
            let (w2, h2, b2) = load_full("two_f2");
            let f1 = Frame { w: w1, h: h1, bgra: &b1 };
            let f2 = Frame { w: w2, h: h2, bgra: &b2 };
            let ov2 = [ExcludeRect { x0: 1540, y0: 300, x1: 2000, y1: 820 }];
            let pls = find_plaques_geom(&f1, &ov2);
            let shifted = camera_shifted(&f1, &f2, &pls, &ov2);
            let el = fit_blast_ellipse(&f1, Some(&f2), Some((770.0, 560.0)), &ov2)
                .expect("two_f1 ellipse must be fitted");
            let hits = select_hit_plaques(Some(&f2), &pls, &el, h1, shifted);
            assert_eq!(hits.len(), 2, "two_f1: ожидалось ровно 2 задетых камня, найдено {hits:?}");
            for h in &hits {
                let filled = fill_plaque_slots(&f1, &pls[h.plaque_idx], &db).expect("fill two_f1 hit");
                assert!(
                    filled.slots.iter().all(|s| !matches!(s.rune, RuneMatch::Unknown { .. })),
                    "two_f1: неожиданный Unknown на камне {}: {:?}",
                    h.plaque_idx,
                    filled.slots
                );
            }
        }

        // Реальный живой F1+F2 двух почти одинаковых 6-слотовых камней (`same2_f1` -> `same2_f2`),
        // где справа к нижней табличке впритык наложилась карточка «Звериная шкура»
        if std::path::Path::new(&format!("{dir}/same2_f1.png")).exists() {
            let (w1, h1, b1) = load_full("same2_f1");
            let (w2, h2, b2) = load_full("same2_f2");
            let f1 = Frame { w: w1, h: h1, bgra: &b1 };
            let f2 = Frame { w: w2, h: h2, bgra: &b2 };
            let ov2 = [ExcludeRect { x0: 1540, y0: 300, x1: 2000, y1: 680 }];
            let pls = find_plaques_geom(&f1, &ov2);
            let shifted = camera_shifted(&f1, &f2, &pls, &ov2);
            let el = fit_blast_ellipse(&f1, Some(&f2), Some((1140.0, 620.0)), &ov2)
                .expect("same2_f1 ellipse must be fitted");
            let hits = select_hit_plaques(Some(&f2), &pls, &el, h1, shifted);
            let mut real_stones = Vec::new();
            for h in &hits {
                if let Some(fl) = fill_plaque_slots(&f1, &pls[h.plaque_idx], &db) {
                    let known = fl.slots.iter().filter(|s| matches!(s.rune, RuneMatch::Known { .. })).count();
                    let unk = fl.slots.iter().filter(|s| matches!(s.rune, RuneMatch::Unknown { .. })).count();
                    if known == 0 && (unk > 0 || fl.slots.len() < 3) {
                        continue;
                    }
                    let names: Vec<String> = fl.slots.iter().map(|s| match s.rune {
                        RuneMatch::Known { code_hash, .. } => format!("{}{}", db.get_by_hash(code_hash).unwrap().name_ru.replace("Руна ", ""), if s.has_crown { "*" } else { "" }),
                        RuneMatch::Empty => "_".into(),
                        RuneMatch::Unknown { score } => format!("?({score:.2})"),
                    }).collect();
                    eprintln!("same2 real hit: {names:?}");
                    assert_eq!(unk, 0, "same2: неожиданный Unknown: {names:?}");
                    real_stones.push(names);
                }
            }
            assert_eq!(real_stones.len(), 2, "same2_f1: ожидалось ровно 2 камня, найдено {real_stones:?}");
            // Проверка клампинга: даже если курсор на другом конце экрана (100, 100), глобальный луч находит реальный круг!
            let clamped = fit_blast_ellipse(&f1, Some(&f2), Some((100.0, 100.0)), &ov2)
                .expect("clamped beam must ignore far cursor");
            assert!((clamped.cx - 1140.0).abs() < 45.0, "clamped cx={}", clamped.cx);
        }

        // Реальный живой F1 касания «на один пиксель» сбоку (`pixel_edge_f1`)
        if std::path::Path::new(&format!("{dir}/pixel_edge_f1.png")).exists() {
            let (w1, h1, b1) = load_full("pixel_edge_f1");
            let f1 = Frame { w: w1, h: h1, bgra: &b1 };
            let ov2 = [ExcludeRect { x0: 1540, y0: 300, x1: 2000, y1: 720 }];
            let pls = find_plaques_geom(&f1, &ov2);
            let el = fit_blast_ellipse(&f1, None, None, &ov2).expect("pixel_edge_f1 ellipse");
            let hits = select_hit_plaques(None, &pls, &el, h1, true);
            eprintln!("pixel_edge_f1: el={el:?} pls={} hits={}", pls.len(), hits.len());
            assert_eq!(hits.len(), 1, "pixel_edge_f1: камень на краю круга обязан засчитываться! el={el:?}, pls={pls:?}");
            let hit_fl = fill_plaque_slots(&f1, &pls[hits[0].plaque_idx], &db).expect("pixel_edge_f1 slots");
            let hit_unk = hit_fl.slots.iter().filter(|s| matches!(s.rune, RuneMatch::Unknown { .. })).count();
            eprintln!("pixel_edge_f1 hit slots={}", hit_fl.slots.len());
            assert_eq!(hit_fl.slots.len(), 5, "pixel_edge_f1: ожидалось 5 слотов");
            assert_eq!(hit_unk, 0, "pixel_edge_f1: не должно быть Unknown слотов");
        }

        // Реальный живой F1 с перекрытым лучом (луч закрыт табличкой и камнем, видна только зелёная область + кольцо!)
        if std::path::Path::new(&format!("{dir}/occluded_beam_f1.png")).exists() {
            let (w1, h1, b1) = load_full("occluded_beam_f1");
            let f1 = Frame { w: w1, h: h1, bgra: &b1 };
            let ov2 = [ExcludeRect { x0: 1540, y0: 300, x1: 2000, y1: 720 }];
            let pls = find_plaques_geom(&f1, &ov2);
            // Работает даже БЕЗ cursor_prior и БЕЗ F2, и при далеком курсоре (100, 100)!
            let el = fit_blast_ellipse(&f1, None, None, &ov2)
                .expect("occluded_beam_f1: глобальное кольцо + зелёная заливка должны найти круг без луча!");
            let el_far = fit_blast_ellipse(&f1, None, Some((100.0, 100.0)), &ov2)
                .expect("occluded_beam_f1: при далеком курсоре тоже обязан находить круг!");
            assert!((el.cx - el_far.cx).abs() < 40.0 && (el.cy - el_far.cy).abs() < 40.0);
            let hits = select_hit_plaques(None, &pls, &el, h1, true);
            eprintln!("occluded_beam_f1: el={el:?} pls={} hits={}", pls.len(), hits.len());
            assert_eq!(hits.len(), 1, "occluded_beam_f1: должен попасть ровно 1 камень в центре! el={el:?}, pls={pls:?}");
            let hit_fl = fill_plaque_slots(&f1, &pls[hits[0].plaque_idx], &db).expect("occluded_beam_f1 slots");
            let hit_unk = hit_fl.slots.iter().filter(|s| matches!(s.rune, RuneMatch::Unknown { .. })).count();
            eprintln!("occluded_beam_f1 hit slots={} unk={hit_unk}", hit_fl.slots.len());
            assert_eq!(hit_fl.slots.len(), 5, "occluded_beam_f1: ожидалось 5 слотов");
            assert_eq!(hit_unk, 0, "occluded_beam_f1: не должно быть Unknown слотов");
        }

        // Негативные кадры без прицеливания (включая зелёный мох live3!) НЕ должны давать ложный эллипс!
        for neg in ["live3", "same2_f2", "two_f2", "ss6"] {
            if std::path::Path::new(&format!("{dir}/{neg}.png")).exists() {
                let (wn, hn, bn) = load_full(neg);
                let fn_ = Frame { w: wn, h: hn, bgra: &bn };
                let ov2 = [ExcludeRect { x0: 1540, y0: 300, x1: 2000, y1: 720 }];
                let res = fit_blast_area(&fn_, None, Some((wn as f32 * 0.5, hn as f32 * 0.5)), None, &ov2);
                assert!(res.is_none(), "{neg}: кадр без прицеливания не должен находить круг, получено {res:?}");
            }
        }
    }

    #[test]
    fn custom_giant_radius_and_no_beam_rejection() {
        // Синтетический кадр 800x450 с зелёным лучом в (400, 225) и огромным радиусом rx = 0.72 * H = 324 px
        let (w, h) = (800usize, 450usize);
        let mut bgra = vec![20u8; w * h * 4];
        let mut set = |x: usize, y: usize, r: u8, g: u8, b: u8| {
            let i = (y * w + x) * 4;
            bgra[i] = b;
            bgra[i + 1] = g;
            bgra[i + 2] = r;
            bgra[i + 3] = 255;
        };
        // Вертикальный зелёный луч (cx=400, y=135..225)
        for y in 135..=225 {
            for x in 392..=408 {
                set(x, y, 120, 240, 120);
            }
        }
        // Тонкое зелёное кольцо с огромным кастомным радиусом rx = 324 (0.72*H), ry = 259
        let (cx, cy, rx, ry) = (400.0f32, 225.0f32, 324.0f32, 259.2f32);
        for i in 0..720 {
            let a = i as f32 * std::f32::consts::TAU / 720.0;
            let px = (cx + rx * a.cos()).round() as isize;
            let py = (cy + ry * a.sin()).round() as isize;
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let xx = px + ox;
                    let yy = py + oy;
                    if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h {
                        set(xx as usize, yy as usize, 30, 210, 40);
                    }
                }
            }
        }
        let f = Frame { w, h, bgra: &bgra };
        // Даже если курсор в углу (50, 50) — луч и гигантский радиус 0.72*H должны найтись точно!
        let el = fit_blast_ellipse(&f, None, Some((50.0, 50.0)), &[])
            .expect("giant custom radius must be fitted");
        assert!((el.cx - 400.0).abs() <= 20.0, "cx={}", el.cx);
        assert!((el.rx - 324.0).abs() <= 24.0, "rx={} expected ~324", el.rx);

        // Пустой тёмный кадр без луча и кольца обязан вернуть None (ноль ложных кругов!)
        let empty = vec![20u8; w * h * 4];
        let fe = Frame { w, h, bgra: &empty };
        assert!(fit_blast_area(&fe, None, Some((400.0, 225.0)), None, &[]).is_none());
    }

    #[test]
    fn camera_shift_tracks_translation_accurately() {
        // Синтетическая текстура 160x90 (stride=16 -> имитация 2560x1440), сдвинутая на (+48, -32) px
        let (w, h, stride) = (160usize, 90usize, 16usize);
        let tex = |x: isize, y: isize| -> u8 {
            let v = ((x.wrapping_mul(37) ^ y.wrapping_mul(73)).wrapping_add((x + y) * 19)) & 0xFF;
            let wave = (((x as f32 * 0.23).sin() + (y as f32 * 0.19).cos()) * 40.0 + 128.0) as i32;
            ((v as i32 + wave) / 2).clamp(0, 255) as u8
        };
        let mut prev_lum = vec![0u8; w * h];
        let mut curr_lum = vec![0u8; w * h];
        // Сдвиг мира на экране: (dx=+3, dy=-2) в ячейках GrayDs => (+48, -32) px
        for y in 0..h {
            for x in 0..w {
                prev_lum[y * w + x] = tex(x as isize, y as isize);
                curr_lum[y * w + x] = tex(x as isize - 3, y as isize + 2);
            }
        }
        let prev = GrayDs { w, h, stride_px: stride, lum: prev_lum };
        let curr = GrayDs { w, h, stride_px: stride, lum: curr_lum };
        let (dx, dy) = estimate_camera_shift(&prev, &curr).expect("shift must be estimated");
        assert!((dx - 48.0).abs() <= 4.0, "dx={dx}, expected ~48");
        assert!((dy - (-32.0)).abs() <= 4.0, "dy={dy}, expected ~-32");
    }

    #[test]
    fn incomplete_beta8_10_regression_if_present() {
        let dir = std::path::Path::new("target/exped-debug-pulled/incomplete_beta8_10/png");
        if !dir.is_dir() {
            return;
        }
        let (db, _) = crate::exped_db::load_bytes(None);
        let load = |name: &str| {
            let mut im = crate::png::decode(&std::fs::read(dir.join(name)).unwrap()).unwrap();
            for p in im.px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            im
        };
        let cases: &[(&str, usize, usize, usize, &[Option<&str>], &[usize])] = &[
            (
                "1798838199617_194736e8.png",
                967,
                618,
                4,
                &[
                    Some("RemnantRuneAdaptive"),
                    Some("RemnantRareRuneOath"),
                    Some("RemnantRuneFire"),
                    Some("RemnantRuneRebirth"),
                ],
                &[1, 2],
            ),
            (
                "1798831771988_f697007d.png",
                1309,
                194,
                6,
                &[
                    Some("RemnantRareRuneOath"),
                    Some("RemnantRuneCyclonic"),
                    Some("RemnantRuneMomentum"),
                    Some("RemnantRuneMoon"),
                    Some("RemnantRuneOpulent"),
                    Some("RemnantRuneBloodletting"),
                ],
                &[1],
            ),
            (
                "1798831751459_5c0e1c8e.png",
                1097,
                412,
                6,
                &[
                    Some("RemnantRuneTempest"),
                    Some("RemnantRuneVision"),
                    Some("RemnantRareRuneTime"),
                    Some("RemnantRuneCelestial"),
                    Some("RemnantRuneWisdom"),
                    Some("RemnantRareRunePower"),
                ],
                &[3, 5],
            ),
            (
                "1798831776422_762a9579.png",
                948,
                367,
                5,
                &[
                    Some("RemnantRunePrismatic"),
                    Some("RemnantRuneWisdom"),
                    Some("RemnantRareRuneSky"),
                    Some("RemnantRuneArcane"),
                    Some("RemnantRuneRebirth"),
                ],
                &[3],
            ),
            (
                "1798829696753_dbb5adb5.png",
                1414,
                430,
                8,
                &[
                    Some("RemnantRuneAdaptive"),
                    None, // Green HP bar occlusion — MUST stay Unknown!
                    None, // Green HP bar occlusion — MUST stay Unknown!
                    Some("RemnantRuneFire"),
                    Some("RemnantRareRuneTime"),
                    Some("RemnantRuneVision"),
                    Some("RemnantRuneBloodletting"),
                    Some("RemnantRuneRebirth"),
                ],
                &[4],
            ),
        ];
        for &(name, tx, ty, n, expected, exp_crowns) in cases {
            let im = load(name);
            let f = Frame { w: im.w, h: im.h, bgra: &im.px };
            // Проверяем ПОЛНЫЙ путь (`find_plaques_geom` + `fill_plaque_slots`), а не только ручные координаты!
            let shapes = find_plaques_geom(&f, &[]);
            let geom = shapes
                .iter()
                .find(|p| {
                    let cx = (p.left + p.right) / 2;
                    cx.abs_diff(tx) <= 35 && p.top.abs_diff(ty) <= 15
                })
                .unwrap_or_else(|| panic!("find_plaques_geom missed target on {name} (shapes={shapes:?})"));
            assert_eq!(geom.slot_count, n, "{name} geom.slot_count");
            let parsed = fill_plaque_slots(&f, geom, &db)
                .unwrap_or_else(|| panic!("fill_plaque_slots failed on {name}"));
            assert_eq!(parsed.slots.len(), expected.len(), "{name}");
            let got_crowns: Vec<usize> = parsed
                .slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.has_crown.then_some(i + 1))
                .collect();
            assert_eq!(got_crowns, exp_crowns, "{name} crowns mismatch");
            for (i, (slot, exp)) in parsed.slots.iter().zip(expected.iter()).enumerate() {
                match (exp, &slot.rune) {
                    (Some(code), RuneMatch::Known { code_hash, score, gap }) => {
                        let got = db.get_by_hash(*code_hash).unwrap().code.as_str();
                        assert_eq!(got, *code, "{name} slot #{}: got {got} (s={score:.3}, gap={gap:.3}), exp {code}", i + 1);
                    }
                    (None, RuneMatch::Unknown { .. }) => {}
                    (exp, got) => panic!("{name} slot #{}: exp {exp:?}, got {got:?}", i + 1),
                }
            }
        }
    }

    #[test]
    fn empty_crowned_and_eight_to_ten_slot_plaques_across_resolutions() {
        let (db, _) = load_bytes(None);
        let fire = db.get_by_code("RemnantRuneFire").unwrap();
        let draw_plaque = |w: usize, h: usize, slots: usize, crowns: &[usize], known_slot: usize, unk_slot: Option<usize>| {
            // Реалистичный средний фон карты (~56 яркости), чтобы нижний буртик не сливался с чёрной канавкой
            let mut bgra = [52u8, 56, 58, 255].repeat(w * h);
            let mut set = |x: usize, y: usize, r: u8, g: u8, b: u8| {
                if x < w && y < h {
                    let i = (y * w + x) * 4;
                    bgra[i] = b;
                    bgra[i + 1] = g;
                    bgra[i + 2] = r;
                    bgra[i + 3] = 255;
                }
            };
            let k = h as f32 / REF_H;
            let pitch = PLAQUE_SLOT_PITCH * h as f32;
            let side_trim = (0.008 * h as f32).round();
            let inner_w = slots as f32 * pitch;
            let cx_mid = w as f32 * 0.5;
            let raw_l = (cx_mid - inner_w * 0.5 - side_trim).round() as usize;
            let raw_r = (cx_mid + inner_w * 0.5 + side_trim).round() as usize;
            let top = (h as f32 * 0.30).round() as usize;
            let dy_groove = (51.0 * k).round() as usize;
            let bev_off = (2.0 * k).round().max(1.0) as usize;

            // Внутренний тёмный фон таблички
            for y in top..=(top + dy_groove + bev_off + 2) {
                for x in raw_l..=raw_r {
                    set(x, y, 16, 16, 18);
                }
            }
            // Верхняя металлическая кромка толщиной 3 px
            for dy in 0..3usize {
                for x in raw_l..=raw_r {
                    set(x, top + dy, 145, 138, 128);
                }
            }
            // Нижний металлический буртик под тёмной канавкой
            for dy in 0..2usize {
                for x in raw_l..=raw_r {
                    set(x, top + dy_groove + bev_off + dy, 130, 122, 114);
                }
            }
            let cy = (top as f32 + 0.0258 * h as f32).round() as usize;
            for i in 0..slots {
                let slot_num = i + 1;
                let cx = (cx_mid + (i as f32 - (slots as f32 - 1.0) * 0.5) * pitch).round() as usize;
                // Золотая корона сверху слота (работает и на пустом, и на заполненном, и на `?`)
                if crowns.contains(&slot_num) {
                    let y0 = top.saturating_sub((0.003 * h as f32).round() as usize);
                    let y1 = top + (0.008 * h as f32).round() as usize;
                    let hx = (0.009 * h as f32).round().max(3.0) as usize;
                    for y in y0..=y1 {
                        for x in cx.saturating_sub(hx)..=(cx + hx) {
                            set(x, y, 225, 190, 85);
                        }
                    }
                }
                if slot_num == known_slot {
                    // Рисуем реальный шаблон `RemnantRuneFire` в масштабе `20*k`
                    let half = 20.0 * k;
                    let x0 = (cx as f32 - half).floor().max(0.0) as usize;
                    let x1 = (cx as f32 + half).ceil().min(w as f32) as usize;
                    let y0 = (cy as f32 - half).floor().max(0.0) as usize;
                    let y1 = (cy as f32 + half).ceil().min(h as f32) as usize;
                    for y in y0..y1 {
                        let ty = (((y as f32 - (cy as f32 - half)) / (2.0 * half)) * TEMPLATE_SIZE as f32)
                            .floor()
                            .clamp(0.0, (TEMPLATE_SIZE - 1) as f32) as usize;
                        for x in x0..x1 {
                            let tx = (((x as f32 - (cx as f32 - half)) / (2.0 * half)) * TEMPLATE_SIZE as f32)
                                .floor()
                                .clamp(0.0, (TEMPLATE_SIZE - 1) as f32) as usize;
                            let tv = fire.template[ty * TEMPLATE_SIZE + tx];
                            if tv > 10 {
                                let v = (80 + tv as i32 * 2).clamp(0, 255) as u8;
                                set(x, y, (v / 3).max(20), ((v as u16 * 3 / 4) as u8).max(30), v);
                            }
                        }
                    }
                } else if unk_slot == Some(slot_num) {
                    // Перекрытие (например, яркая полоска ХП по центру) -> должно стать Unknown, НЕ теряя корону!
                    let hx = (12.0 * k).round().max(4.0) as usize;
                    let hy = (4.0 * k).round().max(2.0) as usize;
                    for y in cy.saturating_sub(hy)..=(cy + hy) {
                        for x in cx.saturating_sub(hx)..=(cx + hx) {
                            set(x, y, 40, 200, 50);
                        }
                    }
                }
            }
            bgra
        };

        for &(w, h, slots) in &[
            (1280usize, 720usize, 8usize),
            (1920, 1080, 8),
            (2560, 1440, 9),
            (3840, 2160, 10),
        ] {
            // Короны: #2 (пустая!), #5 (заполненная Fire!), #7 (? с перекрытием!)
            let bgra = draw_plaque(w, h, slots, &[2, 5, 7], 5, Some(7));
            let f = Frame { w, h, bgra: &bgra };
            let pls = find_plaques_geom(&f, &[]);
            assert_eq!(pls.len(), 1, "{w}x{h} slots={slots}: expected 1 plaque, got {pls:?}");
            assert_eq!(pls[0].slot_count, slots, "{w}x{h} slot_count");
            let parsed = fill_plaque_slots(&f, &pls[0], &db).expect("fill_plaque_slots");
            assert_eq!(parsed.slots.len(), slots, "{w}x{h} parsed.slots.len");
            assert_eq!(parsed.powered, slots >= 7);
            for (i, sl) in parsed.slots.iter().enumerate() {
                let s = i + 1;
                assert_eq!(sl.has_crown, matches!(s, 2 | 5 | 7), "{w}x{h} slot #{s} crown");
                match s {
                    5 => assert!(
                        matches!(sl.rune, RuneMatch::Known { code_hash, .. } if code_hash == fire.code_hash),
                        "{w}x{h} slot #5 expected Fire, got {:?}",
                        sl.rune
                    ),
                    7 => assert!(
                        matches!(sl.rune, RuneMatch::Unknown { .. }),
                        "{w}x{h} slot #7 expected Unknown, got {:?}",
                        sl.rune
                    ),
                    _ => assert!(
                        matches!(sl.rune, RuneMatch::Empty),
                        "{w}x{h} slot #{s} expected Empty, got {:?}",
                        sl.rune
                    ),
                }
            }
        }
    }
}
