//! Список цен для книги «Рунотворческие комбинации» в экспедиции: в каждой строке справа награда.
//! Здесь только разбор прочитанного текста; снимок экрана и само чтение — в `win/ocr.rs`.
//!
//! Распознавание ошибается в отдельных буквах, поэтому названия сверяются с базой с небольшим допуском.
//! Если подходят два названия почти одинаково, не берём ни одного: пропуск лучше чужой цены.

use crate::eval::trade_category;
use crate::pack::{Ns, Pack};
use crate::price::Market;
use std::collections::HashMap;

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

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Пусто — строка книги без определённого предмета, например «Уникальный шлем».
    pub en: String,
    /// Название на том языке, на котором его прочитали.
    pub name: String,
    pub count: u32,
    /// Рядом с названием было число без «x» и скобок: возможно, это количество.
    pub unsure: bool,
    /// Сколько раз такая строка встретилась на экране.
    pub seen: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Priced {
    pub found: Found,
    /// Цена одной штуки в ex. None — на бирже этого нет.
    pub each: Option<f32>,
    /// Сделок так мало, что цене верить нельзя.
    pub thin: bool,
}

impl Priced {
    pub fn total(&self) -> Option<f32> {
        self.each.map(|e| e * self.found.count as f32)
    }
}

/// Тёмные буквы на светлой бумаге: контраст растягивается, пятна и рисунок пергамента уходят в белое.
/// Мелкие экраны увеличиваются вдвое, иначе буквы слишком малы для распознавания.
pub fn prepare(bgra: &[u8], w: usize, h: usize, max_side: usize) -> Gray {
    let src: Vec<u8> = bgra.chunks_exact(4).take(w * h).map(|p| ((p[0].max(p[1]).max(p[2]) as i32 - 50) * 255 / 100).clamp(0, 255) as u8).collect();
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

/// Общий вид для сравнения: без пробелов и знаков, похожие русские и латинские буквы одинаковы.
fn skeleton(s: &str) -> Vec<char> {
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

/// Число правок между словами; если их больше `max`, вернёт `max + 1`.
fn distance(a: &[char], b: &[char], max: usize) -> usize {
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

struct Name {
    key: Vec<char>,
    en: String,
    show: String,
}

/// Все названия, у которых бывает цена: биржевые товары и уникальные вещи, на двух языках.
pub struct Names {
    list: Vec<Name>,
    exact: HashMap<Vec<char>, usize>,
}

impl Names {
    pub fn new(pack: &Pack, market: &Market) -> Names {
        let mut n = Names { list: vec![], exact: HashMap::new() };
        for e in pack.entries() {
            let keep = match e.ns {
                Ns::Unique => true,
                Ns::Gem => market.get(e.en).is_some(),
                Ns::Item => market.get(e.en).is_some() || trade_category(e.category).is_none(),
            };
            if !keep {
                continue;
            }
            for show in [e.en, e.ru] {
                let key = skeleton(show);
                if key.len() >= 4 && !n.exact.contains_key(&key) {
                    n.exact.insert(key.clone(), n.list.len());
                    n.list.push(Name { key, en: e.en.into(), show: show.into() });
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
        let max = (key.len() / 8).min(3);
        if key.len() < 8 {
            return None;
        }
        // уровень камня и подобные числа обязаны совпасть полностью
        let digits = |k: &[char]| k.iter().filter(|c| c.is_ascii_digit()).collect::<String>();
        let mine = digits(&key);
        let (mut best, mut second) = ((max + 1, None), max + 2);
        for n in &self.list {
            let d = distance(&key, &n.key, max + 1);
            if d < best.0 && digits(&n.key) == mine {
                second = best.0.max(d);
                best = (d, Some(n));
            } else if d < second && best.1.is_none_or(|b| b.en != n.en) {
                second = d;
            }
        }
        best.1.filter(|_| second > best.0)
    }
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

/// «3 x» и «(1 250)» двумя словами — тоже количество: склеить в одно. «удачи(1)» — наоборот, разрезать.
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
            let near = w.x - (p.x + p.w) < w.h.max(p.h);
            let open = p.text.starts_with('(') && !p.text.ends_with(')') && w.text.ends_with(')');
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

fn read(names: &Names, words: &[&Word]) -> Option<Found> {
    // остатки значков рядом с названием распознаются как одна-две буквы, их можно отбросить
    let junk = |w: &Word| w.text.chars().filter(|c| c.is_alphanumeric()).count() <= 2;
    for drop in 0..=4usize {
        for head in 0..=drop {
            let tail = drop - head;
            if drop >= words.len() || head > 3 || tail > 3 {
                continue;
            }
            let (a, rest) = words.split_at(head);
            let (mid, b) = rest.split_at(rest.len() - tail);
            let side: Vec<&&Word> = a.iter().chain(b).collect();
            let n = side.iter().find_map(|w| count(&w.text));
            if !side.iter().all(|w| junk(w) || count(&w.text).is_some() || number(&w.text).is_some()) {
                continue;
            }
            let text = mid.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            if let Some(f) = names.find(&text) {
                let bare = side.iter().any(|w| w.text.chars().any(|c| c.is_ascii_digit()) && number(&w.text).is_some_and(|n| n > 1));
                return Some(Found { en: f.en.clone(), name: f.show.clone(), count: n.unwrap_or(1), unsure: n.is_none() && bare, seen: 1 });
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
    let mut add = |f: Found| match out.iter_mut().find(|o| o.same(&f)) {
        Some(o) => o.seen += 1,
        None => out.push(f),
    };
    for (i, p) in parts.iter().enumerate() {
        if let Some(f) = read(names, &p.iter().collect::<Vec<_>>()) {
            used[i] = true;
            add(f);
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
                add(f);
            }
        }
    }
    // остальные строки книги показать без цены, чтобы было видно: их прочитали, но биржа такого не знает
    for (i, p) in parts.iter().enumerate() {
        let right = p.last().map_or(0.0, |w| w.x + w.w);
        // обломки рамки по краям строки не нужны
        let word = |w: &Word| w.text.chars().filter(|c| c.is_alphabetic()).count() >= 2 || count(&w.text).is_some();
        let from = p.iter().position(word).unwrap_or(0);
        let to = p.iter().rposition(word).map_or(p.len(), |i| i + 1);
        let text = p[from..to].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        if !used[i] && edge.contains(&right) && text.chars().filter(|c| c.is_alphabetic()).count() >= 6 && !unknown(&p[from..to], &text) {
            add(Found { en: String::new(), name: text, count: 1, unsure: false, seen: 1 });
        }
    }
    out
}

/// Строка «Неизвестно»: награда ещё не открыта. Она написана рукописным шрифтом и читается с ошибками
/// («НечСесжно»), поэтому узнаём её по виду: количества «(1)» нет, а слово одно или похоже на «Неизвестно».
fn unknown(words: &[Word], text: &str) -> bool {
    if words.iter().any(|w| count(&w.text).is_some()) || general(text) {
        return false;
    }
    let key = skeleton(text);
    words.len() == 1 || ["Неизвестно", "Unknown"].iter().map(|s| skeleton(s)).any(|s| distance(&key, &s, s.len() / 2) <= s.len() / 2)
}

/// Общая награда без имени: «Уникальный шлем».
fn general(s: &str) -> bool {
    let s = s.to_lowercase();
    ["уникальн", "редк", "unique", "rare"].iter().any(|w| s.contains(w))
}

/// Книгу прокрутили и прочитали ещё раз: добавить новые строки к прежним.
pub fn merge(old: Vec<Found>, new: Vec<Found>) -> Vec<Found> {
    let mut out = old;
    for f in new {
        match out.iter_mut().find(|o| o.same(&f)) {
            Some(o) => o.seen = o.seen.max(f.seen),
            None => out.push(f),
        }
    }
    out
}

impl Found {
    /// Строка прочитана верно: предмет из базы или понятная общая награда. По этому выбирается язык.
    pub fn clear(&self) -> bool {
        !self.en.is_empty() || general(&self.name)
    }

    fn same(&self, o: &Found) -> bool {
        self.en == o.en && self.count == o.count && self.unsure == o.unsure && (!self.en.is_empty() || skeleton(&self.name) == skeleton(&o.name))
    }
}

/// От самой дорогой строки к самой дешёвой; без цены — в конце.
pub fn price(market: &Market, found: &[Found]) -> Vec<Priced> {
    let mut v: Vec<Priced> = found.iter().map(|f| Priced { each: market.get(&f.en), thin: market.thin(&f.en), found: f.clone() }).collect();
    v.sort_by(|a, b| b.total().unwrap_or(-1.0).total_cmp(&a.total().unwrap_or(-1.0)));
    v
}
