//! Неопознанные уникальные предметы: подбор кандидатов по базе из `pack.bin` и визуальное
//! автоопределение по иконке под курсором (с опорой на `icons.rs` и `data/ritual.bin`).
//! Чистый модуль без зависимостей от Win32/WinRT.

use crate::icons::{alike, colours_at, framed, tint, unmarked, Frame, Grid, Icon, Icons, Sums, GREY, PITCH};
use crate::pack::{Ns, Pack};
use crate::parse::{Item, Rarity};
use crate::png::Img;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Candidate {
    pub en: String,
    pub ru: String,
    /// Точная английская база кандидата (с учётом RU-коллизий вроде «Барьерный боевой посох»).
    pub base_en: String,
    pub score: Option<f32>,
    pub lum: f32,
    pub color: f32,
    /// Кэшированное превью из `ritual.bin`, чтобы не пересобирать на каждом кадре.
    pub preview: Option<Arc<Img>>,
}

impl Candidate {
    pub fn display_name(&self, ru: bool) -> &str {
        if ru && !self.ru.is_empty() { &self.ru } else { &self.en }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Единственный уник на базе.
    Single,
    /// Уверенно определён по иконке под курсором.
    Auto,
    /// Выбран пользователем вручную из сетки.
    Manual,
    /// Ждёт ручного выбора в сетке.
    Pending,
    /// Пользователь явно выбрал «Искать по базе без выбора».
    RawBase,
}

#[derive(Clone, Debug)]
pub struct Picker {
    /// Исходный неопознанный предмет из `parse::parse()`.
    pub raw: Item,
    /// Экранная точка курсора при проверке (защита от склейки двух разных unid-уников).
    pub at: Option<(i32, i32)>,
    /// Масштаб клетки окна игры в момент проверки (в пикселях).
    pub cell_px: f32,
    pub candidates: Vec<Candidate>,
    pub chosen: Option<usize>,
    pub auto_idx: Option<usize>,
    pub origin: Origin,
    pub picking: bool,
    pub visual_ranked: bool,
}

impl Picker {
    pub fn new(
        raw: Item,
        at: Option<(i32, i32)>,
        cell_px: f32,
        mut candidates: Vec<Candidate>,
        chosen: Option<usize>,
        auto_idx: Option<usize>,
        origin: Origin,
        picking: bool,
        visual_ranked: bool,
    ) -> Self {
        let icons = Icons::shared();
        for c in &mut candidates {
            if c.preview.is_none() {
                c.preview = icons.preview(&c.en, &c.base_en).map(Arc::new);
            }
        }
        Picker { raw, at, cell_px, candidates, chosen, auto_idx, origin, picking, visual_ranked }
    }

    pub fn chosen_candidate(&self) -> Option<&Candidate> {
        self.chosen.and_then(|i| self.candidates.get(i))
    }
}

/// Результат визуального распознавания иконки под курсором.
#[derive(Clone, Debug)]
pub struct MatchResult {
    /// Кандидаты в порядке убывания похожести (или исходном порядке, если сигнала нет).
    pub ranked: Vec<Candidate>,
    /// Индекс уверенного победителя (`Some(0)`), либо `None` (открывать ручной выбор).
    pub auto: Option<usize>,
    /// Применялась ли визуальная сортировка (были осмысленные совпадения).
    pub visual_ranked: bool,
    /// Диагностика для `overlay.log`.
    pub log_line: String,
}

impl MatchResult {
    pub fn none(candidates: Vec<Candidate>, reason: &str) -> Self {
        MatchResult { ranked: candidates, auto: None, visual_ranked: false, log_line: reason.into() }
    }
}

fn strip_rune_prefix(s: &str) -> Option<&str> {
    s.strip_prefix("Runemastered ").or_else(|| s.strip_prefix("Runeforged "))
}

/// Все уникальные предметы-кандидаты для неопознанного уника из `pack.bin`.
///
/// Инвариант: сначала фильтруем `pack.entries()` по точному `unique_base`, и только потом
/// дедуплицируем по `en` — иначе теряются вторые базы у мульти-базовых и `Runemastered` уников.
pub fn candidates(pack: &Pack, it: &Item) -> Vec<Candidate> {
    if it.rarity != Rarity::Unique || !it.unidentified || it.unique_en.is_some() {
        return vec![];
    }
    let mut search_bases: Vec<String> = Vec::new();
    let mut push_base = |b: &str| {
        if !b.is_empty() && !search_bases.iter().any(|x| x == b) {
            search_bases.push(b.to_string());
        }
    };
    push_base(&it.base_en);
    if it.russian && !it.base.is_empty() {
        for e in pack.items(Ns::Item, &it.base) {
            push_base(e.en);
        }
    }
    if search_bases.is_empty() {
        return vec![];
    }

    let collect = |bases: &[String]| -> Vec<Candidate> {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut out: Vec<Candidate> = Vec::new();
        for e in pack.entries() {
            if e.ns != Ns::Unique || e.en == "INCOMPLETE" || e.unique_base.is_empty() {
                continue;
            }
            if !bases.iter().any(|b| b == e.unique_base) {
                continue;
            }
            if !seen.insert(e.en) {
                continue;
            }
            out.push(Candidate {
                en: e.en.to_string(),
                ru: e.ru.to_string(),
                base_en: e.unique_base.to_string(),
                score: None,
                lum: 0.0,
                color: 0.0,
                preview: None,
            });
        }
        out
    };

    let mut out = collect(&search_bases);
    // Fallback строго при 0 совпадений: снимаем префикс Runemastered / Runeforged на случай новых патч-баз.
    if out.is_empty() {
        let stripped: Vec<String> = search_bases.iter().filter_map(|b| strip_rune_prefix(b).map(str::to_string)).collect();
        if !stripped.is_empty() {
            out = collect(&stripped);
        }
    }

    let ru = it.russian;
    out.sort_by(|a, b| a.display_name(ru).to_lowercase().cmp(&b.display_name(ru).to_lowercase()).then_with(|| a.en.cmp(&b.en)));
    out
}

/// Подставить выбранного кандидата в копию исходного неопознанного предмета.
pub fn apply(pack: &Pack, raw: &Item, cand: &Candidate) -> Item {
    let mut it = raw.clone();
    it.unique_en = Some(cand.en.clone());
    it.name = cand.display_name(raw.russian).to_string();
    // При коллизии русских баз («Барьерный боевой посох») уточняем английскую базу,
    // не затирая Runemastered/Runeforged префикс исходного предмета.
    if !cand.base_en.is_empty()
        && it.base_en != cand.base_en
        && strip_rune_prefix(&it.base_en).is_none()
        && strip_rune_prefix(&cand.base_en).is_none()
    {
        if let Some(be) = pack.item(Ns::Item, &cand.base_en) {
            it.base_en = be.en.into();
            it.tagset = be.tagset;
            it.base_armour = be.armour;
        }
    }
    it
}

/// Перманентные «лотерейные» уники, для которых в PoE 2 существует активный unid-рынок
/// и фильтр `identified: false` должен быть включён по умолчанию.
///
/// Исключены `Grand Spectrum` (0 разброс роллов) и `Megalomaniac` (`Allocates` видны до опознания),
/// а также обычные дивайнящиеся уники (их основной рынок — опознанный).
pub fn is_lottery_name(en: &str, category: &str) -> bool {
    (category == "Jewel" && !matches!(en, "Grand Spectrum" | "Megalomaniac"))
        || matches!(
            en,
            "Rite of Passage" | "Ingenuity" | "Morior Invictus" | "Darkness Enthroned" | "Atziri's Splendour" | "Glimpse of Chaos"
        )
}

/// Верхняя оценка размера предмета в клетках по категории — для расчёта ROI на UI-потоке
/// без холодной распаковки `Icons::shared()`.
pub fn roi_cells(category: &str) -> (usize, usize) {
    match category {
        "Jewel" | "Ring" | "Amulet" | "TowerAugment" => (1, 1),
        "Belt" => (2, 1),
        "Flask" | "Charm" => (1, 2),
        "Helmet" | "Gloves" | "Boots" | "Buckler" | "Talisman" => (2, 2),
        "Body Armour" | "Focus" | "Targe" | "CrestShield" | "Sceptre" | "Quiver" | "One Hand Sword" | "One Hand Axe" | "One Hand Mace" | "Claw" | "Dagger" | "Wand" | "Flail" => (2, 3),
        "Relic" => (4, 2),
        _ => (2, 4),
    }
}

/// Базовый размер клетки `1x` (инвентарь, обычный сундук, ритуал, торговля) для окна игры.
pub fn cell_size_1x(game_w: usize, game_h: usize) -> f32 {
    let base_h = (game_h as f32).min(game_w as f32 * 9.0 / 16.0);
    base_h * PITCH
}

/// Инсет внешнего ободка клетки (`0.08` клетки: 2 px @ N=24, 1 px @ N=12; при `n == 6` — 1 px ободок)
/// для `whole_lum`: устраняет коллапс на ховер-рамке и на Stage 1, и на Stage 2.
fn border_inset(w: usize, h: usize, n: usize) -> Vec<f32> {
    let (gw, gh) = (w * n, h * n);
    let thr = if n <= 6 && h >= 2 { 0.09 } else { 0.08 };
    (0..gw * gh)
        .map(|i| {
            let x = ((i % gw) as f32 + 0.5) / n as f32;
            let y = ((i / gw) as f32 + 0.5) / n as f32;
            (x.min(y).min(w as f32 - x).min(h as f32 - y) >= thr) as u8 as f32
        })
        .collect()
}

/// Маски гнёзд PoE 2 (включая горизонтальные `2×1` `Darkness Enthroned`, `2×2`, `2×3` и 3-гн. Exceptional).
fn socket_covers(w: usize, h: usize, n: usize, sockets: u32) -> Vec<Vec<f32>> {
    const R: f32 = 0.42;
    let (gw, gh) = (w * n, h * n);
    let make = |centers: &[(f32, f32)]| -> Vec<f32> {
        if centers.is_empty() {
            return vec![1.0; gw * gh];
        }
        let (hw, hh) = (w as f32 * 0.5, h as f32 * 0.5);
        (0..gw * gh)
            .map(|i| {
                let x = ((i % gw) as f32 + 0.5) / n as f32 - hw;
                let y = ((i / gw) as f32 + 0.5) / n as f32 - hh;
                centers.iter().all(|&(cx, cy)| (x - cx) * (x - cx) + (y - cy) * (y - cy) > R * R) as u8 as f32
            })
            .collect()
    };
    match sockets {
        0 => vec![make(&[])],
        1 => vec![make(&[]), make(&[(0.0, 0.0)])],
        2 => match (w, h) {
            (2, 1) => vec![make(&[(-0.46, 0.0), (0.46, 0.0)])],
            (2, 2) => vec![make(&[(-0.46, 0.0), (0.46, 0.0)]), make(&[(0.0, -0.46), (0.0, 0.46)])],
            (2, _) if h >= 3 => vec![make(&[(-0.46, 0.0), (0.46, 0.0)]), make(&[(0.0, -0.50), (0.0, 0.50)])],
            (1, _) if h >= 2 => vec![make(&[(0.0, -0.50), (0.0, 0.50)])],
            _ => vec![make(&[])],
        },
        _ => {
            if w == 2 && h >= 3 {
                vec![
                    make(&[(-0.46, -0.45), (0.46, -0.45), (0.0, 0.45)]),
                    make(&[(-0.46, -0.48), (0.46, -0.48), (-0.46, 0.48), (0.46, 0.48)]),
                    make(&[(0.0, -0.70), (0.0, 0.0), (0.0, 0.70)]),
                    make(&[(-0.46, 0.0), (0.46, 0.0)]),
                ]
            } else {
                socket_covers(w, h, n, 2)
            }
        }
    }
}

/// Клиновидная маска исключения программного курсора (вниз-вправо от `cursor`) для шкалы `1x`.
/// Возвращает `None`, если курсор закрывает больше 50% непрозрачной маски иконки.
fn cursor_wedge_mask(ic: &Icon, x0: f32, y0: f32, cell: f32, cursor: (f32, f32)) -> Option<Vec<f32>> {
    let (gw, gh) = (ic.w * ic.n, ic.h * ic.n);
    let step = cell / ic.n as f32;
    let csize = (0.52 * cell).clamp(18.0, 44.0);
    let mut out = Vec::with_capacity(gw * gh);
    let (mut total_m, mut kept_m) = (0.0f32, 0.0f32);
    for i in 0..gw * gh {
        let px = x0 + ((i % gw) as f32 + 0.5) * step;
        let py = y0 + ((i / gw) as f32 + 0.5) * step;
        let (dx, dy) = (px - cursor.0, py - cursor.1);
        let in_wedge = dx >= -1.5
            && dy >= -1.5
            && dx <= csize * 0.85
            && dy <= csize * 1.05
            && dx + dy <= csize * 1.45
            && dx <= dy * 1.4 + 2.5
            && dy <= dx * 3.5 + 3.5;
        let v = if in_wedge { 0.0 } else { 1.0 };
        if ic.mask[i] > 0.5 {
            total_m += 1.0;
            if v > 0.5 {
                kept_m += 1.0;
            }
        }
        out.push(v);
    }
    (total_m > 0.0 && kept_m >= total_m * 0.50).then_some(out)
}

/// Уменьшить шаблон `(w*n, h*n)` в 2× для быстрой Stage 1 (например `24→12` или `12→6`).
/// Маленькие шаблоны (`2×1` и `1×2`, `<= 400 px`) не уменьшаем, чтобы не терять точность инсета и гнёзд.
fn downsample_icon(ic: &Icon) -> (usize, Vec<f32>, Vec<f32>) {
    if ic.w * ic.h * ic.n * ic.n <= 400 {
        return (ic.n, ic.lum.clone(), ic.mask.clone());
    }
    let n_c = (ic.n / 2).max(6);
    if n_c == ic.n || ic.n % n_c != 0 {
        return (ic.n, ic.lum.clone(), ic.mask.clone());
    }
    let f = ic.n / n_c;
    let (gw, gh) = (ic.w * n_c, ic.h * n_c);
    let src_w = ic.w * ic.n;
    let inv = 1.0 / (f * f) as f32;
    let mut lum = Vec::with_capacity(gw * gh);
    let mut mask = Vec::with_capacity(gw * gh);
    for y in 0..gh {
        for x in 0..gw {
            let (mut sl, mut sm) = (0.0f32, 0.0f32);
            for dy in 0..f {
                let row = (y * f + dy) * src_w + x * f;
                for dx in 0..f {
                    sl += ic.lum[row + dx];
                    sm += ic.mask[row + dx];
                }
            }
            lum.push(sl * inv);
            mask.push(sm * inv);
        }
    }
    (n_c, lum, mask)
}

/// Оценка яркости `0.5 * (inside + whole)` с инсетом ободка и нормированным фоновым `bg_l`.
fn eval_lum(p: &[f32], lum: &[f32], mask: &[f32], inset: &[f32], sock: &[f32]) -> f32 {
    let inside = alike(p, |i| lum[i], |i| mask[i] * sock[i]);
    let (mut bg_sum, mut bg_cnt) = (0.0f32, 0u32);
    for i in 0..p.len() {
        if mask[i] < 0.05 && inset[i] > 0.5 && sock[i] > 0.5 {
            bg_sum += p[i];
            bg_cnt += 1;
        }
    }
    // Sums хранит яркость в [0..255], а icon.lum в [0..1] — обязательное деление на 255.0.
    let bg_l = if bg_cnt >= 4 { (bg_sum / bg_cnt as f32 / 255.0).clamp(0.0, 0.35) } else { 0.0 };
    let whole = alike(p, |i| lum[i] * mask[i] + bg_l * (1.0 - mask[i]), |i| inset[i] * sock[i]);
    0.5 * (inside + whole)
}

/// Регуляризованное цветовое сходство строго внутри непрозрачной незакрытой маски + флаг серой иконки.
fn eval_color(frame: &Frame, ic: &Icon, x0: f32, y0: f32, cell: f32, sock: &[f32]) -> (f32, bool) {
    if ic.w * ic.h == 1 && ic.hue.len() == ic.n * ic.n {
        let shot = colours_at(frame, x0, y0, cell, ic.n);
        let (mut d2, mut s2, mut t2, mut ws, mut cnt) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0u32);
        for (i, &[r, g, b]) in shot.iter().enumerate() {
            let m = ic.mask[i];
            if m <= 0.75 || sock[i] <= 0.5 {
                continue;
            }
            let l = 0.3 * r + 0.59 * g + 0.11 * b;
            let (sr, sb) = (r - l, b - l);
            let [hr, hb] = ic.hue[i];
            d2 += m * ((sr - hr) * (sr - hr) + (sb - hb) * (sb - hb));
            s2 += m * (sr * sr + sb * sb);
            t2 += m * (hr * hr + hb * hb);
            ws += m;
            cnt += 1;
        }
        if cnt < 8 || ws <= 1e-4 {
            return (0.5, true);
        }
        let d = (d2 / ws).sqrt();
        let s = (s2 / ws).sqrt();
        let t = (t2 / ws).sqrt();
        let csim = 1.0 - (d / (s + t + 0.08)).min(1.0);
        (csim, s < 0.05)
    } else {
        let (gw, gh) = (ic.w * ic.n, ic.h * ic.n);
        let step = cell / ic.n as f32;
        let (mut sum, mut cnt) = ([0.0f32; 3], 0u32);
        for i in 0..gw * gh {
            if ic.mask[i] <= 0.85 || sock[i] <= 0.5 {
                continue;
            }
            let x = (x0 + ((i % gw) as f32 + 0.5) * step) as isize;
            let y = (y0 + ((i / gw) as f32 + 0.5) * step) as isize;
            if x >= 0 && y >= 0 && (x as usize) < frame.w && (y as usize) < frame.h {
                let p = &frame.px[(y as usize * frame.w + x as usize) * 4..][..3];
                sum[0] += p[2] as f32;
                sum[1] += p[1] as f32;
                sum[2] += p[0] as f32;
                cnt += 1;
            }
        }
        if cnt < 8 {
            return (0.5, true);
        }
        let st = tint(sum);
        let norm = |v: &[f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let ns = norm(&st);
        let nt = norm(&ic.tint);
        let dist = norm(&[st[0] - ic.tint[0], st[1] - ic.tint[1], st[2] - ic.tint[2]]);
        let csim = 1.0 - (dist / (ns + nt + 0.30)).min(1.0);
        (csim, ns < GREY)
    }
}

struct ScaleScore<'a> {
    cand_idx: usize,
    icon: &'a Icon,
    lum: f32,
    color: f32,
    combined: f32,
    is_grey: bool,
    x0: f32,
    y0: f32,
    cell: f32,
}

struct ScaleRun<'a> {
    scores: Vec<ScaleScore<'a>>,
    spark_win: bool,
    auto_ok: bool,
    gap: f32,
}

#[allow(clippy::too_many_arguments)]
fn eval_scale<'a>(
    icons: &'a Icons,
    frame: &Frame,
    sums: &Sums,
    cursor: (f32, f32),
    cell: f32,
    alt_scale: Option<f32>,
    cands: &[Candidate],
    cand_icons: &[Vec<&'a Icon>],
    sockets: u32,
    is_quad: bool,
    use_cursor_mask: bool,
    incomplete: bool,
) -> Option<ScaleRun<'a>> {
    let first_ic = cand_icons.iter().flatten().next().copied()?;
    let (w, h, n) = (first_ic.w, first_ic.h, first_ic.n);
    if cell < 14.0 || (frame.w as f32) < w as f32 * cell || (frame.h as f32) < h as f32 * cell {
        return None;
    }

    let max_x0 = (frame.w as f32 - w as f32 * cell).max(0.0);
    let max_y0 = (frame.h as f32 - h as f32 * cell).max(0.0);
    let pad = 0.02 * cell;
    let x_min = (cursor.0 - (w as f32 + 0.02) * cell).clamp(0.0, max_x0);
    let x_max = (cursor.0 + pad).clamp(x_min, max_x0);
    let y_min = (cursor.1 - (h as f32 + 0.02) * cell).clamp(0.0, max_y0);
    let y_max = (cursor.1 + pad).clamp(y_min, max_y0);

    // Stage 1: грубая сетка с единой выборкой патча на позицию.
    let step1 = if w * h == 1 { 0.08 * cell } else { 0.10 * cell };
    let n_c = if w * h * n * n <= 400 { n } else { (n / 2).max(6) };
    let (gw_c, gh_c) = (w * n_c, h * n_c);
    let inset_c = border_inset(w, h, n_c);
    let covers_c = socket_covers(w, h, n_c, sockets);

    struct Coarse<'a> {
        cand_idx: usize,
        icon: &'a Icon,
        lum: Vec<f32>,
        mask: Vec<f32>,
        peaks: Vec<(f32, f32, f32)>,
    }
    let mut coarse: Vec<Coarse<'a>> = Vec::new();
    for (ci, list) in cand_icons.iter().enumerate() {
        for &ic in list {
            if (ic.w, ic.h, ic.n) != (w, h, n) {
                continue;
            }
            let (_, lum_c, mask_c) = downsample_icon(ic);
            coarse.push(Coarse { cand_idx: ci, icon: ic, lum: lum_c, mask: mask_c, peaks: Vec::with_capacity(4) });
        }
    }
    if coarse.is_empty() {
        return None;
    }

    let mut xs = Vec::new();
    let mut x = x_min;
    while x <= x_max + 0.5 {
        xs.push(x.min(x_max));
        if x >= x_max {
            break;
        }
        x += step1;
    }
    let mut ys = Vec::new();
    let mut y = y_min;
    while y <= y_max + 0.5 {
        ys.push(y.min(y_max));
        if y >= y_max {
            break;
        }
        y += step1;
    }

    let min_peak_d2 = (0.25 * cell) * (0.25 * cell);
    let mut patch_c = Vec::with_capacity(gw_c * gh_c);
    let grid_step_c = cell / n_c as f32;
    for &py in &ys {
        for &px in &xs {
            sums.sample_grid(px, py, grid_step_c, gw_c, gh_c, &mut patch_c);
            for item in &mut coarse {
                let mut sc = -1.0f32;
                for cov in &covers_c {
                    sc = sc.max(eval_lum(&patch_c, &item.lum, &item.mask, &inset_c, cov));
                }
                // Храним топ-3 пространственно разнесённых пика.
                if let Some(near) = item.peaks.iter_mut().find(|p| (p.1 - px) * (p.1 - px) + (p.2 - py) * (p.2 - py) < min_peak_d2) {
                    if sc > near.0 {
                        *near = (sc, px, py);
                    }
                } else if item.peaks.len() < 3 {
                    item.peaks.push((sc, px, py));
                } else if let Some(min_i) = item.peaks.iter().enumerate().min_by(|a, b| a.1 .0.total_cmp(&b.1 .0)).map(|x| x.0) {
                    if sc > item.peaks[min_i].0 {
                        item.peaks[min_i] = (sc, px, py);
                    }
                }
            }
        }
    }

    let mut global_s1 = -1.0f32;
    for item in &mut coarse {
        item.peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
        if let Some(p) = item.peaks.first() {
            global_s1 = global_s1.max(p.0);
        }
    }

    // Stage 2: быстрое 2-шаговое уточнение на полном N со строгим клампом в [x_min..x_max] × [y_min..y_max].
    let (gw, gh) = (w * n, h * n);
    let inset_full = border_inset(w, h, n);
    let unmarked_full = unmarked(w, h, n);
    let inset_framed: Vec<f32> = inset_full.iter().zip(&unmarked_full).map(|(a, b)| a * b).collect();
    let covers_full = socket_covers(w, h, n, sockets);
    let mut patch = Vec::with_capacity(gw * gh);
    let step_full = cell / n as f32;

    let mut best_by_cand: Vec<Option<ScaleScore<'a>>> = (0..cands.len()).map(|_| None).collect();
    let mut scale_factors: Vec<f32> = vec![0.96, 1.00, 1.04];
    if let Some(a) = alt_scale {
        if (a - 1.0).abs() > 0.05 {
            scale_factors.push(a);
        }
    }

    for item in &coarse {
        let Some(&top_peak) = item.peaks.first() else { continue };
        let keep_n = if global_s1 - top_peak.0 > 0.25 {
            1
        } else if item.peaks.get(1).is_some_and(|p| top_peak.0 - p.0 <= 0.12) {
            2
        } else {
            1
        };

        let mut best_lum = -1.0f32;
        let mut best_pos = (top_peak.1, top_peak.2);
        let mut best_cov_idx = 0usize;

        for &(_, px0, py0) in item.peaks.iter().take(keep_n) {
            // Шаг 2а: 5×5 (±0.08 * cell, шаг 0.04 * cell) с клампом в окно курсора.
            let mut local_best = (-1.0f32, px0, py0, 0usize);
            for dy in -2..=2 {
                let py = (py0 + dy as f32 * 0.04 * cell).clamp(y_min, y_max);
                for dx in -2..=2 {
                    let px = (px0 + dx as f32 * 0.04 * cell).clamp(x_min, x_max);
                    sums.sample_grid(px, py, step_full, gw, gh, &mut patch);
                    for (ci, cov) in covers_full.iter().enumerate() {
                        let sc = eval_lum(&patch, &item.icon.lum, &item.icon.mask, &inset_full, cov);
                        if sc > local_best.0 {
                            local_best = (sc, px, py, ci);
                        }
                    }
                }
            }
            // Шаг 2б: 3×3 (±0.015 * cell) с клампом в окно курсора.
            let (cx0, cy0) = (local_best.1, local_best.2);
            for dy in -1..=1 {
                let py = (cy0 + dy as f32 * 0.015 * cell).clamp(y_min, y_max);
                for dx in -1..=1 {
                    let px = (cx0 + dx as f32 * 0.015 * cell).clamp(x_min, x_max);
                    sums.sample_grid(px, py, step_full, gw, gh, &mut patch);
                    for (ci, cov) in covers_full.iter().enumerate() {
                        let sc = eval_lum(&patch, &item.icon.lum, &item.icon.mask, &inset_full, cov);
                        if sc > local_best.0 {
                            local_best = (sc, px, py, ci);
                        }
                    }
                }
            }
            if local_best.0 > best_lum {
                best_lum = local_best.0;
                best_pos = (local_best.1, local_best.2);
                best_cov_idx = local_best.3;
            }
        }

        // Шаг 2в: сдвиги масштаба + framed (отложенная награда Ритуала) + опциональная маска курсора.
        let mut best_cell = cell;
        let mut best_x = best_pos.0;
        let mut best_y = best_pos.1;
        let mut best_sock_vec: Option<Vec<f32>> = None;

        for &sf in &scale_factors {
            let sc_cell = cell * sf;
            if (frame.w as f32) < w as f32 * sc_cell || (frame.h as f32) < h as f32 * sc_cell {
                continue;
            }
            let s_max_x = (frame.w as f32 - w as f32 * sc_cell).max(0.0);
            let s_max_y = (frame.h as f32 - h as f32 * sc_cell).max(0.0);
            let s_x_min = (cursor.0 - (w as f32 + 0.02) * sc_cell).clamp(0.0, s_max_x);
            let s_x_max = (cursor.0 + 0.02 * sc_cell).clamp(s_x_min, s_max_x);
            let s_y_min = (cursor.1 - (h as f32 + 0.02) * sc_cell).clamp(0.0, s_max_y);
            let s_y_max = (cursor.1 + 0.02 * sc_cell).clamp(s_y_min, s_max_y);
            let sx = (best_pos.0 + 0.5 * w as f32 * (cell - sc_cell)).clamp(s_x_min, s_x_max);
            let sy = (best_pos.1 + 0.5 * h as f32 * (cell - sc_cell)).clamp(s_y_min, s_y_max);
            sums.sample_grid(sx, sy, sc_cell / n as f32, gw, gh, &mut patch);
            let is_framed = framed(sums, &Grid { x: sx, y: sy, cell: sc_cell }, 0, 0, w, h);
            let ins = if is_framed { &inset_framed } else { &inset_full };
            let cmask = if use_cursor_mask && !is_quad { cursor_wedge_mask(item.icon, sx, sy, sc_cell, cursor) } else { None };
            for (ci, cov) in covers_full.iter().enumerate() {
                let eff_cov: Option<Vec<f32>> = cmask.as_ref().map(|cm| cov.iter().zip(cm).map(|(a, b)| a * b).collect());
                let sock_slice: &[f32] = eff_cov.as_deref().unwrap_or(cov.as_slice());
                let sc = eval_lum(&patch, &item.icon.lum, &item.icon.mask, ins, sock_slice);
                if sc > best_lum || (sf == 1.0 && best_sock_vec.is_none() && (is_framed || cmask.is_some())) {
                    if sc >= best_lum {
                        best_lum = sc;
                        best_cell = sc_cell;
                        best_x = sx;
                        best_y = sy;
                        best_cov_idx = ci;
                        best_sock_vec = eff_cov;
                    }
                }
            }
        }

        let sock_slice: &[f32] = best_sock_vec.as_deref().unwrap_or(covers_full[best_cov_idx].as_slice());
        let (color, is_grey) = eval_color(frame, item.icon, best_x, best_y, best_cell, sock_slice);
        let combined = if w * h == 1 { 0.65 * best_lum + 0.35 * color } else { 0.72 * best_lum + 0.28 * color };

        let slot = &mut best_by_cand[item.cand_idx];
        if slot.as_ref().is_none_or(|old| combined > old.combined) {
            *slot = Some(ScaleScore {
                cand_idx: item.cand_idx,
                icon: item.icon,
                lum: best_lum,
                color,
                combined,
                is_grey,
                x0: best_x,
                y0: best_y,
                cell: best_cell,
            });
        }
    }

    let mut scores: Vec<ScaleScore<'a>> = best_by_cand.into_iter().flatten().collect();
    if scores.is_empty() {
        return None;
    }
    scores.sort_by(|a, b| b.combined.total_cmp(&a.combined));

    // Кластерный тай-брейкер `spark_misses` для `1×1` близнецов (4 `Irradiated Tablet` и др.).
    let mut spark_win = false;
    if w * h == 1 && scores.len() >= 2 && scores[0].lum >= 0.68 {
        let top_comb = scores[0].combined;
        let cluster_idx: Vec<usize> = scores
            .iter()
            .enumerate()
            .filter(|(_, s)| s.lum >= 0.65 && top_comb - s.combined < 0.10)
            .map(|(i, _)| i)
            .collect();
        if cluster_idx.len() >= 2 {
            let has_twins = cluster_idx.iter().enumerate().any(|(a, &ia)| {
                let i1 = scores[ia].icon;
                let drawn: Vec<f32> = i1.lum.iter().zip(&i1.mask).map(|(l, m)| l * m).collect();
                let ones = vec![1.0f32; drawn.len()];
                cluster_idx[a + 1..].iter().any(|&ib| scores[ib].icon.score(&drawn, &ones) > 0.72)
            });
            if has_twins {
                let c_icons: Vec<&Icon> = cluster_idx.iter().map(|&i| scores[i].icon).collect();
                let misses = icons.spark_misses(frame, scores[0].x0, scores[0].y0, scores[0].cell, &c_icons);
                let mut order: Vec<(f32, usize)> = misses.into_iter().zip(cluster_idx.iter().copied()).collect();
                order.sort_by(|a, b| a.0.total_cmp(&b.0));
                if order.len() >= 2 && order[1].0 / order[0].0.max(1e-6) >= 1.40 {
                    spark_win = true;
                    let win_pos = order[0].1;
                    if win_pos != 0 {
                        let winner = scores.remove(win_pos);
                        scores.insert(0, winner);
                    }
                }
            }
        }
    }

    let top = &scores[0];
    let second_comb = scores.get(1).map_or(-1.0, |s| s.combined);
    let second_lum = scores.get(1).map_or(-1.0, |s| s.lum);
    let gap = top.combined - second_comb;
    let lum_gap = top.lum - second_lum;

    let min_col = if w * h == 1 { 0.50 } else { 0.55 };
    let auto_ok = if incomplete {
        false
    } else if is_quad {
        top.lum >= 0.78 && top.color >= 0.55 && (gap >= 0.08 || spark_win)
    } else {
        let color_auto = top.lum >= 0.68 && top.color >= min_col && (gap >= 0.08 || spark_win);
        let grey_auto = top.is_grey && top.lum >= 0.86 && lum_gap >= 0.22;
        color_auto || grey_auto
    };

    Some(ScaleRun { scores, spark_win, auto_ok, gap })
}

/// Двухступенчатый визуальный матчер иконки неопознанного уника под курсором.
/// `cursor` — координаты курсора внутри `frame`, `game_w`/`game_h` — размер клиентской области окна игры.
pub fn match_icon(
    icons: &Icons,
    frame: &Frame,
    cursor: (f32, f32),
    game_w: usize,
    game_h: usize,
    candidates: Vec<Candidate>,
    sockets: u32,
    software_cursor: bool,
) -> MatchResult {
    let t0 = Instant::now();
    if candidates.len() < 2 || frame.w < 16 || frame.h < 16 || frame.px.len() < frame.w * frame.h * 4 {
        return MatchResult::none(candidates, "unid: пропуск (мало кандидатов или малый ROI)");
    }

    let cand_icons: Vec<Vec<&Icon>> = candidates.iter().map(|c| icons.icons_for(&c.en, &c.base_en)).collect();
    let incomplete = cand_icons.iter().any(|v| v.is_empty());
    if cand_icons.iter().all(|v| v.is_empty()) {
        return MatchResult::none(candidates, "unid: нет образцов в ritual.bin");
    }

    let base_h = (game_h as f32).min(game_w as f32 * 9.0 / 16.0);
    let cell_1x = base_h * PITCH;
    let aspect = game_w as f32 / (game_h as f32).max(1.0);
    // На 16:10 (2560×1600, w/h=1.60) base_h = 0.90*game_h, поэтому alt_scale = game_h / base_h = 1.111.
    let alt_scale = (aspect > 1.45 && aspect < 1.75 && base_h > 1.0).then_some(game_h as f32 / base_h);
    let cell_quad = cell_1x * 0.5;

    let sums = Sums::new(frame);
    let mut run_1x = eval_scale(icons, frame, &sums, cursor, cell_1x, alt_scale, &candidates, &cand_icons, sockets, false, software_cursor, incomplete);

    // Если курсор аппаратный (или не распознан) и 1x не дал AUTO — проверяем 1x с клиновидной маской курсора
    // (страховка от кастомных / MTX / оверлейных курсоров, не влияющая на чистые кадры).
    if !software_cursor && run_1x.as_ref().is_none_or(|r| !r.auto_ok) {
        if let Some(masked) = eval_scale(icons, frame, &sums, cursor, cell_1x, alt_scale, &candidates, &cand_icons, sockets, false, true, incomplete) {
            let take = match &run_1x {
                None => true,
                Some(old) => masked.auto_ok || (!old.auto_ok && masked.scores[0].combined > old.scores[0].combined + 0.04),
            };
            if take {
                run_1x = Some(masked);
            }
        }
    }

    let early_1x = run_1x.as_ref().is_some_and(|r| {
        let top = &r.scores[0];
        r.auto_ok && top.lum >= 0.78 && top.color >= 0.60 && (r.gap >= 0.10 || r.spark_win)
    });

    let run_quad = if !early_1x && cell_quad >= 14.0 {
        eval_scale(icons, frame, &sums, cursor, cell_quad, alt_scale, &candidates, &cand_icons, sockets, true, false, incomplete)
    } else {
        None
    };

    // Строгий приоритет 1x над quad: quad побеждает только при lum >= 0.78 и +0.12 над сигналом 1x.
    let best_1x_lum = run_1x.as_ref().map_or(-1.0, |r| r.scores[0].lum);
    let quad_allowed = run_quad.as_ref().is_some_and(|q| q.auto_ok && (best_1x_lum < 0.55 || q.scores[0].lum >= best_1x_lum + 0.12));

    let (chosen_scale, chosen_run, auto) = match (&run_1x, &run_quad) {
        (Some(r1), _) if r1.auto_ok => ("1x", Some(r1), Some(0)),
        (_, Some(rq)) if quad_allowed => ("quad", Some(rq), Some(0)),
        (Some(r1), Some(rq)) => {
            if rq.scores[0].lum >= best_1x_lum + 0.12 && rq.scores[0].combined > r1.scores[0].combined {
                ("quad", Some(rq), None)
            } else {
                ("1x", Some(r1), None)
            }
        }
        (Some(r1), None) => ("1x", Some(r1), None),
        (None, Some(rq)) => ("quad", Some(rq), None),
        (None, None) => return MatchResult::none(candidates, "unid: не удалось оценить ни одну шкалу"),
    };

    let run = chosen_run.unwrap();
    let visual_ranked = run.scores[0].lum >= 0.52;
    let ms = t0.elapsed().as_secs_f32() * 1000.0;
    let top1 = &run.scores[0];
    let top2_str = run
        .scores
        .get(1)
        .map(|s| format!("{} ({:.3})", candidates[s.cand_idx].en, s.combined))
        .unwrap_or_else(|| "-".into());
    let log_line = format!(
        "unid: scale={chosen_scale} top1={} (lum={:.3}, col={:.3}, comb={:.3}), top2={top2_str}, gap={:.3}, auto={}, {:.1} мс",
        candidates[top1.cand_idx].en,
        top1.lum,
        top1.color,
        top1.combined,
        run.gap,
        auto.is_some(),
        ms
    );

    if !visual_ranked && auto.is_none() {
        return MatchResult { ranked: candidates, auto: None, visual_ranked: false, log_line };
    }

    let mut used = vec![false; candidates.len()];
    let mut ranked = Vec::with_capacity(candidates.len());
    for s in &run.scores {
        used[s.cand_idx] = true;
        let mut c = candidates[s.cand_idx].clone();
        c.score = Some(s.combined);
        c.lum = s.lum;
        c.color = s.color;
        ranked.push(c);
    }
    for (i, c) in candidates.into_iter().enumerate() {
        if !used[i] {
            ranked.push(c);
        }
    }

    MatchResult { ranked, auto, visual_ranked, log_line }
}
