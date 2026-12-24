//! Цены уникальных вещей: от обычного экземпляра до удачного.
//!
//! Обычная цена — четверть списка самых дешёвых лотов. Если значения свойств у вещи разные, вторым поиском
//! берётся цена экземпляров, у которых почти все свойства в верхней четверти разброса.
//! Готовые цены собирает сайт (`/api/uniques`), trade2 спрашиваем только о том, чего там нет.
//! Тот же расчёт повторяет unique_market.py на сайте, формат файла общий: менять вместе.

use crate::icons::Seen;
use crate::pack::{Ns, Pack};
use crate::price::{estimate, Market};
use crate::trade::{read_all, Client, Http};
use serde_json::{json, Value};
use std::collections::VecDeque;

const MAGIC: &str = "P2UNIQ1";
/// Старше этого цена уже не годится. Дешёвые вещи дешевеют незаметно, их сайт обходит реже.
pub const FRESH: u64 = 36 * 3600;
const FRESH_CHEAP: u64 = 96 * 3600;
const CHEAP: f32 = 10.0;
/// Дороже обычного меньше чем на треть — это не разница из-за свойств.
const SPREAD: f32 = 1.3;
/// Удачное значение — выше этой доли разброса.
const GOOD: f64 = 0.75;
/// Больше стольких строк в одном поиске trade2 не принимает: «too complex».
const MAX_ROLLS: usize = 10;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Quote {
    /// Цены в сферах возвышения; 0 — в продаже нет.
    pub low: f32,
    pub high: f32,
    /// Свойства у каждого экземпляра свои, верхнюю цену по ним не найти.
    pub varied: bool,
    pub when: u64,
    /// Цена удачных экземпляров ещё не известна; в файл такое не пишем.
    pub draft: bool,
}

impl Quote {
    /// Время «из будущего» бывает, если часы компьютера отстают от сайта.
    fn fresh(&self, now: u64) -> bool {
        now.saturating_sub(self.when) < if self.high < CHEAP { FRESH_CHEAP } else { FRESH }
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
                Some((league.into(), name.into(), Quote { low: price(low)?, high: price(high)?, varied: varied == "1", when: when.parse().ok()?, draft: false }))
            })
            .collect(),
        )
    }

    pub fn save(&self) -> String {
        self.0.iter().filter(|x| !x.2.draft).fold(format!("{MAGIC}\n"), |s, (l, n, q)| format!("{s}{l}\t{n}\t{}\t{}\t{}\t{}\n", q.when, q.low, q.high, q.varied as u8))
    }

    /// Цена, если она не устарела.
    pub fn get(&self, league: &str, name: &str, now: u64) -> Option<&Quote> {
        self.0.iter().find(|x| x.0 == league && x.1 == name).map(|x| &x.2).filter(|q| q.fresh(now))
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

/// Свойство с разбросом: номер на trade2 и границы.
#[derive(Clone, Debug, PartialEq)]
pub struct Roll {
    pub id: String,
    pub lo: f64,
    pub hi: f64,
    /// Лучше меньшее значение.
    pub less: bool,
}

/// Свойства с разбросом по нескольким лотам и признак «у каждого экземпляра свои свойства».
pub fn rolls(items: &[Value]) -> (Vec<Roll>, bool) {
    let mut seen: Vec<(String, Vec<(f64, f64)>)> = vec![];
    let mut count = 0;
    for i in items {
        let Some(mods) = i["item"]["explicitMods"].as_array() else { continue };
        count += 1;
        for m in mods {
            let Some(id) = m["hash"].as_str() else { continue };
            let id = id.strip_prefix("stat.").unwrap_or(id);
            let num = |v: &Value| v.as_f64().or_else(|| v.as_str()?.parse().ok());
            // «Добавляет от 15 до 23» — два числа, trade2 сравнивает их среднее
            let (mut lo, mut hi) = (0.0, 0.0);
            for part in m["mods"].as_array().into_iter().flatten() {
                let g: Vec<(f64, f64)> = part["magnitudes"].as_array().into_iter().flatten().filter_map(|g| Some((num(&g["min"])?, num(&g["max"])?))).collect();
                let n = g.len().max(1) as f64;
                lo += g.iter().map(|x| x.0).sum::<f64>() / n;
                hi += g.iter().map(|x| x.1).sum::<f64>() / n;
            }
            match seen.iter_mut().find(|s| s.0 == id) {
                Some(s) => s.1.push((lo, hi)),
                None => seen.push((id.into(), vec![(lo, hi)])),
            }
        }
    }
    // у вещи с постоянным набором каждое свойство есть почти на всех лотах
    let varied = count >= 4 && seen.iter().filter(|s| s.1.len() * 2 < count).count() > 2;
    let mut out: Vec<Roll> = vec![];
    for (id, v) in seen.into_iter().filter(|s| s.1.len() * 10 >= count * 7) {
        // старые экземпляры могли сохранить прежние границы, берём самые частые
        let (lo, hi) = v.iter().copied().max_by_key(|a| v.iter().filter(|b| a == *b).count()).unwrap_or((0.0, 0.0));
        if hi - lo > 0.001 {
            out.push(Roll { id, lo, hi, less: false });
        }
    }
    out.truncate(MAX_ROLLS);
    (out, varied)
}

/// Сколько свойств из `n` просить удачными, чтобы из `total` лотов нашлось хотя бы несколько.
pub fn wanted(n: usize, total: u64) -> usize {
    let chance = |k: usize| {
        let mut c = 1.0; // сочетания из n по j
        let mut sum = 0.0;
        for j in 0..=n {
            if j >= k {
                sum += c * (1.0 - GOOD).powi(j as i32) * GOOD.powi((n - j) as i32);
            }
            c = c * (n - j) as f64 / (j + 1) as f64;
        }
        sum
    };
    (1..=n).rev().find(|&k| total as f64 * chance(k) >= 2.0).unwrap_or(1)
}

fn query(name: &str, stats: Value) -> String {
    json!({"query": {"status": {"option": "securable"}, "name": name, "stats": [stats]}, "sort": {"price": "asc"}}).to_string()
}

pub fn plain(name: &str) -> String {
    query(name, json!({"type": "and", "filters": []}))
}

/// Поиск удачных экземпляров: хотя бы `want` свойств в лучшей четверти разброса.
pub fn lucky(name: &str, rolls: &[Roll], want: usize) -> String {
    let tenth = |v: f64| (v * 10.0).round() / 10.0;
    let filters: Vec<Value> = rolls
        .iter()
        .map(|r| {
            let gap = (r.hi - r.lo) * GOOD;
            json!({"id": r.id, "value": if r.less { json!({"max": tenth(r.hi - gap)}) } else { json!({"min": tenth(r.lo + gap)}) }})
        })
        .collect();
    query(name, json!({"type": "count", "value": {"min": want}, "filters": filters}))
}

fn price(items: &[Value], pack: &Pack, market: &Market) -> Option<f32> {
    let mut list = read_all(items);
    list.iter_mut().for_each(|l| l.ex = market.to_ex(pack, l.amount, &l.currency));
    estimate(&list, list.len() as u64, 0).map(|e| e.ex)
}

struct Half {
    name: String,
    low: f32,
    rolls: Vec<Roll>,
    want: usize,
}

/// Цены, которых ещё нет: сначала обычная цена всех вещей, потом цена удачных.
pub struct Errand {
    pub league: String,
    market: Market,
    todo: VecDeque<String>,
    second: VecDeque<Half>,
}

/// Что изменилось: название, цена и окончательная ли она.
pub type Answer = (String, Quote, bool);

impl Errand {
    pub fn new(league: String, names: Vec<String>, market: Market) -> Errand {
        Errand { league, market, todo: names.into(), second: VecDeque::new() }
    }

    pub fn done(&self) -> bool {
        self.todo.is_empty() && self.second.is_empty()
    }

    /// Одна вещь: поиск и десять лотов. Ошибка — вещь осталась в очереди.
    pub fn step(&mut self, client: &mut Client, http: &dyn Http, pack: &Pack, now: u64) -> Result<Option<Answer>, String> {
        if let Some(name) = self.todo.front() {
            let b = client.find(http, &self.league, &plain(name))?;
            let items = if b.result.is_empty() { vec![] } else { client.items(http, &b.result[..b.result.len().min(10)], &b.id)? };
            let name = self.todo.pop_front().unwrap_or_default();
            let low = price(&items, pack, &self.market).unwrap_or(0.0);
            let (mut rolls, varied) = rolls(&items);
            rolls.retain(|r| better(pack, &r.id) != 0);
            rolls.iter_mut().for_each(|r| r.less = better(pack, &r.id) < 0);
            let mut q = Quote { low, high: low, varied, when: now, draft: false };
            let last = low <= 0.0 || varied || rolls.is_empty();
            q.draft = !last;
            if !last {
                let want = wanted(rolls.len(), b.total.max(b.result.len() as u64));
                self.second.push_back(Half { name: name.clone(), low, rolls, want });
            }
            return Ok(Some((name, q, last)));
        }
        let Some(h) = self.second.front_mut() else { return Ok(None) };
        let b = client.find(http, &self.league, &lucky(&h.name, &h.rolls, h.want))?;
        if b.result.is_empty() && h.want > 1 {
            h.want -= 1; // настолько удачных никто не продаёт
            return Ok(None);
        }
        let items = if b.result.is_empty() { vec![] } else { client.items(http, &b.result[..b.result.len().min(10)], &b.id)? };
        let high = price(&items, pack, &self.market).filter(|p| *p > h.low * SPREAD).unwrap_or(h.low);
        let q = Quote { low: h.low, high, varied: false, when: now, draft: false };
        let name = std::mem::take(&mut h.name);
        self.second.pop_front();
        Ok(Some((name, q, true)))
    }
}

/// 1 — чем больше, тем лучше, -1 — наоборот, 0 — всё равно.
fn better(pack: &Pack, id: &str) -> i8 {
    pack.better(id).unwrap_or(1)
}

/// Строка списка наград.
#[derive(Clone, Debug, PartialEq)]
pub struct Reward {
    pub place: String,
    pub name: String,
    /// Цена от и до, в сферах возвышения. None — ещё не известна.
    pub price: Option<(f32, f32)>,
    /// Значок подходит к нескольким названиям.
    pub alike: bool,
    pub varied: bool,
    /// Сделок на бирже почти не было.
    pub thin: bool,
    /// Цену ещё ищем.
    pub waiting: bool,
}

/// Вещи, о которых надо спросить: уникальные и без свежей цены.
pub fn missing(pack: &Pack, quotes: &Quotes, league: &str, seen: &[Seen], now: u64) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in seen.iter().flat_map(|s| &s.names) {
        if pack.item(Ns::Unique, n).is_some() && quotes.get(league, n, now).is_none_or(|q| q.draft) && !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

/// Список наград: сверху то, что может стоить дороже. Незнакомые вещи сюда не входят.
/// `busy` — вещи, цену которых ещё ищем.
pub fn rewards(pack: &Pack, market: &Market, quotes: &Quotes, league: &str, seen: &[Seen], busy: &[String], now: u64) -> Vec<Reward> {
    let mut out: Vec<Reward> = seen
        .iter()
        .filter(|s| !s.names.is_empty())
        .map(|s| {
            let mut r = Reward { place: s.place(), name: String::new(), price: None, alike: s.names.len() > 1, varied: false, thin: false, waiting: false };
            let mut shown: Vec<&str> = vec![];
            for n in &s.names {
                let unique = pack.item(Ns::Unique, n);
                shown.push(unique.or_else(|| pack.item(Ns::Item, n)).map_or(n.as_str(), |e| e.ru));
                let p = if unique.is_some() {
                    let q = quotes.get(league, n, now);
                    r.varied |= q.is_some_and(|q| q.varied);
                    q.filter(|q| q.low > 0.0).map(|q| (q.low, q.high.max(q.low)))
                } else {
                    r.thin |= market.thin(n);
                    market.get(n).map(|p| (p, p))
                };
                r.waiting |= busy.contains(n);
                r.price = match (r.price, p) {
                    (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                    (a, b) => a.or(b),
                };
            }
            r.name = join(&shown);
            r
        })
        .collect();
    // вещь за 1–1000 важнее вещи за 20: её стоит проверить, поэтому считаем середину диапазона по порядку величины
    let worth = |r: &Reward| r.price.map_or(-1.0, |p| (p.0 * p.1).sqrt());
    out.sort_by(|a, b| worth(b).total_cmp(&worth(a)));
    out
}

/// «Предзнаменование порчи или правосторонней отмены»: одинаковое первое слово не повторяется.
fn join(names: &[&str]) -> String {
    let first = |s: &str| s.split(' ').next().unwrap_or("").to_string();
    let same = names.len() > 1 && names.iter().all(|n| first(n) == first(names[0]) && n.contains(' '));
    names.iter().enumerate().map(|(i, n)| if same && i > 0 { n.split_once(' ').map_or(*n, |x| x.1) } else { n }).collect::<Vec<_>>().join(" или ")
}
