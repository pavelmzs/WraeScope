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
    // «(З)» с буквой вместо цифры — всё ещё количество. Внутри названия оно сошло бы за опечатку и пропало;
    // а «20)» из «(Level 20)» — часть названия
    let amount = |w: &Word| {
        let (open, close) = (w.text.starts_with('('), w.text.ends_with(')'));
        junk(w) && (open && close || (open || close) && !w.text.chars().any(|c| c.is_ascii_digit()))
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
            if !side.iter().all(|w| junk(w) || count(&w.text).is_some() || number(&w.text).is_some()) {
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
    for (i, p) in parts.iter().enumerate() {
        if let Some(mut f) = read(names, &p.iter().collect::<Vec<_>>()) {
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
        let right = p.last().map_or(0.0, |w| w.x + w.w);
        // обломки рамки по краям строки не нужны
        let word = |w: &Word| w.text.chars().filter(|c| c.is_alphabetic()).count() >= 2 || count(&w.text).is_some();
        let from = p.iter().position(word).unwrap_or(0);
        let to = p.iter().rposition(word).map_or(p.len(), |i| i + 1);
        let text = p[from..to].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        if !used[i] && edge.contains(&right) && text.chars().filter(|c| c.is_alphabetic()).count() >= 6 && !unknown(&p[from..to], &text) {
            out.push(Found { en: String::new(), name: text, count: 1, unsure: false, counted: false, x: p[from].x, y: p[from].y, h: p[from].h });
        }
    }
    out.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)).then(a.x.total_cmp(&b.x)));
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

/// Книгу прокрутили и прочитали ещё раз: общие строки остаются на месте, новые встают до или после них, как в книге.
pub fn merge(old: Vec<Found>, new: Vec<Found>) -> Vec<Found> {
    // длина самой длинной общей последовательности для хвостов обоих списков
    let mut len = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            len[i][j] = if old[i].same(&new[j]) { len[i + 1][j + 1] + 1 } else { len[i + 1][j].max(len[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, vec![]);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i].same(&new[j]) {
            out.push(if old[i].unsure { new[j].clone() } else { old[i].clone() });
            (i, j) = (i + 1, j + 1);
        } else if i < old.len() && (j == new.len() || len[i + 1][j] >= len[i][j + 1]) {
            out.push(old[i].clone());
            i += 1;
        } else {
            out.push(new[j].clone());
            j += 1;
        }
    }
    out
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

    fn same(&self, o: &Found) -> bool {
        self.en == o.en && (self.count == o.count || self.unsure || o.unsure) && (!self.en.is_empty() || skeleton(&self.name) == skeleton(&o.name))
    }
}

/// Цены строк в том же порядке, что в книге.
pub fn price(market: &Market, found: &[Found]) -> Vec<Priced> {
    found.iter().map(|f| Priced { each: market.get(&f.en), thin: market.thin(&f.en), found: f.clone() }).collect()
}

/// Самая выгодная строка.
pub fn best(list: &[Priced]) -> Option<usize> {
    (0..list.len()).filter(|&i| list[i].each.is_some()).max_by(|&a, &b| list[a].total().unwrap_or(0.0).total_cmp(&list[b].total().unwrap_or(0.0)).then(b.cmp(&a)))
}
