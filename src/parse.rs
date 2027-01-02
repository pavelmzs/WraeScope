//! Разбор текста предмета, который игра кладёт в буфер (Ctrl+Alt+C, русский или английский клиент).

use crate::pack::{norm, Entry, Ns, Pack};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rarity {
    Normal,
    Magic,
    Rare,
    Unique,
    Gem,
    Currency,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Explicit,
    Implicit,
    Fractured,
    Desecrated,
    Crafted,
    Enchant,
    Rune,
    /// «Дарует умение: Лужа крови 19 уровня»
    Skill,
}

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Explicit => "explicit",
            Kind::Implicit => "implicit",
            Kind::Fractured => "fractured",
            Kind::Desecrated => "desecrated",
            Kind::Crafted => "crafted",
            Kind::Enchant => "enchant",
            Kind::Rune => "rune",
            Kind::Skill => "skill",
        }
    }
    /// Свойства, которые вместе дают одно число в поиске по explicit.
    pub fn is_affix(self) -> bool {
        matches!(self, Kind::Explicit | Kind::Fractured | Kind::Desecrated | Kind::Crafted)
    }
}

#[derive(Clone, Debug)]
pub struct Found {
    pub off: u32,
    /// Другой стат с точно таким же текстом, если по предмету их не различить.
    pub twin: Option<u32>,
    pub value: Option<f32>,
    pub lo: f32,
    pub hi: f32,
    pub negate: bool,
    pub option: i32,
    pub decimal: bool,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    pub kind: Kind,
    pub tier: Option<u32>,
    pub suffix: Option<bool>,
    /// Порядковый номер `{ ... }`-заголовка, из которого пришла строка (0 — заголовка не было).
    /// У обеих строк гибридного аффикса номер одинаковый.
    pub mod_id: u16,
    pub found: Option<Found>,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub russian: bool,
    pub rarity: Rarity,
    pub name: String,
    pub base: String,
    pub base_en: String,
    /// Имя уникального предмета на английском, если распознан.
    pub unique_en: Option<String>,
    pub category: String,
    pub trade_tag: String,
    pub tagset: u32,
    pub base_armour: [f32; 3],
    pub is_gem: bool,
    pub ilvl: u32,
    pub req_level: u32,
    pub quality: f32,
    pub stack: u32,
    pub gem_level: u32,
    pub sockets: u32,
    pub corrupted: bool,
    pub double_corrupted: bool,
    pub exceptional: bool,
    pub mirrored: bool,
    pub sanctified: bool,
    pub unidentified: bool,
    /// Число заглушек Бездны, без уже раскрытых свойств.
    pub unrevealed: u8,
    pub skill_level: u32,
    /// Игра показала разброс и тиры (Ctrl+Alt+C). Иначе не понять, какое число постоянное, а какое выпало.
    pub detailed: bool,
    /// Сколько префиксов и суффиксов занято на предмете (только при Ctrl+Alt+C, по заголовкам `{ ... }`).
    pub prefixes: Option<u8>,
    pub suffixes: Option<u8>,
    pub phys: f32,
    pub ele: f32,
    pub chaos: f32,
    pub aps: f32,
    pub crit: f32,
    pub armour: f32,
    pub evasion: f32,
    pub es: f32,
    /// Рунический барьер: есть у основ «Руннокованый» и «Рунномастерский».
    pub ward: f32,
    pub block: f32,
    pub spirit: f32,
    pub map_tier: u32,
    /// Итоги путевого камня из шапки: редкость предметов, размер групп, редкость, эффективность монстров, шанс выпадения камня.
    pub map: [f32; 5],
    pub area_level: u32,
    /// Заряды плитки Предтеч (`17 uses remaining` / `Осталось применений: 17`). `None` — не распознано.
    pub tablet_uses: Option<u8>,
    pub tablet_max_uses: Option<u8>,
    pub lines: Vec<Line>,
}

/// Строка начинается с одной из меток (английской или русской) — вернуть остаток.
fn after<'a>(l: &'a str, labels: &[&str]) -> Option<&'a str> {
    labels.iter().find_map(|p| {
        let r = l.strip_prefix(p)?.trim_start();
        r.strip_prefix(':').map(str::trim)
    })
}

/// Число из строки свойства: "1,043", "5.00%", "5,00%", "+20%", "1 043".
fn numbers(s: &str) -> Vec<f32> {
    let c: Vec<char> = s.chars().map(|c| if c == '\u{a0}' || c == '\u{202f}' { ' ' } else { c }).collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut n = String::new();
        while i < c.len() {
            let digits = |from: usize| c[from.min(c.len())..].iter().take_while(|x| x.is_ascii_digit()).count();
            if c[i].is_ascii_digit() {
                n.push(c[i]);
            } else if (c[i] == ',' || c[i] == ' ') && digits(i + 1) == 3 && !n.contains('.') {
                // разделитель тысяч
            } else if (c[i] == '.' || c[i] == ',') && digits(i + 1) > 0 && !n.contains('.') {
                n.push('.');
            } else {
                break;
            }
            i += 1;
        }
        out.push(n.parse().unwrap_or(0.0));
    }
    out
}

fn first(s: &str) -> f32 {
    numbers(s).first().copied().unwrap_or(0.0)
}

/// "27-36 (fire), 9-13 (cold)" -> сумма средних.
fn damage(s: &str) -> f32 {
    let mut total = 0.0;
    // запятая между диапазонами всегда с пробелом, внутри числа без него
    for part in s.split(", ") {
        let n = numbers(&part.replace(" - ", "-"));
        match n.len() {
            0 => {}
            1 => total += n[0],
            _ => total += (n[0] + n[1]) / 2.0,
        }
    }
    total
}

struct Num {
    start: usize,
    end: usize,
    lit: String,
    val: f32,
    lo: Option<f32>,
    hi: Option<f32>,
    decimal: bool,
}

/// Находит числа вида 34(30-39), +12, -5(-7--3), 7.59(7-7.9), 1 234(1 000 – 1 500), 1,234.5.
fn scan(line: &str) -> Vec<Num> {
    let is_dash = |c: char| matches!(c, '-' | '–' | '−');
    let skip_ws = |mut j: usize| -> usize {
        for (off, ch) in line[j..].char_indices() {
            if !matches!(ch, ' ' | '\t' | '\u{a0}' | '\u{202f}') {
                return j + off;
            }
        }
        j = line.len();
        j
    };
    let num = |start: usize| -> Option<(usize, f32, bool)> {
        let mut j = start;
        let mut neg = false;
        if let Some(ch) = line[j..].chars().next() {
            if ch == '+' {
                j += ch.len_utf8();
            } else if ch == '-' || ch == '−' {
                neg = true;
                j += ch.len_utf8();
            }
        }
        let mut clean = String::new();
        if neg {
            clean.push('-');
        }
        let mut digits = 0usize;
        let mut group_left = 0usize;
        let mut has_thousands = false;
        let mut first_digit: Option<char> = None;
        let mut decimal = false;
        while j < line.len() {
            let ch = line[j..].chars().next()?;
            if ch.is_ascii_digit() {
                if first_digit.is_none() {
                    first_digit = Some(ch);
                }
                clean.push(ch);
                digits += 1;
                group_left += 1;
                j += 1;
                continue;
            }
            if matches!(ch, ' ' | '\u{a0}' | '\u{202f}' | ',') {
                let valid_left = group_left > 0 && group_left <= 3 && !(!has_thousands && group_left == 1 && first_digit == Some('0'));
                if valid_left {
                    let after = &line[j + ch.len_utf8()..];
                    let mut it = after.chars();
                    let d3 = matches!((it.next(), it.next(), it.next()), (Some(a), Some(b), Some(c)) if a.is_ascii_digit() && b.is_ascii_digit() && c.is_ascii_digit());
                    let fourth_digit = it.next().is_some_and(|c| c.is_ascii_digit());
                    if d3 && !fourth_digit {
                        clean.push_str(&after[..3]);
                        digits += 3;
                        group_left = 3;
                        has_thousands = true;
                        j += ch.len_utf8() + 3;
                        continue;
                    }
                }
            }
            if ch == '.' || ch == ',' {
                let after = &line[j + ch.len_utf8()..];
                if after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    decimal = true;
                    clean.push('.');
                    j += ch.len_utf8();
                    while j < line.len() {
                        let d = line[j..].chars().next()?;
                        if d.is_ascii_digit() {
                            clean.push(d);
                            digits += 1;
                            j += 1;
                        } else {
                            break;
                        }
                    }
                }
            }
            break;
        }
        if digits == 0 {
            return None;
        }
        let v = clean.parse::<f32>().ok()?;
        Some((j, v, decimal))
    };

    let mut out: Vec<Num> = vec![];
    let mut i = 0usize;
    let mut prev: Option<char> = None;
    while i < line.len() {
        let ch = line[i..].chars().next().unwrap();
        let prev_ok = prev.is_none_or(|p| !(p.is_ascii_digit() || p == ')'));
        if !prev_ok || !(ch.is_ascii_digit() || ch == '+' || ch == '-' || ch == '−') {
            prev = Some(ch);
            i += ch.len_utf8();
            continue;
        }
        let Some((mut end, val, decimal)) = num(i) else {
            prev = Some(ch);
            i += ch.len_utf8();
            continue;
        };
        let lit = line[i..end].to_string();
        let (mut lo, mut hi) = (None, None);
        if line[end..].starts_with('(') {
            let p1 = skip_ws(end + 1);
            if let Some((j0, a, _)) = num(p1) {
                let j = skip_ws(j0);
                if line[j..].starts_with(')') {
                    (lo, hi, end) = (Some(a), Some(a), j + 1);
                } else if let Some(dch) = line[j..].chars().next().filter(|c| is_dash(*c)) {
                    let p2 = skip_ws(j + dch.len_utf8());
                    if let Some((k0, z, _)) = num(p2) {
                        let k = skip_ws(k0);
                        if line[k..].starts_with(')') {
                            (lo, hi, end) = (Some(a), Some(z), k + 1);
                        }
                    }
                }
            }
        }
        out.push(Num { start: i, end, lit, val, lo, hi, decimal });
        prev = line[..end].chars().next_back();
        i = end;
    }
    out
}

fn is_armour(c: &str) -> bool {
    matches!(c, "Body Armour" | "Helmet" | "Gloves" | "Boots" | "Shield" | "TowerShield" | "Focus" | "Buckler" | "Targe" | "CrestShield")
}
pub fn is_weapon(c: &str) -> bool {
    matches!(
        c,
        "One Hand Mace" | "Two Hand Mace" | "Warstaff" | "Bow" | "Spear" | "Crossbow" | "Two Hand Sword" | "One Hand Sword" | "Talisman"
            | "Dagger" | "Staff" | "Wand" | "Flail" | "Two Hand Axe" | "One Hand Axe" | "Sceptre" | "Claw"
    )
}

/// Подходит ли условие вроде "ARMOUR", "Jewel" или "rune:Body Armour" к предмету.
fn cond_rank(cond: &str, kind: Kind, item: &Item) -> i32 {
    if cond.is_empty() {
        return 1;
    }
    let (k, c) = cond.split_once(':').unwrap_or(("", cond));
    if !k.is_empty() && k != kind.id() {
        return 0;
    }
    let squash = |s: &str| s.replace(' ', "").to_lowercase();
    let ok = match c {
        "ARMOUR" => is_armour(&item.category),
        "WEAPON" => is_weapon(&item.category),
        "LOCAL" => is_weapon(&item.category) || is_armour(&item.category),
        "Unique" => item.rarity == Rarity::Unique,
        "Rare" => item.rarity == Rarity::Rare,
        "Magic" => item.rarity == Rarity::Magic,
        c => squash(c) == squash(&item.category) || squash(c) == squash(&item.base_en) || item.unique_en.as_deref() == Some(c),
    };
    if ok { 2 } else { 0 }
}

/// Уникальные вещи, у которых из двух статов с одинаковым текстом стоит не тот, что положен виду вещи:
/// общий вместо местного или стат жезла на посохе. Проверено поиском на trade2. Пустое имя — любая уникальная вещь:
/// «ко всем характеристикам» у уникального оружия всегда общее, под местным кодом на сайте нет ни одной.
const ODD: &[(&str, &str)] = &[
    ("", "explicit.stat_1379411836"),
    ("Dusk Vigil", "explicit.stat_586295982"),
    ("The Celestial Brace", "explicit.stat_4147897060"),
];

fn odd(item: &Item, ids: &str) -> bool {
    let name = item.unique_en.as_deref();
    item.rarity == Rarity::Unique && ODD.iter().any(|(n, id)| (n.is_empty() || name == Some(*n)) && ids.split(' ').any(|i| i == *id))
}

/// Ищет строку в базе, подставляя # вместо чисел (часть чисел бывает частью самого текста).
fn match_line(pack: &Pack, text: &str, kind: Kind, item: &Item) -> Option<Found> {
    let nums = scan(text);
    let n = nums.len().min(6);
    let mut masks: Vec<u32> = (0..1u32 << n).collect();
    masks.sort_by_key(|m| m.count_ones());
    // Строка целиком есть в базе как она есть, вместе с числами («раз в 4 секунды восстанавливает 4 здоровья»):
    // это другой стат, чем похожий шаблон с решётками, и на сайте у него свой код.
    if !nums.is_empty() && nums.iter().all(|x| x.lo.is_none()) {
        if let Some(i) = masks.iter().position(|m| m.count_ones() as usize == n) {
            let whole = pack.stats(&norm(text)).any(|m| !m.stat.en.contains('#') && m.option == 0 && m.stat.id(kind.id()).is_some());
            if whole {
                masks.swap(0, i);
            }
        }
    }
    let mut second = None;
    for mask in masks {
        let mut s = String::with_capacity(text.len());
        let mut pos = 0;
        for (i, x) in nums.iter().enumerate() {
            s.push_str(&text[pos..x.start]);
            if i < n && mask & (1 << i) == 0 {
                s.push('#')
            } else {
                s.push_str(&x.lit)
            }
            pos = x.end;
        }
        s.push_str(&text[pos..]);
        let s = norm(&s);
        let mut best: Option<(i32, crate::pack::StatMatch)> = None;
        let mut twin = None;
        for m in pack.stats(&s) {
            let own = m.stat.id(kind.id()).is_some();
            // текст бывает общим у двух статов: тот, у которого есть код для этого вида свойства, важнее условия
            let c = if own && odd(item, m.stat.ids) { 30 } else { cond_rank(m.cond, kind, item) * 10 };
            let r = if own && c > 0 { c + 105 } else if own { 5 } else { c };
            if r >= 5 && best.as_ref().map_or(true, |b| r > b.0) {
                best = Some((r, m));
                twin = None;
            } else if best.as_ref().is_some_and(|b| r == b.0 && r % 10 == 5 && b.1.stat.id(kind.id()) != m.stat.id(kind.id())) {
                twin = Some(m.off);
            }
        }
        let Some((rank, m)) = best else { continue };
        let v: Vec<&Num> = nums.iter().enumerate().filter(|(i, _)| *i < n && mask & (1 << i) == 0).map(|x| x.1).collect();
        let avg = |f: &dyn Fn(&Num) -> f32| v.iter().map(|x| f(x)).sum::<f32>() / v.len() as f32;
        let sign = if m.negate { -1.0 } else { 1.0 };
        let mut f = Found {
            off: m.off,
            twin,
            value: None,
            lo: 0.0,
            hi: 0.0,
            negate: m.negate,
            option: m.option,
            decimal: v.iter().any(|x| x.decimal || x.lo.is_some_and(|a| a.fract() != 0.0) || x.hi.is_some_and(|z| z.fract() != 0.0)),
        };
        if !v.is_empty() {
            f.value = Some(sign * avg(&|x| x.val));
            let (a, z) = (sign * avg(&|x| x.lo.unwrap_or(x.val)), sign * avg(&|x| x.hi.unwrap_or(x.val)));
            (f.lo, f.hi) = (a.min(z), a.max(z));
        }
        if let (None, Some(x), true) = (f.value, m.fixed, m.stat.en.contains('#')) {
            (f.value, f.lo, f.hi) = (Some(x), x, x);
        }
        if rank % 10 == 5 {
            return Some(f);
        }
        second.get_or_insert(f); // текст знаком, но для другого вида свойства
    }
    second
}

/// "{ Prefix Modifier "Merciless" (Tier: 1) — Damage }"
fn mod_header(l: &str) -> (Kind, Option<u32>, Option<bool>) {
    let head = l.trim_matches(|c| c == '{' || c == '}').split('—').next().unwrap_or("");
    let label = head.split('"').next().unwrap_or("").to_lowercase().replace('ё', "е");
    let has = |a: &str, b: &str| label.contains(a) || label.contains(b);
    let tail = head.rsplit('"').next().unwrap_or("");
    let tier = ["Tier:", "Уровень:", "Ранг:"].iter().find_map(|t| tail.split_once(t)).map(|x| first(x.1) as u32).filter(|t| *t > 0);
    let suffix = if has("prefix", "префикс") {
        Some(false)
    } else if has("suffix", "суффикс") {
        Some(true)
    } else {
        None
    };
    let kind = if has("fractured", "расколот") {
        Kind::Fractured
    } else if has("desecrated", "очерненн") {
        Kind::Desecrated
    } else if has("crafted", "ремесленн") {
        Kind::Crafted
    } else if has("implicit", "собственное") {
        Kind::Implicit
    } else if has("enhancement", "улучшение") || has("enchant", "зачаров") || has("deliri", "делир") || has("abyss", "бездн") {
        Kind::Enchant
    } else {
        Kind::Explicit
    };
    (kind, tier, suffix)
}

/// Снимает пометку " (rune)" в конце строки.
fn line_mark(l: &str) -> (&str, Option<Kind>) {
    const MARKS: &[(&str, Kind)] = &[
        ("(rune)", Kind::Rune),
        ("(added rune)", Kind::Rune),
        ("(enchant)", Kind::Enchant),
        ("(implicit)", Kind::Implicit),
        ("(fractured)", Kind::Fractured),
        ("(desecrated)", Kind::Desecrated),
        ("(crafted)", Kind::Crafted),
        ("(руна)", Kind::Rune),
        ("(зачарование)", Kind::Enchant),
        ("(собственное)", Kind::Implicit),
        ("(расколотое)", Kind::Fractured),
        ("(очернённое)", Kind::Desecrated),
        ("(ремесленное)", Kind::Crafted),
    ];
    let l = l.trim_end();
    for (m, k) in MARKS {
        if let Some(r) = l.strip_suffix(m) {
            return (r.trim_end(), Some(*k));
        }
    }
    (l, None)
}

fn strip_name(s: &str) -> &str {
    let mut s = s.trim();
    loop {
        if let Some(r) = s.strip_prefix("Superior ").or_else(|| s.strip_prefix("Exceptional ")) {
            s = r;
            continue;
        }
        if let Some(r) = s.strip_suffix(" высокого качества") {
            s = r;
            continue;
        }
        let mut cut = None;
        for p in ["Образцовый ", "Образцовая ", "Образцовое ", "Образцовые "] {
            if let Some(r) = s.strip_prefix(p) {
                cut = Some(r);
                break;
            }
        }
        if let Some(r) = cut {
            s = r;
            continue;
        }
        break;
    }
    s
}

fn is_exceptional_raw(raw_base: &str) -> bool {
    let s = raw_base.trim().strip_prefix("Superior ").unwrap_or(raw_base.trim());
    let s = s.strip_suffix(" высокого качества").unwrap_or(s).trim();
    s.starts_with("Exceptional ")
        || ["Образцовый ", "Образцовая ", "Образцовое ", "Образцовые "].iter().any(|p| s.starts_with(p))
}

fn parse_skill_level(line: &str) -> Option<u32> {
    if let Some((_, rest)) = line.split_once("Level ") {
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(v) = num.parse::<u32>() {
            return (v > 0).then_some(v);
        }
    }
    if let Some((before, _)) = line.split_once(" уровня") {
        let word = before.split_whitespace().last()?;
        if let Ok(v) = word.parse::<u32>() {
            return (v > 0).then_some(v);
        }
    }
    if let Some((_, rest)) = line.split_once("ур. ") {
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(v) = num.parse::<u32>() {
            return (v > 0).then_some(v);
        }
    }
    None
}

/// База внутри имени волшебного предмета: самый длинный кусок, который есть в базе.
fn magic_base<'a>(pack: &'a Pack, name: &str) -> Option<Entry<'a>> {
    let w: Vec<&str> = name.split_whitespace().collect();
    for len in (1..=w.len()).rev() {
        for s in 0..=w.len() - len {
            if let Some(e) = pack.item(Ns::Item, &w[s..s + len].join(" ")) {
                if !e.category.is_empty() && !matches!(e.category, "Currency" | "QuestItem") {
                    return Some(e);
                }
            }
        }
    }
    None
}

pub fn looks_like_item(text: &str) -> bool {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    ["Item Class:", "Класс предмета:", "Rarity:", "Редкость:"].iter().any(|p| t.starts_with(p))
}

pub fn parse(pack: &Pack, text: &str) -> Result<Item, String> {
    if !looks_like_item(text) {
        return Err("В буфере нет предмета из игры".into());
    }
    let text = text.trim_start_matches('\u{feff}').replace('\r', "");
    let mut sections: Vec<Vec<&str>> = text
        .split("\n--------")
        .map(|s| s.trim_start_matches('-').lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>())
        .filter(|s| !s.is_empty())
        .collect();
    let mut head = sections.remove(0);
    let cannot = |l: &&str| l.starts_with("You cannot use this item") || l.starts_with("Вы не можете использовать этот предмет");
    if head.iter().any(cannot) {
        head.retain(|l| !cannot(&l));
        if head.len() < 3 && !sections.is_empty() {
            head.extend(sections.remove(0));
        }
    }

    let mut russian = false;
    let mut rarity = Rarity::Other;
    let mut class = "";
    let mut names = vec![];
    for l in head {
        if let Some(v) = after(l, &["Item Class", "Класс предмета"]) {
            class = v;
            russian = l.starts_with('К');
        } else if let Some(v) = after(l, &["Rarity", "Редкость"]) {
            russian |= l.starts_with('Р');
            rarity = match v.to_lowercase().as_str() {
                "normal" | "обычный" => Rarity::Normal,
                "magic" | "волшебный" => Rarity::Magic,
                "rare" | "редкий" => Rarity::Rare,
                "unique" | "уникальный" => Rarity::Unique,
                "gem" | "камень" => Rarity::Gem,
                "currency" | "валюта" => Rarity::Currency,
                _ => Rarity::Other,
            };
        } else {
            names.push(l);
        }
    }
    let first_name = names.first().copied().ok_or("У предмета нет имени")?;
    let raw_base = names.get(1).copied().unwrap_or(first_name).trim();
    let exceptional = rarity != Rarity::Currency && is_exceptional_raw(raw_base);
    // у валюты качества не бывает, «Exceptional» в её имени настоящее
    let strip = if rarity == Rarity::Currency { str::trim } else { strip_name };
    let base_line = strip(raw_base);

    let mut it = Item {
        russian,
        rarity,
        name: strip(first_name).to_string(),
        base: base_line.to_string(),
        base_en: String::new(),
        unique_en: None,
        category: String::new(),
        trade_tag: String::new(),
        tagset: 0,
        base_armour: [0.0; 3],
        is_gem: rarity == Rarity::Gem,
        ilvl: 0,
        req_level: 0,
        quality: 0.0,
        stack: 1,
        gem_level: 0,
        sockets: 0,
        corrupted: false,
        double_corrupted: false,
        exceptional,
        mirrored: false,
        sanctified: false,
        unidentified: false,
        unrevealed: 0,
        skill_level: 0,
        detailed: false,
        prefixes: None,
        suffixes: None,
        phys: 0.0,
        ele: 0.0,
        chaos: 0.0,
        aps: 0.0,
        crit: 0.0,
        armour: 0.0,
        evasion: 0.0,
        es: 0.0,
        ward: 0.0,
        block: 0.0,
        spirit: 0.0,
        map_tier: 0,
        map: [0.0; 5],
        area_level: 0,
        tablet_uses: None,
        tablet_max_uses: None,
        lines: vec![],
    };

    // ---- что это за предмет
    let cat_hint = class_category(class);
    let entry = if it.is_gem {
        pack.item(Ns::Gem, base_line)
    } else {
        // у неогранённых камней уровень стоит в имени: "Uncut Skill Gem (Level 19)"
        pack.item(Ns::Item, base_line)
            .or_else(|| {
                if cat_hint == "TowerAugment" {
                    let alias = if base_line.eq_ignore_ascii_case("Precursor Tablet") {
                        "Irradiated Tablet".to_string()
                    } else {
                        base_line.replace(" Precursor Tablet", " Tablet")
                    };
                    if alias != base_line { pack.item(Ns::Item, &alias) } else { None }
                } else {
                    None
                }
            })
            .or_else(|| if names.len() < 2 { magic_base(pack, base_line) } else { None })
            .or_else(|| pack.item(Ns::Gem, base_line))
    };
    if let Some(e) = entry {
        it.base_en = e.en.into();
        it.base = if russian { e.ru } else { e.en }.into();
        it.category = e.category.into();
        it.trade_tag = e.tag.into();
        it.tagset = e.tagset;
        it.base_armour = e.armour;
        it.is_gem |= e.ns == Ns::Gem;
    }
    if rarity == Rarity::Unique {
        if let Some(u) = pack.item(Ns::Unique, &it.name) {
            it.unique_en = Some(u.en.into());
            // Разрешаем коллизии русских названий баз (например, «Барьерный боевой посох» = Barrier / Warding Quarterstaff)
            if !u.unique_base.is_empty() && it.base_en != u.unique_base {
                if let Some(be) = pack.item(Ns::Item, u.unique_base) {
                    if it.base_en.is_empty() || (be.ru == it.base && !it.base_en.starts_with("Runemastered ") && !it.base_en.starts_with("Runeforged ")) {
                        it.base_en = be.en.into();
                        it.tagset = be.tagset;
                        it.base_armour = be.armour;
                    }
                }
            }
        }
    }
    if it.category.is_empty() {
        it.category = class_category(class).into();
    }

    // ---- свойства
    let mut rest: Vec<Vec<&str>> = vec![];
    for s in &sections {
        let mut left = vec![];
        for l in s {
            if !property(&mut it, l) {
                left.push(*l);
            }
        }
        if !left.is_empty() {
            rest.push(left);
        }
    }

    for s in &mut rest {
        s.retain(|l| {
            let skill = l.starts_with("Дарует умение") || l.starts_with("Grants Skill");
            if skill {
                if let Some(lv) = parse_skill_level(l) {
                    it.skill_level = it.skill_level.max(lv);
                }
                if let Some(f) = match_line(pack, l, Kind::Skill, &it) {
                    it.lines.push(Line { text: l.to_string(), kind: Kind::Skill, tier: None, suffix: None, mod_id: 0, found: Some(f) });
                }
            }
            !skill
        });
    }

    // ---- аффиксы
    let advanced = rest.iter().flatten().any(|l| l.starts_with('{'));
    it.detailed = advanced;
    let moddable = !matches!(rarity, Rarity::Currency | Rarity::Gem) && !it.is_gem;
    if moddable {
        let (mut p, mut s, mut next_id) = (0u8, 0u8, 0u16);
        for sec in &rest {
            let (lines, sp, ss) = section_lines(pack, sec, &mut it, advanced, &mut next_id);
            it.lines.extend(lines);
            p = p.saturating_add(sp);
            s = s.saturating_add(ss);
        }
        if advanced {
            it.prefixes = Some(p);
            it.suffixes = Some(s);
        }
    }
    Ok(it)
}

fn property(it: &mut Item, l: &str) -> bool {
    let set = |dst: &mut f32, v: Option<&str>, f: fn(&str) -> f32| v.map(|v| *dst = f(v)).is_some();
    let add = |dst: &mut f32, v: Option<&str>| v.map(|v| *dst += damage(v)).is_some();
    let mut lvl = 0.0;
    if set(&mut lvl, after(l, &["Item Level", "Уровень предмета"]), first) {
        it.ilvl = lvl as u32;
        return true;
    }
    if set(&mut lvl, after(l, &["Waystone Tier", "Уровень путевого камня", "Map Tier"]), first) {
        it.map_tier = lvl as u32;
        return true;
    }
    const MAP: [[&str; 2]; 5] = [
        ["Item Rarity", "Редкость предметов"],
        ["Pack Size", "Размер групп монстров"],
        ["Monster Rarity", "Редкость монстров"],
        ["Monster Effectiveness", "Эффективность монстров"],
        ["Waystone Drop Chance", "Шанс выпадения путевого камня"],
    ];
    if it.category == "Map" && it.map.iter_mut().zip(&MAP).any(|(dst, names)| set(dst, after(l, names), first)) {
        return true;
    }
    if set(&mut lvl, after(l, &["Area Level", "Уровень области"]), first) {
        it.area_level = lvl as u32;
        return true;
    }
    if it.is_gem && set(&mut lvl, after(l, &["Level", "Уровень"]), first) {
        it.gem_level = lvl as u32;
        return true;
    }
    if let Some(v) = after(l, &["Stack Size", "Размер стопки"]) {
        it.stack = (first(v.split('/').next().unwrap_or(v)) as u32).max(1);
        return true;
    }
    if let Some((u, m)) = parse_tablet_uses(l) {
        it.tablet_uses = Some(u);
        it.tablet_max_uses = m;
        return true;
    }
    if let Some(v) = after(l, &["Sockets", "Гнезда", "Гнёзда"]) {
        it.sockets = v.split_whitespace().count() as u32;
        return true;
    }
    if set(&mut it.quality, after(l, &["Quality", "Качество"]), first)
        || add(&mut it.phys, after(l, &["Physical Damage", "Физический урон"]))
        || add(&mut it.ele, after(l, &["Elemental Damage", "Урон от стихий", "Lightning Damage", "Урон от молнии", "Cold Damage", "Урон от холода", "Fire Damage", "Урон от огня"]))
        || add(&mut it.chaos, after(l, &["Chaos Damage", "Урон хаосом", "Урон от хаоса"]))
        || set(&mut it.crit, after(l, &["Critical Hit Chance", "Critical Strike Chance", "Шанс крит. попадания", "Шанс критического попадания", "Шанс критического удара"]), first)
        || set(&mut it.aps, after(l, &["Attacks per Second", "Атак в секунду"]), first)
        || set(&mut it.armour, after(l, &["Armour", "Броня"]), first)
        || set(&mut it.evasion, after(l, &["Evasion Rating", "Уклонение"]), first)
        || set(&mut it.es, after(l, &["Energy Shield", "Энергетический щит", "Энерг. щит"]), first)
        || set(&mut it.ward, after(l, &["Runic Ward", "Рунический барьер"]), first)
        || set(&mut it.block, after(l, &["Block chance", "Шанс блока"]), first)
        || set(&mut it.spirit, after(l, &["Spirit", "Дух"]), first)
    {
        return true;
    }
    if let Some(v) = after(l, &["Requires", "Требуется"]) {
        // «Уровень 73, 157 Сила»: уровень всегда первый, без него строка начинается с характеристики
        if v.starts_with("Уровень") || v.starts_with("Level") {
            it.req_level = first(v.split(',').next().unwrap_or("")) as u32;
        }
        return true;
    }
    let low = l.trim_end().to_lowercase();
    match low.as_str() {
        "corrupted" | "осквернено" => it.corrupted = true,
        "twice corrupted" | "дважды осквернено" => {
            it.corrupted = true;
            it.double_corrupted = true;
        }
        "mirrored" | "отражено" => it.mirrored = true,
        "sanctified" | "освящено" => it.sanctified = true,
        "fractured item" | "расколотый предмет" => {}
        s if s.starts_with("unidentified") || s.starts_with("неопознано") => it.unidentified = true,
        s if ["requires", "требуется", "требования", "requirements", "note:", "примечание:", "reload time", "время перезарядки", "charm slots:", "ячейки оберегов:", "monster level", "уровень монстров"]
            .iter()
            .any(|p| s.starts_with(p)) => {}
        _ => return false,
    }
    true
}

pub(crate) fn parse_tablet_uses(line: &str) -> Option<(u8, Option<u8>)> {
    let t = line.trim();
    for pfx in ["Uses remaining", "Uses Remaining", "Осталось применений", "Осталось зарядов"] {
        if let Some(rest) = t.strip_prefix(pfx) {
            let trimmed = rest.trim_start();
            let after_sep = trimmed
                .strip_prefix(':')
                .or_else(|| trimmed.strip_prefix('-'))
                .or_else(|| trimmed.strip_prefix('–'))
                .or_else(|| trimmed.strip_prefix('—'));
            if let Some(v) = after_sep {
                return parse_uses_pair(v.trim());
            }
        }
    }
    let low = t.to_lowercase();
    for suf in ["uses remaining", "use remaining", "осталось применений", "осталось зарядов", "применений осталось", "зарядов осталось"] {
        if let Some(head) = low.strip_suffix(suf) {
            return parse_uses_pair(head.trim());
        }
    }
    None
}

fn parse_uses_pair(raw: &str) -> Option<(u8, Option<u8>)> {
    let clean = raw.trim().trim_end_matches(|c: char| !c.is_ascii_digit());
    if clean.is_empty() {
        return None;
    }
    if let Some((a, b)) = clean.split_once('/') {
        let u = a.trim().parse::<u8>().ok()?;
        let m = b.trim().parse::<u8>().ok()?;
        if (1..=30).contains(&m) && u <= m {
            return Some((u, Some(m)));
        }
        return None;
    }
    let u = clean.parse::<u8>().ok()?;
    (u <= 30).then_some((u, None))
}

pub(crate) fn unrevealed_affix(text: &str) -> bool {
    matches!(norm(line_mark(text).0).as_str(), "desecrated prefix" | "desecrated suffix" | "очерненный префикс" | "очерненный суффикс")
}

fn section_lines(pack: &Pack, sec: &[&str], it: &mut Item, advanced: bool, next_id: &mut u16) -> (Vec<Line>, u8, u8) {
    let mut out: Vec<Line> = vec![];
    let mut cur: Option<(Kind, Option<u32>, Option<bool>)> = None;
    let mut cur_id = 0u16;
    let (mut prefixes, mut suffixes) = (0u8, 0u8);
    let mut i = 0;
    let mut any = false;
    while i < sec.len() {
        let l = sec[i];
        if l.starts_with('{') {
            let h = mod_header(l);
            *next_id = next_id.saturating_add(1);
            cur_id = *next_id;
            if h.0.is_affix() {
                match h.2 {
                    Some(false) => prefixes = prefixes.saturating_add(1),
                    Some(true) => suffixes = suffixes.saturating_add(1),
                    None => {}
                }
            }
            cur = Some(h);
            any = true;
            i += 1;
            continue;
        }
        if l.starts_with('(') {
            // пояснение игры в скобках, бывает на несколько строк
            while i < sec.len() && !sec[i].ends_with(')') {
                i += 1
            }
            i += 1;
            continue;
        }
        let mut hit = None;
        // Заголовок может быть пустым или "Veiled". Сама строка встречается и без заголовка.
        if unrevealed_affix(l) {
            it.unrevealed = it.unrevealed.saturating_add(1);
            i += 1;
            continue;
        }
        for take in (1..=4.min(sec.len() - i)).rev() {
            if sec[i..i + take].iter().any(|x| x.starts_with('{')) {
                continue;
            }
            let joined = sec[i..i + take].iter().map(|x| clean(x)).collect::<Vec<_>>().join(" ");
            let mark = sec[i..i + take].iter().find_map(|x| line_mark(x).1);
            let kind = match (mark, cur) {
                (Some(m), _) => m,
                (None, Some(c)) => c.0,
                (None, None) => Kind::Explicit,
            };
            if let Some(f) = match_line(pack, &joined, kind, it) {
                hit = Some((take, joined, kind, f));
                break;
            }
        }
        let (tier, suffix) = cur.map_or((None, None), |c| (c.1, c.2));
        match hit {
            Some((take, text, kind, f)) => {
                any = true;
                out.push(Line { text, kind, tier, suffix, mod_id: cur_id, found: Some(f) });
                i += take;
            }
            None => {
                let (t, mark) = line_mark(l);
                let known = cur.is_some() || mark.is_some();
                any |= mark.is_some();
                if known || !advanced {
                    out.push(Line { text: clean(t), kind: mark.or(cur.map(|c| c.0)).unwrap_or(Kind::Explicit), tier, suffix, mod_id: cur_id, found: None });
                }
                i += 1;
            }
        }
    }
    // без пометок и совпадений это подпись или описание, а не свойства
    if any { (out, prefixes, suffixes) } else { (vec![], 0, 0) }
}

fn clean(l: &str) -> String {
    let (l, _) = line_mark(l);
    let l = l.strip_suffix("— Unscalable Value").or_else(|| l.strip_suffix("— Неизменяемое значение")).unwrap_or(l);
    line_mark(l).0.replace("(...)", "").trim().to_string()
}

fn class_category(c: &str) -> &'static str {
    match c.to_lowercase().replace('ё', "е").as_str() {
        "amulets" | "амулеты" => "Amulet",
        "rings" | "кольца" => "Ring",
        "belts" | "пояса" => "Belt",
        "body armours" | "нательные доспехи" => "Body Armour",
        "helmets" | "шлемы" => "Helmet",
        "gloves" | "перчатки" => "Gloves",
        "boots" | "сапоги" | "обувь" => "Boots",
        "shields" | "щиты" => "Shield",
        "tower shields" | "ростовые щиты" => "TowerShield",
        "crest shields" | "гербовые щиты" => "CrestShield",
        "bucklers" | "баклеры" => "Buckler",
        "targes" | "тарджеты" => "Targe",
        "foci" | "фокусы" => "Focus",
        "quivers" | "колчаны" => "Quiver",
        "bows" | "луки" => "Bow",
        "crossbows" | "самострелы" => "Crossbow",
        "wands" | "жезлы" => "Wand",
        "staves" | "посохи" => "Staff",
        "quarterstaves" | "боевые посохи" => "Warstaff",
        "one hand maces" | "одноручные булавы" => "One Hand Mace",
        "two hand maces" | "двуручные булавы" => "Two Hand Mace",
        "one hand swords" | "одноручные мечи" => "One Hand Sword",
        "two hand swords" | "двуручные мечи" => "Two Hand Sword",
        "one hand axes" | "одноручные топоры" => "One Hand Axe",
        "two hand axes" | "двуручные топоры" => "Two Hand Axe",
        "daggers" | "кинжалы" => "Dagger",
        "claws" | "когти" => "Claw",
        "flails" | "кистени" => "Flail",
        "spears" | "копья" => "Spear",
        "sceptres" | "скипетры" => "Sceptre",
        "talismans" | "талисманы" => "Talisman",
        "jewels" | "самоцветы" => "Jewel",
        "waystones" | "путевые камни" => "Map",
        "tablet" | "tablets" | "плитки" => "TowerAugment",
        "charms" | "обереги" => "Charm",
        "relics" | "реликвии" => "Relic",
        "life flasks" | "mana flasks" | "флаконы жизни" | "флаконы маны" => "Flask",
        _ => "",
    }
}

/// Английская строка с trade2 -> русская, по тем же шаблонам. Если шаблона нет, остаётся как была.
pub fn translate(pack: &Pack, line: &str) -> String {
    let nums = scan(line);
    let n = nums.len().min(4);
    let mut masks: Vec<u32> = (0..1u32 << n).collect();
    masks.sort_by_key(|m| m.count_ones());
    for mask in masks {
        let (mut s, mut pos, mut keep) = (String::new(), 0, vec![]);
        for (i, x) in nums.iter().enumerate() {
            s.push_str(&line[pos..x.start]);
            if i < n && mask & (1 << i) == 0 {
                s.push('#');
                keep.push(x.lit.as_str());
            } else {
                s.push_str(&x.lit)
            }
            pos = x.end;
        }
        s.push_str(&line[pos..]);
        // перевёрнутые («reduced») и фиксированные строки подставлять нельзя: число значит другое
        let Some(m) = pack.stats(&norm(&s)).find(|m| !m.negate && m.fixed.is_none() && m.option == 0) else { continue };
        if m.stat.ru == m.stat.en || m.stat.ru.matches('#').count() != keep.len() {
            continue;
        }
        let mut it = keep.iter();
        return m.stat.ru.replace("\\n", " ").split('#').map(|p| p.to_string()).reduce(|a, b| a + it.next().unwrap_or(&"") + &b).unwrap_or_default();
    }
    line.to_string()
}
