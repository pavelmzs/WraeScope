//! Награды ритуала: окно «Дары» показывает одни значки, поэтому вещи узнаём по рисунку.
//! Здесь только разбор снимка; сам снимок делает `win/ocr.rs`. Образцы лежат в data/ritual.bin,
//! их собирает tools/build_icons.py.
//!
//! Когда дани не хватает, игра рисует значки серыми, поэтому рисунок сравнивается по яркости, а цвет
//! помогает только там, где он есть. Похожие значки не угадываем: показываем все подходящие названия.

static PACKED: &[u8] = include_bytes!("../data/ritual.bin");

pub const COLS: usize = 12;
pub const ROWS: usize = 10;
/// Сторона клетки и верх сетки в долях высоты окна игры.
const PITCH: f32 = 0.048_813;
const TOP: f32 = 0.246_8;
/// Насколько верх сетки может отличаться от расчётного, в клетках. Больше нельзя: сетка тайника
/// такая же, но сдвинута на две трети клетки.
const DRIFT: f32 = 0.15;
/// Слабее этого сходства вещь считается незнакомой.
const SURE: f32 = 0.68;
/// Насколько второй значок должен быть хуже первого, чтобы первый считался единственным.
const NEAR: f32 = 0.07;
/// Больше стольких одинаковых названий — это уже не ответ.
const MANY: usize = 6;
/// Серые предзнаменования почти на одно лицо: к лучшему добавляем те, что похожи на него сами по себе.
const TWIN: f32 = 0.84;
/// Оттенок слабее этого — значок серый.
const GREY: f32 = 0.2;

struct Icon {
    en: String,
    w: usize,
    h: usize,
    /// Точек на клетку: у мелких вещей больше.
    n: usize,
    /// Яркость и непрозрачность, 0..1.
    lum: Vec<f32>,
    mask: Vec<f32>,
    /// Оттенок: насколько красный, зелёный и синий отличаются от яркости.
    tint: [f32; 3],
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
    /// Английские названия. Несколько — значки неотличимы; пусто — вещь незнакома.
    pub names: Vec<String>,
}

impl Seen {
    /// Место в сетке: столбец буквой, строка числом.
    pub fn place(&self) -> String {
        format!("{}{}", (b'A' + self.col as u8) as char, self.row + 1)
    }
}

/// Суммы по прямоугольникам: среднее любой области за четыре обращения.
struct Sums {
    w: usize,
    v: Vec<u32>,
}

impl Sums {
    fn new(f: &Frame) -> Sums {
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
}

fn light(p: &[u8]) -> u32 {
    (11 * p[0] as u32 + 59 * p[1] as u32 + 30 * p[2] as u32 + 50) / 100
}

/// Найти сетку даров. Высота окна задаёт размер клетки, а по ширине место зависит от открытых панелей,
/// поэтому ищем его по тонким линиям между клетками.
fn grid(f: &Frame, lum: &Sums) -> Option<Grid> {
    let cell = f.h as f32 * PITCH;
    let y0 = f.h as f32 * TOP;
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
    let mut best = (0usize, 0f32);
    for x in 1..(f.w as f32 - cell * COLS as f32) as usize {
        let x = x as f32;
        let n = (0..=COLS).flat_map(|c| (0..ROWS).map(move |r| (c, r))).filter(|&(c, r)| upright(x + (c as f32 * cell).round(), y0 + r as f32 * cell)).count();
        if n > best.0 {
            best = (n, x);
        }
    }
    let span = (cell * DRIFT) as i32;
    let place = |x: f32| {
        let across = |y: f32, r: f32| (0..COLS).filter(|&c| near(&|y| flat(x + c as f32 * cell, y), y + r * cell)).count();
        let (rows, y) = (-span..=span).map(|d| y0 + d as f32).map(|y| ((0..=ROWS).map(|r| across(y, r as f32)).sum::<usize>(), y)).max_by_key(|v| (v.0, -((v.1 - y0).abs() as i32)))?;
        let columns = (0..=COLS).flat_map(|c| (0..ROWS).map(move |r| (c, r))).filter(|&(c, r)| near(&|x| upright(x, y + r as f32 * cell), x + c as f32 * cell)).count();
        Some((x, y, columns, rows, across(y, -1.0).max(across(y, ROWS as f32 + 1.0))))
    };
    // под вещами линии почти не видны, и первый поиск мог ошибиться на целую клетку;
    // зато у занятых клеток цветной фон, а рамка вокруг сетки такого не даёт
    let filled = |x: f32, y: f32| (0..COLS).flat_map(|c| (0..ROWS).map(move |r| (c, r))).filter(|&(c, r)| matches!(backdrop(f, &Grid { x, y, cell }, c, r), [b, g, r] if b > 2 * g.max(r) || r > 3 * g.max(b))).count();
    let (x, y, columns, rows, outside) = (-4..=4)
        .map(|k| best.1 + (k as f32 * cell).round())
        .filter(|x| *x >= 1.0 && x + cell * COLS as f32 <= f.w as f32)
        .filter_map(place)
        .max_by_key(|v| v.2 + v.3 + 3 * filled(v.0, v.1))?;
    // Часть линий закрыта вещами. Ниже и выше даров клеток нет, а в тайнике они продолжаются.
    let enough = columns * 4 >= (COLS + 1) * ROWS && rows * 4 >= (ROWS + 1) * COLS;
    (enough && outside < COLS / 2).then_some(Grid { x, y, cell })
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
fn alike(a: &[f32], b: impl Fn(usize) -> f32, weight: impl Fn(usize) -> f32) -> f32 {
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
    fn score(&self, p: &[f32]) -> f32 {
        let inside = alike(p, |i| self.lum[i], |i| self.mask[i]);
        let whole = alike(p, |i| self.lum[i] * self.mask[i], |_| 1.0);
        (inside + whole) / 2.0
    }
}

impl Icons {
    pub fn load() -> Icons {
        let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(PACKED, 16 << 20).expect("ritual");
        let mut p = &raw[..];
        let mut list = vec![];
        while p.len() > 7 {
            let (w, h, n) = (p[0] as usize, p[1] as usize, p[2] as usize);
            let tint = [3, 4, 5].map(|i| (p[i] as f32 - 128.0) / 64.0);
            let len = p[6] as usize;
            let en = String::from_utf8_lossy(&p[7..7 + len]).into_owned();
            let size = w * h * n * n;
            let body = &p[7 + len..][..size];
            list.push(Icon { en, w, h, n, lum: body.iter().map(|b| (b >> 3) as f32 / 31.0).collect(), mask: body.iter().map(|b| (b & 7) as f32 / 7.0).collect(), tint });
            p = &p[7 + len + size..];
        }
        Icons { list }
    }

    /// Все названия, для которых есть образец.
    #[cfg(test)]
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|i| i.en.as_str())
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
        if f.w < 200 || f.h < 200 || f.px.len() < f.w * f.h * 4 {
            return None;
        }
        let lum = Sums::new(f);
        let g = grid(f, &lum)?;
        let mut free = [[false; ROWS]; COLS];
        for (c, col) in free.iter_mut().enumerate() {
            for (r, cell) in col.iter_mut().enumerate() {
                *cell = taken(f, &g, c, r);
            }
        }
        let fits = |free: &[[bool; ROWS]; COLS], c: usize, r: usize, w: usize, h: usize| c + w <= COLS && r + h <= ROWS && (c..c + w).all(|x| (r..r + h).all(|y| free[x][y]));
        let mut sizes: Vec<(usize, usize)> = self.list.iter().map(|i| (i.w, i.h)).collect();
        sizes.sort();
        sizes.dedup();
        let mut hits: Vec<(f32, usize, usize, usize, usize, Vec<usize>)> = vec![];
        for (c, r) in (0..COLS).flat_map(|c| (0..ROWS).map(move |r| (c, r))) {
            for &(w, h) in sizes.iter().filter(|s| fits(&free, c, r, s.0, s.1)) {
                if let Some((score, who)) = self.best(&lum, &g, c, r, w, h) {
                    hits.push((score, c, r, w, h, who));
                }
            }
        }
        hits.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out = vec![];
        for (_, c, r, w, h, who) in hits {
            if !fits(&free, c, r, w, h) {
                continue;
            }
            (c..c + w).for_each(|x| (r..r + h).for_each(|y| free[x][y] = false));
            let mut who = self.by_colour(f, &g, c, r, who);
            if who.len() > MANY {
                who.clear();
            }
            out.push(Seen { col: c, row: r, names: who.iter().map(|&i| self.list[i].en.clone()).collect() });
        }
        // занятые клетки, которые остались: соседние считаем одной незнакомой вещью
        for r in 0..ROWS {
            for c in 0..COLS {
                if free[c][r] {
                    let mut todo = vec![(c, r)];
                    while let Some((x, y)) = todo.pop() {
                        if x < COLS && y < ROWS && std::mem::take(&mut free[x][y]) {
                            todo.extend([(x + 1, y), (x.wrapping_sub(1), y), (x, y + 1), (x, y.wrapping_sub(1))]);
                        }
                    }
                    out.push(Seen { col: c, row: r, names: vec![] });
                }
            }
        }
        out.sort_by_key(|s| (s.row, s.col));
        Some((g, out))
    }

    /// Самый похожий значок такого размера и все, кто от него почти не отличается.
    fn best(&self, lum: &Sums, g: &Grid, c: usize, r: usize, w: usize, h: usize) -> Option<(f32, Vec<usize>)> {
        let n = self.list.iter().find(|i| (i.w, i.h) == (w, h))?.n;
        let p = patch(lum, g, c, r, w, h, n, (0.0, 0.0));
        let mut v: Vec<(f32, usize)> = self.list.iter().enumerate().filter(|(_, i)| (i.w, i.h) == (w, h)).map(|(k, i)| (i.score(&p), k)).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.truncate(12);
        if v.first().is_none_or(|x| x.0 < SURE - 0.3) {
            return None;
        }
        // место в клетке бывает сдвинуто на пиксель-другой
        for (dx, dy) in (0..25).map(|i| ((i % 5) as f32 - 2.0, (i / 5) as f32 - 2.0)) {
            let p = patch(lum, g, c, r, w, h, n, (dx * 0.02, dy * 0.02));
            v.iter_mut().for_each(|x| x.0 = x.0.max(self.list[x.1].score(&p)));
        }
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        let top = v[0].0;
        let first = &self.list[v[0].1];
        let twin = |i: &Icon| w * h == 1 && i.score(&first.lum.iter().zip(&first.mask).map(|(l, m)| l * m).collect::<Vec<_>>()) > TWIN;
        let who: Vec<usize> = v.iter().filter(|x| x.0 > top - NEAR || x.0 > top - 0.2 && twin(&self.list[x.1])).map(|x| x.1).collect();
        (top >= SURE).then_some((top, who))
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
}

fn tint(c: [f32; 3]) -> [f32; 3] {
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
    let side = (g.cell * 0.8) as usize;
    let dark = |ch: usize| {
        let mut n = [0usize; 256];
        for i in 0..side * side {
            let (x, y) = (x0 as usize + i % side, y0 as usize + i / side);
            if x < f.w && y < f.h {
                n[f.px[(y * f.w + x) * 4 + ch] as usize] += 1;
            }
        }
        let mut left = side * side * 3 / 10;
        n.iter().position(|k| { let done = *k > left; left = left.saturating_sub(*k); done }).unwrap_or(0)
    };
    [dark(0), dark(1), dark(2)]
}
