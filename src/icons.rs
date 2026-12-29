//! Награды ритуала: окно «Дары» показывает одни значки, поэтому вещи узнаём по рисунку.
//! Здесь только разбор снимка; сам снимок делает `win/ocr.rs`. Образцы лежат в data/ritual.bin,
//! их собирает tools/build_icons.py.
//!
//! Когда дани не хватает, игра рисует значки серыми, поэтому рисунок сравнивается по яркости, а цвет
//! помогает только там, где он есть. Похожие значки не угадываем: показываем все подходящие названия.

static PACKED: &[u8] = include_bytes!("../data/ritual.bin");

pub const COLS: usize = 12;
pub const ROWS: usize = 10;
/// Окно «Купить / продать» торговца (Безымянный прорицатель): 12×11 клеток.
pub const VENDOR_ROWS: usize = 11;
/// Сторона клетки и верх сетки в долях высоты окна игры.
pub(crate) const PITCH: f32 = 0.048_813;
const TOP: f32 = 0.246_8;
const VENDOR_PITCH: f32 = 0.048_611;
const VENDOR_TOP: f32 = 0.255_25;

/// Тип окна с сеткой вещей.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Окно «Дары» ритуала (12×10).
    Ritual,
    /// Окно «Купить / продать» торговца униками (12×11).
    Vendor,
}

impl Kind {
    pub fn rows(self) -> usize {
        match self {
            Kind::Ritual => ROWS,
            Kind::Vendor => VENDOR_ROWS,
        }
    }

    fn geom(self) -> (f32, f32, usize) {
        match self {
            Kind::Ritual => (PITCH, TOP, ROWS),
            Kind::Vendor => (VENDOR_PITCH, VENDOR_TOP, VENDOR_ROWS),
        }
    }
}
/// Насколько верх сетки может отличаться от расчётного, в клетках. Больше нельзя: сетка тайника
/// такая же, но сдвинута на две трети клетки.
const DRIFT: f32 = 0.15;
/// Слабее этого сходства вещь считается незнакомой.
const SURE: f32 = 0.68;
/// Насколько второй значок должен быть хуже первого, чтобы первый считался единственным.
const NEAR: f32 = 0.07;
/// Больше стольких одинаковых названий — это уже не ответ.
const MANY: usize = 6;
/// Предзнаменования почти на одно лицо: к лучшему добавляем те, что похожи на него сами по себе.
const TWIN: f32 = 0.84;
/// Во сколько раз второй из таких близнецов должен расходиться со снимком сильнее первого.
const CLEAR: f32 = 1.25;
/// То же для товаров биржи: у сущностей и рун отличается только маленький знак посередине.
const CLEAR_GOODS: f32 = 1.6;
/// Гнездо для рун рисуется поверх вещи: радиус круга в клетках.
const SOCKET: f32 = 0.42;
/// На отложенных наградах игра рисует серебряную рамку и круглый знак в правом нижнем углу.
/// Толщина рамки, место знака от угла и его радиус, в клетках.
const FRAME: f32 = 0.12;
const BADGE: (f32, f32) = (0.22, 0.2);
const BADGE_R: f32 = 0.19;
/// Оттенок слабее этого — значок серый.
pub(crate) const GREY: f32 = 0.2;

/// Товары биржи, кроме предзнаменований, узнаём строже: их сотни, и кусок незнакомой большой вещи
/// легко принять за один из них.
const SURE_GOODS: f32 = 0.8;
/// Товар рядом с незнакомой вещью должен быть похож ещё сильнее.
const SURE_ALONE: f32 = 0.9;
/// По одной верхней части узнаём строже.
const SURE_TOP: f32 = 0.8;
/// Доля высоты значка, которую не закрывает чужая цена.
const PLATE: f32 = 0.62;

#[cfg_attr(test, derive(Clone))]
pub(crate) struct Icon {
    pub(crate) en: String,
    pub(crate) w: usize,
    pub(crate) h: usize,
    /// Точек на клетку: у мелких вещей больше.
    pub(crate) n: usize,
    /// Товар биржи: не уникальная вещь и не предзнаменование.
    pub(crate) goods: bool,
    /// Яркость и непрозрачность, 0..1.
    pub(crate) lum: Vec<f32>,
    pub(crate) mask: Vec<f32>,
    /// Оттенок: насколько красный, зелёный и синий отличаются от яркости.
    pub(crate) tint: [f32; 3],
    /// Цвет каждой точки (красный и синий минус яркость), только у вещей в одну клетку:
    /// предзнаменования различаются искрами.
    pub(crate) hue: Vec<[f32; 2]>,
}

pub struct Icons {
    list: Vec<Icon>,
}

/// Снимок, BGRA подряд.
pub struct Frame<'a> {
    pub w: usize,
    pub h: usize,
    pub px: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub x: f32,
    pub y: f32,
    pub cell: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub col: usize,
    pub row: usize,
    /// Сколько клеток занимает.
    pub w: usize,
    pub h: usize,
    /// Английские названия. Несколько — значки неотличимы; пусто — вещь незнакома.
    pub names: Vec<String>,
}

impl Seen {
    /// Все клетки незнакомой вещи: «A1» или «A1–B3».
    pub fn span(&self) -> String {
        let end = Seen { col: self.col + self.w - 1, row: self.row + self.h - 1, w: 1, h: 1, names: vec![] };
        if self.w * self.h > 1 { format!("{}–{}", self.place(), end.place()) } else { self.place() }
    }

    /// Место в сетке: столбец буквой, строка числом.
    pub fn place(&self) -> String {
        format!("{}{}", (b'A' + self.col as u8) as char, self.row + 1)
    }
}

/// Суммы по прямоугольникам: среднее любой области за четыре обращения.
pub(crate) struct Sums {
    w: usize,
    v: Vec<u32>,
}

impl Sums {
    pub(crate) fn new(f: &Frame) -> Sums {
        let w = f.w + 1;
        let mut v = vec![0u32; w * (f.h + 1)];
        for y in 0..f.h {
            let mut row = 0u32;
            for x in 0..f.w {
                row = row.wrapping_add(light(&f.px[(y * f.w + x) * 4..][..4]));
                // на очень больших экранах сумма переполняется, но разности остаются верными
                v[(y + 1) * w + x + 1] = v[y * w + x + 1].wrapping_add(row);
            }
        }
        Sums { w, v }
    }

    /// Среднее по прямоугольнику с дробными краями, края округляются до пикселя.
    fn mean(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        let h = self.v.len() / self.w - 1;
        let fit = |v: f32, max: usize| (v.round().max(0.0) as usize).min(max);
        let (a, b) = (fit(x0, self.w - 2), fit(y0, h - 1));
        let (c, d) = (fit(x1, self.w - 1).max(a + 1), fit(y1, h).max(b + 1));
        let at = |x: usize, y: usize| self.v[y * self.w + x];
        at(c, d).wrapping_add(at(a, b)).wrapping_sub(at(a, d)).wrapping_sub(at(c, b)) as f32 / ((c - a) * (d - b)) as f32
    }

    /// То же, но дробные края учитываются точно: для мелких значков пиксель уже много значит.
    fn exact(&self, x0: f32, y0: f32, side: f32) -> f32 {
        let h = self.v.len() / self.w - 1;
        let origin = ((x0.max(0.0) as usize).min(self.w - 1), (y0.max(0.0) as usize).min(h));
        let at = |i: usize, j: usize| self.v[j * self.w + i];
        // сумма от угла рядом с областью: числа небольшие, и точности f32 хватает
        let near = |i: usize, j: usize| at(i, j).wrapping_add(at(origin.0, origin.1)).wrapping_sub(at(origin.0, j)).wrapping_sub(at(i, origin.1)) as f32;
        let sum = |x: f32, y: f32| {
            let (x, y) = (x.clamp(origin.0 as f32, self.w as f32 - 1.0), y.clamp(origin.1 as f32, h as f32));
            let (i, j) = ((x as usize).min(self.w - 2), (y as usize).min(h - 1));
            let (u, w) = (x - i as f32, y - j as f32);
            // угол может оказаться на самом краю снимка, тогда области справа от него нет
            if i < origin.0 || j < origin.1 {
                return 0.0;
            }
            (near(i, j) * (1.0 - u) + near(i + 1, j) * u) * (1.0 - w) + (near(i, j + 1) * (1.0 - u) + near(i + 1, j + 1) * u) * w
        };
        let (x1, y1) = (x0 + side, y0 + side);
        (sum(x1, y1) + sum(x0, y0) - sum(x0, y1) - sum(x1, y0)) / (side * side)
    }

    /// Быстрая батчевая выборка сетки `gw × gh` ячеек со стороной `step` начиная от `(x0, y0)`.
    /// Вычисляет узлы `(gw + 1) × (gh + 1)` ровно один раз (в ~4× быстрее попиксельного `exact`).
    pub(crate) fn sample_grid(&self, x0: f32, y0: f32, step: f32, gw: usize, gh: usize, out: &mut Vec<f32>) {
        out.clear();
        out.reserve(gw * gh);
        if gw == 0 || gh == 0 || step <= 1e-4 {
            out.resize(gw * gh, 0.0);
            return;
        }
        let h = self.v.len() / self.w - 1;
        let ox = (x0.max(0.0) as usize).min(self.w - 1);
        let oy = (y0.max(0.0) as usize).min(h);
        let max_x = self.w as f32 - 1.0;
        let max_y = h as f32;
        let origin_val = self.v[oy * self.w + ox];
        let mut xs = Vec::with_capacity(gw + 1);
        for ix in 0..=gw {
            let x = (x0 + ix as f32 * step).clamp(ox as f32, max_x);
            let i = (x as usize).min(self.w - 2);
            let u = x - i as f32;
            xs.push((i, u));
        }
        let mut ys = Vec::with_capacity(gh + 1);
        for iy in 0..=gh {
            let y = (y0 + iy as f32 * step).clamp(oy as f32, max_y);
            let j = (y as usize).min(h - 1);
            let w = y - j as f32;
            ys.push((j, w));
        }
        let nw = gw + 1;
        let mut nodes = vec![0.0f32; nw * (gh + 1)];
        for (iy, &(j, w)) in ys.iter().enumerate() {
            if j < oy {
                continue;
            }
            let row0 = j * self.w;
            let row1 = (j + 1) * self.w;
            let a0 = self.v[row0 + ox];
            let a1 = self.v[row1 + ox];
            for (ix, &(i, u)) in xs.iter().enumerate() {
                if i < ox {
                    continue;
                }
                let b0 = self.v[oy * self.w + i];
                let b1 = self.v[oy * self.w + i + 1];
                let n00 = self.v[row0 + i].wrapping_add(origin_val).wrapping_sub(a0).wrapping_sub(b0) as f32;
                let n10 = self.v[row0 + i + 1].wrapping_add(origin_val).wrapping_sub(a0).wrapping_sub(b1) as f32;
                let n01 = self.v[row1 + i].wrapping_add(origin_val).wrapping_sub(a1).wrapping_sub(b0) as f32;
                let n11 = self.v[row1 + i + 1].wrapping_add(origin_val).wrapping_sub(a1).wrapping_sub(b1) as f32;
                nodes[iy * nw + ix] = (n00 * (1.0 - u) + n10 * u) * (1.0 - w) + (n01 * (1.0 - u) + n11 * u) * w;
            }
        }
        let inv = 1.0 / (step * step);
        for iy in 0..gh {
            let r0 = iy * nw;
            let r1 = (iy + 1) * nw;
            for ix in 0..gw {
                out.push((nodes[r1 + ix + 1] + nodes[r0 + ix] - nodes[r0 + ix + 1] - nodes[r1 + ix]) * inv);
            }
        }
    }
}

fn light(p: &[u8]) -> u32 {
    (11 * p[0] as u32 + 59 * p[1] as u32 + 30 * p[2] as u32 + 50) / 100
}

/// Найти сетку даров или торговца. Высота окна задаёт размер клетки, а по ширине место зависит от открытых панелей,
/// поэтому ищем его по тонким линиям между клетками.
fn grid(f: &Frame, lum: &Sums, kind: Kind) -> Option<Grid> {
    grid_dy(f, lum, kind).map(|(g, _)| g)
}

/// Есть ли прямо над сеткой характерная тёмная полоса с тёплой бронзовой вкладкой (`-1-`, `-2-`, …) окна «Купить / продать».
/// Устойчива к тултипам, закрывающим нижнюю строку торговца; у окна «Дары» ритуала бока яркие (кнопки) и вкладки нет.
fn has_vendor_tab_bar(f: &Frame, g: &Grid) -> bool {
    let ya = (g.y - 0.50 * g.cell).round() as isize;
    let yb = (g.y - 0.12 * g.cell).round() as isize;
    if ya < 0 || yb <= ya + 2 || yb as usize > f.h {
        return false;
    }
    let (y0, y1) = (ya as usize, yb as usize);
    let col_range = |ca: f32, cb: f32| -> Option<(usize, usize)> {
        let xa = (g.x + ca * g.cell).round() as isize;
        let xb = (g.x + cb * g.cell).round() as isize;
        if xa < 0 || xb <= xa + 2 || xb as usize > f.w {
            return None;
        }
        Some((xa as usize, xb as usize))
    };
    let (Some((lx0, lx1)), Some((rx0, rx1))) = (col_range(0.5, 2.5), col_range(9.5, 11.5)) else {
        return false;
    };
    let mut flank_lums = Vec::with_capacity((y1 - y0) * ((lx1 - lx0) + (rx1 - rx0)));
    let mut flank_sum = 0f32;
    for y in y0..y1 {
        let row = y * f.w * 4;
        for x in (lx0..lx1).chain(rx0..rx1) {
            let l = light(&f.px[row + x * 4..][..4]) as u8;
            flank_lums.push(l);
            flank_sum += l as f32;
        }
    }
    if flank_lums.is_empty() {
        return false;
    }
    let flank_lum = flank_sum / flank_lums.len() as f32;
    let p90_idx = (flank_lums.len() - 1) * 9 / 10;
    let flank_p90 = *flank_lums.select_nth_unstable(p90_idx).1;
    if flank_p90 > 35 {
        return false;
    }
    // Скользящее окно шириной 0.95 клетки по центру (c ∈ [3.0, 9.0]) — поддерживает и -1-, и многовкладочных торговцев.
    let mut i = 0usize;
    while i <= 50 {
        let ca = 3.0 + i as f32 * 0.1;
        if let Some((wx0, wx1)) = col_range(ca, ca + 0.95) {
            let (mut lsum, mut rbsum, mut cnt) = (0f32, 0f32, 0usize);
            for y in y0..y1 {
                let row = y * f.w * 4;
                for x in wx0..wx1 {
                    let p = &f.px[row + x * 4..][..4];
                    lsum += light(p) as f32;
                    rbsum += p[2] as f32 - p[0] as f32;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                let pill_lum = lsum / cnt as f32;
                let pill_rb = rbsum / cnt as f32;
                if pill_lum >= flank_lum * 2.0 && pill_lum - flank_lum >= 20.0 && pill_rb >= 15.0 {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Найти сетку и её нормированный вертикальный сдвиг `|y - y0| / cell` от расчётного положения.
fn grid_dy(f: &Frame, lum: &Sums, kind: Kind) -> Option<(Grid, f32)> {
    let (pitch, top, n_rows) = kind.geom();
    let cell = f.h as f32 * pitch;
    let y0 = f.h as f32 * top;
    if cell < 20.0 || f.w as f32 <= cell * COLS as f32 {
        return None;
    }
    let (gap, inset) = ((cell * 0.08).max(3.0), cell * 0.15);
    let bright = |a: f32, side: f32| a - side > 4.0 && a > side * 1.25;
    // линия толщиной в пиксель видна между клетками: ярче того, что рядом с обеих сторон
    let upright = |x: f32, y: f32| {
        let m = |x: f32| lum.mean(x, y + inset, x + 1.0, y + cell - inset);
        bright(m(x), m(x - gap).max(m(x + gap)))
    };
    let flat = |x: f32, y: f32| {
        let m = |y: f32| lum.mean(x + inset, y, x + cell - inset, y + 1.0);
        bright(m(y), m(y - gap).max(m(y + gap)))
    };
    let near = |test: &dyn Fn(f32) -> bool, at: f32| test(at) || test(at - 1.0) || test(at + 1.0);
    // Предвычисляем вертикальные линии один раз по всем (x, r) вместо 13-кратного пересчёта в первом цикле.
    let col_offs: [usize; COLS + 1] = std::array::from_fn(|c| (c as f32 * cell).round() as usize);
    let max_x = (f.w as f32 - cell * COLS as f32) as usize;
    let scan_w = max_x + col_offs[COLS];
    let mut col_hits = vec![0u8; scan_w.min(f.w)];
    let col_len = col_hits.len();
    for x in 1..col_len {
        let xf = x as f32;
        let mut h = 0u8;
        for r in 0..n_rows {
            if upright(xf, y0 + r as f32 * cell) {
                h += 1;
            }
        }
        col_hits[x] = h;
    }
    let mut best = (0usize, 0f32);
    for x in 1..max_x {
        let n: usize = col_offs.iter().map(|&off| col_hits.get(x + off).copied().unwrap_or(0) as usize).sum();
        if n > best.0 {
            best = (n, x as f32);
        }
    }
    let span = (cell * DRIFT) as i32;
    let place = |x: f32| {
        let across = |y: f32, r: f32| (0..COLS).filter(|&c| near(&|y| flat(x + c as f32 * cell, y), y + r * cell)).count();
        let up_row = |y: f32, row: f32| (0..=COLS).filter(|&c| near(&|x| upright(x, y + row * cell), x + c as f32 * cell)).count();
        let (rows, y) = (-span..=span).map(|d| y0 + d as f32).map(|y| ((0..=n_rows).map(|r| across(y, r as f32)).sum::<usize>(), y)).max_by_key(|v| (v.0, -((v.1 - y0).abs() as i32)))?;
        let columns = (0..=COLS).flat_map(|c| (0..n_rows).map(move |r| (c, r))).filter(|&(c, r)| near(&|x| upright(x, y + r as f32 * cell), x + c as f32 * cell)).count();
        // Шкала под дарами у конца ритуала светлая и длинная, её край похож на линию клеток. У настоящих клеток есть и стенки.
        let cells = |edge: f32, row: f32| across(y, edge) >= COLS / 2 && up_row(y, row) >= COLS / 3;
        let mut outside = cells(-1.0, -1.0) || cells(n_rows as f32 + 1.0, n_rows as f32);
        let mut ends_ok = true;
        match kind {
            Kind::Vendor => {
                // У торговца 11 строк: требуем реальные стенки в первой и последней строке (отсекает ритуал 12×10)
                // и отсутствие 12-й строки стенок снизу (отсекает тайник 12×12 даже с золотой рамкой).
                ends_ok = up_row(y, 0.0) >= COLS / 2 && up_row(y, (n_rows - 1) as f32) >= COLS / 2;
                outside |= up_row(y, n_rows as f32) >= COLS / 2;
            }
            Kind::Ritual => {
                // Вето на окно торговца (даже если тултип закрыл 11-ю строку): полоса вкладки `-1-` сверху или стенки 11-й строки.
                let g = Grid { x, y, cell };
                outside |= up_row(y, n_rows as f32) >= COLS / 2 || has_vendor_tab_bar(f, &g);
            }
        }
        Some((x, y, columns, rows, outside || !ends_ok))
    };
    // под вещами линии почти не видны, и первый поиск мог ошибиться на целую клетку;
    // зато у занятых клеток цветной фон (с порогом яркости против чёрного шума), а рамка вокруг сетки такого не даёт
    let filled = |x: f32, y: f32| (0..COLS).flat_map(|c| (0..n_rows).map(move |r| (c, r))).filter(|&(c, r)| matches!(backdrop(f, &Grid { x, y, cell }, c, r), [b, g, r] if (b > 12 && b > 2 * g.max(r)) || (r > 12 && r > 3 * g.max(b)))).count();
    let (x, y, columns, rows, outside) = (-4..=4)
        .map(|k| best.1 + (k as f32 * cell).round())
        .filter(|x| *x >= 1.0 && x + cell * COLS as f32 <= f.w as f32)
        .filter_map(place)
        .max_by_key(|v| v.2 + v.3 + 3 * filled(v.0, v.1))?;
    // Сумка персонажа — такая же сетка в 12 столбцов, только рядов пять, и на высоких экранах она попадает
    // ровно в нижнюю половину. У даров линии есть и сверху, и снизу.
    let half = |from: usize| (from..from + n_rows / 2).map(|r| (0..COLS).filter(|&c| near(&|y| flat(x + c as f32 * cell, y), y + r as f32 * cell)).count()).sum::<usize>();
    let whole = half(0).min(half(n_rows / 2 + 1)) * 5 >= COLS * n_rows / 2;
    // Часть линий закрыта вещами. Ниже и выше даров клеток нет, а в тайнике они продолжаются.
    let enough = columns * 4 >= (COLS + 1) * n_rows && rows * 4 >= (n_rows + 1) * COLS;
    (enough && whole && !outside).then_some((Grid { x, y, cell }, (y - y0).abs() / cell))
}

/// Кусок снимка, приведённый к размеру образца.
fn patch(s: &Sums, g: &Grid, col: usize, row: usize, w: usize, h: usize, n: usize, shift: (f32, f32)) -> Vec<f32> {
    let step = g.cell / n as f32;
    let (x0, y0) = (g.x + (col as f32 + shift.0) * g.cell, g.y + (row as f32 + shift.1) * g.cell);
    (0..w * n * h * n)
        .map(|i| {
            let (x, y) = (x0 + (i % (w * n)) as f32 * step, y0 + (i / (w * n)) as f32 * step);
            s.exact(x, y, step)
        })
        .collect()
}

/// Сходство рисунков от -1 до 1. Общая яркость и контраст значения не имеют.
pub(crate) fn alike(a: &[f32], b: impl Fn(usize) -> f32, weight: impl Fn(usize) -> f32) -> f32 {
    let (mut s, mut sa, mut sb, mut saa, mut sbb, mut sab) = (1e-6, 0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, a) in a.iter().enumerate() {
        let (w, b) = (weight(i), b(i));
        s += w;
        sa += w * a;
        sb += w * b;
        saa += w * a * a;
        sbb += w * b * b;
        sab += w * a * b;
    }
    let (va, vb) = (saa - sa * sa / s, sbb - sb * sb / s);
    if va <= 1e-3 || vb <= 1e-6 { 0.0 } else { (sab - sa * sb / s) / (va * vb).sqrt() }
}

impl Icon {
    /// Половина оценки за рисунок внутри вещи, половина за её очертания.
    pub(crate) fn score(&self, p: &[f32], seen: &[f32]) -> f32 {
        let inside = alike(p, |i| self.lum[i], |i| self.mask[i] * seen[i]);
        let whole = alike(p, |i| self.lum[i] * self.mask[i], |i| seen[i]);
        (inside + whole) / 2.0
    }

    /// Цвет точки: красный, зелёный, синий.
    pub(crate) fn rgb(&self, i: usize) -> [f32; 3] {
        let (l, [r, b]) = (self.lum[i], self.hue[i]);
        [l + r, l - (0.3 * r + 0.11 * b) / 0.59, l + b]
    }
}

/// Обведена ли вещь рамкой отложенной награды: со всех четырёх сторон ровная полоса ярче того, что внутри.
pub(crate) fn framed(s: &Sums, g: &Grid, c: usize, r: usize, w: usize, h: usize) -> bool {
    let k = g.cell;
    let (x0, y0, x1, y1) = (g.x + c as f32 * k, g.y + r as f32 * k, g.x + (c + w) as f32 * k, g.y + (r + h) as f32 * k);
    let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let skip = 0.2 * k;
    // снизу и справа смотрим только на половину: дальше знак или наша цена
    let sides = |a: f32, b: f32| {
        let (a, b) = (a * k, b * k);
        [
            s.mean(x0 + skip, y0 + a, x1 - skip, y0 + b),
            s.mean(x0 + skip, y1 - b, mx, y1 - a),
            s.mean(x0 + a, y0 + skip, x0 + b, y1 - skip),
            s.mean(x1 - b, y0 + skip, x1 - a, my),
        ]
    };
    sides(0.04, 0.09).iter().zip(sides(0.14, 0.19)).all(|(edge, inside)| *edge > 22.0 && *edge > inside + 6.0)
}

/// Точки, не закрытые рамкой и знаком отложенной награды.
pub(crate) fn unmarked(w: usize, h: usize, n: usize) -> Vec<f32> {
    (0..w * n * h * n)
        .map(|i| {
            let (x, y) = (((i % (w * n)) as f32 + 0.5) / n as f32, ((i / (w * n)) as f32 + 0.5) / n as f32);
            let (right, below) = (w as f32 - x, h as f32 - y);
            let badge = (right - BADGE.0).powi(2) + (below - BADGE.1).powi(2) < BADGE_R * BADGE_R;
            (x.min(y).min(right).min(below) > FRAME && !badge) as u8 as f32
        })
        .collect()
}

/// Какие точки вещи не закрыты гнёздами: без гнёзд, с одним посередине, с двумя друг под другом.
fn covers(w: usize, h: usize, n: usize) -> Vec<Vec<f32>> {
    let kinds: &[&[f32]] = match h {
        1 => &[&[]],
        2 => &[&[], &[0.0]],
        _ => &[&[], &[0.0], &[-0.5, 0.5]],
    };
    let open = |i: usize, at: &[f32]| {
        let (x, y) = (((i % (w * n)) as f32 + 0.5) / n as f32 - w as f32 / 2.0, ((i / (w * n)) as f32 + 0.5) / n as f32 - h as f32 / 2.0);
        at.iter().all(|c| x * x + (y - c) * (y - c) > SOCKET * SOCKET)
    };
    kinds.iter().map(|at| (0..w * n * h * n).map(|i| open(i, at) as u8 as f32).collect()).collect()
}

/// Что под курсором в окне даров.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Under {
    /// Вещь: показывать надо только её.
    Item,
    /// Пустая клетка или рамка окна.
    Window,
    /// Курсор вообще не на этом окне.
    Away,
}

/// `x`, `y` — место курсора на снимке.
pub fn under(f: &Frame, g: &Grid, x: f32, y: f32) -> Under {
    under_kind(f, g, Kind::Ritual, x, y)
}

/// То же, но с учётом числа строк окна (ритуал 12×10 или торговец 12×11).
pub fn under_kind(f: &Frame, g: &Grid, kind: Kind, x: f32, y: f32) -> Under {
    let (c, r) = ((x - g.x) / g.cell, (y - g.y) / g.cell);
    let (cols, rows) = (COLS as f32, kind.rows() as f32);
    if (0.0..cols).contains(&c) && (0.0..rows).contains(&r) {
        return if taken(f, g, c as usize, r as usize) { Under::Item } else { Under::Window };
    }
    // сверху заголовок и дань/вкладка, снизу кнопка/поиск
    if (-1.0..cols + 1.0).contains(&c) && (-4.0..rows + 3.0).contains(&r) { Under::Window } else { Under::Away }
}

/// Результат полного сканирования кадра.
pub enum Scan {
    /// Распознано окно ритуала или торговца униками.
    Hit(Kind, Grid, Vec<Seen>),
    /// Найдена сетка 12×11 обычного торговца (уников мало) — не откатываемся к ритуалу, воде и книге.
    OtherVendor,
    /// Ни ритуала, ни торговца на кадре нет.
    None,
}

impl Icons {
    /// Кэшированный на всё время жизни процесса экземпляр базы значков (распаковывается один раз).
    pub fn shared() -> &'static Icons {
        static SHARED: std::sync::OnceLock<Icons> = std::sync::OnceLock::new();
        SHARED.get_or_init(Icons::load)
    }

    pub fn load() -> Icons {
        let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(PACKED, 16 << 20).expect("ritual");
        let mut p = &raw[..];
        let mut list = vec![];
        while p.len() > 7 {
            let (w, h, n) = (p[0] as usize, p[1] as usize, (p[2] & 127) as usize);
            let goods = p[2] > 127;
            let tint = [3, 4, 5].map(|i| (p[i] as f32 - 128.0) / 64.0);
            let len = p[6] as usize;
            let en = String::from_utf8_lossy(&p[7..7 + len]).into_owned();
            let size = w * h * n * n;
            let body = &p[7 + len..][..size];
            p = &p[7 + len + size..];
            let mut hue = vec![];
            if w * h == 1 {
                hue = p[..size].iter().map(|b| [(b >> 4) as f32, (b & 15) as f32].map(|v| (v - 8.0) / 10.0)).collect();
                p = &p[size..];
            }
            list.push(Icon { en, w, h, n, goods, hue, lum: body.iter().map(|b| (b >> 3) as f32 / 31.0).collect(), mask: body.iter().map(|b| (b & 7) as f32 / 7.0).collect(), tint });
        }
        Icons { list }
    }

    /// Все названия, для которых есть образец.
    #[cfg(test)]
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|i| i.en.as_str())
    }

    /// Без одной вещи, как будто её нет в базе; картинки, похожие на неё, тоже убираются.
    #[cfg(test)]
    pub fn without(&self, name: &str) -> Icons {
        let gone = self.list.iter().find(|i| i.en == name).unwrap();
        let all = vec![1.0; gone.lum.len()];
        let drawn: Vec<f32> = gone.lum.iter().zip(&gone.mask).map(|(l, m)| l * m).collect();
        let list = self.list.iter().filter(|i| (i.w, i.h) != (gone.w, gone.h) || i.score(&drawn, &all) < SURE).cloned().collect();
        Icons { list }
    }

    #[cfg(test)]
    pub fn sizes(&self) -> impl Iterator<Item = (&str, usize, usize, bool)> {
        self.list.iter().map(|i| (i.en.as_str(), i.w, i.h, i.goods))
    }

    /// Образец для рисования проверочной картинки: размер и точка (яркость, непрозрачность, оттенок) по долям 0..1.
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub fn sample(&self, name: &str) -> Option<(usize, usize, impl Fn(f32, f32) -> (f32, f32, [f32; 3]) + '_)> {
        let i = self.list.iter().find(|i| i.en == name)?;
        let (w, h) = (i.w * i.n, i.h * i.n);
        Some((i.w, i.h, move |x: f32, y: f32| {
            let k = ((y * h as f32) as usize).min(h - 1) * w + ((x * w as f32) as usize).min(w - 1);
            (i.lum[k], i.mask[k], i.tint)
        }))
    }

    /// Прочитать окно даров. None — на снимке его нет.
    pub fn read(&self, f: &Frame) -> Option<(Grid, Vec<Seen>)> {
        self.read_kind(f, Kind::Ritual)
    }

    /// Прочитать окно торговца униками (12×11) или окно даров ритуала (12×10).
    pub fn read_any(&self, f: &Frame) -> Option<(Kind, Grid, Vec<Seen>)> {
        match self.read_scan(f) {
            Scan::Hit(kind, g, seen) => Some((kind, g, seen)),
            Scan::OtherVendor | Scan::None => None,
        }
    }

    /// Полное сканирование с различением обычного торговца (чтобы не запускать на нём проверку вод и книги).
    pub fn read_scan(&self, f: &Frame) -> Scan {
        if f.w < 200 || f.h < 200 || f.px.len() < f.w * f.h * 4 {
            return Scan::None;
        }
        let lum = Sums::new(f);
        let v = grid_dy(f, &lum, Kind::Vendor);
        let r = grid_dy(f, &lum, Kind::Ritual);
        // Если совпали обе геометрии — выбираем ту, чей верх ближе к расчётному (`|dy| / cell`).
        let winner = match (v, r) {
            (Some((vg, vd)), Some((rg, rd))) => if vd <= rd { Some((Kind::Vendor, vg)) } else { Some((Kind::Ritual, rg)) },
            (Some((vg, _)), None) => Some((Kind::Vendor, vg)),
            (None, Some((rg, _))) => Some((Kind::Ritual, rg)),
            (None, None) => None,
        };
        let Some((kind, g)) = winner else {
            return Scan::None;
        };
        let (seen, occupied) = self.read_grid(f, &lum, &g, kind);
        if kind == Kind::Vendor {
            // Обычный городской торговец имеет ту же сетку 12×11 — запускаемся только если внутри
            // действительно в основном однозначно узнанные уники (Безымянный прорицатель).
            let uniq1 = seen.iter().filter(|s| s.names.len() == 1).count();
            let uniq1_cells: usize = seen.iter().filter(|s| s.names.len() == 1).map(|s| s.w * s.h).sum();
            return if uniq1 >= 3 && uniq1_cells * 5 >= occupied * 2 {
                Scan::Hit(Kind::Vendor, g, seen)
            } else {
                Scan::OtherVendor
            };
        }
        Scan::Hit(Kind::Ritual, g, seen)
    }

    fn read_kind(&self, f: &Frame, kind: Kind) -> Option<(Grid, Vec<Seen>)> {
        if f.w < 200 || f.h < 200 || f.px.len() < f.w * f.h * 4 {
            return None;
        }
        let lum = Sums::new(f);
        let g = grid(f, &lum, kind)?;
        Some((g, self.read_grid(f, &lum, &g, kind).0))
    }

    fn read_grid(&self, f: &Frame, lum: &Sums, g: &Grid, kind: Kind) -> (Vec<Seen>, usize) {
        let n_rows = kind.rows();
        let uniques_only = kind == Kind::Vendor;
        let allow_framed = kind == Kind::Ritual;
        let mut free = [[false; VENDOR_ROWS]; COLS];
        let mut occupied = 0usize;
        for (c, col) in free.iter_mut().enumerate() {
            for (r, cell) in col.iter_mut().take(n_rows).enumerate() {
                *cell = taken(f, g, c, r);
                occupied += *cell as usize;
            }
        }
        let fits = |free: &[[bool; VENDOR_ROWS]; COLS], c: usize, r: usize, w: usize, h: usize| c + w <= COLS && r + h <= n_rows && (c..c + w).all(|x| (r..r + h).all(|y| free[x][y]));
        let mut sizes: Vec<(usize, usize)> = self.list.iter().filter(|i| !uniques_only || (!i.goods && !i.en.starts_with("Omen of"))).map(|i| (i.w, i.h)).collect();
        sizes.sort();
        sizes.dedup();
        let mut hits: Vec<(f32, usize, usize, usize, usize, Vec<usize>)> = vec![];
        for (c, r) in (0..COLS).flat_map(|c| (0..n_rows).map(move |r| (c, r))) {
            for &(w, h) in sizes.iter().filter(|s| fits(&free, c, r, s.0, s.1)) {
                if let Some((score, who)) = self.best(lum, g, c, r, w, h, false, uniques_only, allow_framed) {
                    hits.push((score, c, r, w, h, who));
                }
            }
        }
        hits.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out = vec![];
        let mut shaky = vec![];
        for (score, c, r, w, h, who) in hits {
            if !fits(&free, c, r, w, h) {
                continue;
            }
            (c..c + w).for_each(|x| (r..r + h).for_each(|y| free[x][y] = false));
            let mut who = if w * h == 1 { self.by_sparks(f, lum, g, c, r, who, allow_framed) } else { self.by_colour(f, g, c, r, who) };
            // На торговце однозначные многоклеточные уники (напр. Tangletongue 0.79) не сносим из-за соседней неизвестной вещи.
            let weak_unique = !uniques_only || who.len() != 1;
            if (w * h > 1 && score < SURE_GOODS && weak_unique) || (score < SURE_ALONE && who.iter().any(|&i| self.list[i].goods)) {
                shaky.push((c, r, w, h));
            }
            if who.len() > MANY {
                who.clear();
            }
            out.push(Seen { col: c, row: r, w, h, names: who.iter().map(|&i| self.list[i].en.clone()).collect() });
        }
        // другой оверлей мог закрыть низ значка своей ценой: смотрим на верх, но верим только одному названию (только ритуал)
        if allow_framed {
            for (c, r) in (0..COLS).flat_map(|c| (0..n_rows).map(move |r| (c, r))) {
                if !free[c][r] {
                    continue;
                }
                if let Some((_, who)) = self.best(lum, g, c, r, 1, 1, true, uniques_only, true).filter(|x| x.1.len() == 1) {
                    free[c][r] = false;
                    out.push(Seen { col: c, row: r, w: 1, h: 1, names: vec![self.list[who[0]].en.clone()] });
                }
            }
        }
        // «товар» или слабое совпадение вплотную к незнакомой вещи скорее её кусок: возвращаем клетки ей
        for (c, r, w, h) in shaky {
            let side = (r..r + h).any(|y| c > 0 && free[c - 1][y] || c + w < COLS && free[c + w][y]);
            if side || (c..c + w).any(|x| r > 0 && free[x][r - 1] || r + h < n_rows && free[x][r + h]) {
                (c..c + w).for_each(|x| (r..r + h).for_each(|y| free[x][y] = true));
                out.retain(|s| (s.col, s.row) != (c, r));
            }
        }
        // рамка показывает точные границы отложенной награды ритуала, даже если сама вещь незнакома
        if allow_framed {
            for (c, r) in (0..COLS).flat_map(|c| (0..n_rows).map(move |r| (c, r))) {
                if let Some(&(w, h)) = sizes.iter().rev().find(|s| fits(&free, c, r, s.0, s.1) && framed(lum, g, c, r, s.0, s.1)) {
                    (c..c + w).for_each(|x| (r..r + h).for_each(|y| free[x][y] = false));
                    out.push(Seen { col: c, row: r, w, h, names: vec![] });
                }
            }
        }
        // занятые клетки, которые остались: соседние считаем одной незнакомой вещью
        for r in 0..n_rows {
            for c in 0..COLS {
                if free[c][r] {
                    let (mut left, mut right, mut below) = (c, c, r);
                    let mut todo = vec![(c, r)];
                    while let Some((x, y)) = todo.pop() {
                        if x < COLS && y < n_rows && std::mem::take(&mut free[x][y]) {
                            (left, right, below) = (left.min(x), right.max(x), below.max(y));
                            todo.extend([(x + 1, y), (x.wrapping_sub(1), y), (x, y + 1), (x, y.wrapping_sub(1))]);
                        }
                    }
                    out.push(Seen { col: left, row: r, w: right - left + 1, h: below - r + 1, names: vec![] });
                }
            }
        }
        out.sort_by_key(|s| (s.row, s.col));
        (out, occupied)
    }

    /// Самый похожий значок такого размера и все, кто от него почти не отличается.
    #[allow(clippy::too_many_arguments)]
    fn best(&self, lum: &Sums, g: &Grid, c: usize, r: usize, w: usize, h: usize, hidden: bool, uniques_only: bool, allow_framed: bool) -> Option<(f32, Vec<usize>)> {
        let n = self.list.iter().find(|i| (i.w, i.h) == (w, h))?.n;
        let covers = if hidden { vec![(0..w * n * h * n).map(|i| ((i / (w * n)) as f32 <= (h * n) as f32 * PLATE) as u8 as f32).collect()] } else {
            let mut all = covers(w, h, n);
            if allow_framed && framed(lum, g, c, r, w, h) {
                let open = unmarked(w, h, n);
                all.iter_mut().for_each(|c| c.iter_mut().zip(&open).for_each(|(c, o)| *c *= o));
            }
            all
        };
        let score = |i: &Icon, p: &[f32]| covers.iter().map(|seen| i.score(p, seen)).fold(-1.0, f32::max);
        let p = patch(lum, g, c, r, w, h, n, (0.0, 0.0));
        let mut v: Vec<(f32, usize)> = self.list.iter().enumerate().filter(|(_, i)| (i.w, i.h) == (w, h) && (!uniques_only || (!i.goods && !i.en.starts_with("Omen of")))).map(|(k, i)| (score(i, &p), k)).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.truncate(48);
        if v.first().is_none_or(|x| x.0 < SURE - 0.3) {
            return None;
        }
        // место в клетке бывает сдвинуто на пиксель-другой
        for (dx, dy) in shifts() {
            let p = patch(lum, g, c, r, w, h, n, (dx, dy));
            v.iter_mut().for_each(|x| x.0 = x.0.max(score(&self.list[x.1], &p)));
        }
        v.retain(|x| x.0 >= SURE_GOODS || !self.list[x.1].goods);
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        let top = v.first()?.0;
        let first = &self.list[v[0].1];
        let drawn: Vec<f32> = first.lum.iter().zip(&first.mask).map(|(l, m)| l * m).collect();
        let twin = |i: &Icon| w * h == 1 && i.score(&drawn, &vec![1.0; drawn.len()]) > TWIN;
        let who: Vec<usize> = v.iter().filter(|x| x.0 > top - NEAR || x.0 > top - 0.2 && twin(&self.list[x.1])).map(|x| x.1).collect();
        (top >= if hidden { SURE_TOP } else { SURE }).then_some((top, who))
    }

    /// Близнецы в одну клетку отличаются только искрами. Рисуем каждый так, как его нарисовала бы игра, цветным и серым,
    /// и сравниваем со снимком там, где близнецы расходятся.
    #[allow(clippy::too_many_arguments)]
    fn by_sparks(&self, f: &Frame, lum: &Sums, g: &Grid, c: usize, r: usize, who: Vec<usize>, allow_framed: bool) -> Vec<usize> {
        if who.len() < 2 {
            return who;
        }
        let n = self.list[who[0]].n;
        let open = if allow_framed && framed(lum, g, c, r, 1, 1) { unmarked(1, 1, n) } else { vec![1.0; n * n] };
        let [b, gr, re] = backdrop(f, g, c, r).map(|v| v as f32 / 255.0);
        let draw = |k: usize, grey: bool| -> Vec<[f32; 3]> {
            let i = &self.list[k];
            (0..n * n).map(|p| {
                let (c, m) = (if grey { [i.lum[p]; 3] } else { i.rgb(p) }, i.mask[p]);
                [c[0] * m + re * (1.0 - m), c[1] * m + gr * (1.0 - m), c[2] * m + b * (1.0 - m)]
            }).collect()
        };
        let shots: Vec<Vec<[f32; 3]>> = shifts().map(|s| colours(f, g, c, r, n, s)).collect();
        let mut miss = vec![f32::MAX; who.len()];
        for grey in [false, true] {
            let looks: Vec<_> = who.iter().map(|&k| draw(k, grey)).collect();
            let weight: Vec<f32> = (0..n * n)
                .map(|p| {
                    // в левом верхнем углу игра пишет количество
                    if p % n * 10 < n * 3 && p / n * 10 < n * 4 || open[p] == 0.0 {
                        return 0.0;
                    }
                    (0..3).map(|ch| looks.iter().map(|l| l[p][ch]).fold(0.0, f32::max) - looks.iter().map(|l| l[p][ch]).fold(1.0, f32::min)).sum()
                })
                .collect();
            for (look, miss) in looks.iter().zip(&mut miss) {
                for shot in &shots {
                    let (mut ab, mut aa, mut bb) = (0.0, 1e-6, 1e-6);
                    for ((l, s), w) in look.iter().zip(shot).zip(&weight) {
                        for ch in 0..3 {
                            ab += w * l[ch] * s[ch];
                            aa += w * l[ch] * l[ch];
                            bb += w * s[ch] * s[ch];
                        }
                    }
                    *miss = miss.min(1.0 - ab * ab / (aa * bb)); // общая яркость значения не имеет
                }
            }
        }
        let clear = if who.iter().any(|&k| self.list[k].goods) { CLEAR_GOODS } else { CLEAR };
        let best = miss.iter().copied().fold(f32::MAX, f32::min);
        let mut out: Vec<(f32, usize)> = miss.into_iter().zip(who).filter(|x| x.0 <= best * clear).collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|x| x.1).collect()
    }

    /// Одинаковые рисунки разного цвета: если значок не серый, выбрать по оттенку.
    fn by_colour(&self, f: &Frame, g: &Grid, c: usize, r: usize, who: Vec<usize>) -> Vec<usize> {
        if who.len() < 2 {
            return who;
        }
        let i = &self.list[who[0]];
        let mut sum = [0f32; 3];
        for (k, _) in i.mask.iter().enumerate().filter(|m| *m.1 > 0.9) {
            let at = |v: usize, from: f32, cell: usize| (from + (cell as f32 + (v as f32 + 0.5) / i.n as f32) * g.cell) as usize;
            let (x, y) = (at(k % (i.w * i.n), g.x, c), at(k / (i.w * i.n), g.y, r));
            if x < f.w && y < f.h {
                (0..3).for_each(|n| sum[n] += f.px[(y * f.w + x) * 4 + 2 - n] as f32);
            }
        }
        let tint = tint(sum);
        let size = |t: &[f32; 3]| t.iter().map(|v| v * v).sum::<f32>().sqrt();
        let far = |k: usize| size(&[0, 1, 2].map(|i| self.list[k].tint[i] - tint[i]));
        if size(&tint) < GREY {
            return who;
        }
        let close = who.iter().map(|&k| far(k)).fold(f32::MAX, f32::min);
        who.into_iter().filter(|&k| far(k) <= close * 1.4 + 0.04).collect()
    }

    /// Все образцы для уника с учётом спецправила выбора цвета для `Grand Spectrum`.
    pub(crate) fn icons_for<'a>(&'a self, en: &str, base_en: &str) -> Vec<&'a Icon> {
        let v: Vec<&Icon> = self.list.iter().filter(|i| i.en == en).collect();
        if en == "Grand Spectrum" && v.len() > 1 {
            let ch = match base_en {
                "Ruby" => Some(0usize),
                "Emerald" => Some(1),
                "Sapphire" => Some(2),
                _ => None,
            };
            if let Some(ch) = ch {
                if let Some(&best) = v.iter().max_by(|a, b| a.tint[ch].total_cmp(&b.tint[ch])) {
                    return vec![best];
                }
            }
        }
        v
    }

    /// Мгновенное цветное превью уника в прямом RGBA прямо из `ritual.bin` (0 мс, работает офлайн).
    pub fn preview(&self, en: &str, base_en: &str) -> Option<crate::png::Img> {
        let icon = *self.icons_for(en, base_en).first()?;
        let (w, h) = (icon.w * icon.n, icon.h * icon.n);
        let mut px = Vec::with_capacity(w * h * 4);
        let one_cell = icon.w * icon.h == 1 && icon.hue.len() == w * h;
        for i in 0..w * h {
            let rgb = if one_cell {
                icon.rgb(i).map(|v| v.clamp(0.0, 1.0))
            } else {
                let c = [0, 1, 2].map(|ch| icon.lum[i] * (1.0 + icon.tint[ch]).max(0.0));
                let mx = c[0].max(c[1]).max(c[2]);
                if mx > 1.0 { c.map(|v| v / mx) } else { c }
            };
            let a = (icon.mask[i].clamp(0.0, 1.0) * 255.0).round() as u8;
            px.push((rgb[0] * 255.0).round() as u8);
            px.push((rgb[1] * 255.0).round() as u8);
            px.push((rgb[2] * 255.0).round() as u8);
            px.push(a);
        }
        Some(crate::png::Img { w, h, px })
    }

    /// Кластерное сравнение близнецов `1×1` в произвольном боксе `(x0, y0, cell)` без `Grid` и `framed()`.
    /// Возвращает ошибку `miss` для каждого кандидата из `cands` (меньше — лучше).
    pub(crate) fn spark_misses(&self, f: &Frame, x0: f32, y0: f32, cell: f32, cands: &[&Icon]) -> Vec<f32> {
        if cands.len() < 2 {
            return vec![0.0; cands.len()];
        }
        let n = cands[0].n;
        let [re, gr, b] = backdrop_rgb(f, x0, y0, cell);
        let looks: Vec<Vec<[f32; 3]>> = cands
            .iter()
            .map(|i| {
                (0..n * n)
                    .map(|p| {
                        let (c, m) = (i.rgb(p).map(|v| v.clamp(0.0, 1.0)), i.mask[p]);
                        [c[0] * m + re * (1.0 - m), c[1] * m + gr * (1.0 - m), c[2] * m + b * (1.0 - m)]
                    })
                    .collect()
            })
            .collect();
        let weight: Vec<f32> = (0..n * n)
            .map(|p| {
                (0..3)
                    .map(|ch| looks.iter().map(|l| l[p][ch]).fold(0.0f32, f32::max) - looks.iter().map(|l| l[p][ch]).fold(1.0f32, f32::min))
                    .sum()
            })
            .collect();
        let mut shots = Vec::with_capacity(9);
        for dy in -1..=1 {
            for dx in -1..=1 {
                shots.push(colours_at(f, x0 + dx as f32 * 0.02 * cell, y0 + dy as f32 * 0.02 * cell, cell, n));
            }
        }
        let mut miss = vec![f32::MAX; cands.len()];
        for (look, m) in looks.iter().zip(&mut miss) {
            for shot in &shots {
                let (mut ab, mut aa, mut bb) = (0.0f32, 1e-6f32, 1e-6f32);
                for ((l, s), w) in look.iter().zip(shot).zip(&weight) {
                    for ch in 0..3 {
                        ab += w * l[ch] * s[ch];
                        aa += w * l[ch] * l[ch];
                        bb += w * s[ch] * s[ch];
                    }
                }
                *m = m.min(1.0 - ab * ab / (aa * bb));
            }
        }
        miss
    }
}

/// Сдвиги рисунка внутри клетки, в долях клетки.
fn shifts() -> impl Iterator<Item = (f32, f32)> {
    (0..25).map(|i| (((i % 5) as f32 - 2.0) * 0.02, ((i / 5) as f32 - 2.0) * 0.02))
}

/// Цветной кусок снимка в одну клетку, приведённый к размеру образца: красный, зелёный, синий, 0..1.
fn colours(f: &Frame, g: &Grid, col: usize, row: usize, n: usize, shift: (f32, f32)) -> Vec<[f32; 3]> {
    let (x0, y0) = (g.x + (col as f32 + shift.0) * g.cell, g.y + (row as f32 + shift.1) * g.cell);
    colours_at(f, x0, y0, g.cell, n)
}

/// Цветной кусок снимка в произвольном квадрате `(x0, y0, cell)` размера `n × n`: RGB 0..1.
pub(crate) fn colours_at(f: &Frame, x0: f32, y0: f32, cell: f32, n: usize) -> Vec<[f32; 3]> {
    let step = cell / n as f32;
    let parts = |from: f32, max: usize| -> Vec<(usize, f32)> {
        let to = from + step;
        (from.max(0.0) as usize..=to.max(0.0) as usize)
            .map(|p| (p.min(max - 1), (to.min(p as f32 + 1.0) - from.max(p as f32)).max(0.0)))
            .collect()
    };
    let across: Vec<_> = (0..n).map(|i| parts(x0 + i as f32 * step, f.w)).collect();
    let down: Vec<_> = (0..n).map(|i| parts(y0 + i as f32 * step, f.h)).collect();
    let mut out = Vec::with_capacity(n * n);
    let inv = 1.0 / (step * step * 255.0).max(1e-6);
    for ys in &down {
        for xs in &across {
            let mut sum = [0f32; 3];
            for (y, h) in ys {
                for (x, w) in xs {
                    let p = &f.px[(y * f.w + x) * 4..][..3];
                    (0..3).for_each(|ch| sum[ch] += p[2 - ch] as f32 * w * h);
                }
            }
            out.push(sum.map(|v| v * inv));
        }
    }
    out
}

pub(crate) fn tint(c: [f32; 3]) -> [f32; 3] {
    let l = (0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]).max(1e-3);
    c.map(|v| v / l - 1.0)
}

/// Занята ли клетка. Пустая — тёмная и серая; под вещью виден синий или красный фон,
/// а если вещь закрыла его целиком, клетка заметно светлее пустой.
fn taken(f: &Frame, g: &Grid, c: usize, r: usize) -> bool {
    let (x0, y0) = (g.x + (c as f32 + 0.1) * g.cell, g.y + (r as f32 + 0.1) * g.cell);
    let side = (g.cell * 0.8) as usize;
    let (mut tinted, mut bright) = (0, 0);
    for i in 0..side * side {
        let (x, y) = (x0 as usize + i % side, y0 as usize + i / side);
        if x < f.w && y < f.h {
            let p = &f.px[(y * f.w + x) * 4..][..3];
            let (lo, hi) = (*p.iter().min().unwrap(), *p.iter().max().unwrap());
            tinted += (hi - lo > 14) as usize;
            bright += (hi > 40) as usize;
        }
    }
    tinted * 25 > side * side || bright * 10 > side * side
}

/// Цвет тёмных мест клетки (синий, зелёный, красный): там виден фон, а не вещь.
fn backdrop(f: &Frame, g: &Grid, c: usize, r: usize) -> [usize; 3] {
    let (x0, y0) = (g.x + (c as f32 + 0.1) * g.cell, g.y + (r as f32 + 0.1) * g.cell);
    backdrop_at(f, x0, y0, (g.cell * 0.8) as usize)
}

fn backdrop_at(f: &Frame, x0: f32, y0: f32, side: usize) -> [usize; 3] {
    if side == 0 {
        return [0, 0, 0];
    }
    let mut n = [[0usize; 256]; 3];
    let (bx, by) = (x0.max(0.0) as usize, y0.max(0.0) as usize);
    for dy in 0..side {
        let y = by + dy;
        if y >= f.h {
            break;
        }
        let row = y * f.w * 4;
        for dx in 0..side {
            let x = bx + dx;
            if x >= f.w {
                break;
            }
            let p = &f.px[row + x * 4..][..3];
            n[0][p[0] as usize] += 1;
            n[1][p[1] as usize] += 1;
            n[2][p[2] as usize] += 1;
        }
    }
    let pick = |hist: &[usize; 256]| {
        let mut left = side * side * 3 / 10;
        hist.iter().position(|k| { let done = *k > left; left = left.saturating_sub(*k); done }).unwrap_or(0)
    };
    [pick(&n[0]), pick(&n[1]), pick(&n[2])]
}

/// Тёмный фон произвольной клетки `(x0, y0, cell)` в явном порядке `[R, G, B]` (0..1).
pub(crate) fn backdrop_rgb(f: &Frame, x0: f32, y0: f32, cell: f32) -> [f32; 3] {
    let bg = backdrop_at(f, x0 + 0.1 * cell, y0 + 0.1 * cell, (cell * 0.8).max(1.0) as usize);
    [bg[2] as f32 / 255.0, bg[1] as f32 / 255.0, bg[0] as f32 / 255.0]
}
