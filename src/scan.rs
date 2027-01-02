//! Список цен для книги «Рунотворческие комбинации» в экспедиции: в каждой строке справа награда.
//! Здесь разбор снимка (сегментация карточек, очистка чата, сборка чистого листа) и сверка текста с базой;
//! сам захват экрана и вызов Windows OCR — в `win/ocr.rs`.
//!
//! Распознавание ошибается в отдельных буквах, поэтому названия сверяются с базой с небольшим допуском.
//! Если подходят два названия почти одинаково, не берём ни одного: пропуск лучше чужой цены.

use crate::eval::trade_category;
use crate::pack::{Ns, Pack};
use crate::price::Market;
use crate::uniq::Quote;
use std::collections::{HashMap, VecDeque};

/// Слово с экрана и его место в пикселях снимка.
#[derive(Clone, Debug, Default)]
pub struct Word {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Картинка в оттенках серого.
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// Вырезанная текстовая полоса одной карточки до масштабирования на лист.
#[derive(Clone, Debug)]
pub struct StripRect {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

/// Верхняя полоса рун карточки (до обрезки `two_band_y` и `find_rune_end_x`).
#[derive(Clone, Copy, Debug)]
pub struct RuneBand {
    pub x0_part: usize,
    pub y0_upper: usize,
    pub y1_upper: usize,
}

/// Результат быстрой геометрической сегментации книги до запуска WinRT OCR.
#[derive(Clone, Debug, Default)]
pub struct BookLayout {
    /// Правый край карточек в координатах вырезки `part`.
    pub card_right_part_x: Option<usize>,
    /// Правый край карточек в координатах клиента окна игры.
    pub card_right_game_x: Option<usize>,
    /// Выделенные текстовые полосы карточек (в координатах `part`, уже без рун и с `inset`).
    pub rects: Vec<StripRect>,
    /// Параллельные полосы рун (для `exped_book`: включает верхний ярус 2-ярусных карточек).
    pub rune_bands: Vec<RuneBand>,
    /// Высота окна игры в пикселях.
    pub game_h: usize,
    /// Начальная оценка высоты глифа одной строки.
    pub glyph_h: f32,
}

/// Очищенная от чата и локально выровненная текстовая полоса (Gray8) для точечных кропов `(N)`.
#[derive(Clone, Debug)]
pub struct CleanStrip {
    pub orig_x0: usize,
    pub orig_y0: usize,
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// Отображение полосы на собранном листе обратно в координаты вырезки `part`.
#[derive(Clone, Debug)]
pub struct SheetBand {
    pub strip_idx: usize,
    pub sheet_x0: f32,
    pub sheet_w: f32,
    pub sheet_y0: f32,
    pub sheet_y1: f32,
    pub orig_x0: f32,
    pub orig_y0: f32,
    pub scale: f32,
}

/// Собранный чистый лист для одного вызова Windows OCR + карта полос и очищенные исходники для кропов `(N)`.
pub struct BookSheet {
    pub gray: Gray,
    pub bands: Vec<SheetBand>,
    pub strips: Vec<CleanStrip>,
    pub glyph_h: f32,
    pub out_glyph: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Пусто — строка книги без определённого предмета, например «Уникальный шлем».
    pub en: String,
    /// Название на том языке, на котором его прочитали.
    pub name: String,
    pub count: u32,
    /// Рядом с названием было число без «x» и скобок: возможно, это количество.
    pub unsure: bool,
    /// Количество прочитано, а не принято за единицу.
    pub counted: bool,
    /// Место названия на снимке: по нему строки идут в том же порядке, что в книге.
    pub x: f32,
    pub y: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Priced {
    pub found: Found,
    /// Гарантированная цена одной штуки в ex (или нижняя граница диапазона). None — не известна.
    pub each: Option<f32>,
    /// Верхняя граница диапазона за 1 шт. (для умений без фикс. уровня, неогранённых камней без уровня и случайной валюты).
    pub high: Option<f32>,
    /// Короткое пояснение диапазона или типа награды («ур. 1–20», «случайная валюта», «особая награда»).
    pub note: Option<String>,
    /// Сделок так мало, что цене верить нельзя.
    pub thin: bool,
    /// Цена не с биржи, а по лотам trade2: умение или уникальная вещь.
    pub lots: bool,
    /// Такого никто не продаёт.
    pub unsold: bool,
    /// Особая квестовая/босс-награда без цены на бирже (Дар Олроту, Ключ к Бухте Криллсона).
    pub special: bool,
    /// Нижняя граница `(Skill)` ещё не запрашивалась на trade2.
    pub need_low: bool,
    /// Верхняя граница `(Level 20)` ещё не запрашивалась на trade2.
    pub need_high: bool,
}

impl Priced {
    pub fn total(&self) -> Option<f32> {
        self.each.map(|e| e * self.found.count as f32)
    }

    pub fn total_high(&self) -> Option<f32> {
        self.high.map(|h| h * self.found.count as f32)
    }
}

pub(crate) fn percentile_u8(vals: &mut [u8], num: usize, den: usize) -> u8 {
    if vals.is_empty() {
        return 0;
    }
    let idx = ((vals.len() - 1) * num / den).min(vals.len() - 1);
    *vals.select_nth_unstable(idx).1
}

#[inline]
fn is_warm_paper(r: u8, g: u8, b: u8, min_r: u8) -> bool {
    r >= min_r
        && g >= min_r.saturating_sub(15)
        && b >= min_r.saturating_sub(45)
        && (r as i32) + 8 >= g as i32
        && (g as i32) + 8 >= b as i32
        && (r as i32 - b as i32) <= 75
}

/// Быстрая (< 1 мс) проверка сырого BGRA-снимка области книги до запуска WinRT OCR:
/// есть ли в правой текстовой части хотя бы одна светлая тёплая пергаментная полоса
/// и вертикальная структура книги (контраст к рамкам/зазорам).
/// Тёмный тайник и однотонный бежевый фон отсекаются мгновенно без запуска OCR.
pub fn looks_like_book(bgra: &[u8], w: usize, h: usize) -> bool {
    if w < 40 || h < 40 || bgra.len() < w * h * 4 {
        return false;
    }
    let y0 = h * 9 / 100;
    let (x0, x1) = (w * 45 / 100, w * 94 / 100);
    let span = x1.saturating_sub(x0);
    if span < 16 || h <= y0 + 4 {
        return false;
    }
    let thick = (h as f32 * 0.028).round().max(3.0) as usize;
    let rows_n = h - y0;
    let mut row_med = vec![0u8; rows_n];
    let mut sample = Vec::with_capacity(span / 2 + 2);
    let mut bands: Vec<(usize, usize, u8)> = vec![];
    let mut run = 0usize;
    let mut band_meds: Vec<u8> = vec![];

    for (ry, y) in (y0..h).enumerate() {
        let mut warm = 0usize;
        let mut cnt = 0usize;
        sample.clear();
        let row_off = y * w * 4;
        let mut x = x0;
        while x < x1 {
            let i = row_off + x * 4;
            let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
            if is_warm_paper(r, g, b, 130) {
                warm += 1;
            }
            sample.push(r.max(g).max(b));
            cnt += 1;
            x += 2;
        }
        let med = percentile_u8(&mut sample, 1, 2);
        row_med[ry] = med;
        if cnt > 0 && warm * 10 >= cnt * 4 {
            run += 1;
            band_meds.push(med);
        } else {
            if run >= thick {
                let bm = percentile_u8(&mut band_meds, 1, 2);
                bands.push((ry - run, ry, bm));
            }
            run = 0;
            band_meds.clear();
        }
    }
    if run >= thick {
        let bm = percentile_u8(&mut band_meds, 1, 2);
        bands.push((rows_n - run, rows_n, bm));
    }
    if bands.is_empty() {
        return false;
    }

    let mut all = row_med.clone();
    let p10 = percentile_u8(&mut all, 10, 100);
    let p90 = percentile_u8(&mut all, 90, 100);
    if p90.saturating_sub(p10) >= 40 {
        return true;
    }

    let margin = (h * 8 / 100).max(8);
    bands.iter().any(|&(s, e, bm)| {
        let lo = s.saturating_sub(margin);
        let hi = (e + margin).min(rows_n);
        row_med[lo..hi].iter().any(|&m| m.saturating_add(25) <= bm)
    })
}

/// Сегментация книги на карточки и поиск фактического правого края `card_right`.
/// `capture_x0` — левый край вырезки `part` в координатах окна игры (`0.035*H` в рантайме, `0.045*H` на `book_one_row.png`).
pub fn segment_book(bgra: &[u8], w: usize, h: usize, game_h: usize, capture_x0: usize) -> BookLayout {
    let mut out = BookLayout { game_h, ..Default::default() };
    if w < 40 || h < 40 || game_h < 200 || bgra.len() < w * h * 4 {
        return out;
    }
    let to_part_x = |k: f32| -> usize { ((k * game_h as f32).round().max(0.0) as usize).saturating_sub(capture_x0).min(w) };
    let (px0, px1) = (to_part_x(0.30), to_part_x(0.49));
    if px1 <= px0 + 16 {
        return out;
    }

    let y_start = (h as f32 * 0.085).round() as usize;
    if h <= y_start + 12 {
        return out;
    }
    let rows_n = h - y_start;
    let mut row_p75 = vec![0u8; rows_n];
    let mut row_warm = vec![false; rows_n];
    let mut sample = Vec::with_capacity((px1 - px0) / 2 + 2);

    for (ry, y) in (y_start..h).enumerate() {
        let mut warm = 0usize;
        let mut cnt = 0usize;
        sample.clear();
        let row_off = y * w * 4;
        let mut x = px0;
        while x < px1 {
            let i = row_off + x * 4;
            let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
            if is_warm_paper(r, g, b, 115) {
                warm += 1;
            }
            sample.push(r.max(g).max(b));
            cnt += 1;
            x += 2;
        }
        row_p75[ry] = percentile_u8(&mut sample, 75, 100);
        row_warm[ry] = cnt > 0 && warm * 100 >= cnt * 25;
    }

    let mut sorted = row_p75.clone();
    let lo_lum = percentile_u8(&mut sorted, 15, 100);
    // Одна компактная 1-строчная карточка занимает ~6% высоты области книги, поэтому верх берём по p97.
    let hi_lum = percentile_u8(&mut sorted, 97, 100);
    if hi_lum < 125 || hi_lum < lo_lum.saturating_add(22) {
        return out;
    }
    // Порог бумаги карточки: выше тёмного фона страницы (`lo_lum ≈ 120`), но ниже затенённого низа верхнего яруса (`~148`).
    let card_thr = (lo_lum as i32 + 24).max((hi_lum as i32 - 58).min(lo_lum as i32 + 32)).max(125) as u8;
    let is_card_row: Vec<bool> = (0..rows_n).map(|ry| row_p75[ry] >= card_thr && row_warm[ry]).collect();

    // Мостик через 1–2 px внутренний разделитель двухъярусной карточки; межкарточные зазоры >= 4 px рвут серию.
    let bridge = (game_h as f32 * 0.0022).round().max(2.0) as usize;
    let min_card_h = (game_h as f32 * 0.018).round().max(12.0) as usize;
    let mut cards: Vec<(usize, usize)> = vec![];
    let mut ry = 0usize;
    while ry < rows_n {
        if !is_card_row[ry] {
            ry += 1;
            continue;
        }
        let s = ry;
        let mut e = ry + 1;
        let mut gap = 0usize;
        ry += 1;
        while ry < rows_n {
            if is_card_row[ry] {
                e = ry + 1;
                gap = 0;
            } else {
                gap += 1;
                if gap > bridge {
                    break;
                }
            }
            ry += 1;
        }
        if e - s >= min_card_h {
            cards.push((y_start + s, y_start + e));
        }
    }
    if cards.is_empty() {
        return out;
    }

    // Оцениваем медианную яркость бумаги по найденным карточкам.
    let mut card_lums: Vec<u8> = cards.iter().flat_map(|&(cy0, cy1)| row_p75[cy0 - y_start..cy1 - y_start].iter().copied()).collect();
    let card_paper_med = percentile_u8(&mut card_lums, 50, 100).max(135);

    // Поиск `card_right` по `col_p85(x)` в окне `to_part_x(0.44) .. to_part_x(0.512)`.
    let rx_lo = to_part_x(0.44);
    let rx_hi = to_part_x(0.512).max(rx_lo);
    let rx_bright_hi = to_part_x(0.506).min(rx_hi);
    let mut right_votes: Vec<usize> = vec![];
    let mut left_votes: Vec<usize> = vec![];
    let lx_scan_start = to_part_x(0.15).min(w.saturating_sub(1));
    let lx_scan_min = to_part_x(0.038);

    for &(cy0, cy1) in &cards {
        let (iy0, iy1) = ((cy0 + 2).min(cy1), cy1.saturating_sub(2).max(cy0 + 1));
        if iy1 <= iy0 + 2 {
            continue;
        }
        if rx_hi > rx_lo + 4 {
            let mut col_p85 = Vec::with_capacity(rx_hi - rx_lo);
            let mut col = Vec::with_capacity(iy1 - iy0);
            for x in rx_lo..rx_hi {
                col.clear();
                for y in iy0..iy1 {
                    let i = (y * w + x) * 4;
                    col.push(bgra[i].max(bgra[i + 1]).max(bgra[i + 2]));
                }
                col_p85.push(percentile_u8(&mut col, 85, 100));
            }
            let bright_thr = card_paper_med.saturating_sub(25);
            let dark_thr = card_paper_med.saturating_sub(45);
            let start_lim = rx_bright_hi.saturating_sub(rx_lo).min(col_p85.len());
            if let Some(st) = col_p85[..start_lim].iter().position(|&v| v >= bright_thr) {
                let mut found_edge = None;
                for off in st..col_p85.len().saturating_sub(1) {
                    if col_p85[off] < dark_thr && col_p85[off + 1] < dark_thr {
                        found_edge = Some(rx_lo + off);
                        break;
                    }
                }
                // Если вырезка кончается прямо на краю бумаги (как `book_one_row.png`), берём `rx_hi`.
                right_votes.push(found_edge.unwrap_or(rx_hi));
            }
        }
        // Левый край карточки (обходим 4–6 px тёмной рамки переплёта слева).
        let mut col = Vec::with_capacity(iy1 - iy0);
        let mut left_edge = lx_scan_min;
        let dark_thr = card_paper_med.saturating_sub(45);
        for x in (lx_scan_min..=lx_scan_start).rev() {
            col.clear();
            for y in iy0..iy1 {
                let i = (y * w + x) * 4;
                col.push(bgra[i].max(bgra[i + 1]).max(bgra[i + 2]));
            }
            if percentile_u8(&mut col, 85, 100) < dark_thr {
                left_edge = (x + 1).min(lx_scan_start);
                break;
            }
        }
        left_votes.push(left_edge);
    }

    let card_right_part = if right_votes.is_empty() {
        to_part_x(0.502).min(w)
    } else {
        right_votes.sort_unstable();
        right_votes[right_votes.len() / 2]
    };
    let card_left_part = if left_votes.is_empty() {
        to_part_x(0.045)
    } else {
        left_votes.sort_unstable();
        left_votes[left_votes.len() / 2]
    };
    if card_right_part <= card_left_part + 32 {
        return out;
    }

    out.card_right_part_x = Some(card_right_part);
    out.card_right_game_x = Some(capture_x0 + card_right_part);

    let inset_x = (game_h as f32 * 0.003).round().max(2.0) as usize;
    let inset_y = (game_h as f32 * 0.0015).round().max(1.0) as usize;
    let dy_lo = (game_h as f32 * 0.032).round() as usize;
    let dy_hi = (game_h as f32 * 0.043).round() as usize;
    let min_lower_h = (game_h as f32 * 0.015).round().max(10.0) as usize;

    for (cy0, cy1) in cards {
        let ch = cy1 - cy0;
        let (x_in0, x_in1) = ((card_left_part + inset_x).min(card_right_part), card_right_part.saturating_sub(inset_x));
        if x_in1 <= x_in0 + 24 {
            continue;
        }

        // Проверяем 2-ярусную карточку строго в абсолютном окне `dy ∈ [0.032..0.043] * game_h`.
        let mut two_band_y: Option<usize> = None;
        if ch > dy_lo + min_lower_h {
            let max_dy = dy_hi.min(ch.saturating_sub(min_lower_h));
            let mut best_div: Option<(i32, usize)> = None;
            for dy in dy_lo..=max_dy {
                let y_div = cy0 + dy;
                let r_div = row_p75[y_div - y_start] as i32;
                let up_lo = y_div.saturating_sub(6).max(cy0);
                let dn_hi = (y_div + 7).min(cy1);
                if y_div <= up_lo + 1 || dn_hi <= y_div + 2 {
                    continue;
                }
                let up_med = median_slice(&row_p75[up_lo - y_start..y_div - y_start]) as i32;
                let dn_med = median_slice(&row_p75[y_div + 2 - y_start..dn_hi - y_start]) as i32;
                let jump = dn_med - up_med;
                let dip = dn_med - r_div;
                if jump >= 20 && dip >= 25 {
                    let score = jump + dip;
                    if best_div.is_none_or(|b| score > b.0) {
                        best_div = Some((score, y_div));
                    }
                }
            }
            if let Some((_, y_div)) = best_div {
                // Признак (b): правая половина верхнего яруса без тёмных чернил текста (`p0.5 >= 95`).
                let ux0 = x_in0 + (x_in1 - x_in0) * 55 / 100;
                let ux1 = x_in0 + (x_in1 - x_in0) * 95 / 100;
                let uy0 = (cy0 + inset_y).min(y_div);
                let uy1 = y_div.saturating_sub(1).max(uy0);
                let mut upper_lums = Vec::with_capacity((ux1.saturating_sub(ux0)) * (uy1.saturating_sub(uy0)) / 2 + 1);
                for y in uy0..uy1 {
                    let mut x = ux0;
                    while x < ux1 {
                        let i = (y * w + x) * 4;
                        upper_lums.push(bgra[i].max(bgra[i + 1]).max(bgra[i + 2]));
                        x += 2;
                    }
                }
                let upper_no_ink = upper_lums.is_empty() || percentile_u8(&mut upper_lums, 5, 1000) >= 95;

                // Признак (c): левая часть нижнего яруса без полноразмерных вертикальных рамок рун.
                let ly0 = (y_div + 1 + inset_y).min(cy1);
                let ly1 = cy1.saturating_sub(inset_y).max(ly0);
                let lower_has_runes = find_rune_end_x(bgra, w, x_in0, x_in1, ly0, ly1, game_h, card_paper_med).is_some();

                if upper_no_ink && !lower_has_runes {
                    two_band_y = Some(y_div + 1);
                }
            }
        }

        let (ty0, ty1, tx0) = if let Some(ly) = two_band_y {
            let y0 = (ly + inset_y).min(cy1);
            let y1 = cy1.saturating_sub(inset_y);
            (y0, y1, x_in0)
        } else {
            let y0 = (cy0 + inset_y).min(cy1);
            let y1 = cy1.saturating_sub(inset_y);
            let mut x0 = x_in0;
            if let Some(rune_end) = find_rune_end_x(bgra, w, x_in0, x_in1, y0, y1, game_h, card_paper_med) {
                let pad = (game_h as f32 * 0.003).round().max(2.0) as usize;
                let max_cut = x_in0 + (x_in1 - x_in0) * 60 / 100;
                x0 = (rune_end + pad).min(max_cut);
            }
            (y0, y1, x0)
        };

        if x_in1 > tx0 + 16 && ty1 > ty0 + 8 {
            let (ry0, ry1) = if let Some(ly) = two_band_y {
                ((cy0 + inset_y).min(ly), ly.saturating_sub(1).max(cy0 + inset_y))
            } else {
                (ty0, ty1)
            };
            out.rects.push(StripRect { x0: tx0, y0: ty0, x1: x_in1, y1: ty1 });
            out.rune_bands.push(RuneBand { x0_part: x_in0, y0_upper: ry0, y1_upper: ry1 });
        }
    }

    out.glyph_h = (game_h as f32 * 0.015).clamp(10.0, 48.0);
    out
}

fn median_slice(s: &[u8]) -> u8 {
    let mut v = s.to_vec();
    percentile_u8(&mut v, 1, 2)
}

/// Ищет правый край квадратных рамок рун в левой зоне одноярусной карточки (`x - card_left < 0.14 * game_h`).
/// Требует непрерывного вертикального штриха/рамки длиной `>= 0.72 * strip_h.min(0.038 * game_h)`
/// (устойчиво и на обычных, и на 2-строчных 1-ярусных карточках высотой 52–60 px).
fn find_rune_end_x(bgra: &[u8], w: usize, x0: usize, x1: usize, y0: usize, y1: usize, game_h: usize, paper_med: u8) -> Option<usize> {
    let sh = y1.saturating_sub(y0);
    if sh < 10 || x1 <= x0 + 24 {
        return None;
    }
    let zone_end = (x0 + (game_h as f32 * 0.14).round() as usize).min(x1);
    let min_span = (0.72 * (sh as f32).min(0.038 * game_h as f32)).round().max(8.0) as usize;
    let dark_thr = paper_med.saturating_sub(50).min(125);
    let mut rune_cols: Vec<usize> = vec![];

    for x in x0..zone_end {
        let mut best_run = 0usize;
        let mut cur_run = 0usize;
        let mut gap = 0usize;
        for y in y0..y1 {
            let i = (y * w + x) * 4;
            let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            let border_px = (mx < dark_thr || mx - mn >= 40) && !is_warm_paper(r, g, b, 120);
            if border_px {
                cur_run += 1;
                gap = 0;
                best_run = best_run.max(cur_run);
            } else {
                gap += 1;
                if gap > 2 {
                    cur_run = 0;
                }
            }
        }
        if best_run >= min_span {
            rune_cols.push(x);
        }
    }
    // Настоящая квадратная рамка руны имеет минимум 2 вертикальные стенки (левую и правую).
    if rune_cols.len() < 2 {
        return None;
    }
    let last_rune = *rune_cols.last()?;
    // Убеждаемся, что правее рамок есть хоть небольшой зазор или отступ перед текстом.
    if last_rune + 4 >= x1 {
        return None;
    }
    Some(last_rune + 1)
}

/// Бережная очистка чата по сырому BGRA одной текстовой полосы:
/// относительный к бумаге белый чат (включая серый AA `[186..222]`), цветной чат (торг, гильдия,
/// розовый шёпот, тёмно-красная система) и условный BFS обводки на `2..3 px`.
/// Возвращает булеву маску пикселей чата (`true` — закрасить под бумагу).
pub fn clean_chat_mask(bgra: &[u8], w: usize, h: usize, glyph_h: f32) -> (Vec<bool>, (u8, u8, u8)) {
    let n = w * h;
    let mut mask = vec![false; n];
    if n == 0 || bgra.len() < n * 4 {
        return (mask, (190, 180, 160));
    }

    // 1. Локальная медиана тёплой бумаги полосы (pr, pg, pb).
    let (mut rs, mut gs, mut bs) = (Vec::with_capacity(n / 2 + 1), Vec::with_capacity(n / 2 + 1), Vec::with_capacity(n / 2 + 1));
    let mut all_r = Vec::with_capacity(n / 4 + 1);
    let mut all_g = Vec::with_capacity(n / 4 + 1);
    let mut all_b = Vec::with_capacity(n / 4 + 1);
    for (idx, p) in bgra.chunks_exact(4).take(n).enumerate() {
        let (b, g, r) = (p[0], p[1], p[2]);
        if idx % 2 == 0 && r >= 100 && (r as i32) + 8 >= g as i32 && (g as i32) + 8 >= b as i32 && (r as i32 - b as i32) <= 75 {
            rs.push(r);
            gs.push(g);
            bs.push(b);
        }
        if idx % 4 == 0 {
            all_r.push(r);
            all_g.push(g);
            all_b.push(b);
        }
    }
    let (pr, pg, pb) = if rs.len() >= 16 {
        (percentile_u8(&mut rs, 1, 2), percentile_u8(&mut gs, 1, 2), percentile_u8(&mut bs, 1, 2))
    } else {
        (percentile_u8(&mut all_r, 1, 2), percentile_u8(&mut all_g, 1, 2), percentile_u8(&mut all_b, 1, 2))
    };
    let paper_med = pr.max(pg).max(pb) as i32;

    // 2. Выделение ядра белого и цветного чата.
    let mut white_core = vec![false; n];
    let mut color_core = vec![false; n];
    let (mut white_cnt, mut color_cnt) = (0usize, 0usize);
    let w_thr = (pb as i32 + 25).max(195);

    for (idx, p) in bgra.chunks_exact(4).take(n).enumerate() {
        let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
        let mx = r.max(g).max(b);
        let mn = r.min(g).min(b);
        let sat = mx - mn;

        let is_w = (mn >= w_thr && sat <= 12)
            || (mn >= 238 && sat <= 14)
            || (pb < 140 && mn >= pb as i32 + 35 && sat <= 10);
        if is_w {
            white_core[idx] = true;
            white_cnt += 1;
        }

        let is_c = sat >= 45 && (b > r + 10 || g > r + 10 || g < b - 10 || (r - b >= 85 && r >= 120));
        if is_c {
            color_core[idx] = true;
            color_cnt += 1;
        }
    }

    let use_white = white_cnt > 0 && white_cnt * 100 <= n * 18;
    let use_color = color_cnt > 0 && color_cnt * 100 <= n * 45;
    if !use_white && !use_color {
        return (mask, (pr, pg, pb));
    }

    // 3. Гистерезис для серого AA белого чата (`[175..195]` рядом с ядром получает `dist = 0`, не тратя радиус обводки),
    // затем условный BFS радиуса `r = 2..3 px` по чёрной обводке и полутонам AA (останавливается на тёплой бумаге).
    let r_bfs = (glyph_h * 0.125).round().clamp(2.0, 3.0) as u8;
    let mut dist = vec![u8::MAX; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    let aa_thr = (pb as i32 + 10).max(175);
    for idx in 0..n {
        if (use_white && white_core[idx]) || (use_color && color_core[idx]) {
            mask[idx] = true;
            dist[idx] = 0;
            q.push_back(idx);
        }
    }
    if use_white {
        let mut aa_seeds: Vec<usize> = vec![];
        for idx in 0..n {
            if !white_core[idx] {
                continue;
            }
            let (x, y) = (idx % w, idx / w);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let nidx = ny * w + nx;
                    if dist[nidx] == 0 {
                        continue;
                    }
                    let p = &bgra[nidx * 4..][..3];
                    let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
                    let mx = r.max(g).max(b);
                    let mn = r.min(g).min(b);
                    if mn >= aa_thr && mx - mn <= 10 {
                        aa_seeds.push(nidx);
                    }
                }
            }
        }
        for nidx in aa_seeds {
            if dist[nidx] != 0 {
                mask[nidx] = true;
                dist[nidx] = 0;
                q.push_back(nidx);
            }
        }
    }
    let dark_outline_thr = paper_med - 45;

    while let Some(idx) = q.pop_front() {
        let d = dist[idx];
        if d >= r_bfs {
            continue;
        }
        let (x, y) = (idx % w, idx / w);
        let nd = d + 1;
        for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                let nidx = ny * w + nx;
                if dist[nidx] <= nd {
                    continue;
                }
                let p = &bgra[nidx * 4..][..3];
                let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
                let mx = r.max(g).max(b);
                let mn = r.min(g).min(b);
                let sat = mx - mn;

                let dark_outline = mx < dark_outline_thr;
                let achromatic_aa = sat <= 10;
                let colored_aa = nd == 1 && sat >= 25 && !(r + 6 >= g && g + 6 >= b && r - b <= 75);
                if dark_outline || achromatic_aa || colored_aa {
                    mask[nidx] = true;
                    dist[nidx] = nd;
                    q.push_back(nidx);
                }
            }
        }
    }

    (mask, (pr, pg, pb))
}

/// Очистка и 1D локальное выравнивание одной текстовой полосы (`p75` + сглаженный `bg(x)` + `feather`).
/// Возвращает `None`, если полоса пуста или содержит только слабый водяной знак.
pub fn normalize_strip(bgra: &[u8], w: usize, h: usize, rect: &StripRect, glyph_h: f32) -> Option<CleanStrip> {
    let (sw, sh) = (rect.x1.saturating_sub(rect.x0), rect.y1.saturating_sub(rect.y0));
    if sw < 12 || sh < 8 || rect.x1 > w || rect.y1 > h || bgra.len() < w * h * 4 {
        return None;
    }
    let mut sub = Vec::with_capacity(sw * sh * 4);
    for y in rect.y0..rect.y1 {
        let row = (y * w + rect.x0) * 4;
        sub.extend_from_slice(&bgra[row..row + sw * 4]);
    }
    let (mask, _) = clean_chat_mask(&sub, sw, sh, glyph_h);

    // Оценка пустоты / водяного знака строго по незамаскированным пикселям.
    let mut unmasked = Vec::with_capacity(sw * sh);
    for (idx, p) in sub.chunks_exact(4).enumerate() {
        if !mask[idx] {
            unmasked.push(p[0].max(p[1]).max(p[2]));
        }
    }
    if unmasked.len() < 32 {
        return None;
    }
    let paper_p75 = percentile_u8(&mut unmasked, 75, 100);
    let p0_5 = percentile_u8(&mut unmasked, 5, 1000);
    let dark_thr = paper_p75.saturating_sub(75);
    let dark_cnt = unmasked.iter().filter(|&&v| v < dark_thr).count();

    if paper_p75.saturating_sub(p0_5) < 85
        || (p0_5 as u32) * 100 >= (paper_p75 as u32) * 55
        || dark_cnt * 500 < unmasked.len()
    {
        return None;
    }

    // 1D локальный профиль бумаги `col_p75(x)`, сглаженный по горизонтали окном `3 * glyph_h`.
    let mut col_p75 = vec![paper_p75; sw];
    let mut col_vals = Vec::with_capacity(sh);
    for x in 0..sw {
        col_vals.clear();
        for y in 0..sh {
            let idx = y * sw + x;
            if !mask[idx] {
                let p = &sub[idx * 4..][..3];
                col_vals.push(p[0].max(p[1]).max(p[2]));
            }
        }
        if col_vals.len() >= 4 {
            col_p75[x] = percentile_u8(&mut col_vals, 75, 100);
        }
    }
    let win = (3.0 * glyph_h).round().max(15.0) as usize;
    let rad = win / 2;
    let mut prefix = vec![0u32; sw + 1];
    for x in 0..sw {
        prefix[x + 1] = prefix[x] + col_p75[x] as u32;
    }
    let mut bg = vec![paper_p75; sw];
    for x in 0..sw {
        let lo = x.saturating_sub(rad);
        let hi = (x + rad + 1).min(sw);
        bg[x] = ((prefix[hi] - prefix[lo]) / (hi - lo).max(1) as u32) as u8;
    }

    let mut px = vec![255u8; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            let idx = y * sw + x;
            if mask[idx] {
                continue;
            }
            let p = &sub[idx * 4..][..3];
            let lum = p[0].max(p[1]).max(p[2]) as i32;
            let b = (bg[x] as i32).max(45);
            let ink = (p0_5 as i32).min(b - 45);
            let v = ((lum - ink) * 255 / (b - ink).max(1)).clamp(0, 255) as u8;
            px[idx] = v;
        }
    }

    // Мягкая растушёвка (`feather`) внешних 2 px периметра в 255 против фантомных `1` / `[` на белом листе.
    for y in 0..sh {
        for x in 0..sw {
            let d = x.min(sw - 1 - x).min(y).min(sh - 1 - y);
            if d == 0 {
                let v = px[y * sw + x] as u32;
                px[y * sw + x] = ((v + 255 * 3) / 4) as u8;
            } else if d == 1 {
                let v = px[y * sw + x] as u32;
                px[y * sw + x] = ((v * 2 + 255) / 3) as u8;
            }
        }
    }

    Some(CleanStrip { orig_x0: rect.x0, orig_y0: rect.y0, w: sw, h: sh, px })
}

/// Уточняем высоту чернил одной строки `glyph_h` по очищенным полосам.
fn estimate_glyph_h(strips: &[CleanStrip], game_h: usize) -> f32 {
    let lo = (game_h as f32 * 0.011).max(8.0);
    let hi = (game_h as f32 * 0.022).max(lo + 2.0);
    let mut spans: Vec<f32> = vec![];
    for s in strips {
        let mut ink_runs: Vec<usize> = vec![];
        let mut run = 0usize;
        for y in 0..s.h {
            let has_ink = s.px[y * s.w..(y + 1) * s.w].iter().any(|&v| v < 130);
            if has_ink {
                run += 1;
            } else {
                if run >= 6 {
                    ink_runs.push(run);
                }
                run = 0;
            }
        }
        if run >= 6 {
            ink_runs.push(run);
        }
        for r in ink_runs {
            let rf = r as f32;
            if rf >= lo * 0.8 && rf <= hi * 1.25 {
                spans.push(rf);
            }
        }
    }
    if spans.is_empty() {
        return (game_h as f32 * 0.015).clamp(lo, hi);
    }
    spans.sort_by(|a, b| a.total_cmp(b));
    spans[spans.len() / 2].clamp(lo, hi)
}

/// Универсальное билинейное масштабирование Gray8 для любого `scale > 0.0` (включая `scale < 1.0`).
pub(crate) fn scale_bilinear(src: &[u8], sw: usize, sh: usize, dst: &mut [u8], dw_stride: usize, dx0: usize, dy0: usize, dw: usize, dh: usize) {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return;
    }
    let sx_step = sw as f32 / dw as f32;
    let sy_step = sh as f32 / dh as f32;
    for y in 0..dh {
        let sy = ((y as f32 + 0.5) * sy_step - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        let row0 = &src[y0 * sw..(y0 + 1) * sw];
        let row1 = &src[y1 * sw..(y1 + 1) * sw];
        let out_row = &mut dst[(dy0 + y) * dw_stride + dx0..(dy0 + y) * dw_stride + dx0 + dw];
        for (x, slot) in out_row.iter_mut().enumerate() {
            let sx = ((x as f32 + 0.5) * sx_step - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;
            let a = row0[x0] as f32 * (1.0 - fx) + row0[x1] as f32 * fx;
            let b = row1[x0] as f32 * (1.0 - fx) + row1[x1] as f32 * fx;
            *slot = (a * (1.0 - fy) + b * fy).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Собирает один чистый лист Gray8 из всех непустых текстовых полос (1 раз вне цикла по языкам).
pub fn compose_sheet(bgra: &[u8], w: usize, h: usize, layout: &BookLayout, max_dim: usize) -> Option<BookSheet> {
    if layout.rects.is_empty() || max_dim < 128 {
        return None;
    }
    let init_glyph = layout.glyph_h.max(8.0);
    let mut strips: Vec<CleanStrip> = layout.rects.iter().filter_map(|r| normalize_strip(bgra, w, h, r, init_glyph)).collect();
    if strips.is_empty() {
        return None;
    }
    let glyph_h = estimate_glyph_h(&strips, layout.game_h.max(h));
    let mut k = (28.0 / glyph_h).clamp(1.0, 2.5);

    // Ограничиваем масштаб сверху так, чтобы итоговый лист с полями/зазорами и запасом округления строго <= max_dim.
    let max_sw = strips.iter().map(|s| s.w).max().unwrap_or(1) as f32;
    let sum_sh: f32 = strips.iter().map(|s| s.h as f32).sum();
    let n_strips = strips.len() as f32;
    let need_w = max_sw + 2.0 * 1.4 * glyph_h;
    let need_h = sum_sh + (2.0 * 1.3 + (n_strips - 1.0).max(0.0) * 1.8) * glyph_h;
    let safe_max = max_dim.saturating_sub(strips.len() * 2 + 8) as f32;
    if need_w * k > safe_max {
        k = (safe_max / need_w).min(k);
    }
    if need_h * k > safe_max {
        k = (safe_max / need_h).min(k);
    }
    if k <= 0.1 {
        return None;
    }

    let out_glyph = glyph_h * k;
    let pad_x = (out_glyph * 1.4).round().max(4.0) as usize;
    let pad_y = (out_glyph * 1.3).round().max(4.0) as usize;
    let gap_y = (out_glyph * 1.8).round().max(6.0) as usize;

    let dims: Vec<(usize, usize)> = strips
        .iter()
        .map(|s| (((s.w as f32 * k).round().max(1.0) as usize), ((s.h as f32 * k).round().max(1.0) as usize)))
        .collect();
    let sheet_w = (dims.iter().map(|d| d.0).max().unwrap_or(1) + pad_x * 2).min(max_dim);
    let total_h: usize = dims.iter().map(|d| d.1).sum::<usize>() + gap_y * dims.len().saturating_sub(1) + pad_y * 2;
    if sheet_w == 0 || total_h == 0 || total_h > max_dim {
        return None;
    }

    let mut px = vec![255u8; sheet_w * total_h];
    let mut bands = Vec::with_capacity(strips.len());
    let mut cy = pad_y;

    for (idx, (s, &(dw, dh))) in strips.iter().zip(&dims).enumerate() {
        let dw = dw.min(sheet_w.saturating_sub(pad_x * 2)).max(1);
        scale_bilinear(&s.px, s.w, s.h, &mut px, sheet_w, pad_x, cy, dw, dh);
        bands.push(SheetBand {
            strip_idx: idx,
            sheet_x0: pad_x as f32,
            sheet_w: dw as f32,
            sheet_y0: cy as f32,
            sheet_y1: (cy + dh) as f32,
            orig_x0: s.orig_x0 as f32,
            orig_y0: s.orig_y0 as f32,
            scale: k,
        });
        cy += dh + gap_y;
    }

    // Освобождаем лишние копии и возвращаем готовый лист.
    strips.shrink_to_fit();
    Some(BookSheet { gray: Gray { w: sheet_w, h: total_h, px }, bands, strips, glyph_h, out_glyph })
}

/// Точечный адаптивный кроп правого хвоста очищенной полосы для дочитывания пропавшего `(N)`.
pub fn tail_crop(strip: &CleanStrip, glyph_h: f32, max_dim: usize) -> Option<Gray> {
    if strip.w == 0 || strip.h == 0 || max_dim < 64 {
        return None;
    }
    let tail_w = (glyph_h * 11.0).round().max(32.0) as usize;
    let x0 = strip.w.saturating_sub(tail_w);
    let sw = strip.w - x0;
    let sh = strip.h;
    let mut k = (44.0 / glyph_h.max(8.0)).clamp(1.5, 3.0);
    let safe_max = max_dim.saturating_sub(8) as f32;
    let need_w = sw as f32 + 1.4 * sh as f32;
    let need_h = sh as f32 * 2.4;
    if need_w * k > safe_max {
        k = (safe_max / need_w).min(k);
    }
    if need_h * k > safe_max {
        k = (safe_max / need_h).min(k);
    }
    let dw = (sw as f32 * k).round().max(1.0) as usize;
    let dh = (sh as f32 * k).round().max(1.0) as usize;
    let pad = (dh as f32 * 0.7).round().max(8.0) as usize;
    let (ow, oh) = (dw + pad * 2, dh + pad * 2);
    if ow > max_dim || oh > max_dim {
        return None;
    }
    let mut sub = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        sub.extend_from_slice(&strip.px[y * strip.w + x0..y * strip.w + strip.w]);
    }
    let mut out = vec![255u8; ow * oh];
    scale_bilinear(&sub, sw, sh, &mut out, ow, pad, pad, dw, dh);
    Some(Gray { w: ow, h: oh, px: out })
}

/// Извлекает количество `(N)` из OCR-строк точечного кропа хвоста с защитой от `(Level N)` / `(уровень N)`.
pub fn extract_tail_count(en: &str, lines: &[Vec<Word>]) -> Option<u32> {
    let level_item = en.ends_with(')');
    let level_word = |s: &str| {
        let k = skeleton(s);
        ["Level", "уровень", "Tier", "Тир"]
            .iter()
            .map(|l| skeleton(l))
            .any(|l| distance(&k, &l, 2) <= 2)
    };
    for line in lines {
        let words = glue(line);
        let right_close_count = words.iter().filter(|w| w.text.contains(')')).count();
        for idx in (0..words.len()).rev() {
            let t = &words[idx].text;
            if !t.contains(['(', ')']) {
                continue;
            }
            let Some(n) = count(t) else {
                continue;
            };
            let closing_only = !t.starts_with('(') && t.ends_with(')');
            if closing_only && idx > 0 {
                let prev = &words[idx - 1].text;
                if (prev.starts_with('(') && prev.chars().any(char::is_alphabetic)) || level_word(prev) {
                    continue;
                }
            }
            if level_item {
                let complete_paren = t.starts_with('(') && t.ends_with(')');
                let has_prev_close = words[..idx].iter().any(|w| w.text.contains(')'));
                if !complete_paren && !(has_prev_close || right_close_count >= 2 && idx > 0 && words[..idx].iter().any(|w| w.text.contains(')'))) {
                    continue;
                }
            }
            return Some(n);
        }
    }
    None
}

/// Результат одного языкового прохода по `BookSheet`.
pub struct SheetPass {
    pub found: Vec<Found>,
    pub unknown_strips: usize,
    pub total_strips: usize,
}

/// Разбирает OCR-строки `BookSheet` строго по полосам `SheetBand` с обратным переводом координат
/// в пространство `ocr::book(game)` (`dx = rel_book.left - capture_x0`) и дочитыванием пропавших `(N)`.
#[allow(clippy::too_many_arguments)]
pub fn read_sheet_pass(
    names: &Names,
    market: &Market,
    sheet: &BookSheet,
    lines: &[Vec<Word>],
    dx: f32,
    max_dim: usize,
    mut read_tail_count: impl FnMut(&str, &Gray) -> Option<u32>,
) -> SheetPass {
    let n_bands = sheet.bands.len();
    let mut per_band: Vec<Vec<Vec<Word>>> = vec![vec![]; n_bands];
    let gap_tol = sheet.out_glyph * 0.6;

    // Раскладываем слова каждой OcrLine по полосам SheetBand с сохранением деления на строки.
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let mut buckets: Vec<(usize, Vec<Word>)> = vec![];
        for w in line {
            let cy = w.y + w.h * 0.5;
            let hit = sheet
                .bands
                .iter()
                .enumerate()
                .find(|(_, b)| cy >= b.sheet_y0 - gap_tol && cy <= b.sheet_y1 + gap_tol)
                .map(|(i, _)| i);
            if let Some(bi) = hit {
                if let Some((_, v)) = buckets.iter_mut().find(|(i, _)| *i == bi) {
                    v.push(w.clone());
                } else {
                    buckets.push((bi, vec![w.clone()]));
                }
            }
        }
        for (bi, ws) in buckets {
            per_band[bi].push(ws);
        }
    }

    let mut out: Vec<Found> = vec![];
    let mut unknown_strips = 0usize;

    for (bi, band) in sheet.bands.iter().enumerate() {
        let band_lines = &per_band[bi];
        if band_lines.is_empty() {
            continue;
        }
        let edge = (band.sheet_x0 + band.sheet_w - 6.0 * sheet.out_glyph)..(band.sheet_x0 + band.sheet_w + 1.5 * sheet.out_glyph);
        let mut found = items(names, band_lines, edge);
        if found.is_empty() {
            let raw_text: String = band_lines.iter().flatten().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            if is_unknown_text(&raw_text) {
                unknown_strips += 1;
            }
            continue;
        }
        for f in &mut found {
            if f.lost(market) {
                if let Some(crop) = tail_crop(&sheet.strips[band.strip_idx], sheet.glyph_h, max_dim) {
                    if let Some(n) = read_tail_count(&f.en, &crop) {
                        (f.count, f.counted, f.unsure) = (n, true, false);
                    }
                }
            }
            f.x = (band.orig_x0 + (f.x - band.sheet_x0) / band.scale - dx).max(0.0);
            f.y = band.orig_y0 + (f.y - band.sheet_y0) / band.scale;
            f.h /= band.scale;
        }
        out.extend(found);
    }

    out.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)).then(a.x.total_cmp(&b.x)));
    SheetPass { found: out, unknown_strips, total_strips: n_bands }
}

/// Тёмные буквы на светлой бумаге: контраст растягивается, пятна и рисунок пергамента уходят в белое.
/// Мелкие экраны увеличиваются вдвое, иначе буквы слишком малы для распознавания.
pub fn prepare(bgra: &[u8], w: usize, h: usize, max_side: usize) -> Gray {
    let mut src: Vec<u8> = bgra.chunks_exact(4).take(w * h).map(|p| ((p[0].max(p[1]).max(p[2]) as i32 - 50) * 255 / 100).clamp(0, 255) as u8).collect();
    hide_chat(&mut src, bgra, w, h);
    if h >= 1800 || w.max(h) * 2 > max_side || src.len() < w * h || w < 2 || h < 2 {
        let k = w.max(h).div_ceil(max_side.max(1)).max(1);
        if k == 1 || src.len() < w * h {
            return Gray { w, h, px: src };
        }
        let (nw, nh) = (w / k, h / k);
        let px = (0..nw * nh).map(|i| {
            let (x, y) = (i % nw * k, i / nw * k);
            ((0..k * k).map(|j| src[(y + j / k) * w + x + j % k] as usize).sum::<usize>() / (k * k)) as u8
        });
        return Gray { w: nw, h: nh, px: px.collect() };
    }
    let (nw, nh) = (w * 2, h * 2);
    let mut px = vec![0u8; nw * nh];
    for (y, row) in px.chunks_exact_mut(nw).enumerate() {
        let a = &src[y / 2 * w..][..w];
        let b = &src[(y / 2 + y % 2).min(h - 1) * w..][..w];
        for x in 0..w {
            let v = (a[x] as u16 + b[x] as u16) / 2;
            let n = (x + 1).min(w - 1);
            row[x * 2] = v as u8;
            row[x * 2 + 1] = ((v + (a[n] as u16 + b[n] as u16) / 2) / 2) as u8;
        }
    }
    Gray { w: nw, h: nh, px }
}

/// Чат игры лежит поверх нижних строк книги: белые буквы с чёрной обводкой. Бумага такой белой не бывает,
/// поэтому чисто белые точки вместе с обводкой закрашиваются под бумагу, и чернила под ними читаются.
fn hide_chat(gray: &mut [u8], bgra: &[u8], w: usize, h: usize) {
    if gray.len() < w * h {
        return;
    }
    let white: Vec<usize> = bgra.chunks_exact(4).take(w * h).enumerate().filter(|(_, p)| p[0].min(p[1]).min(p[2]) >= 225).map(|x| x.0).collect();
    // белого слишком много — это не буквы, а яркий экран
    if white.len() * 20 > w * h {
        return;
    }
    let r = (h / 320).max(1);
    for i in white {
        let (x, y) = (i % w, i / w);
        for v in y.saturating_sub(r)..(y + r + 1).min(h) {
            gray[v * w + x.saturating_sub(r)..v * w + (x + r + 1).min(w)].fill(255);
        }
    }
}

/// Общий вид для сравнения: без пробелов и знаков, похожие русские и латинские буквы одинаковы.
pub(crate) fn skeleton(s: &str) -> Vec<char> {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| match c {
            'а' => 'a',
            'в' => 'b',
            'е' | 'ё' => 'e',
            'к' => 'k',
            'м' => 'm',
            'н' => 'h',
            'о' => 'o',
            'р' => 'p',
            'с' => 'c',
            'т' => 't',
            'у' => 'y',
            'х' => 'x',
            'і' => 'i',
            'й' => 'и',
            c => c,
        })
        .collect()
}

/// Свёртка ASCII-биграмм OCR (`rn -> m`, `cl -> d`, `vv -> w`) до кириллической свёртки `skeleton`.
pub(crate) fn ocr_skeleton(s: &str) -> Vec<char> {
    let low = s.to_lowercase();
    let mut collapsed = String::with_capacity(low.len());
    let mut it = low.chars().peekable();
    while let Some(c) = it.next() {
        match (c, it.peek().copied()) {
            ('r', Some('n')) => {
                it.next();
                collapsed.push('m');
            }
            ('c', Some('l')) => {
                it.next();
                collapsed.push('d');
            }
            ('v', Some('v')) => {
                it.next();
                collapsed.push('w');
            }
            _ => collapsed.push(c),
        }
    }
    skeleton(&collapsed)
}

fn key_digits(k: &[char]) -> String {
    k.iter().filter(|c| c.is_ascii_digit()).collect()
}

/// Визуальные пары символов OCR в алфавите после `skeleton()` со стоимостью 40 вместо 100.
#[inline]
pub(crate) fn ocr_pair_cost(a: char, b: char) -> usize {
    if a == b {
        return 0;
    }
    let cheap = matches!(
        (a, b),
        ('t', 'г') | ('г', 't')
            | ('п', 'л') | ('л', 'п')
            | ('п', 'h') | ('h', 'п')
            | ('л', 'h') | ('h', 'л')
            | ('и', 'ц') | ('ц', 'и')
            | ('и', 'ш') | ('ш', 'и')
            | ('ш', 'щ') | ('щ', 'ш')
            | ('o', 'a') | ('a', 'o')
            | ('o', '0') | ('0', 'o')
            | ('з', 'э') | ('э', 'з')
            | ('з', '3') | ('3', 'з')
            | ('e', 'c') | ('c', 'e')
            | ('b', 'б') | ('б', 'b')
            | ('b', '8') | ('8', 'b')
            | ('k', 'h') | ('h', 'k')
            | ('l', 'i') | ('i', 'l')
            | ('l', '1') | ('1', 'l')
            | ('i', '1') | ('1', 'i')
    );
    if cheap { 40 } else { 100 }
}

/// Число правок между словами; если их больше `max`, вернёт `max + 1`.
pub(crate) fn distance(a: &[char], b: &[char], max: usize) -> usize {
    if a.len().abs_diff(b.len()) > max {
        return max + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut row = vec![0; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        row[0] = i + 1;
        let mut low = row[0];
        for (j, y) in b.iter().enumerate() {
            row[j + 1] = (prev[j] + (x != y) as usize).min(prev[j + 1] + 1).min(row[j] + 1);
            low = low.min(row[j + 1]);
        }
        if low > max {
            return max + 1;
        }
        std::mem::swap(&mut prev, &mut row);
    }
    prev[b.len()].min(max + 1)
}

/// Чисто стоимостная взвешенная дистанция OCR (без Парето-бага лексикографических пар);
/// если стоимость больше `limit`, вернёт `limit + 1`.
pub(crate) fn ocr_distance(a: &[char], b: &[char], limit: usize) -> usize {
    if a.len().abs_diff(b.len()) * 100 > limit {
        return limit + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).map(|j| j * 100).collect();
    let mut row = vec![0; b.len() + 1];
    for (i, &x) in a.iter().enumerate() {
        row[0] = (i + 1) * 100;
        let mut low = row[0];
        for (j, &y) in b.iter().enumerate() {
            let sub = prev[j] + ocr_pair_cost(x, y);
            let del = prev[j + 1] + 100;
            let ins = row[j] + 100;
            row[j + 1] = sub.min(del).min(ins);
            low = low.min(row[j + 1]);
        }
        if low > limit {
            return limit + 1;
        }
        std::mem::swap(&mut prev, &mut row);
    }
    prev[b.len()].min(limit + 1)
}

struct Name {
    key: Vec<char>,
    ocr_key: Vec<char>,
    digits: String,
    en: String,
    show: String,
}

impl Name {
    fn new(en: impl Into<String>, show: impl Into<String>) -> Name {
        let show = show.into();
        let key = skeleton(&show);
        let ocr_key = ocr_skeleton(&show);
        let digits = key_digits(&key);
        Name { key, ocr_key, digits, en: en.into(), show }
    }
}

/// Все названия, у которых бывает цена: биржевые товары и уникальные вещи, на двух языках.
/// Камни умений отдельно: книга пишет их по-своему, «Уровень умения 20: Отталкивание».
pub struct Names {
    list: Vec<Name>,
    exact: HashMap<Vec<char>, usize>,
    skills: Vec<Name>,
    supports: Vec<Name>,
}

/// Связка веризия. Её нет ни на бирже, ни в списке предметов trade2: сразу превращается в веризий.
const PILE: [&str; 2] = ["Verisium Pile", "Груда веризия"];

/// Случайная валюта из рунотворческих комбинаций («5 шт. случайной валюты» / «5x Random Currency»).
pub const RANDOM_CURRENCY: &str = "Random Currency";

/// Особые квестовые/босс-награды из книги экспедиции (без цены на бирже).
const SPECIAL_REWARDS: [(&str, &str); 5] = [
    ("Olroth's Boon", "Дар Олроту"),
    ("Vorana's Boon", "Дар Воране"),
    ("Medved's Boon", "Дар Медведю"),
    ("Uhtred's Boon", "Дар Утреду"),
    ("Krillson's Bay Key", "Ключ к Бухте Криллсона"),
];

fn is_special_reward(en: &str) -> bool {
    SPECIAL_REWARDS.iter().any(|(e, _)| *e == en)
}

fn is_ru_text(s: &str) -> bool {
    s.chars().any(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'))
}

/// Асимметричная проверка цифр: уровневые предметы обязаны совпасть строго,
/// а в словах без цифр допускаются 1..=max_edits визуальных цифр `{0, 1, 3, 8}`.
#[inline]
fn digits_match(cand_digits: &str, query_digits: &str, max_edits: usize) -> bool {
    if !cand_digits.is_empty() {
        cand_digits == query_digits
    } else {
        query_digits.is_empty()
            || (query_digits.len() <= max_edits && query_digits.chars().all(|c| matches!(c, '0' | '1' | '3' | '8')))
    }
}

/// Ближайшее название, если оно одно такое.
fn closest<'a>(list: &'a [Name], text: &str) -> Option<&'a Name> {
    let raw_key = skeleton(text);
    if raw_key.is_empty() {
        return None;
    }

    // 1. Точное совпадение по raw skeleton — всегда первым (поддерживает короткие умения Arc/Pin/Rake/Snap/Daze/Шок).
    let mut exact_hit: Option<&Name> = None;
    for n in list {
        if n.key == raw_key {
            if let Some(prev) = exact_hit {
                if prev.en != n.en {
                    return None;
                }
            } else {
                exact_hit = Some(n);
            }
        }
    }
    if exact_hit.is_some() {
        return exact_hit;
    }

    // 2. Слова короче 5 символов ищутся только точно.
    if raw_key.len() < 5 {
        return None;
    }

    let q_ocr = ocr_skeleton(text);
    let q_digits = key_digits(&raw_key);

    // 3. Короткий режим (`q_ocr.len() <= 7`): биграмма ИЛИ 1 правка по raw_key (без двойного прыжка).
    if q_ocr.len() <= 7 {
        // Шаг 1: однозначное совпадение `n.ocr_key == q_ocr` среди `n.key.len() >= 5` (уникальность до фильтра цифр).
        let mut bg_hit: Option<&Name> = None;
        let mut bg_ambig = false;
        for n in list {
            if n.key.len() >= 5 && n.ocr_key == q_ocr {
                if let Some(prev) = bg_hit {
                    if prev.en != n.en {
                        bg_ambig = true;
                        break;
                    }
                } else {
                    bg_hit = Some(n);
                }
            }
        }
        if !bg_ambig {
            if let Some(n) = bg_hit {
                if digits_match(&n.digits, &q_digits, 1) {
                    return Some(n);
                }
            }
        }

        // Шаг 2: нечёткий поиск по несвёрнутому `raw_key` (max_cost = 100, max_edits = 1, отрыв +100).
        let (max_cost, max_edits, margin) = (100usize, 1usize, 100usize);
        let limit = max_cost + margin;
        let (mut best, mut second) = ((limit + 1, None::<&Name>), limit + 1);
        for n in list {
            if n.key.len() < 5 {
                continue;
            }
            let d = ocr_distance(&raw_key, &n.key, limit);
            if d > limit {
                continue;
            }
            let ok = d <= max_cost && digits_match(&n.digits, &q_digits, max_edits) && distance(&raw_key, &n.key, max_edits) <= max_edits;
            if ok && d < best.0 {
                if let Some(prev) = best.1 {
                    if prev.en != n.en {
                        second = second.min(best.0);
                    }
                }
                best = (d, Some(n));
            } else if d < second && best.1.is_none_or(|b| b.en != n.en) {
                second = d;
            }
        }
        return best.1.filter(|_| second >= best.0 + margin);
    }

    // 4. Длинный режим (`q_ocr.len() >= 8`): cost DP + exact edits + отрыв +100 (`second` до фильтров).
    let max_cost = (q_ocr.len() / 8).min(3) * 100;
    let max_edits = (q_ocr.len() / 6).min(3).max(1);
    let margin = 100usize;
    let limit = max_cost + margin;
    let (mut best, mut second) = ((limit + 1, None::<&Name>), limit + 1);

    for n in list {
        if n.key.len() < 5 {
            continue;
        }
        let d = ocr_distance(&q_ocr, &n.ocr_key, limit);
        if d > limit {
            continue;
        }
        let ok = d <= max_cost && digits_match(&n.digits, &q_digits, max_edits) && distance(&q_ocr, &n.ocr_key, max_edits) <= max_edits;
        if ok && d < best.0 {
            if let Some(prev) = best.1 {
                if prev.en != n.en {
                    second = second.min(best.0);
                }
            }
            best = (d, Some(n));
        } else if d < second && best.1.is_none_or(|b| b.en != n.en) {
            second = d;
        }
    }
    best.1.filter(|_| second >= best.0 + margin)
}

impl Names {
    pub fn new(pack: &Pack, market: &Market) -> Names {
        let mut n = Names { list: vec![], exact: HashMap::new(), skills: vec![], supports: vec![] };
        for show in PILE {
            let item = Name::new(PILE[0], show);
            n.exact.insert(item.key.clone(), n.list.len());
            n.list.push(item);
        }
        for &(en, ru) in &SPECIAL_REWARDS {
            for show in [en, ru] {
                let item = Name::new(en, show);
                if !n.exact.contains_key(&item.key) {
                    n.exact.insert(item.key.clone(), n.list.len());
                    n.list.push(item);
                }
            }
        }
        for lvl in 5..=7u32 {
            let en = format!("Thaumaturgic Flux (Level {lvl})");
            let ru = format!("Чародейский расплав (Уровень {lvl})");
            for show in [en.as_str(), ru.as_str()] {
                let item = Name::new(&en, show);
                if !n.exact.contains_key(&item.key) {
                    n.exact.insert(item.key.clone(), n.list.len());
                    n.list.push(item);
                }
            }
        }
        for e in pack.entries() {
            if e.ns == Ns::Gem && !e.category.starts_with("Uncut") {
                let to = if e.category.starts_with("Support") { &mut n.supports } else { &mut n.skills };
                to.extend([e.en, e.ru].map(|show| Name::new(e.en, show)));
            }
            let keep = match e.ns {
                Ns::Unique => true,
                Ns::Gem => market.get(e.en).is_some() || (e.category.starts_with("Uncut") && !e.en.contains("(Level ")),
                Ns::Item => market.get(e.en).is_some() || trade_category(e.category).is_none(),
            };
            if !keep {
                continue;
            }
            for show in [e.en, e.ru] {
                let item = Name::new(e.en, show);
                if item.key.len() >= 4 && !n.exact.contains_key(&item.key) {
                    n.exact.insert(item.key.clone(), n.list.len());
                    n.list.push(item);
                }
            }
        }
        n
    }

    fn find(&self, text: &str) -> Option<&Name> {
        let key = skeleton(text);
        if let Some(i) = self.exact.get(&key) {
            return Some(&self.list[*i]);
        }
        if key.len() < 5 { None } else { closest(&self.list, text) }
    }

    /// «Миал руна барьера»: испорчено только первое слово, остальные совпали (до 1 визуальной опечатки <= 40).
    /// Выбор тогда лишь между «Малая», «Большая» и подобными, поэтому ошибок в первом слове прощаем больше.
    /// Кандидаты с цифрами (уровневые камни/флюсы) пропускаются, чтобы не обходить защиту уровней.
    fn tier(&self, words: &[&Word]) -> Option<&Name> {
        let (first, rest) = words.split_first()?;
        let first_ocr = ocr_skeleton(&first.text);
        let rest_text = rest.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let rest_ocr = ocr_skeleton(&rest_text);
        if first_ocr.len() < 4 || rest_ocr.len() < 8 {
            return None;
        }
        let mut near: Vec<(usize, usize, &Name)> = self
            .list
            .iter()
            .filter(|n| n.digits.is_empty() && n.ocr_key.len() > rest_ocr.len())
            .filter_map(|n| {
                let tail = &n.ocr_key[n.ocr_key.len() - rest_ocr.len()..];
                let tail_d = if tail == rest_ocr.as_slice() { 0 } else { ocr_distance(&rest_ocr, tail, 40) };
                if tail_d > 40 {
                    return None;
                }
                let word = n.ocr_key.len() - rest_ocr.len();
                let d = ocr_distance(&first_ocr, &n.ocr_key[..word], 900);
                Some((d, word, n))
            })
            .collect();
        near.sort_by_key(|x| x.0);
        let (d, word, n) = *near.first()?;
        (d <= 300 && d * 5 <= word * 300 && near.iter().skip(1).all(|x| x.2.en == n.en || x.0 >= d + 200)).then_some(n)
    }
}

/// Нормализация римского суффикса (`I/II/III/IV/V`) у камней поддержки при OCR-ошибках `I -> l/1/|`.
fn normalize_roman_suffix(words: &[&Word]) -> String {
    let mut parts: Vec<String> = words.iter().map(|w| w.text.clone()).collect();
    if let Some(last) = parts.last_mut() {
        let is_roman_like = !last.is_empty() && last.len() <= 4 && last.chars().all(|c| matches!(c, 'I' | 'i' | 'l' | 'L' | '1' | '|' | 'V' | 'v'));
        if is_roman_like && last.chars().any(|c| matches!(c, 'I' | 'i' | 'V' | 'v')) {
            *last = last
                .chars()
                .map(|c| match c {
                    'l' | 'L' | '1' | '|' | 'i' => 'I',
                    'v' => 'V',
                    c => c,
                })
                .collect();
        }
    }
    parts.join(" ")
}

/// «Уровень умения 20: Отталкивание»: номер слова, с которого строка начинается, уровень и название.
/// Перед ней могли прочитаться обломки значков рун.
fn skill_row(words: &[&Word]) -> Option<(usize, u32, String)> {
    // обломок мог и слипнуться с первым словом: «4)Уровень»
    let starts = words.iter().enumerate().take(6).flat_map(|(i, w)| {
        let glued = w.text.find(char::is_alphabetic).filter(|n| *n > 0);
        [Some((i, 0)), glued.map(|n| (i, n))].into_iter().flatten()
    });
    starts.into_iter().find_map(|(i, cut)| {
        let text = words[i..].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ").split_off(cut);
        let (head, rest) = text.split_at(text.find(|c: char| c.is_ascii_digit())?);
        let head = skeleton(head);
        if !["Уровень умения", "Skill Level", "Level"].iter().map(|s| skeleton(s)).any(|s| distance(&head, &s, 4) <= s.len() / 4) {
            return None;
        }
        let (level, name) = rest.split_at(rest.find([':', ';', '.', ',', ' '])?);
        let name = name.trim_start_matches(|c: char| !c.is_alphanumeric());
        let name = name.strip_prefix("Skill:").unwrap_or(name).trim();
        let level = number(level).filter(|n| *n <= 40)?;
        (name.chars().filter(|c| c.is_alphabetic()).count() >= 3).then(|| (i, level, name.to_string()))
    })
}

/// Награда-умение или камень поддержки. `right` — строка прижата к правому краю книги.
fn gem(names: &Names, words: &[&Word], right: bool) -> Option<Found> {
    let row = |i: usize, en: String, name: String| Found { en, name, count: 1, unsure: false, counted: false, x: words[i].x, y: words[i].y, h: words[i].h };
    let russian = |s: &str| s.chars().any(|c| matches!(c, 'а'..='я' | 'А'..='Я'));
    if let Some((i, level, text)) = skill_row(words) {
        let n = closest(&names.skills, &text);
        let show = n.map_or(text.as_str(), |n| &n.show);
        let name = if russian(show) { format!("Уровень умения {level}: {show}") } else { format!("Skill Level {level}: {show}") };
        return Some(row(i, n.map_or(String::new(), |n| format!("{} (Level {level})", n.en)), name));
    }
    let support = |i: usize, n: &Name| row(i, format!("{} (Support)", n.en), format!("{}: {}", if russian(&n.show) { "Поддержка" } else { "Support" }, n.show));
    let head = |w: &Word| ["Поддержка", "Support"].iter().map(|s| skeleton(s)).any(|s| distance(&skeleton(&w.text), &s, 2) <= 2);
    if let Some(i) = words.iter().position(|w| head(w)) {
        let text = normalize_roman_suffix(&words[i + 1..]);
        if let Some(n) = closest(&names.supports, &text) {
            return Some(support(i, n));
        }
    }
    // 3-рунная награда без фиксированного 20-го уровня: «Умение: Реликты Калгуура» / «Skill: Remnants of Kalguur»
    // Перед «Умение:»/«Skill:» допустимы только короткие обломки значков рун (`junk_word`), а не слова вроде «Uncut».
    let skill_head = |w: &Word| ["Умение", "Skill"].iter().map(|s| skeleton(s)).any(|s| distance(&skeleton(&w.text), &s, 1) <= 1);
    if let Some(i) = words.iter().position(|w| skill_head(w)) {
        let rest = &words[i + 1..];
        let clean_prefix = words[..i].iter().all(|w| junk_word(w));
        let has_colon = words[i].text.contains(':') || rest.first().is_some_and(|w| w.text.starts_with(':'));
        if clean_prefix && !rest.is_empty() && !rest[0].text.chars().any(|c| c.is_ascii_digit()) {
            let text = rest
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let text = text.trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
            if text.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
                let n = closest(&names.skills, text);
                if n.is_some() || has_colon {
                    let show = n.map_or(text, |n| &n.show);
                    let name = if russian(show) { format!("Умение: {show}") } else { format!("Skill: {show}") };
                    return Some(row(i, n.map_or(String::new(), |n| format!("{} (Skill)", n.en)), name));
                }
            }
        }
    }
    // начало строки закрыл чат игры: «Поддер*****Сотрясающие руны». Конец прочитан без ошибок, этого хватает
    let key = skeleton(&words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "));
    let n = names.supports.iter().filter(|n| right && n.key.len() >= 10 && key.ends_with(&n.key)).max_by_key(|n| n.key.len())?;
    Some(support(0, n))
}

/// Особые строковые награды книги: «5 шт. случайной валюты» / «5x Random Currency» / «Случайная валюта (5)».
fn special_row(words: &[&Word]) -> Option<Found> {
    if words.is_empty() {
        return None;
    }
    let joined = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    let low = joined.to_lowercase();
    let sk = ocr_skeleton(&joined);
    let is_rc = (low.contains("случайн") && low.contains("валют"))
        || (low.contains("random") && low.contains("currenc"))
        || ["случайнойвалюты", "случайнаявалюта", "randomcurrency"]
            .iter()
            .any(|cand| {
                let c = ocr_skeleton(cand);
                let letters: Vec<char> = sk.iter().copied().filter(|ch| ch.is_alphabetic()).collect();
                letters.len() >= c.len().saturating_sub(2) && ocr_distance(&letters, &c, 220) <= 220
            });
    if !is_rc {
        return None;
    }
    // Извлекаем количество: «5 шт. ...», «5x ...» или «... (5)».
    let n = words
        .iter()
        .find_map(|w| count(&w.text))
        .or_else(|| words.iter().take(2).find_map(|w| number(&w.text)));
    let ru = is_ru_text(&joined);
    Some(Found {
        en: RANDOM_CURRENCY.into(),
        name: if ru { "Случайная валюта".into() } else { "Random Currency".into() },
        count: n.unwrap_or(1),
        unsure: false,
        counted: n.is_some(),
        x: words[0].x,
        y: words[0].y,
        h: words[0].h,
    })
}

/// «(3)», «3x», «Зх», «×3», «1,250x» -> количество. Одна скобка могла не прочитаться.
fn count(s: &str) -> Option<u32> {
    if s.starts_with('(') || s.ends_with(')') {
        return number(s.trim_start_matches('(').trim_end_matches(')'));
    }
    let s = s.to_lowercase();
    let cross = |c: char| matches!(c, 'x' | 'х' | '×');
    let body = s.strip_suffix(cross).or_else(|| s.strip_prefix(cross))?;
    number(body)
}

fn number(s: &str) -> Option<u32> {
    let mut out = String::new();
    for c in s.chars() {
        out.push(match c {
            '0'..='9' => c,
            'з' | 'З' => '3',
            'э' | 'Э' => '3',
            'о' | 'О' | 'o' | 'O' => '0',
            'l' | 'i' | 'I' | '|' => '1',
            ',' | '.' | ' ' => continue,
            _ => return None,
        });
    }
    out.parse().ok().filter(|n| (1..=50000).contains(n))
}

/// Разрезать строку там, где между словами большой промежуток: это уже другая колонка или подпись.
fn segments(line: &[Word]) -> Vec<&[Word]> {
    let mut out = vec![];
    let mut from = 0;
    for i in 1..=line.len() {
        if i == line.len() || line[i].x - (line[i - 1].x + line[i - 1].w) > 1.6 * line[i].h.max(line[i - 1].h) {
            out.push(&line[from..i]);
            from = i;
        }
    }
    out
}

/// «3 x», «(1 250)», «(50 000)», «(1 25 0)», «( 1 )» несколькими словами — склеить в одно.
/// «удачи(1)» — наоборот, разрезать.
fn glue(line: &[Word]) -> Vec<Word> {
    let mut out: Vec<Word> = vec![];
    let cut = line.iter().flat_map(|w| match w.text.find('(') {
        Some(i) if i > 0 && count(&w.text[i..]).is_some() => {
            let k = w.text[..i].chars().count() as f32 / w.text.chars().count() as f32 * w.w;
            vec![Word { text: w.text[..i].into(), w: k, ..w.clone() }, Word { text: w.text[i..].into(), x: w.x + k, w: w.w - k, ..w.clone() }]
        }
        _ => vec![w.clone()],
    });
    for w in cut {
        if let Some(p) = out.last_mut() {
            let both = format!("{}{}", p.text, w.text);
            let near = w.x - (p.x + p.w) < 1.5 * w.h.max(p.h);
            let open = p.text.starts_with('(') && !p.text.ends_with(')') && !w.text.starts_with('(');
            if near && (open || count(&p.text).is_none() && count(&w.text).is_none()) && count(&both).is_some() {
                p.text = both;
                p.w = w.x + w.w - p.x;
                continue;
            }
        }
        out.push(w);
    }
    out
}

fn junk_word(w: &Word) -> bool {
    w.text.chars().filter(|c| c.is_alphanumeric()).count() <= 2
}

fn read(names: &Names, words: &[&Word]) -> Option<Found> {
    // «(З)» с буквой вместо цифры — всё ещё количество. Внутри названия оно сошло бы за опечатку и пропало;
    // а «20)» из «(Level 20)» — часть названия
    let amount = |w: &Word| {
        let (open, close) = (w.text.starts_with('('), w.text.ends_with(')'));
        junk_word(w) && (open && close || (open || close) && !w.text.chars().any(|c| c.is_ascii_digit()))
    };
    for drop in 0..=4usize {
        for head in 0..=drop {
            let tail = drop - head;
            if drop >= words.len() || head > 3 || tail > 3 {
                continue;
            }
            let (a, rest) = words.split_at(head);
            let (mid, b) = rest.split_at(rest.len() - tail);
            if mid.last().is_some_and(|w| amount(w)) {
                continue;
            }
            let side: Vec<&&Word> = a.iter().chain(b).collect();
            let n = side.iter().find_map(|w| count(&w.text));
            if !side.iter().all(|w| junk_word(w) || count(&w.text).is_some() || number(&w.text).is_some()) {
                continue;
            }
            let text = mid.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            if let Some(f) = names.find(&text) {
                let bare = side.iter().any(|w| w.text.chars().any(|c| c.is_ascii_digit()) && number(&w.text).is_some_and(|n| n > 1));
                return Some(Found { en: f.en.clone(), name: f.show.clone(), count: n.unwrap_or(1), unsure: n.is_none() && bare, counted: n.is_some(), x: words[head].x, y: words[head].y, h: words[head].h });
            }
        }
    }
    None
}

/// Все награды из прочитанных строк. `edge` — где по ширине снимка кончаются строки книги: они прижаты вправо,
/// поэтому так отличаем незнакомую награду от заголовка и значков рун.
pub fn items(names: &Names, lines: &[Vec<Word>], edge: std::ops::Range<f32>) -> Vec<Found> {
    let lines: Vec<Vec<Word>> = lines.iter().map(|l| glue(l)).collect();
    let parts: Vec<&[Word]> = lines.iter().flat_map(|l| segments(l)).filter(|p| !p.is_empty()).collect();
    let refs = |p: &[&'_ [Word]]| -> Vec<Word> { p.iter().flat_map(|x| x.iter().cloned()).collect() };
    let mut used = vec![false; parts.len()];
    let mut out: Vec<Found> = vec![];
    // «(3)» могло попасть в отдельную строку или показаться слишком далёким от названия
    let beside = |p: &[Word]| {
        let (a, b) = (&p[0], &p[p.len() - 1]);
        let near = |w: &Word| (w.y + w.h / 2.0 - a.y - a.h / 2.0).abs() < a.h * 0.5 && (0.0..a.h * 5.0).contains(&(w.x - b.x - b.w));
        lines.iter().flatten().filter(|w| w.text.contains(['(', ')']) && near(w)).find_map(|w| count(&w.text))
    };
    let at_edge = |p: &[Word]| edge.contains(&p.last().map_or(0.0, |w| w.x + w.w));
    let tier = |p: &[&Word]| {
        let start = p.iter().take(2).take_while(|w| junk_word(w)).count();
        let trimmed = &p[start..];
        if trimmed.len() < 2 {
            return None;
        }
        let n = trimmed.last().and_then(|w| count(&w.text));
        let body = &trimmed[..trimmed.len() - n.is_some() as usize];
        let name = names.tier(body)?;
        Some(Found { en: name.en.clone(), name: name.show.clone(), count: n.unwrap_or(1), unsure: false, counted: n.is_some(), x: trimmed[0].x, y: trimmed[0].y, h: trimmed[0].h })
    };
    for (i, p) in parts.iter().enumerate() {
        let words: Vec<&Word> = p.iter().collect();
        // умение с нечитаемым названием тоже остаётся в списке, но без цены
        if let Some(mut f) = read(names, &words).or_else(|| gem(names, &words, at_edge(p))).or_else(|| special_row(&words)).or_else(|| tier(&words)) {
            used[i] = true;
            if let (false, Some(n)) = (f.counted, beside(p)) {
                (f.count, f.counted, f.unsure) = (n, true, false);
            }
            out.push(f);
        }
    }
    // длинное название могло перенестись на вторую строку
    for i in 0..parts.len() {
        if used[i] {
            continue;
        }
        let a = &parts[i][0];
        let below = (0..parts.len()).filter(|&j| j != i && !used[j]).find(|&j| {
            let b = &parts[j][0];
            let gap = b.y - (a.y + a.h);
            let (al, ar) = (a.x, parts[i].last().map_or(0.0, |w| w.x + w.w));
            let (bl, br) = (b.x, parts[j].last().map_or(0.0, |w| w.x + w.w));
            gap > -0.3 * a.h && gap < 0.9 * a.h && ar.min(br) > al.max(bl)
        });
        if let Some(j) = below {
            let both = refs(&[parts[i], parts[j]]);
            if let Some(f) = read(names, &both.iter().collect::<Vec<_>>()) {
                used[i] = true;
                used[j] = true;
                out.push(f);
            }
        }
    }
    // остальные строки книги показать без цены, чтобы было видно: их прочитали, но биржа такого не знает
    for (i, p) in parts.iter().enumerate() {
        // обломки рамки по краям строки не нужны
        let word = |w: &Word| w.text.chars().filter(|c| c.is_alphabetic()).count() >= 2 || count(&w.text).is_some();
        let from = p.iter().position(word).unwrap_or(0);
        let to = p.iter().rposition(word).map_or(p.len(), |i| i + 1);
        let text = p[from..to].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        if !used[i] && at_edge(p) && text.chars().filter(|c| c.is_alphabetic()).count() >= 6 && !unknown(&p[from..to], &text) {
            out.push(Found { en: String::new(), name: text, count: 1, unsure: false, counted: false, x: p[from].x, y: p[from].y, h: p[from].h });
        }
    }
    out.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)).then(a.x.total_cmp(&b.x)));
    out
}

/// Часть снимка по высоте, где лежат светлые строки книги: страница под ними темнее.
fn paper(g: &Gray) -> Option<std::ops::Range<usize>> {
    let (a, b) = (g.w * 60 / 100, g.w * 97 / 100);
    let light = |y: usize| g.px[y * g.w + a..y * g.w + b].iter().filter(|p| **p >= 240).count() * 10 >= (b - a) * 4;
    // тонкие светлые линии бывают и в рисунке переплёта
    let thick = (g.h / 60).max(4);
    let (mut run, mut out) = (0, None::<std::ops::Range<usize>>);
    for y in 0..g.h {
        run = if light(y) { run + 1 } else { 0 };
        if run >= thick {
            out = Some(out.map_or(y + 1 - run, |r| r.start)..y + 1);
        }
    }
    out
}

/// Награды со снимка книги. `edge` — правый край строк в долях ширины, `again` читает кусок снимка ещё раз.
/// Второй раз читаются только строки, где с первого не всё ясно.
pub fn page(names: &Names, market: &Market, g: &Gray, edge: std::ops::Range<f32>, lines: &[Vec<Word>], again: impl Fn(&Gray) -> Vec<Vec<Word>>, log: impl Fn(String)) -> Vec<Found> {
    let w = g.w as f32;
    let border = edge.start * w..edge.end * w;
    let text = |l: &[Vec<Word>]| l.iter().flatten().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    let clear = |f: &[Found]| f.iter().filter(|x| x.clear()).count();
    // строки книги прижаты к правому краю; если таких нет, это не книга
    let book = |l: &[Vec<Word>]| {
        let f = items(names, l, border.clone());
        if l.iter().any(|l| l.last().is_some_and(|w| border.contains(&(w.x + w.w)))) && clear(&f) > 0 { f } else { vec![] }
    };
    let mut f = book(lines);
    // Почти пустую книгу Windows целиком не читает: рисунки на странице мешают найти в ней одну-две строки.
    // Те же строки, вырезанные из страницы, читаются.
    if let (true, Some(rows)) = (clear(&f) < 4, paper(g)) {
        let (x0, tall) = ((w * 0.27) as usize, rows.len());
        let one: Vec<u8> = rows.clone().flat_map(|y| &g.px[y * g.w + x0..(y + 1) * g.w]).copied().collect();
        // три копии подряд: в какой-то из них буквы прочтутся верно
        let mut l = again(&Gray { w: g.w - x0, h: tall * 3, px: one.repeat(3) });
        log(format!("в книге мало строк, читаю только их: {}", text(&l)));
        l.iter_mut().flatten().for_each(|w| (w.x, w.y) = (w.x + x0 as f32, w.y + rows.start as f32));
        let copy = |f: &Found| ((f.y + f.h / 2.0 - rows.start as f32) / tall as f32) as usize;
        let all = book(&l);
        let best = (0..3).map(|n| all.iter().filter(|f| copy(f) == n).map(|f| Found { y: f.y - (n * tall) as f32, ..f.clone() }).collect::<Vec<_>>()).max_by_key(|f| clear(f));
        f = best.filter(|b| clear(b) > clear(&f)).unwrap_or(f);
    }
    if f.is_empty() {
        return f;
    }
    let mut more = missed(&f, (g.w, g.h));
    let known: Vec<f32> = f.iter().filter(|x| !x.vague()).map(|x| x.y + x.h / 2.0).collect();
    for x in f.iter_mut().filter(|x| x.vague()).take(5).chain(more.iter_mut()) {
        // начало строки может закрывать чат игры, тогда хватит и её правой трети
        for from in [x.x, w * 0.66] {
            let part = Found { x: from.max(x.x), ..x.clone() };
            let l = again(&zoom(g, &part, border.end));
            log(format!("строка не прочитана: «{}», второй раз: {}", x.name, text(&l)));
            // zoom увеличивает вдвое и добавляет поля
            let at = |v: f32| (v - part.x + x.h * 0.35) * 2.0 + 40.0;
            // в кусок мог попасть край соседней строки, она в списке уже есть
            let own = |n: &Found| {
                let y = (n.y + n.h / 2.0 - 40.0) / 2.0 + x.y - x.h * 0.35;
                known.iter().all(|k| (k - y).abs() > x.h * 0.7)
            };
            if let Some(n) = items(names, &l, at(border.start)..at(border.end)).into_iter().find(|n| !n.en.is_empty() && own(n)) {
                x.retake(n);
                break;
            }
        }
    }
    more.retain(|x| !x.en.is_empty());
    f.extend(more);
    f.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)));
    // у товара пропало «(3)»
    for x in f.iter_mut().filter(|x| x.lost(market)) {
        let l = again(&zoom(g, x, border.end));
        log(format!("количество не прочитано: {}, второй раз: {}", x.name, text(&l)));
        if let Some(n) = items(names, &l, 0.0..0.0).into_iter().find(|n| n.en == x.en && n.counted) {
            (x.count, x.counted, x.unsure) = (n.count, true, false);
        }
    }
    f
}

/// Строгое нечёткое узнавание «Неизвестно» / «Unknown» (без эвристики `words.len() == 1` — для подсчёта `active_strips`).
fn is_unknown_text(text: &str) -> bool {
    let key = skeleton(text);
    !key.is_empty() && ["Неизвестно", "Unknown"].iter().map(|s| skeleton(s)).any(|s| distance(&key, &s, s.len() / 2) <= s.len() / 2)
}

/// Строка «Неизвестно»: награда ещё не открыта. Она написана рукописным шрифтом и читается с ошибками
/// («НечСесжно»), поэтому узнаём её по виду: количества «(1)» нет, а слово одно или похоже на «Неизвестно».
fn unknown(words: &[Word], text: &str) -> bool {
    if words.iter().any(|w| count(&w.text).is_some()) || general(text) {
        return false;
    }
    words.len() == 1 || is_unknown_text(text)
}

/// Общая награда без имени: «Уникальный шлем».
fn general(s: &str) -> bool {
    let s = s.to_lowercase();
    ["уникальн", "редк", "unique", "rare"].iter().any(|w| s.contains(w))
}

/// Книгу прокрутили и прочитали ещё раз: общие строки остаются на месте, новые встают до или после них, как в книге.
/// Если открыта уже другая книга, прежние строки в список не попадают. `bar` — у книги видна полоса прокрутки.
pub fn merge(old: Vec<Found>, new: Vec<Found>, bar: bool) -> Vec<Found> {
    if old.is_empty() || new.is_empty() {
        return new;
    }
    // длина самой длинной общей последовательности для хвостов обоих списков
    let mut dp = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            dp[i][j] = if old[i].same(&new[j]) { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
        }
    }

    // Извлекаем явный список якорей LCS с симметричным тай-брейком на первом якоре
    // (правейший матч в `old` при скролле вниз и правейший матч в `new` при скролле вверх).
    let (mut i, mut j) = (0, 0);
    let mut anchors: Vec<(usize, usize)> = vec![];
    while i < old.len() && j < new.len() {
        if anchors.is_empty() && j == 0 && dp[i + 1][j] == dp[i][j] {
            i += 1;
        } else if anchors.is_empty() && i == 0 && dp[i][j + 1] == dp[i][j] {
            j += 1;
        } else if old[i].same(&new[j]) {
            anchors.push((i, j));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let common = anchors.len();
    if common == 0 {
        return new;
    }

    let mut out = Vec::with_capacity(old.len() + new.len());
    let mut skip = 0usize;
    let mut replaced_vague = 0usize;

    // 1. Префикс до первого якоря.
    let (a0_o, a0_n) = anchors[0];
    let (po, pn) = (&old[..a0_o], &new[..a0_n]);
    if common >= 2 && (1..=2).contains(&po.len()) && pn.len() >= po.len() && po.iter().all(Found::vague) && pn[pn.len() - po.len()..].iter().all(|f| !f.vague()) {
        out.extend_from_slice(pn);
        replaced_vague += po.len();
    } else if common >= 2 && (1..=2).contains(&pn.len()) && po.len() >= pn.len() && pn.iter().all(Found::vague) && po[po.len() - pn.len()..].iter().all(|f| !f.vague()) {
        out.extend_from_slice(po);
        replaced_vague += pn.len();
    } else {
        skip += po.len().min(pn.len());
        out.extend_from_slice(po);
        out.extend_from_slice(pn);
    }

    // 2. Якоря и межъякорные интервалы.
    for w in 0..anchors.len() {
        let (oi, nj) = anchors[w];
        let chosen = if new[nj].rank() > old[oi].rank() { &new[nj] } else { &old[oi] };
        out.push(chosen.clone());

        if w + 1 < anchors.len() {
            let (oi2, nj2) = anchors[w + 1];
            let (go, gn) = (&old[oi + 1..oi2], &new[nj + 1..nj2]);
            if go.len() == 1 && gn.len() == 1 && (go[0].vague() ^ gn[0].vague()) {
                out.push(if go[0].vague() { gn[0].clone() } else { go[0].clone() });
                replaced_vague += 1;
            } else {
                skip += go.len().max(gn.len());
                out.extend_from_slice(go);
                out.extend_from_slice(gn);
            }
        }
    }

    // 3. Суффикс после последнего якоря (включая 1–2 нижние строки под чатом).
    let (al_o, al_n) = *anchors.last().unwrap();
    let (so, sn) = (&old[al_o + 1..], &new[al_n + 1..]);
    if common >= 2 && (1..=2).contains(&so.len()) && sn.len() >= so.len() && so.iter().all(Found::vague) && sn[..so.len()].iter().all(|f| !f.vague()) {
        out.extend_from_slice(sn);
        replaced_vague += so.len();
    } else if common >= 2 && (1..=2).contains(&sn.len()) && so.len() >= sn.len() && sn.iter().all(Found::vague) && so[..sn.len()].iter().all(|f| !f.vague()) {
        out.extend_from_slice(so);
        replaced_vague += sn.len();
    } else {
        skip += so.len().min(sn.len());
        out.extend_from_slice(so);
        out.extend_from_slice(sn);
    }

    // Без полосы прокрутки книга не скроллится: возвращаем `new`, кроме строгого уточнения на тех же индексах.
    if !bar {
        let same_book_refine = old.len() == new.len()
            && skip == 0
            && common >= 2
            && common + replaced_vague == new.len()
            && anchors.iter().all(|&(oi, nj)| oi == nj);
        return if same_book_refine { out } else { new };
    }

    // Одна общая строка допустима только при нулевом skip и нулевом отбросе vague.
    let few = common < if skip == 0 && replaced_vague == 0 { 1 } else { 2 };
    if few || skip * 3 > common {
        return new;
    }
    out
}

/// Поиск полосы прокрутки в заданном горизонтальном коридоре `[x_lo..=x_hi]` (в пикселях полного снимка игры).
fn bar_in_range(px: &[u8], w: usize, h: usize, x_lo: f32, x_hi: f32) -> bool {
    if w < 64 || h < 120 || px.len() < w * h * 4 {
        return false;
    }
    let hf = h as f32;
    let w_half = (0.0020 * hf).floor().max(1.0) as usize;
    let b0 = (0.0033 * hf).round().max((w_half + 1) as f32) as usize;
    let b1 = (0.0052 * hf).round().max((b0 + 1) as f32) as usize;
    let cx_min = (x_lo.floor().max(0.0) as usize).max(b1);
    let cx_max = (x_hi.ceil().max(0.0) as usize).min(w.saturating_sub(b1 + 1));
    if cx_min > cx_max {
        return false;
    }

    let y0 = (0.12 * hf) as usize;
    let y1 = ((0.66 * hf) as usize).min(h);
    let max_chat_gap = (0.045 * hf).round().max(4.0) as usize;
    let run_need = (0.04 * hf).round().max(6.0) as usize;
    let split_run_need = (0.03 * hf).round().max(5.0) as usize;
    let split_total_need = (0.045 * hf).round().max(8.0) as usize;

    let lum_at = |x: usize, y: usize| -> i32 {
        let i = (y * w + x) * 4;
        px[i].max(px[i + 1]).max(px[i + 2]) as i32
    };

    for cx in cx_min..=cx_max {
        let (mut best_run, mut cur_run, mut total, mut chat_gap) = (0usize, 0usize, 0usize, 0usize);
        let mut last_thumb_mid: Option<i32> = None;

        for y in y0..y1 {
            let (mut lo, mut hi) = (255i32, 0i32);
            for x in (cx - w_half)..=(cx + w_half) {
                let v = lum_at(x, y);
                lo = lo.min(v);
                hi = hi.max(v);
            }
            let mid = (lo + hi) / 2;
            let side_l = ((cx - b1)..=(cx - b0)).map(|x| lum_at(x, y)).max().unwrap_or(0);
            let side_r = ((cx + b0)..=(cx + b1)).map(|x| lum_at(x, y)).max().unwrap_or(0);
            let bevel_delta = if hi < 55 { 18 } else { 25 };
            let smooth = last_thumb_mid.is_none_or(|pm| (mid - pm).abs() <= 10);
            let ok = (hi - lo <= 12) && (side_l > hi + bevel_delta) && (side_r > hi + bevel_delta) && smooth;

            if ok {
                last_thumb_mid = Some(mid);
                cur_run += 1;
                total += 1;
                chat_gap = 0;
                best_run = best_run.max(cur_run);
            } else {
                // Мостик разрешён только на строках с реальными признаками чата поверх ползунка.
                let mut has_chat = false;
                for x in (cx - b1)..=(cx + b1) {
                    let i = (y * w + x) * 4;
                    let (b, g, r) = (px[i], px[i + 1], px[i + 2]);
                    let mx = r.max(g).max(b);
                    let mn = r.min(g).min(b);
                    if mn >= 180 || mx - mn >= 55 || mx < 45 {
                        has_chat = true;
                        break;
                    }
                }
                if has_chat && cur_run > 0 && chat_gap < max_chat_gap {
                    chat_gap += 1;
                } else {
                    cur_run = 0;
                    chat_gap = 0;
                    last_thumb_mid = None;
                }
            }
        }
        if best_run >= run_need || (best_run >= split_run_need && total >= split_total_need) {
            return true;
        }
    }
    false
}

/// Видна ли справа от строк книги полоса прокрутки. `px` — снимок игры в BGRA.
/// Ползунок — ровная тёмная полоска со светлыми краями, а на её месте в короткой книге пёстрый рисунок переплёта.
pub fn bar(px: &[u8], w: usize, h: usize) -> bool {
    let hf = h as f32;
    bar_in_range(px, w, h, 0.510 * hf, 0.528 * hf)
}

/// Поиск полосы прокрутки относительно фактического правого края карточек `card_right_game_x` (в пикселях окна игры).
pub fn bar_near(px: &[u8], w: usize, h: usize, card_right_game_x: usize) -> bool {
    let hf = h as f32;
    let base = card_right_game_x as f32;
    bar_in_range(px, w, h, base + 0.010 * hf, base + 0.025 * hf)
}

/// Места, где строка книги должна быть, а прочитать её не вышло: строки стоят с одинаковым шагом.
/// `size` — размер снимка книги.
pub fn missed(found: &[Found], size: (usize, usize)) -> Vec<Found> {
    let mid: Vec<f32> = found.iter().map(|f| f.y + f.h / 2.0).collect();
    let tall = found.iter().map(|f| f.h).fold(0.0, f32::max);
    let step = mid.windows(2).map(|m| m[1] - m[0]).filter(|d| *d > tall * 1.2).fold(f32::MAX, f32::min);
    let (Some(last), true) = (mid.last(), step < size.1 as f32 * 0.12) else { return vec![] };
    let after = (1..).map(|n| last + step * n as f32).take_while(|y| *y < size.1 as f32 * 0.95);
    let inside = mid.windows(2).filter(|m| m[1] - m[0] > step * 1.6).map(|m| m[0] + step);
    let blank = |y: f32| Found { en: String::new(), name: String::new(), count: 1, unsure: false, counted: false, x: size.0 as f32 * 0.3, y: y - tall / 2.0, h: tall };
    inside.chain(after).take(3).map(blank).collect()
}

/// Книга пишет количество у каждого товара, даже «(1)». Если у остальных строк оно есть, а тут пропало,
/// значит его не разобрали: цену за одну штуку нельзя выдавать за цену строки.
pub fn doubt(found: &mut [Found], market: &Market) {
    if found.iter().any(|f| f.counted) {
        found.iter_mut().filter(|f| f.lost(market)).for_each(|f| f.unsure = true);
    }
}

/// Строка книги крупнее и с белыми полями: короткое «(3)» с первого раза читается не всегда.
pub fn zoom(g: &Gray, f: &Found, right: f32) -> Gray {
    let pad = (f.h * 0.35) as usize;
    let (x0, y0) = ((f.x as usize).saturating_sub(pad), (f.y as usize).saturating_sub(pad));
    let (x1, y1) = ((right as usize).min(g.w).max(x0 + 1), ((f.y + f.h) as usize + pad).min(g.h).max(y0 + 1));
    let (w, h, edge) = ((x1 - x0) * 2, (y1 - y0) * 2, 40);
    let mut out = Gray { w: w + edge * 2, h: h + edge * 2, px: vec![255; (w + edge * 2) * (h + edge * 2)] };
    let at = |x: usize, y: usize| g.px[(y0 + y).min(y1 - 1).min(g.h - 1) * g.w + (x0 + x).min(x1 - 1).min(g.w - 1)] as u32;
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x / 2, y / 2);
            let sum = at(u, v) + at(u + x % 2, v) + at(u, v + y % 2) + at(u + x % 2, v + y % 2);
            out.px[(y + edge) * out.w + x + edge] = (sum / 4) as u8;
        }
    }
    out
}

impl Found {
    /// Место на распознанной картинке перевести в пиксели экрана.
    pub fn stretch(&mut self, k: f32) {
        (self.x, self.y, self.h) = (self.x * k, self.y * k, self.h * k);
    }

    /// Строка прочитана верно: предмет из базы или понятная общая награда. По этому выбирается язык.
    pub fn clear(&self) -> bool {
        !self.en.is_empty() || general(&self.name)
    }

    /// У товара с биржи не нашлось количества.
    pub fn lost(&self, market: &Market) -> bool {
        !self.counted && market.get(&self.en).is_some()
    }

    /// Строка книги есть, а что в ней, не ясно: стоит прочитать ещё раз.
    /// Структурированные заголовки умений («Уровень умения N: …», «Умение: …») не считаются `vague()`.
    pub fn vague(&self) -> bool {
        self.en.is_empty()
            && !general(&self.name)
            && !self.name.starts_with("Уровень умения ")
            && !self.name.starts_with("Skill Level ")
            && !self.name.starts_with("Умение: ")
            && !self.name.starts_with("Skill: ")
    }

    /// Приоритет качества количества при слиянии двух прочтений одной строки.
    fn rank(&self) -> (bool, bool, bool) {
        (self.counted && !self.unsure, self.counted, !self.unsure)
    }

    /// Взять прочитанное со второго раза, место оставить прежним.
    pub fn retake(&mut self, o: Found) {
        *self = Found { x: self.x, y: self.y, h: self.h, ..o };
    }

    fn same(&self, o: &Found) -> bool {
        self.en == o.en && (self.count == o.count || self.unsure || o.unsure) && (!self.en.is_empty() || skeleton(&self.name) == skeleton(&o.name))
    }
}

/// Цены строк в том же порядке, что в книге. `quote` — цена по лотам: у умений и уникальных вещей биржи нет.
pub fn price(market: &Market, found: &[Found], quote: impl Fn(&str) -> Option<Quote>) -> Vec<Priced> {
    let one = |f: &Found| {
        let ru = is_ru_text(&f.name);

        // 1. «Умение: <Название>» без фикс. уровня: диапазон от обычного уровня `(Skill)` до 20-го `(Level 20)`.
        if let Some(base) = f.en.strip_suffix(" (Skill)") {
            let q_low = quote(&f.en);
            let q_hi = quote(&format!("{base} (Level 20)"));
            let low = q_low.as_ref().map(|q| q.low).filter(|p| *p > 0.0);
            let hi = q_hi.as_ref().map(|q| q.low).filter(|p| *p > 0.0);
            let high = hi.map(|h| h.max(low.unwrap_or(0.0)));
            return Priced {
                found: f.clone(),
                each: low,
                high,
                note: Some(if ru { "ур. 1–20" } else { "lvl 1–20" }.into()),
                thin: false,
                lots: low.is_some() || hi.is_some(),
                unsold: q_low.is_some() && low.is_none() && q_hi.is_some() && hi.is_none(),
                special: false,
                need_low: q_low.is_none(),
                need_high: q_hi.is_none(),
            };
        }

        // 2. «N шт. случайной валюты»: живой диапазон от базовых сфер биржи до Божественной сферы.
        if f.en == RANDOM_CURRENCY {
            const FLOOR_ORBS: [&str; 7] = [
                "Orb of Transmutation",
                "Orb of Augmentation",
                "Orb of Alchemy",
                "Regal Orb",
                "Vaal Orb",
                "Chaos Orb",
                "Exalted Orb",
            ];
            let lo = FLOOR_ORBS.iter().filter_map(|n| market.get(n)).reduce(f32::min);
            let hi = market.get("Divine Orb").or_else(|| market.get("Exalted Orb")).map(|h| h.max(lo.unwrap_or(0.0)));
            return Priced {
                found: f.clone(),
                each: lo,
                high: hi,
                note: Some(if ru { "случайная валюта (до div)" } else { "random currency (up to div)" }.into()),
                thin: false,
                lots: false,
                unsold: false,
                special: false,
                need_low: false,
                need_high: false,
            };
        }

        // 3. Неогранённый камень без указанного уровня: диапазон уровней с текущей биржи `Market`.
        if matches!(f.en.as_str(), "Uncut Skill Gem" | "Uncut Spirit Gem" | "Uncut Support Gem") {
            let max_lvl = if f.en == "Uncut Support Gem" { 5u32 } else { 20 };
            let mut min_lvl = u32::MAX;
            let mut hi_lvl = 0u32;
            let mut lo = f32::INFINITY;
            let mut hi = 0.0f32;
            for lvl in 1..=max_lvl {
                if let Some(ex) = market.get(&format!("{} (Level {lvl})", f.en)) {
                    min_lvl = min_lvl.min(lvl);
                    hi_lvl = hi_lvl.max(lvl);
                    lo = lo.min(ex);
                    hi = hi.max(ex);
                }
            }
            if hi > 0.0 && min_lvl <= hi_lvl {
                return Priced {
                    found: f.clone(),
                    each: Some(lo),
                    high: (hi > lo * 1.05).then_some(hi),
                    note: Some(if ru { format!("ур. {min_lvl}–{hi_lvl}") } else { format!("lvl {min_lvl}–{hi_lvl}") }),
                    thin: false,
                    lots: false,
                    unsold: false,
                    special: false,
                    need_low: false,
                    need_high: false,
                };
            }
        }

        // 4. Особые квестовые/босс-награды (Дар Олроту, Ключ к Бухте Криллсона и др.).
        if is_special_reward(&f.en) {
            return Priced {
                found: f.clone(),
                each: None,
                high: None,
                note: Some(if ru { "особая награда" } else { "special reward" }.into()),
                thin: false,
                lots: false,
                unsold: false,
                special: true,
                need_low: false,
                need_high: false,
            };
        }

        // 5. Обычный предмет биржи, фиксированное умение `(Level N)`, поддержка `(Support)` или уник.
        let each = market.get(&f.en);
        let q = if each.is_none() { quote(&f.en) } else { None };
        let sold = q.as_ref().map(|q| q.low).filter(|p| *p > 0.0);
        Priced {
            found: f.clone(),
            each: each.or(sold),
            high: None,
            note: None,
            thin: market.thin(&f.en),
            lots: sold.is_some(),
            unsold: f.en == PILE[0] || q.is_some() && sold.is_none(),
            special: false,
            need_low: false,
            need_high: false,
        }
    };
    found.iter().map(one).collect()
}

/// Самая выгодная гарантированная строка (случайная валюта не перебивает гарантированный лут).
pub fn best(list: &[Priced]) -> Option<usize> {
    (0..list.len())
        .filter(|&i| list[i].each.is_some() && list[i].found.en != RANDOM_CURRENCY)
        .max_by(|&a, &b| list[a].total().unwrap_or(0.0).total_cmp(&list[b].total().unwrap_or(0.0)).then(b.cmp(&a)))
}
