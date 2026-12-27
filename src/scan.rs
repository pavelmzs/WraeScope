//! Список цен для книги «Рунотворческие комбинации» в экспедиции: в каждой строке справа награда.
//! Здесь только разбор прочитанного текста; снимок экрана и само чтение — в `win/ocr.rs`.
//!
//! Распознавание ошибается в отдельных буквах, поэтому названия сверяются с базой с небольшим допуском.
//! Если подходят два названия почти одинаково, не берём ни одного: пропуск лучше чужой цены.

use crate::eval::trade_category;
use crate::pack::{Ns, Pack};
use crate::price::Market;
use crate::uniq::Quote;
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
    /// Цена одной штуки в ex. None — не известна.
    pub each: Option<f32>,
    /// Сделок так мало, что цене верить нельзя.
    pub thin: bool,
    /// Цена не с биржи, а по лотам trade2: умение или уникальная вещь.
    pub lots: bool,
    /// Такого никто не продаёт.
    pub unsold: bool,
}

impl Priced {
    pub fn total(&self) -> Option<f32> {
        self.each.map(|e| e * self.found.count as f32)
    }
}

/// Быстрая (< 1 мс) проверка сырого BGRA-снимка области книги до запуска WinRT OCR:
/// есть ли в правой текстовой части хотя бы одна светлая тёплая пергаментная полоса.
/// Тёмный тайник (перекрывается с областью книги слева) отсекается мгновенно без запуска OCR.
pub fn looks_like_book(bgra: &[u8], w: usize, h: usize) -> bool {
    if w < 40 || h < 40 || bgra.len() < w * h * 4 {
        return false;
    }
    let (x0, x1) = (w * 45 / 100, w * 96 / 100);
    let span = x1.saturating_sub(x0);
    if span < 16 {
        return false;
    }
    let thick = (h / 50).max(3);
    let mut run = 0usize;
    for y in 0..h {
        let mut warm = 0usize;
        for x in x0..x1 {
            let p = &bgra[(y * w + x) * 4..][..3];
            let (b, g, r) = (p[0], p[1], p[2]);
            // тёплая светлая бумага пергамента: R >= G >= B (с небольшим допуском на шум/сжатие)
            if r >= 130 && g >= 115 && b >= 85 && r as i32 + 8 >= g as i32 && g as i32 + 8 >= b as i32 && (r as i32 - b as i32) <= 75 {
                warm += 1;
            }
        }
        if warm * 10 >= span * 4 {
            run += 1;
            if run >= thick {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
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
/// Камни умений отдельно: книга пишет их по-своему, «Уровень умения 20: Отталкивание».
pub struct Names {
    list: Vec<Name>,
    exact: HashMap<Vec<char>, usize>,
    skills: Vec<Name>,
    supports: Vec<Name>,
}

/// Связка веризия. Её нет ни на бирже, ни в списке предметов trade2: сразу превращается в веризий.
const PILE: [&str; 2] = ["Verisium Pile", "Груда веризия"];

/// Ближайшее название, если оно одно такое.
fn closest<'a>(list: &'a [Name], key: &[char]) -> Option<&'a Name> {
    let max = (key.len() / 8).min(3);
    // уровень камня и подобные числа обязаны совпасть полностью
    let digits = |k: &[char]| k.iter().filter(|c| c.is_ascii_digit()).collect::<String>();
    let mine = digits(key);
    let (mut best, mut second) = ((max + 1, None::<&Name>), max + 2);
    for n in list {
        let d = distance(key, &n.key, max + 1);
        if d < best.0 && digits(&n.key) == mine {
            second = best.0.max(d);
            best = (d, Some(n));
        } else if d < second && best.1.is_none_or(|b| b.en != n.en) {
            second = d;
        }
    }
    best.1.filter(|_| second > best.0)
}

impl Names {
    pub fn new(pack: &Pack, market: &Market) -> Names {
        let mut n = Names { list: vec![], exact: HashMap::new(), skills: vec![], supports: vec![] };
        for show in PILE {
            n.exact.insert(skeleton(show), n.list.len());
            n.list.push(Name { key: skeleton(show), en: PILE[0].into(), show: show.into() });
        }
        for e in pack.entries() {
            if e.ns == Ns::Gem && !e.category.starts_with("Uncut") {
                let to = if e.category.starts_with("Support") { &mut n.supports } else { &mut n.skills };
                to.extend([e.en, e.ru].map(|show| Name { key: skeleton(show), en: e.en.into(), show: show.into() }));
            }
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
        if key.len() < 8 { None } else { closest(&self.list, &key) }
    }

    /// «Миал руна барьера»: испорчено только первое слово, остальные совпали. Выбор тогда лишь между «Малая»,
    /// «Большая» и подобными, поэтому ошибок в этом слове можно простить больше, чем во всём названии.
    fn tier(&self, words: &[&Word]) -> Option<&Name> {
        let (first, rest) = words.split_first()?;
        let first = skeleton(&first.text);
        let rest = skeleton(&rest.iter().map(|w| w.text.as_str()).collect::<String>());
        if first.len() < 4 || rest.len() < 8 {
            return None;
        }
        let mut near: Vec<(usize, &Name)> = self.list.iter().filter(|n| n.key.len() > rest.len() && n.key.ends_with(&rest)).map(|n| (distance(&first, &n.key[..n.key.len() - rest.len()], 9), n)).collect();
        near.sort_by_key(|x| x.0);
        let (d, n) = *near.first()?;
        let word = n.key.len() - rest.len();
        (d <= 3 && d * 5 <= word * 3 && near.iter().skip(1).all(|x| x.1.en == n.en || x.0 >= d + 2)).then_some(n)
    }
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
        let n = closest(&names.skills, &skeleton(&text));
        let show = n.map_or(text.as_str(), |n| &n.show);
        let name = if russian(show) { format!("Уровень умения {level}: {show}") } else { format!("Skill Level {level}: {show}") };
        return Some(row(i, n.map_or(String::new(), |n| format!("{} (Level {level})", n.en)), name));
    }
    let support = |i: usize, n: &Name| row(i, format!("{} (Support)", n.en), format!("{}: {}", if russian(&n.show) { "Поддержка" } else { "Support" }, n.show));
    let head = |w: &Word| ["Поддержка", "Support"].iter().map(|s| skeleton(s)).any(|s| distance(&skeleton(&w.text), &s, 2) <= 2);
    if let Some(i) = words.iter().position(|w| head(w)) {
        let text: String = words[i + 1..].iter().map(|w| w.text.as_str()).collect();
        if let Some(n) = closest(&names.supports, &skeleton(&text)) {
            return Some(support(i, n));
        }
    }
    // начало строки закрыл чат игры: «Поддер*****Сотрясающие руны». Конец прочитан без ошибок, этого хватает
    let key = skeleton(&words.iter().map(|w| w.text.as_str()).collect::<String>());
    let n = names.supports.iter().filter(|n| right && n.key.len() >= 10 && key.ends_with(&n.key)).max_by_key(|n| n.key.len())?;
    Some(support(0, n))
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
    let at_edge = |p: &[Word]| edge.contains(&p.last().map_or(0.0, |w| w.x + w.w));
    let tier = |p: &[&Word]| {
        let n = p.last().and_then(|w| count(&w.text));
        let name = names.tier(&p[..p.len() - n.is_some() as usize])?;
        Some(Found { en: name.en.clone(), name: name.show.clone(), count: n.unwrap_or(1), unsure: false, counted: n.is_some(), x: p[0].x, y: p[0].y, h: p[0].h })
    };
    for (i, p) in parts.iter().enumerate() {
        let words: Vec<&Word> = p.iter().collect();
        // умение с нечитаемым названием тоже остаётся в списке, но без цены
        if let Some(mut f) = read(names, &words).or_else(|| gem(names, &words, at_edge(p))).or_else(|| tier(&words)) {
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
/// Если открыта уже другая книга, прежние строки в список не попадают. `bar` — у книги видна полоса прокрутки.
pub fn merge(old: Vec<Found>, new: Vec<Found>, bar: bool) -> Vec<Found> {
    // длина самой длинной общей последовательности для хвостов обоих списков
    let mut len = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            len[i][j] = if old[i].same(&new[j]) { len[i + 1][j + 1] + 1 } else { len[i + 1][j].max(len[i][j + 1]) };
        }
    }
    // Прокрутка даёт соседние страницы: общие строки идут подряд, а новые стоят только с одной стороны от них.
    // `skip` — строки, которые этому противоречат: пропущенные внутри общей части или разные на одном месте.
    let (mut common, mut skip, mut gap) = (0, 0, (0usize, 0usize));
    let (mut i, mut j, mut out) = (0, 0, vec![]);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i].same(&new[j]) {
            skip += if common == 0 { gap.0.min(gap.1) } else { gap.0.max(gap.1) };
            (common, gap) = (common + 1, (0, 0));
            out.push(if old[i].unsure { new[j].clone() } else { old[i].clone() });
            (i, j) = (i + 1, j + 1);
        } else if i < old.len() && (j == new.len() || len[i + 1][j] >= len[i][j + 1]) {
            out.push(old[i].clone());
            gap.0 += 1;
            i += 1;
        } else {
            out.push(new[j].clone());
            gap.1 += 1;
            j += 1;
        }
    }
    skip += gap.0.min(gap.1);
    // без полосы прокрутки книга видна целиком: все её строки могли найтись в прежней и случайно
    let whole = common == new.len() && !bar;
    // одна общая строка — чаще совпадение: «Сфера возвышения (1)» есть во многих книгах
    let few = common < if bar && skip == 0 { 1 } else { 2 };
    if few || skip * 3 > common || whole {
        return new;
    }
    out
}

/// Видна ли справа от строк книги полоса прокрутки. `px` — снимок игры в BGRA.
/// Ползунок — ровная тёмная полоска со светлыми краями, а на её месте в короткой книге пёстрый рисунок переплёта.
pub fn bar(px: &[u8], w: usize, h: usize) -> bool {
    let k = h as f32;
    let at = |x: f32, y: usize| {
        let i = (y * w + (x * k) as usize) * 4;
        px.get(i..i + 3).map_or(0, |p| p.iter().copied().max().unwrap_or(0)) as i32
    };
    if (0.525 * k) as usize >= w {
        return false;
    }
    let thumb = |y: usize| {
        let mid = [0.5135, 0.5150, 0.5165, 0.5180].map(|x| at(x, y));
        let (low, high) = (mid.iter().min().unwrap_or(&0), mid.iter().max().unwrap_or(&0));
        let side = |xs: [f32; 3]| xs.iter().map(|x| at(*x, y)).max().unwrap_or(0);
        high - low <= 14 && side([0.5110, 0.5118, 0.5126]) > high + 25 && side([0.5190, 0.5198, 0.5206]) > high + 25
    };
    let rows = (0.12 * k) as usize..(0.66 * k) as usize;
    let all = rows.len();
    rows.filter(|&y| thumb(y)).count() * 10 > all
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
    pub fn vague(&self) -> bool {
        self.en.is_empty() && !general(&self.name)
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
        let each = market.get(&f.en);
        let q = if each.is_none() { quote(&f.en) } else { None };
        let sold = q.as_ref().map(|q| q.low).filter(|p| *p > 0.0);
        Priced { each: each.or(sold), thin: market.thin(&f.en), lots: sold.is_some(), unsold: f.en == PILE[0] || q.is_some() && sold.is_none(), found: f.clone() }
    };
    found.iter().map(one).collect()
}

/// Самая выгодная строка.
pub fn best(list: &[Priced]) -> Option<usize> {
    (0..list.len()).filter(|&i| list[i].each.is_some()).max_by(|&a, &b| list[a].total().unwrap_or(0.0).total_cmp(&list[b].total().unwrap_or(0.0)).then(b.cmp(&a)))
}
