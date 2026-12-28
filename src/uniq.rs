//! Цены уникальных вещей: от обычного экземпляра до удачного.
//!
//! Все цены берутся из готового файла сайта (`/api/uniques`), сама программа trade2 о них не спрашивает:
//! поиски игрока остаются игроку, а список появляется сразу. Как считается цена, написано в unique_market.py
//! сайта; формат файла общий, менять вместе.
//!
//! База пополняется и отсюда: когда игрок сам проверил уникальную вещь, найденная цена уходит на сайт.
//! Уходят только лига, название и цена.

use crate::eval::{Plan, Shop, Target, LUCKY};
use crate::icons::Seen;
use crate::pack::{Ns, Pack};
use crate::parse::{Item, Kind};
use crate::price::{estimate, Market};
use crate::trade::Found;
use serde_json::json;

const MAGIC: &str = "P2UNIQ1";
/// Старше этого цена уже не годится.
pub const FRESH: u64 = 7 * 86400;
/// Старше этого — показываем, но говорим сколько ей дней.
const OLD: u64 = 3 * 86400;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Quote {
    /// Цены в сферах возвышения; 0 — в продаже нет.
    pub low: f32,
    pub high: f32,
    /// Свойства у каждого экземпляра свои, верхнюю цену по ним не найти.
    pub varied: bool,
    pub when: u64,
    /// Цена удачных экземпляров сайту ещё не известна.
    pub draft: bool,
}

impl Quote {
    /// Время «из будущего» бывает, если часы компьютера отстают от сайта.
    fn fresh(&self, now: u64) -> bool {
        now.saturating_sub(self.when) < FRESH
    }
}

/// Известные цены по лигам.
#[derive(Default)]
pub struct Quotes(Vec<(String, String, Quote)>);

impl Quotes {
    pub fn load(text: &str) -> Quotes {
        let mut l = text.lines();
        if l.next() != Some(MAGIC) {
            return Quotes::default();
        }
        Quotes(
            l.filter_map(|s| {
                let c: Vec<&str> = s.split('\t').collect();
                let [league, name, when, low, high, varied] = c[..] else { return None };
                let price = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
                Some((league.into(), name.into(), Quote { low: price(low)?, high: price(high)?, varied: varied == "1", when: when.parse().ok()?, draft: varied == "2" }))
            })
            .collect(),
        )
    }

    pub fn save(&self) -> String {
        self.0.iter().fold(format!("{MAGIC}\n"), |s, (l, n, q)| format!("{s}{l}\t{n}\t{}\t{}\t{}\t{}\n", q.when, q.low, q.high, if q.draft { 2 } else { q.varied as u8 }))
    }

    /// Цена, если она не устарела.
    pub fn get(&self, league: &str, name: &str, now: u64) -> Option<&Quote> {
        self.0.iter().find(|x| x.0 == league && x.1 == name).map(|x| &x.2).filter(|q| q.fresh(now))
    }

    /// Запомнить у себя то, что игрок только что увидел; сайт поступает так же.
    pub fn learn(&mut self, league: &str, s: &Sight, now: u64) {
        let old = self.get(league, &s.name, now).filter(|q| q.low > 0.0).cloned();
        let q = match old {
            None if s.rolled => return,
            None => Quote { low: s.price, high: s.price, varied: false, when: now, draft: true },
            Some(q) if s.rolled && s.price <= q.high * SPREAD => return,
            Some(q) if s.rolled => Quote { high: s.price, ..q },
            Some(q) => Quote { low: s.price, high: if q.high <= q.low { s.price } else { q.high.max(s.price) }, when: now, ..q },
        };
        self.put(league, &s.name, q);
    }

    pub fn put(&mut self, league: &str, name: &str, q: Quote) {
        self.0.retain(|x| x.0 != league || x.1 != name);
        self.0.push((league.into(), name.into(), q));
    }

    /// Взять из файла сайта то, что новее нашего, и забыть устаревшее.
    pub fn merge(&mut self, other: Quotes, now: u64) {
        let mut all: std::collections::BTreeMap<(String, String), Quote> = Default::default();
        for (l, n, q) in self.0.drain(..).chain(other.0) {
            match all.get(&(l.clone(), n.clone())) {
                Some(o) if o.when >= q.when => {}
                _ => drop(all.insert((l, n), q)),
            }
        }
        self.0 = all.into_iter().filter(|x| x.1.fresh(now)).map(|((l, n), q)| (l, n, q)).collect();
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// Дороже обычного меньше чем на треть — это не разница из-за свойств.
const SPREAD: f32 = 1.3;

/// Цена, которую игрок увидел, проверив уникальную вещь.
#[derive(Clone, Debug, PartialEq)]
pub struct Sight {
    pub name: String,
    pub price: f32,
    /// Искали по числам: это цена хорошего экземпляра, а не обычного.
    pub rolled: bool,
}

/// Что рассказать сайту об этом поиске. None — цена ничего не говорит о вещи вообще: искали осквернённую,
/// с гнёздами, у продавцов с личным обменом, за одну валюту или нашли только похожие.
pub fn sight(plan: &Plan, it: &Item, shop: &Shop, found: &Found) -> Option<Sight> {
    let name = it.unique_en.clone()?;
    // цены личного обмена в общую базу не идут: по ним вещь сразу не купить
    if shop.status != Shop::default().status {
        return None;
    }
    let q = plan.query(it, shop, found.relaxed);
    let plain_filters = q["query"]["filters"].as_object()?.iter().all(|(g, f)| {
        f["filters"].as_object().is_some_and(|f| f.iter().all(|(k, v)| g == "misc_filters" && k == "corrupted" && v["option"] == "false"))
    });
    let mut rolled = q["query"]["stats"].as_array()?.iter().any(|g| g["filters"].as_array().is_some_and(|f| !f.is_empty()));
    if rolled {
        // Верхняя цена в базе — у вещей, где почти все числа в верхней четверти. Слабая вещь почти ничего не отсекает,
        // её цена обычная. Середина не говорит ни о той, ни о другой, а случайные свойства у каждой вещи свои.
        // Постоянные свойства и умение есть у всех, удачность по ним не судят.
        let on: Vec<_> = plan.rows.iter().filter(|r| r.on && !r.fixed && r.kind != Kind::Skill && matches!(r.target, Target::Stat(_))).collect();
        let luck: Vec<f32> = on.iter().filter_map(|r| r.luck()).collect();
        let good = luck.iter().filter(|l| **l >= LUCKY).count();
        if on.iter().any(|r| r.random) || luck.len() < on.len() {
            return None;
        } else if luck.iter().all(|l| *l <= 1.0 - LUCKY) && (!plan.chosen || luck.is_empty()) {
            rolled = false;
        } else if good * 4 < luck.len() * 3 {
            return None;
        }
    }
    if !plain_filters || rolled && found.relaxed > 0 || found.list.len() < if rolled { 3 } else { 2 } {
        return None;
    }
    // десять лотов, как на сайте: по двадцати та же вещь вышла бы дороже
    let price = estimate(&found.list[..found.list.len().min(10)], found.total, 0)?.ex;
    Some(Sight { name, price, rolled })
}

/// Письмо сайту: что игрок увидел и о чём сайт ещё не знает.
pub fn letter(league: &str, seen: &[Sight], want: &[String]) -> String {
    let seen: Vec<_> = seen.iter().map(|s| json!({"name": s.name, "price": s.price, "rolled": s.rolled})).collect();
    json!({"league": league, "seen": seen, "want": want}).to_string()
}

/// Уникальные вещи на экране, о которых в базе нет ничего или нет цены удачных экземпляров.
pub fn unknown(pack: &Pack, quotes: &Quotes, league: &str, seen: &[Seen], now: u64) -> Vec<String> {
    let mut out: Vec<String> = seen.iter().filter(|s| s.names.len() == 1).map(|s| s.names[0].clone()).collect();
    out.retain(|n| pack.item(Ns::Unique, n).is_some() && quotes.get(league, n, now).is_none_or(|q| q.draft));
    out.sort();
    out.dedup();
    out
}

/// Камень умения в базе цен: «Repulsion (Level 20)», «Repulsion (Skill)» или «Concussive Runes (Support)» -> имя на trade2 и уровень.
/// Неогранённые камни — товары биржи, хотя уровень в названии есть и у них.
pub fn gem(name: &str) -> Option<(&str, Option<u32>)> {
    if let Some(n) = name.strip_suffix(" (Support)").or_else(|| name.strip_suffix(" (Skill)")) {
        return Some((n, None));
    }
    let (n, level) = name.strip_suffix(')')?.split_once(" (Level ")?;
    (!n.starts_with("Uncut ")).then_some((n, Some(level.parse().ok()?)))
}

/// Награды книги экспедиции, о цене которых не известно ничего: умения (включая ур. 1–20) и уникальные вещи.
pub fn unpriced_book(pack: &Pack, list: &[crate::scan::Priced]) -> Vec<String> {
    let ask = |n: &str| gem(n).is_some() || pack.item(Ns::Unique, n).is_some();
    let mut out: Vec<String> = Vec::new();
    for p in list {
        if let Some(base) = p.found.en.strip_suffix(" (Skill)") {
            if p.need_low {
                out.push(p.found.en.clone());
            }
            if p.need_high {
                out.push(format!("{base} (Level 20)"));
            }
        } else if p.each.is_none() && !p.unsold && ask(&p.found.en) {
            out.push(p.found.en.clone());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Уникальные вещи на экране, о цене которых не известно ничего: их ищет кнопка «Найти цены».
pub fn unpriced(pack: &Pack, quotes: &Quotes, league: &str, seen: &[Seen], now: u64) -> Vec<String> {
    let mut out: Vec<String> = seen.iter().flat_map(|s| &s.names).filter(|n| pack.item(Ns::Unique, n).is_some() && quotes.get(league, n, now).is_none()).cloned().collect();
    out.sort();
    out.dedup();
    out
}

/// Обычная цена по самым дешёвым лотам, найденным кнопкой. Лотов нет — цена 0: вещь не продают.
/// По одному лоту цену показываем, но сайту не отправляем, поэтому второе значение — можно ли поделиться.
pub fn found(name: &str, list: &[crate::price::Listing], total: u64) -> Option<(Sight, bool)> {
    let price = match estimate(&list[..list.len().min(10)], total, 0) {
        Some(e) => e.ex,
        None if total == 0 => 0.0,
        None => return None, // лоты есть, но курс их валюты не известен
    };
    Some((Sight { name: name.into(), price, rolled: false }, price > 0.0 && list.len() >= 2))
}

/// Одна вещь, на которую похож значок.
#[derive(Clone, Debug, PartialEq)]
pub struct Guess {
    pub name: String,
    /// Цена от и до, в сферах возвышения. None — не известна.
    pub price: Option<(f32, f32)>,
}

/// Строка списка наград.
#[derive(Clone, Debug, PartialEq)]
pub struct Reward {
    pub place: String,
    /// Клетки: столбец, строка, ширина, высота.
    pub at: (usize, usize, usize, usize),
    /// Обычно одна вещь. Несколько — значки неотличимы, и у каждой своя цена: общая ничего бы не значила.
    pub guesses: Vec<Guess>,
    pub varied: bool,
    /// Цена удачных экземпляров ещё не собрана.
    pub draft: bool,
    /// Искали, но никто такое не продаёт.
    pub unsold: bool,
    /// Товар биржи, который бывает стопкой: цена за одну штуку, число в углу значка мы не читаем.
    pub each: bool,
    /// Сделок на бирже почти не было.
    pub thin: bool,
    /// Сколько дней цене, если она старая.
    pub days: u64,
}

impl Reward {
    /// Вещь за 1–1000 важнее вещи за 20: её стоит проверить, поэтому берём середину диапазона по порядку величины.
    fn worth(&self) -> f32 {
        self.guesses.iter().filter_map(|g| g.price).map(|p| (p.0 * p.1).sqrt()).fold(-1.0, f32::max)
    }
}

/// Список наград: сверху то, что может стоить дороже. Незнакомые вещи сюда не входят.
pub fn rewards(pack: &Pack, market: &Market, quotes: &Quotes, league: &str, seen: &[Seen], now: u64) -> Vec<Reward> {
    let mut out: Vec<Reward> = seen
        .iter()
        .filter(|s| !s.names.is_empty())
        .map(|s| {
            let mut r = Reward { place: s.place(), at: (s.col, s.row, s.w, s.h), guesses: vec![], varied: false, draft: false, unsold: false, each: false, thin: false, days: 0 };
            for n in &s.names {
                let unique = pack.item(Ns::Unique, n);
                let name = unique.or_else(|| pack.item(Ns::Item, n)).map_or(n.as_str(), |e| e.ru).to_string();
                let price = if unique.is_some() {
                    let q = quotes.get(league, n, now);
                    if let Some(q) = q {
                        r.varied |= q.varied;
                        r.draft |= q.draft && q.low > 0.0;
                        r.unsold |= q.low <= 0.0;
                        let age = now.saturating_sub(q.when);
                        r.days = r.days.max(if age > OLD { age / 86400 } else { 0 });
                    }
                    q.filter(|q| q.low > 0.0).map(|q| (q.low, q.high.max(q.low)))
                } else {
                    r.each |= !n.starts_with("Omen of");
                    r.thin |= market.thin(n);
                    market.get(n).map(|p| (p, p))
                };
                r.guesses.push(Guess { name, price });
            }
            r
        })
        .collect();
    out.sort_by(|a, b| b.worth().total_cmp(&a.worth()));
    out
}
