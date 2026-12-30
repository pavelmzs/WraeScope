//! Встроенная база: шаблоны строк игры, имена предметов, тиры аффиксов.
//! Всё лежит одним блоком (~1.5 МБ) и ищется двоичным поиском, отдельных строк в памяти нет.

use std::sync::OnceLock;

static PACKED: &[u8] = include_bytes!("../data/pack.bin");

pub struct Pack {
    raw: Vec<u8>,
    text: usize,
    m: (usize, usize),
    i: (usize, usize),
    t: (usize, usize),
    k: (usize, usize),
    conds: u32,
    stat_ids: OnceLock<Vec<u64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ns {
    Item = 0,
    Unique = 1,
    Gem = 2,
}

/// Стат: название на двух языках и ID на trade2.
#[derive(Clone, Copy, Debug)]
pub struct Stat<'a> {
    pub better: i8,
    pub en: &'a str,
    pub ru: &'a str,
    pub ids: &'a str,
}

impl<'a> Stat<'a> {
    pub fn id(&self, kind: &str) -> Option<&'a str> {
        self.ids.split(' ').find(|i| i.split('.').next() == Some(kind))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct StatMatch<'a> {
    pub off: u32,
    pub stat: Stat<'a>,
    pub negate: bool,
    pub option: i32,
    /// Число, которое в тексте не написано («дополнительный снаряд» = 1).
    pub fixed: Option<f32>,
    pub cond: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub ns: Ns,
    pub en: &'a str,
    pub ru: &'a str,
    pub category: &'a str,
    pub tag: &'a str,
    pub unique_base: &'a str,
    pub tagset: u32,
    pub armour: [f32; 3],
}

pub fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xCBF29CE484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001B3))
}

/// Единый вид строки для сравнения. Парная функция: norm() в tools/build_data.py.
pub fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let low = s.to_lowercase();
    let mut it = low.chars().peekable();
    let mut space = false;
    while let Some(c) = it.next() {
        let c = match c {
            'ё' => 'е',
            '−' => '-',
            '’' => '\'',
            c if c.is_whitespace() => {
                space = true;
                continue;
            }
            '+' if matches!(it.peek(), Some(n) if *n == '#' || n.is_ascii_digit()) => continue,
            c => c,
        };
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(c);
    }
    out
}

/// Где в Exiled Exchange 2 лучшая сторона числа не сходится со знаком сайта (проверено поиском на trade2).
/// «Уменьшение» зарядов, охлаждения, шока, поджога и получаемого урона (если не получали удар недавно) сайт хранит с плюсом: больше значит лучше.
/// Штрафные «#% less ...», требования и получаемый урон сайт тоже хранит с плюсом: меньше значит лучше.
/// «Уменьшение» отравления и шанса крита по вам хранит с минусом: меньше значит лучше.
const SIDE: &[(&str, i8)] = &[
    ("explicit.stat_1570770415", 1),
    ("explicit.stat_644456512", 1),
    ("explicit.stat_1478653032", 1),
    ("explicit.stat_3801067695", 1),
    ("explicit.stat_1269971728", 1),
    ("explicit.stat_67637087", 1),    // #% less Damage taken if you have not been Hit Recently (positive on trade2, higher = better)
    ("explicit.stat_2650053239", 0),  // Indigon: #% increased Cost of Skills per 200 Mana Spent (build-dependent)
    ("explicit.stat_3301100256", -1),
    ("explicit.stat_3923947492", -1),
    ("explicit.stat_1633735772", -1), // #% less maximum Life
    ("explicit.stat_1274947822", -1), // #% less Damage
    ("explicit.stat_537850431", -1),  // #% less Spirit
    ("explicit.stat_2146799605", -1), // #% less Movement Speed
    ("explicit.stat_1803659985", -1), // #% less Armour, Evasion and Energy Shield
    ("explicit.stat_4181072906", -1), // Players have #% less Recovery Rate of Life and Energy Shield
    ("explicit.stat_3045154261", -1), // #% less maximum Mana
    ("explicit.stat_3156445245", -1), // #% less Movement and Skill Speed per Dodge Roll
    ("explicit.stat_1613322341", -1), // Enemies Immobilised by you take #% less Damage
    ("explicit.stat_295075366", -1),  // #% increased Strength Requirement
    ("explicit.stat_752930724", -1),  // Equipment and Skill Gems have #% increased Attribute Requirements
    ("explicit.stat_227374493", -1),  // #% increased Movement Speed Penalty while Readied
    ("explicit.stat_70236565", -1),   // Every Rage also grants #% increased physical Damage Taken
    ("explicit.stat_2448633171", -1), // #% of Damage taken bypasses Energy Shield
    ("explicit.stat_1311130924", -1), // #% of Damage taken from Hits bypasses Energy Shield if ES < half
];

impl Pack {
    pub fn load() -> Pack {
        let size = u32::from_le_bytes(PACKED[..4].try_into().unwrap()) as usize;
        let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(&PACKED[4..], size).expect("pack");
        let u = |p: usize| u32::from_le_bytes(raw[p..p + 4].try_into().unwrap()) as usize;
        let (tl, nm, ni, nt, nk, conds) = (u(4), u(8), u(12), u(16), u(20), u(24) as u32);
        let text = 28;
        let m = text + tl;
        let i = m + nm * 20;
        let t = i + ni * 16;
        let k = t + nt * 16;
        Pack { raw, text, m: (m, nm), i: (i, ni), t: (t, nt), k: (k, nk), conds, stat_ids: OnceLock::new() }
    }

    fn u32(&self, p: usize) -> u32 {
        u32::from_le_bytes(self.raw[p..p + 4].try_into().unwrap())
    }
    fn u64(&self, p: usize) -> u64 {
        u64::from_le_bytes(self.raw[p..p + 8].try_into().unwrap())
    }

    fn line(&self, off: u32) -> &str {
        let s = &self.raw[self.text + off as usize..self.m.0];
        let end = s.iter().position(|b| *b == b'\n').unwrap_or(s.len());
        std::str::from_utf8(&s[..end]).unwrap_or("")
    }

    /// Позиции всех записей с данным ключом.
    fn find(&self, (base, n): (usize, usize), step: usize, key: u64) -> impl Iterator<Item = usize> + '_ {
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.u64(base + mid * step) < key {
                lo = mid + 1
            } else {
                hi = mid
            }
        }
        (lo..n).map(move |i| base + i * step).take_while(move |p| self.u64(*p) == key)
    }

    pub fn stat_at(&self, off: u32) -> Stat<'_> {
        let mut c = self.line(off).split('\t');
        let mut n = || c.next().unwrap_or("");
        let mut st = Stat { better: n().parse().unwrap_or(1), en: n(), ru: n(), ids: n() };
        if let Some(b) = SIDE.iter().find(|(id, _)| st.ids.split(' ').next() == Some(id)) {
            st.better = b.1;
        }
        st
    }

    /// `text` уже должен пройти через norm().
    pub fn stats(&self, text: &str) -> impl Iterator<Item = StatMatch<'_>> + '_ {
        self.find(self.m, 20, fnv(text)).map(move |p| {
            let off = self.u32(p + 8);
            StatMatch {
                off,
                stat: self.stat_at(off),
                option: if self.raw[p + 16] & 2 == 0 { self.u32(p + 12) as i32 } else { 0 },
                fixed: (self.raw[p + 16] & 2 != 0).then(|| self.u32(p + 12) as i32 as f32),
                negate: self.raw[p + 16] & 1 == 1,
                cond: self.line(self.conds).split('\t').nth(1 + self.raw[p + 17] as usize).unwrap_or(""),
            }
        })
    }

    pub fn item(&self, ns: Ns, name: &str) -> Option<Entry<'_>> {
        let p = self.find(self.i, 16, fnv(&norm(name))).find(|p| self.u32(p + 12) == ns as u32)?;
        Some(self.entry(p))
    }

    /// Все записи с данным именем (на случай коллизий русских названий баз, напр. «Барьерный боевой посох»).
    pub fn items<'a>(&'a self, ns: Ns, name: &str) -> impl Iterator<Item = Entry<'a>> + 'a {
        let q = norm(name);
        self.find(self.i, 16, fnv(&q))
            .filter(move |p| self.u32(*p + 12) == ns as u32)
            .map(move |p| self.entry(p))
            .filter(move |e| norm(e.en) == q || norm(e.ru) == q)
    }

    /// Все предметы базы; одна запись может встретиться дважды, по разу на язык.
    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> + '_ {
        (0..self.i.1).map(|n| self.entry(self.i.0 + n * 16))
    }

    fn entry(&self, p: usize) -> Entry<'_> {
        let ns = match self.u32(p + 12) {
            1 => Ns::Unique,
            2 => Ns::Gem,
            _ => Ns::Item,
        };
        let mut c = self.line(self.u32(p + 8)).split('\t');
        let mut n = || c.next().unwrap_or("");
        Entry {
            ns,
            en: n(),
            ru: n(),
            category: n(),
            tag: n(),
            unique_base: n(),
            tagset: n().parse().unwrap_or(0),
            armour: [n().parse().unwrap_or(0.0), n().parse().unwrap_or(0.0), n().parse().unwrap_or(0.0)],
        }
    }

    /// Диапазоны всех тиров стата на такой базе, лучший первым.
    pub fn tiers(&self, tagset: u32, stat_id: &str) -> Vec<(f32, f32)> {
        let num = stat_id.split_once('.').map_or(stat_id, |x| x.1);
        let Some(p) = self.find(self.t, 16, fnv(&format!("{tagset}|{num}"))).next() else { return vec![] };
        self.line(self.u32(p + 8))
            .split(' ')
            .filter_map(|r| r.split_once(':'))
            .filter_map(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
            .collect()
    }

    pub fn meta_name(&self, meta: &str) -> Option<&str> {
        self.find(self.k, 16, fnv(meta)).next().map(|p| self.line(self.u32(p + 8)))
    }

    /// Проверяет, существует ли базовый ID стата (без суффикса `|<option>`) в локальной базе `Pack`.
    pub fn has_stat_id(&self, id: &str) -> bool {
        let base = id.split_once('|').map_or(id, |(b, _)| b);
        if base.is_empty() {
            return false;
        }
        let ids = self.stat_ids.get_or_init(|| {
            let mut offs: Vec<u32> = (0..self.m.1).map(|i| self.u32(self.m.0 + i * 20 + 8)).collect();
            offs.sort_unstable();
            offs.dedup();
            let mut out = Vec::with_capacity(offs.len() * 2 + 4);
            for off in offs {
                for tok in self.stat_at(off).ids.split(' ') {
                    if !tok.is_empty() {
                        out.push(fnv(tok));
                    }
                }
            }
            for pseudo in [
                "pseudo.pseudo_total_elemental_resistance",
                "pseudo.pseudo_total_attributes",
                "pseudo.pseudo_number_of_crafted_mods",
                "pseudo.pseudo_number_of_empty_affix_mods",
            ] {
                out.push(fnv(pseudo));
            }
            out.sort_unstable();
            out.dedup();
            out
        });
        ids.binary_search(&fnv(base)).is_ok()
    }

    #[cfg(test)]
    pub fn all_stats(&self) -> Vec<u32> {
        let mut v: Vec<u32> = (0..self.m.1).map(|i| self.u32(self.m.0 + i * 20 + 8)).collect();
        v.sort();
        v.dedup();
        v
    }
}
