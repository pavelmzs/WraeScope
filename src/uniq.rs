//! Цены уникальных вещей: от обычного экземпляра до удачного.
//!
//! Все цены берутся из готового файла сайта (`/api/uniques`), сама программа trade2 о них не спрашивает:
//! поиски игрока остаются игроку, а список появляется сразу. Как считается цена, написано в unique_market.py
//! сайта; формат файла общий, менять вместе.

use crate::icons::Seen;
use crate::pack::{Ns, Pack};
use crate::price::Market;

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

    #[cfg(test)]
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
    /// Обычно одна вещь. Несколько — значки неотличимы, и у каждой своя цена: общая ничего бы не значила.
    pub guesses: Vec<Guess>,
    pub varied: bool,
    /// Цена удачных экземпляров ещё не собрана.
    pub draft: bool,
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
            let mut r = Reward { place: s.place(), guesses: vec![], varied: false, draft: false, thin: false, days: 0 };
            for n in &s.names {
                let unique = pack.item(Ns::Unique, n);
                let name = unique.or_else(|| pack.item(Ns::Item, n)).map_or(n.as_str(), |e| e.ru).to_string();
                let price = if unique.is_some() {
                    let q = quotes.get(league, n, now);
                    if let Some(q) = q {
                        r.varied |= q.varied;
                        r.draft |= q.draft;
                        let age = now.saturating_sub(q.when);
                        r.days = r.days.max(if age > OLD { age / 86400 } else { 0 });
                    }
                    q.filter(|q| q.low > 0.0).map(|q| (q.low, q.high.max(q.low)))
                } else {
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
