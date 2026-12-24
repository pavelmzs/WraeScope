//! Важность аффиксов по рынку.
//!
//! Для класса предметов берём с trade2 две выборки редких вещей: дорогие и дешёвые, и считаем,
//! во сколько раз чаще стат встречается у дорогих. Начальная важность записана в data/affixes.txt, рынок её двигает:
//! сама частота видит не всё, например не отличает сильный тир от слабого.
//! Данные хранятся в market.cache отдельно для каждой лиги и пересобираются, когда вышла новая
//! лига, обновилась игра или прошло несколько дней. Сначала берём готовый файл сайта, он собирает то же самое
//! для всех сразу; сами изучаем только то, чего в нём нет.

use crate::trade::{Client, Http};
use crate::price::Listing;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fmt::Write;
use std::time::{Duration, Instant};

/// Сколько дней верим собранным данным.
pub const FRESH_DAYS: u64 = 3;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Class {
    pub league: String,
    /// Категория trade2: weapon.twosword, accessory.ring …
    pub name: String,
    pub when: u64,
    /// Отметка версии игры: сменилась — был патч.
    pub game: u64,
    pub hi: u16,
    pub lo: u16,
    /// Обычный DPS (или сумма защиты) у дешёвых и у дорогих вещей.
    pub power: (f32, f32),
    /// Номер стата, у скольких дорогих есть, у скольких дешёвых.
    pub stats: Vec<(u32, u16, u16)>,
}

/// Номер стата из "explicit.stat_3035140377" или "stat.crafted.stat_3035140377|5".
pub fn stat_no(id: &str) -> Option<u32> {
    let d = &id[id.rfind("stat_")? + 5..];
    d[..d.find(|c: char| !c.is_ascii_digit()).unwrap_or(d.len())].parse().ok()
}

/// Какой это стат по своему устройству. Конкретных названий здесь нет, только форма.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// «+3 к уровню умений»
    Level,
    /// Срабатывание, новое свойство, любая строка без чисел: меняет, как работает вещь.
    Effect,
    /// Обычное число: урон, здоровье, сопротивление.
    Number,
}

pub fn shape(en: &str) -> Shape {
    let s = en.to_lowercase();
    if s.contains("level of all") || s.contains("to level of") {
        Shape::Level
    } else if !en.contains('#') || s.contains("trigger") || s.starts_with("grants skill") || s.starts_with("allocates") {
        Shape::Effect
    } else {
        Shape::Number
    }
}

impl Class {
    pub fn fresh(&self, now: u64, game: u64) -> bool {
        now.saturating_sub(self.when) < FRESH_DAYS * 86400 && (game == 0 || self.game == 0 || self.game == game)
    }

    fn count(&self, no: u32) -> (f32, f32) {
        self.stats.binary_search_by_key(&no, |s| s.0).map_or((0.0, 0.0), |i| (self.stats[i].1 as f32, self.stats[i].2 as f32))
    }

    /// Во сколько раз чаще стат бывает у дорогих вещей и на скольких вещах это видно.
    pub fn lift(&self, no: u32) -> (f32, f32) {
        let (h, l) = self.count(no);
        (((h + 0.5) / (self.hi as f32 + 1.0)) / ((l + 0.5) / (self.lo as f32 + 1.0)), h + l)
    }

    /// Где число лежит между дешёвыми (0) и дорогими (1) вещами.
    pub fn power_at(&self, v: f32) -> Option<f32> {
        let (a, b) = self.power;
        (b > a && a > 0.0).then(|| (v - a) / (b - a))
    }
}

/// Встроенный список важности data/affixes.txt: (к каким классам, текст стата, важность 0..1).
pub fn book() -> &'static [(&'static str, &'static str, f32)] {
    static BOOK: std::sync::OnceLock<Vec<(&str, &str, f32)>> = std::sync::OnceLock::new();
    BOOK.get_or_init(|| {
        let (mut out, mut classes) = (vec![], "*");
        for l in include_str!("../data/affixes.txt").lines().map(str::trim) {
            if let Some(c) = l.strip_prefix('[') {
                classes = c.trim_end_matches(']');
            } else if let Some((n, text)) = l.split_once(' ') {
                if let Ok(n) = n.parse::<f32>() {
                    out.push((classes, text, n / 100.0));
                }
            }
        }
        out
    })
}

/// Насколько строка списка подходит классу: 3 — названа сама вещь, 2 — её группа, 1 — любые вещи.
fn fits(classes: &str, name: &str) -> u8 {
    let one = |c: &str| match c.strip_suffix('*') {
        Some("") => 1,
        Some(group) if name.starts_with(group) => 2,
        None if c == name => 3,
        _ => 0,
    };
    classes.split(' ').map(one).max().unwrap_or(0)
}

/// Важность без данных рынка. Уровни и особые эффекты выше чисел, остальное по списку.
fn prior(name: Option<&str>, en: &str) -> f32 {
    let name = name.unwrap_or("");
    let listed = book().iter().filter(|b| b.1 == en).map(|b| (fits(b.0, name), b.2)).filter(|b| b.0 > 0).max_by_key(|b| b.0);
    match (listed, shape(en)) {
        (Some((_, w)), _) => w,
        (_, Shape::Level) => 0.86,
        (_, Shape::Effect) => 0.8,
        // свойства карт и прочего в списке не описаны: там все числа равны
        _ if !ALL.contains(&name) => 0.5,
        _ => 0.45,
    }
}

/// Важность 0..1 и пояснение «во сколько раз чаще у дорогих». `name` — класс вещи, как на trade2.
pub fn importance(class: Option<&Class>, name: Option<&str>, id: &str, en: &str) -> (f32, Option<f32>) {
    let prior = prior(name, en);
    let (Some(c), Some(no)) = (class, stat_no(id)) else { return (prior, None) };
    let (lift, seen) = c.lift(no);
    let (h, l) = c.count(no);
    // Насколько случайным может быть такое отношение. При 5 вещах против 7 оно почти ничего не значит.
    let spread = 1.0 / (h + 0.5) + 1.0 / (l + 0.5);
    let k = 0.35 / (0.35 + spread);
    let mut v = prior + 0.3 * lift.ln().clamp(-2.0, 2.0) * k;
    // Заведомо важное рынок опускает, только если он явно против, а не из-за случайности или редкости в выборке.
    if prior >= 0.6 && !(seen >= 12.0 && lift < 0.6 && lift.ln() + 1.5 * spread.sqrt() < 0.0) {
        v = v.max(prior - 0.06);
    }
    (v.clamp(0.05, 1.0), (seen >= 3.0).then_some(lift))
}

#[derive(Clone, Debug, Default)]
pub struct Store {
    pub list: Vec<Class>,
}

impl Store {
    pub fn get(&self, league: &str, class: &str) -> Option<&Class> {
        self.list.iter().find(|c| c.league == league && c.name == class)
    }

    pub fn put(&mut self, c: Class) {
        self.list.retain(|x| !(x.league == c.league && x.name == c.name));
        self.list.push(c);
    }

    /// Готовый файл сайта: берём классы, которых у нас нет или которые там новее. Сколько взято.
    /// Свой более свежий класс остаётся: игрок изучил его сам.
    pub fn merge(&mut self, site: Store, now: u64) -> usize {
        let mut taken = 0;
        for c in site.list {
            // время из будущего держало бы запись свежей вечно
            let usable = c.hi > 0 && c.lo > 0 && !c.stats.is_empty() && c.when <= now + 3600;
            if usable && self.get(&c.league, &c.name).map_or(true, |mine| mine.when < c.when) {
                self.put(c);
                taken += 1;
            }
        }
        taken
    }

    pub fn save(&self) -> String {
        let mut o = String::from("P2MARKET1\n");
        for c in &self.list {
            let _ = write!(o, "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t", c.league, c.name, c.when, c.game, c.hi, c.lo, c.power.0, c.power.1);
            for (i, s) in c.stats.iter().enumerate() {
                let _ = write!(o, "{}{}:{}:{}", if i > 0 { "," } else { "" }, s.0, s.1, s.2);
            }
            o.push('\n');
        }
        o
    }

    pub fn load(s: &str) -> Store {
        let mut st = Store::default();
        let mut l = s.lines();
        if l.next() != Some("P2MARKET1") {
            return st;
        }
        for x in l {
            let f: Vec<&str> = x.split('\t').collect();
            if f.len() != 9 {
                continue;
            }
            let n = |i: usize| f[i].parse::<f64>().unwrap_or(0.0);
            let mut stats: Vec<(u32, u16, u16)> = f[8]
                .split(',')
                .filter_map(|s| {
                    let mut p = s.split(':');
                    Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?))
                })
                .collect();
            stats.sort();
            st.list.push(Class { league: f[0].into(), name: f[1].into(), when: n(2) as u64, game: n(3) as u64, hi: n(4) as u16, lo: n(5) as u16, power: (n(6) as f32, n(7) as f32), stats });
        }
        st
    }
}

/// Ценовые полосы: (дорогая ли, минимум, максимум, валюта).
const HI: [(f32, Option<f32>, &str); 5] = [(100.0, None, "divine"), (30.0, None, "divine"), (10.0, None, "divine"), (3.0, None, "divine"), (1.0, None, "divine")];
const LO: [(f32, Option<f32>, &str); 2] = [(5.0, Some(15.0), "exalted"), (20.0, Some(40.0), "exalted")];
/// Сколько вещей берём из одной полосы и сколько всего нужно дорогих.
const PER_BAND: usize = 20;
const WANT_HI: usize = 50;

/// Сбор данных по одному классу, маленькими шагами: каждый шаг — один запрос.
pub struct Learner {
    pub league: String,
    pub class: String,
    pub game: u64,
    bands: Vec<(bool, (f32, Option<f32>, &'static str))>,
    ids: Vec<String>,
    query: String,
    hi_side: bool,
    hi: Vec<Listing>,
    lo: Vec<Listing>,
}

impl Learner {
    pub fn new(league: &str, class: &str, game: u64) -> Self {
        // с конца: сначала дешёвые, потом дорогие от самых дорогих вниз
        let mut bands: Vec<_> = HI.iter().rev().map(|b| (true, *b)).collect();
        bands.extend(LO.iter().map(|b| (false, *b)));
        Learner { league: league.into(), class: class.into(), game, bands, ids: vec![], query: String::new(), hi_side: false, hi: vec![], lo: vec![] }
    }

    fn body(&self, b: (f32, Option<f32>, &str)) -> Value {
        let mut price = json!({"min": b.0 as i64, "option": b.2});
        if let Some(m) = b.1 {
            price["max"] = json!(m as i64);
        }
        let mut ty = json!({"category": {"option": self.class}, "rarity": {"option": "rare"}});
        if !self.class.starts_with("jewel") {
            ty["ilvl"] = json!({"min": 75});
        }
        json!({"query": {
            "status": {"option": "securable"},
            "stats": [{"type": "and", "filters": []}],
            "filters": {
                "type_filters": {"filters": ty},
                // старые лоты чаще переоценены: их просто никто не купил
                "trade_filters": {"filters": {"price": price, "indexed": {"option": "1week"}}}
            }
        }, "sort": {"price": "asc"}})
    }

    /// Один шаг. Some — готово. При ошибке шаг не теряется: следующий вызов повторит его.
    pub fn step(&mut self, c: &mut Client, http: &dyn Http, now: u64) -> Result<Option<Class>, String> {
        if !self.ids.is_empty() {
            let n = self.ids.len().min(10);
            let got = c.fetch(http, &self.ids[..n], &self.query)?;
            self.ids.drain(..n);
            if self.hi_side { &mut self.hi } else { &mut self.lo }.extend(got);
            return Ok(None);
        }
        let next = loop {
            match self.bands.pop() {
                // дорогих уже хватает, более дешёвые полосы не нужны
                Some((true, _)) if self.hi.len() >= WANT_HI => continue,
                x => break x,
            }
        };
        let Some((side, band)) = next else { return Ok(Some(self.finish(now))) };
        let r = match c.find(http, &self.league, &self.body(band).to_string()) {
            Ok(r) => r,
            Err(e) => {
                self.bands.push((side, band));
                return Err(e);
            }
        };
        self.hi_side = side;
        self.query = r.id;
        // берём равномерно по всей выдаче, а не первые подряд
        let n = r.result.len();
        let k = n.min(PER_BAND);
        self.ids = (0..k).map(|i| r.result[i * n / k].clone()).collect();
        Ok(None)
    }

    pub fn finish(&self, now: u64) -> Class {
        let mut m: std::collections::BTreeMap<u32, (u16, u16)> = Default::default();
        for (side, list) in [(true, &self.hi), (false, &self.lo)] {
            for l in list {
                for s in &l.stats {
                    let e = m.entry(*s).or_default();
                    if side { e.0 += 1 } else { e.1 += 1 }
                }
            }
        }
        let median = |l: &[Listing]| {
            let mut v: Vec<f32> = l.iter().map(|x| if x.dps > 0.0 { x.dps } else { x.defence }).filter(|v| *v > 0.0).collect();
            v.sort_by(f32::total_cmp);
            v.get(v.len() / 2).copied().unwrap_or(0.0)
        };
        Class {
            league: self.league.clone(),
            name: self.class.clone(),
            when: now,
            game: self.game,
            hi: self.hi.len() as u16,
            lo: self.lo.len() as u16,
            power: (median(&self.lo), median(&self.hi)),
            stats: m.into_iter().map(|(k, v)| (k, v.0, v.1)).collect(),
        }
    }

    /// Готовые выборки, для проверок.
    #[cfg(test)]
    pub fn feed(&mut self, hi: Vec<Listing>, lo: Vec<Listing>) {
        (self.hi, self.lo) = (hi, lo);
    }
}

struct Task {
    learner: Learner,
    steps: u32,
    /// Сервер уже один раз отверг запрос этого класса.
    refused: bool,
}

/// Что вышло из очередного шага очереди.
pub enum Progress {
    /// Класс, сделано шагов, осталось классов после него.
    Step(String, u32, usize),
    Done(Class),
    /// Сбой: очередь цела, продолжим через столько секунд.
    Paused(String, u64),
    /// Сервер дважды отверг запрос именно этого класса, идём дальше без него.
    Skipped(String, String),
}

/// Очередь классов. Сбой сети её не стирает, а ставит на паузу: 30 с, 1, 2, 4, 8 и дальше по 10 минут.
#[derive(Default)]
pub struct Study {
    queue: VecDeque<Task>,
    pause: Option<Instant>,
    fails: u32,
}

impl Study {
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// Добавить класс; если он уже в очереди, собранное сохраняется. `urgent` — раньше остальных.
    pub fn add(&mut self, league: &str, class: &str, game: u64, urgent: bool) {
        let old = self.queue.iter().position(|q| q.learner.class == class && q.learner.league == league);
        let task = old.and_then(|i| self.queue.remove(i)).unwrap_or_else(|| Task { learner: Learner::new(league, class, game), steps: 0, refused: false });
        if urgent { self.queue.push_front(task) } else { self.queue.push_back(task) }
    }

    /// Лига сменилась: классы прежней больше не нужны, лимиты trade2 на них не тратим.
    pub fn only(&mut self, league: &str) {
        self.queue.retain(|q| q.learner.league == league);
    }

    /// trade2 снова отвечает: паузу можно не досиживать. Лимиты запросов при этом действуют как обычно.
    pub fn resume(&mut self) {
        (self.pause, self.fails) = (None, 0);
    }

    pub fn ready(&self, t: Instant) -> bool {
        !self.queue.is_empty() && self.pause.map_or(true, |p| t >= p)
    }

    /// Один запрос для первого класса в очереди. Запас лимита проверяет вызывающий.
    pub fn step(&mut self, c: &mut Client, http: &dyn Http, now: u64, t: Instant) -> Option<Progress> {
        if !self.ready(t) {
            return None;
        }
        let left = self.queue.len() - 1;
        let q = self.queue.front_mut()?;
        let e = match q.learner.step(c, http, now) {
            Ok(done) => {
                q.steps += 1;
                let step = Progress::Step(q.learner.class.clone(), q.steps, left);
                self.resume();
                return Some(match done {
                    Some(class) => {
                        self.queue.pop_front();
                        Progress::Done(class)
                    }
                    None => step,
                });
            }
            Err(e) => e,
        };
        if matches!(c.status, 400 | 404 | 422) {
            // Связь есть, не понравился сам запрос. Мог устареть номер поиска, поэтому один раз собираем класс заново.
            if q.refused {
                let class = q.learner.class.clone();
                self.queue.pop_front();
                return Some(Progress::Skipped(class, e));
            }
            let l = &q.learner;
            *q = Task { learner: Learner::new(&l.league, &l.class, l.game), steps: 0, refused: true };
        }
        let secs = (30u64 << self.fails.min(5)).min(600);
        self.fails += 1;
        self.pause = Some(Instant::now().max(t) + Duration::from_secs(secs));
        if self.fails % 3 == 0 {
            self.queue.rotate_left(1); // вдруг дело в одном классе: пусть не держит остальные
        }
        Some(Progress::Paused(e, secs))
    }
}

/// Классы для пункта «Изучить рынок целиком».
pub const ALL: [&str; 31] = [
    "accessory.amulet", "accessory.ring", "accessory.belt", "armour.chest", "armour.helmet", "armour.gloves", "armour.boots", "armour.quiver",
    "armour.towershield", "armour.crestshield", "armour.targe", "armour.buckler", "armour.focus", "jewel", "weapon.bow", "weapon.crossbow",
    "weapon.warstaff", "weapon.staff", "weapon.wand", "weapon.sceptre", "weapon.spear", "weapon.talisman", "weapon.twosword", "weapon.onesword",
    "weapon.twomace", "weapon.onemace", "weapon.twoaxe", "weapon.oneaxe", "weapon.flail", "weapon.dagger", "weapon.claw",
];
