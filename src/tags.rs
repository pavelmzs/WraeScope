//! Цены прямо на наградах: что и где написать. Рисует их `win/marks.rs`.

use crate::price::Market;
use crate::scan::Priced;
use crate::uniq::Reward;

/// Плашка: одна строка или две, когда диапазон в одну не помещается.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    /// Прямоугольник награды в пикселях экрана: x, y, ширина, высота.
    pub on: (f32, f32, f32, f32),
    /// Число и код валюты; у «?» валюты нет.
    pub lines: Vec<(String, &'static str)>,
    /// Самая ценная из показанных.
    pub best: bool,
}

/// Число покороче: на плашке места на четыре-пять знаков.
fn brief(v: f32) -> String {
    let s = match v {
        v if v >= 9_950.0 => return format!("{:.0}к", v / 1000.0),
        v if v >= 999.5 => format!("{:.1}к", v / 1000.0),
        v if v >= 9.95 => return format!("{v:.0}"),
        v if v >= 1.995 => format!("{v:.1}"),
        v if v >= 0.01 => format!("{v:.2}"),
        _ => return "<0,01".into(),
    };
    // «5,0» — это «5», а «0,95» / «1,04» остаются точными
    s.trim_end_matches('к').trim_end_matches('0').trim_end_matches('.').replace('.', ",") + if s.ends_with('к') { "к" } else { "" }
}

fn coin(ex: f32, divine: f32) -> (String, &'static str) {
    if divine > 0.0 && ex >= divine * 0.95 { (brief(ex / divine), "div") } else { (brief(ex), "ex") }
}

fn coin_pair(low: f32, high: f32, divine: f32) -> ((String, &'static str), (String, &'static str)) {
    let mut lo = if low.is_finite() { low.max(0.0) } else { 0.0 };
    let mut hi = if high.is_finite() { high.max(0.0) } else { 0.0 };
    if lo > hi {
        std::mem::swap(&mut lo, &mut hi);
    }
    if divine > 0.0 && hi >= divine * 0.95 && lo >= divine * 0.50 {
        ((brief(lo / divine), "div"), (brief(hi / divine), "div"))
    } else {
        (coin(lo, divine), coin(hi, divine))
    }
}

/// Сетка ритуала: `at` — её левый верхний угол на экране и сторона клетки.
/// Вопрос стоит там, где значок не узнан или похож на несколько вещей сразу: общая цена обманула бы.
pub fn ritual(list: &[Reward], strange: &[(usize, usize)], market: &Market, at: (f32, f32, f32)) -> Vec<Tag> {
    let place = |(c, r, w, h): (usize, usize, usize, usize)| (at.0 + c as f32 * at.2, at.1 + r as f32 * at.2, w as f32 * at.2, h as f32 * at.2);
    let ask = || vec![("?".to_string(), "")];
    let mut out: Vec<Tag> = list
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let known = r.guesses.iter().any(|g| g.price.is_some());
            let lines = match &r.guesses[..] {
                [g] => match g.price {
                    Some((low, high)) if high > low * if g.ceiling_cut { 1.15 } else { 1.05 } => {
                        let (a, b) = coin_pair(low, high, market.divine);
                        let tail = if g.draft || g.ceiling_cut { "+" } else { "" };
                        // «31–900» в одной валюте — одна строка, иначе две
                        match a.1 == b.1 {
                            _ if a == b => vec![(format!("{}{tail}", a.0), a.1)],
                            true if a.0.chars().count() + b.0.chars().count() + tail.len() <= 3 * r.at.2 + 2 => vec![(format!("{}–{}{tail}", a.0, b.0), a.1)],
                            _ => vec![a, (format!("–{}{tail}", b.0), b.1)],
                        }
                    }
                    Some((p, _)) => {
                        let (v, u) = coin(p, market.divine);
                        vec![(if g.draft || g.ceiling_cut { format!("{v}+") } else { v }, u)]
                    }
                    None => ask(),
                },
                _ => ask(),
            };
            Tag { on: place(r.at), lines, best: i == 0 && known && r.guesses.len() == 1 }
        })
        .collect();
    out.extend(strange.iter().map(|&(c, r)| Tag { on: place((c, r, 1, 1)), lines: ask(), best: false }));
    out
}

/// Строки книги, прочитанные последними. `book` — место книги на экране: x, y, ширина.
/// `top` — цена самой выгодной строки списка: она могла остаться в прокрученной части книги.
pub fn book(rows: &[Priced], market: &Market, top: Option<f32>, book: (f32, f32, f32)) -> Vec<Tag> {
    rows.iter()
        .filter_map(|p| {
            let lo = p.total();
            let hi = p.total_high();
            let (lines, is_best) = match (lo, hi) {
                (Some(a), Some(b)) if b > a * 1.05 => {
                    let ((va, ua), (vb, ub)) = coin_pair(a, b, market.divine);
                    let lines = if (&va, ua) == (&vb, ub) {
                        vec![(va, ua)]
                    } else if ua == ub {
                        vec![(format!("{va}–{vb}"), ua)]
                    } else {
                        vec![(format!("{va} {ua}–{vb}"), ub)]
                    };
                    let eligible = p.found.en != crate::scan::RANDOM_CURRENCY && top.is_some_and(|t| a >= t * 0.999);
                    (lines, eligible)
                }
                (Some(total), _) => {
                    let (v, u) = coin(total, market.divine);
                    let v = if p.found.unsure { format!("{v}+") } else { v };
                    let eligible = p.found.en != crate::scan::RANDOM_CURRENCY && top.is_some_and(|t| total >= t * 0.999);
                    (vec![(v, u)], eligible)
                }
                (None, Some(b)) => {
                    let (vb, ub) = coin(b, market.divine);
                    (vec![(format!("до {vb}"), ub)], false)
                }
                (None, None) => return None,
            };
            Some(Tag { on: (book.0, book.1 + p.found.y, book.2, p.found.h), lines, best: is_best })
        })
        .collect()
}
