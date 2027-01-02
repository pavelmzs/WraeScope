//! Поиск на trade2: один запрос поиска и один запрос лотов на проверку.
//! Лимиты читаются из ответов сервера, до их нарушения дело не доходит.

use crate::eval::{Plan, Shop};
use crate::parse::{Item, Rarity};
use crate::price::Listing;
use crate::meta::stat_no;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Адреса поиска: домен и начало пути. Второй — новый сайт PoE 2, правила и лимиты у них общие.
pub const HOSTS: [(&str, &str); 2] = [("www.pathofexile.com", "/api/trade2"), ("pathofexile2.com", "/api/trade")];

pub struct Resp {
    pub status: u32,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.as_str())
    }
}

pub trait Http {
    fn send(&self, method: &str, host: &str, path: &str, body: Option<&str>) -> Result<Resp, String>;

    fn send_many(&self, reqs: &[(&str, &str, &str, Option<&str>)]) -> Vec<Result<Resp, String>> {
        reqs.iter().map(|&(m, h, p, b)| self.send(m, h, p, b)).collect()
    }
}

/// Отдельный бакет правил одного имени (`ip`, `account`, ...), чтобы чужие запросы в одном правиле не удваивались в другом.
/// Метки времени хранятся в знаковых миллисекундах `i64` относительно `Limiter::origin` (отрицательные метки
/// корректно представляют до-загрузочную историю при uptime Windows < 5 мин, не блокируя короткие окна `Alt+E`).
struct RuleBucket {
    name: String,
    rules: Vec<(usize, u64)>,
    hits_ms: Vec<i64>,
}

impl RuleBucket {
    fn new(name: &str, rules: &[(usize, u64)]) -> Self {
        RuleBucket { name: name.into(), rules: rules.to_vec(), hits_ms: vec![] }
    }

    fn used(&self, now_ms: i64, win: u64) -> usize {
        let win_ms = (win as i64 + 1) * 1000;
        self.hits_ms.iter().filter(|&&h| now_ms - h < win_ms).count()
    }

    fn wait(&self, now_ms: i64) -> Duration {
        let mut w = Duration::ZERO;
        for &(max, win) in &self.rules {
            let win_ms = (win as i64 + 1) * 1000;
            let recent: Vec<i64> = self.hits_ms.iter().copied().filter(|&h| now_ms - h < win_ms).collect();
            if max > 0 && recent.len() >= max {
                let oldest = recent[recent.len() - max];
                let rem_ms = (win_ms - (now_ms - oldest)).max(0) as u64;
                w = w.max(Duration::from_millis(rem_ms));
            }
        }
        w
    }

    fn hit(&mut self, now_ms: i64) {
        let keep_ms = (self.rules.iter().map(|r| r.1).max().unwrap_or(60) as i64 + 1) * 1000;
        self.hits_ms.retain(|&h| now_ms - h < keep_ms);
        self.hits_ms.push(now_ms);
    }

    fn foreign(&mut self, mut seen: Vec<(u64, u64)>, now_ms: i64) {
        seen.sort();
        let mut newest: i64 = 0;
        for (win, n) in seen {
            let mine = self.used(now_ms, win) as u64;
            let t_ms = now_ms - newest * 1000;
            (mine..n).for_each(|_| self.hits_ms.push(t_ms));
            self.hits_ms.sort_unstable();
            newest = win as i64 + 1;
        }
    }
}

/// Повторяет правила сервера (`x-rate-limit-*`): не больше max запросов за window секунд.
pub struct Limiter {
    origin: Instant,
    buckets: Vec<RuleBucket>,
    blocked: Option<Instant>,
    /// Получали ли уже настоящие правила от сервера (после старта или reset — ещё нет).
    learned: bool,
}

impl Limiter {
    pub fn new(rules: &[(usize, u64)]) -> Self {
        Limiter { origin: Instant::now(), buckets: vec![RuleBucket::new("_default", rules)], blocked: None, learned: false }
    }

    fn now_ms(&self, now: Instant) -> i64 {
        if now >= self.origin {
            now.duration_since(self.origin).as_millis().min(i64::MAX as u128) as i64
        } else {
            -(self.origin.duration_since(now).as_millis().min(i64::MAX as u128) as i64)
        }
    }

    /// Сколько ждать до следующего разрешённого запроса.
    pub fn wait(&self, now: Instant) -> Duration {
        let mut w = self.blocked.map_or(Duration::ZERO, |b| b.saturating_duration_since(now));
        let now_ms = self.now_ms(now);
        for b in &self.buckets {
            w = w.max(b.wait(now_ms));
        }
        w
    }

    pub fn is_blocked(&self, now: Instant) -> bool {
        self.blocked.is_some_and(|b| b > now)
    }

    pub fn is_learned(&self) -> bool {
        self.learned
    }

    pub fn has_window_at_least(&self, min_win: u64) -> bool {
        self.buckets.iter().any(|b| b.rules.iter().any(|&(max, win)| max > 0 && win >= min_win))
    }

    /// Хватает ли свободных слотов сразу на `n` запросов во всех окнах без нарушения лимита.
    pub fn can_fit(&self, n: usize, now: Instant) -> bool {
        let now_ms = self.now_ms(now);
        !self.is_blocked(now)
            && !self.buckets.is_empty()
            && self.buckets.iter().all(|b| !b.rules.is_empty() && b.rules.iter().all(|&(max, win)| max > 0 && b.used(now_ms, win) + n <= max))
    }

    /// Критичный остаток в длинных окнах (минута, 5 минут, 6 часов): оставляем ~10% (2 из 15, 3 из 30, 10 из 600)
    /// на ручной поиск, чтобы автопоиск не уводил в долгий блок. Короткое окно (5 за 10 с) не триггерит кнопку.
    pub fn tight(&self, now: Instant) -> bool {
        let now_ms = self.now_ms(now);
        self.buckets.iter().any(|b| {
            b.rules.iter().filter(|r| r.1 >= 60).any(|&(max, win)| {
                let reserve = max.div_ceil(10).clamp(1, 10);
                max > 0 && b.used(now_ms, win) + reserve >= max
            })
        })
    }

    /// Предельный остаток для серий однотипных предметов и однозапросных проверок (карты, уники):
    /// пропускаем автопоиск почти до конца лимита, оставляя последний слот на ручную кнопку.
    pub fn critical(&self, now: Instant) -> bool {
        let now_ms = self.now_ms(now);
        self.buckets.iter().any(|b| {
            b.rules.iter().filter(|r| r.1 >= 60).any(|&(max, win)| {
                let reserve = if max >= 100 { 5 } else { 1 };
                max > 0 && b.used(now_ms, win) + reserve >= max
            })
        })
    }

    /// Проверка фазового запаса для распределённого помощника по всем выученным бакетам.
    pub fn helper_search_ok(&self, steps_left: usize, now: Instant) -> bool {
        if !self.learned || self.is_blocked(now) || !self.wait(now).is_zero() || !self.has_window_at_least(3600) {
            return false;
        }
        let now_ms = self.now_ms(now);
        let need = steps_left.max(1);
        self.buckets.iter().all(|b| {
            !b.rules.is_empty()
                && b.rules.iter().all(|&(max, win)| {
                    if max == 0 {
                        return false;
                    }
                    let u = b.used(now_ms, win);
                    if win <= 15 {
                        u == 0
                    } else if win < 3600 {
                        (u + need) * 4 <= max
                    } else {
                        (u + need) * 2 <= max
                    }
                })
        })
    }

    /// Текущее заполнение `(used, max)` самого тесного длинного окна (`win >= 3600 с`) после обучения заголовкам.
    pub fn long_window_usage(&self, now: Instant) -> Option<(usize, usize)> {
        if !self.learned {
            return None;
        }
        let now_ms = self.now_ms(now);
        let mut best: Option<(usize, usize)> = None;
        for b in &self.buckets {
            for &(max, win) in &b.rules {
                if win >= 3600 && max > 0 {
                    let u = b.used(now_ms, win);
                    let replace = match best {
                        None => true,
                        Some((bu, bm)) => u * bm > bu * max || (u * bm == bu * max && max < bm),
                    };
                    if replace {
                        best = Some((u, max));
                    }
                }
            }
        }
        best
    }

    /// Проверка фазового запаса `/fetch` для помощника (`allow_one_short`: допускаем наш 1 хит из `HelpFetch1`).
    pub fn helper_fetch_ok(&self, need_fetches: usize, allow_one_short: bool, now: Instant) -> bool {
        if !self.learned || self.is_blocked(now) || !self.wait(now).is_zero() {
            return false;
        }
        let now_ms = self.now_ms(now);
        let need = need_fetches.max(1);
        self.buckets.iter().all(|b| {
            !b.rules.is_empty()
                && b.rules.iter().all(|&(max, win)| {
                    if max == 0 {
                        return false;
                    }
                    let u = b.used(now_ms, win);
                    if win <= 5 {
                        if allow_one_short {
                            u <= 1 && (u + 1) * 4 <= max
                        } else {
                            u == 0
                        }
                    } else {
                        (u + need) * 4 <= max
                    }
                })
        })
    }

    pub fn hit(&mut self, now: Instant) {
        let now_ms = self.now_ms(now);
        for b in &mut self.buckets {
            b.hit(now_ms);
        }
    }

    pub fn learn(&mut self, r: &Resp, now: Instant) {
        let now_ms = self.now_ms(now);
        if let Some(names) = r.header("x-rate-limit-rules") {
            let mut parsed_any = false;
            let mut active_names: Vec<String> = Vec::new();
            let default_hits = self.buckets.iter().find(|b| b.name == "_default").map(|b| b.hits_ms.clone());
            for raw_n in names.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let key = raw_n.to_ascii_lowercase();
                let limit = r.header(&format!("x-rate-limit-{raw_n}")).unwrap_or("");
                let state = r.header(&format!("x-rate-limit-{raw_n}-state")).unwrap_or("");
                let mut rules = vec![];
                let mut seen: Vec<(u64, u64)> = vec![];
                for (l, s) in limit.split(',').zip(state.split(',').chain(std::iter::repeat(""))) {
                    let v: Vec<u64> = l.split(':').filter_map(|x| x.trim().parse().ok()).collect();
                    let st: Vec<u64> = s.split(':').filter_map(|x| x.trim().parse().ok()).collect();
                    let [max, win, ..] = v[..] else { continue };
                    rules.push((max as usize, win));
                    seen.push((win, st.first().copied().unwrap_or(0).min(max)));
                    if let Some(&p) = st.get(2).filter(|p| **p > 0) {
                        self.block(now, p);
                    }
                }
                if !rules.is_empty() {
                    parsed_any = true;
                    active_names.push(key.clone());
                    if let Some(b) = self.buckets.iter_mut().find(|b| b.name == key) {
                        b.rules = rules;
                        b.foreign(seen, now_ms);
                    } else {
                        let mut b = RuleBucket::new(&key, &rules);
                        if let Some(h) = &default_hits {
                            b.hits_ms = h.clone();
                        }
                        b.foreign(seen, now_ms);
                        self.buckets.push(b);
                    }
                }
            }
            if parsed_any {
                self.buckets.retain(|b| active_names.iter().any(|n| n == &b.name));
                self.learned = true;
            }
        }
        if r.status == 429 {
            let s = r.header("retry-after").and_then(|v| v.trim().parse().ok()).unwrap_or(60);
            self.block(now, s);
        }
    }

    fn block(&mut self, now: Instant, secs: u64) {
        let t = now + Duration::from_secs(secs.min(3600));
        self.blocked = Some(self.blocked.map_or(t, |b| b.max(t)));
    }

    /// Сбросить накопленную историю запросов и активную блокировку (например, после смены IP).
    pub fn reset(&mut self) {
        for b in &mut self.buckets {
            b.hits_ms.clear();
        }
        self.blocked = None;
        self.learned = false;
    }
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    message: String,
}
#[derive(Deserialize)]
pub struct SearchBody {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub result: Vec<String>,
    #[serde(default)]
    pub total: u64,
    error: Option<ApiError>,
}
#[derive(Deserialize)]
struct FetchBody {
    #[serde(default)]
    result: Vec<Value>,
    error: Option<ApiError>,
}

/// Один лот. Поля берём по одному: лишнее или новое поле в ответе не ломает остальное.
fn listing(v: &Value) -> Option<Listing> {
    let (l, i) = (v.get("listing")?, v.get("item")?);
    let p = l.get("price")?;
    let e = &i["extended"];
    let f = |v: &Value| v.as_f64().unwrap_or(0.0) as f32;
    let mut stats: Vec<u32> = ["explicitMods", "fracturedMods", "desecratedMods", "craftedMods"]
        .iter()
        .filter_map(|k| i[*k].as_array())
        .flatten()
        .filter_map(|m| stat_no(m["hash"].as_str()?))
        .collect();
    if stats.is_empty() {
        // прежний вид ответа: extended.hashes.explicit = [["explicit.stat_1", [0]], …]
        let h = ["explicit", "fractured", "desecrated", "crafted"];
        stats = h.iter().filter_map(|k| e["hashes"][*k].as_array()).flatten().filter_map(|x| stat_no(x[0].as_str()?)).collect();
    }
    stats.sort();
    stats.dedup();
    Some(Listing {
        item: crate::lot::Lot::read(i),
        amount: f(&p["amount"]),
        currency: p["currency"].as_str()?.into(),
        ex: None,
        seller: l["account"]["name"].as_str().unwrap_or("").into(),
        indexed: unix(l["indexed"].as_str().unwrap_or("")).unwrap_or(0),
        ilvl: i["ilvl"].as_u64().unwrap_or(0) as u32,
        dps: f(&e["dps"]),
        defence: f(&e["ar"]) + f(&e["ev"]) + f(&e["es"]),
        stats,
    })
}

pub fn read_all(items: &[Value]) -> Vec<Listing> {
    items.iter().filter_map(listing).collect()
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Условие именно этой выдачи, даже пока в окне уже меняют фильтры.
    pub unrevealed_min: u8,
    pub id: String,
    pub total: u64,
    pub list: Vec<Listing>,
    /// 0 — точный поиск, 1 — «все, кроме одного», 2 — только два главных стата (уникальные — только имя).
    pub relaxed: u8,
    /// Когда получен ответ: сохранённая цена показывается вместе с возрастом.
    pub at: Option<Instant>,
    host: usize,
    rest: Vec<String>,
}

impl Found {
    pub fn more(&self) -> bool {
        !self.rest.is_empty()
    }
}

/// Ответы последних поисков. Тот же предмет с теми же фильтрами не тратит лимит trade2 заново.
#[derive(Default)]
pub struct Recent(Vec<(String, Instant, Found)>);

impl Recent {
    /// Сколько верим ответу. «Обновить» ищет заново всегда.
    pub const KEEP: Duration = Duration::from_secs(15 * 60);

    pub fn key(league: &str, plan: &Plan, it: &Item, shop: &Shop) -> String {
        // мягкие уровни входят в ключ: они зависят не только от точного запроса
        (0..plan.levels()).fold(league.to_string(), |k, level| format!("{k}\n{}", plan.query(it, shop, level)))
    }

    pub fn get(&self, key: &str, now: Instant) -> Option<&Found> {
        self.0.iter().find(|x| x.0 == key && now.duration_since(x.1) < Self::KEEP).map(|x| &x.2)
    }

    pub fn put(&mut self, key: String, now: Instant, f: Found) {
        self.0.retain(|x| x.0 != key && now.duration_since(x.1) < Self::KEEP);
        if self.0.len() >= 96 {
            self.0.remove(0);
        }
        self.0.push((key, now, f));
    }
}

/// Почему нет ответа.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// Лимит trade2: искать можно с этого момента, и только когда игрок нажмёт кнопку.
    Limit(Instant),
    /// Поисков подряд уже много: следующий начнёт игрок кнопкой.
    Ask,
    Other(String),
}

/// Кто начал поиск.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Программа сама: на экране новый предмет.
    Auto,
    /// Игрок нажал «Искать» с новыми условиями: такой же недавний ответ подойдёт.
    Click,
    /// Игрок нажал «Обновить»: нужен свежий ответ.
    Fresh,
}

/// Все поиски игрока идут через этот стол: память ответов, лимит, сам поиск.
/// После лимита ни одного запроса, пока игрок сам не нажмёт кнопку поиска.
#[derive(Default)]
pub struct Desk {
    pub client: Client,
    recent: Recent,
    hold: Option<Instant>,
    /// Серия однотипных предметов подряд: категория, время последнего и число подряд.
    streak: Option<(String, Instant, usize)>,
    /// Последний ответ взят из памяти.
    pub cached: bool,
}

impl Desk {
    /// Пока проверки одной категории идут с паузой не дольше этого, считаем их серией (например, пачка карт).
    const SERIES: Duration = Duration::from_secs(45);
    /// Короткая пауза короткого окна (5 за 10 с), которую поток пережидает сам без ошибки и без кнопки.
    pub const PACE_MAX: Duration = Duration::from_secs(12);

    /// Однозапросный предмет (карта/путевой камень, уник, точный план) или серия однотипных вещей подряд.
    fn is_series(&self, plan: &Plan, it: &Item, now: Instant) -> bool {
        plan.levels() == 1
            || !it.category.is_empty()
                && self.streak.as_ref().is_some_and(|(cat, t, _)| *cat == it.category && now.duration_since(*t) <= Self::SERIES)
    }

    fn record_streak(&mut self, it: &Item, now: Instant) {
        if it.category.is_empty() {
            self.streak = None;
            return;
        }
        self.streak = match &self.streak {
            Some((cat, t, n)) if *cat == it.category && now.duration_since(*t) <= Self::SERIES => Some((cat.clone(), now, n + 1)),
            _ => Some((it.category.clone(), now, 1)),
        };
    }

    /// Есть ли уже свежий ответ в памяти (такой не тратит лимит и не ждёт).
    pub fn has_cached(&self, league: &str, plan: &Plan, it: &Item, shop: &Shop, how: How) -> bool {
        how != How::Fresh && self.recent.get(&Recent::key(league, plan, it, shop), Instant::now()).is_some()
    }

    /// Можно ли начать автопоиск без кнопки.
    pub fn can_auto(&self, plan: &Plan, it: &Item, now: Instant) -> bool {
        if self.hold.is_some() {
            return false;
        }
        if self.is_series(plan, it, now) {
            !self.client.critical(now)
        } else {
            !self.client.tight(now)
        }
    }

    /// Короткая пауза из-за быстрого окна (5 за 10 с): если она <= `PACE_MAX` и сервер не выдавал бан,
    /// поток может мягко переждать её (с мгновенной отменой при новом предмете) вместо срабатывания лимита.
    pub fn pace(&self, now: Instant) -> Option<Duration> {
        if self.hold.is_some()
            || self.client.search.is_blocked(now)
            || self.client.fetch.is_blocked(now)
            || self.client.fetch.wait(now) > Duration::from_secs(4)
        {
            return None;
        }
        let w = self.client.search.wait(now);
        (!w.is_zero() && w <= Self::PACE_MAX).then_some(w)
    }

    /// Ждём игрока: чтобы не слать лишних запросов, пока лимит не освободится.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn held(&self) -> bool {
        self.hold.is_some()
    }

    /// Вручную снять блокировку и счётчики лимитов (например, если сменился IP или лимит снялся раньше).
    pub fn reset_limit(&mut self) {
        self.client.reset_limits();
        self.hold = None;
        self.streak = None;
    }

    fn trouble(&mut self, e: String) -> Trouble {
        self.hold = self.client.limited;
        self.hold.map_or(Trouble::Other(e), Trouble::Limit)
    }

    /// Кнопка снимает прошедшую паузу и не ждёт других поисков.
    /// Ответ приходит один раз, сразу с двадцатью лотами: по первым десяти цена получалась другой и прыгала.
    #[allow(clippy::too_many_arguments)]
    pub fn search(&mut self, http: &dyn Http, league: &str, plan: &Plan, it: &Item, shop: &Shop, how: How) -> Result<Found, Trouble> {
        self.client.status = 0;
        self.client.fetch_warn = None;
        self.cached = false;
        let now = Instant::now();
        let click = how != How::Auto;
        if click && self.hold.is_some_and(|t| now >= t) {
            self.hold = None;
        }
        let key = Recent::key(league, plan, it, shop);
        if let Some(f) = self.recent.get(&key, now).filter(|_| how != How::Fresh).cloned() {
            self.record_streak(it, now);
            self.cached = true;
            return Ok(f);
        }
        if let Some(t) = self.hold {
            return Err(Trouble::Limit(t));
        }
        let fw = self.client.fetch.wait(now);
        if self.client.fetch.is_blocked(now) || fw > Duration::from_secs(4) {
            let t = now + fw;
            self.hold = Some(t);
            return Err(Trouble::Limit(t));
        }
        if !click && !self.can_auto(plan, it, now) {
            return Err(Trouble::Ask);
        }
        self.record_streak(it, now);
        // По «Показать похожие» не тратим лишний слот лимита на повторный level 0, если его пустой/малый ответ уже свежий.
        let (start, fallback) = if plan.similar && plan.levels() > 1 {
            let exact_key = format!("{league}\n{}", plan.query(it, shop, 0));
            match self.recent.get(&exact_key, now).filter(|f| f.relaxed == 0 && f.list.len() < 3).cloned() {
                Some(f0) => (1, Some(f0)),
                None => (0, None),
            }
        } else {
            (0, None)
        };
        let mut f = self.client.first_from(http, league, plan, it, shop, start, fallback, true).map_err(|e| self.trouble(e))?;
        f.at = Some(Instant::now());
        if f.relaxed == 0 && !plan.strict() {
            // точный ответ годится и тогда, когда игрок потом сам вернёт те же строки
            let mut exact = plan.clone();
            (exact.chosen, exact.similar) = (true, false);
            self.recent.put(Recent::key(league, &exact, it, shop), Instant::now(), f.clone());
        }
        self.recent.put(key, Instant::now(), f.clone());
        Ok(f)
    }

    /// Когда можно искать следующую вещь из списка. Не чаще одной за 2,5 с: на пять поисков в 10 секунд
    /// одно место остаётся игроку, который наведёт курсор на вещь.
    pub fn next(&self, now: Instant) -> Duration {
        let calm = self.client.asked.map_or(Duration::ZERO, |t| Duration::from_millis(2500).saturating_sub(now.duration_since(t)));
        let hold = self.hold.map_or(Duration::ZERO, |t| t.saturating_duration_since(now));
        calm.max(hold).max(self.client.search.wait(now)).max(self.client.fetch.wait(now))
    }

    /// Самые дешёвые лоты уникальной вещи или камня умения: один поиск и десять лотов. Вызывать, когда `next` вернул ноль.
    /// Условия те же, что у сайта в unique_market.py: цены должны совпадать.
    pub fn named(&mut self, http: &dyn Http, league: &str, name: &str) -> Result<Found, Trouble> {
        let now = Instant::now();
        if let Some(t) = self.hold {
            if now < t {
                return Err(Trouble::Limit(t));
            }
            self.hold = None;
        }
        self.client.fetch_warn = None;
        let mut q = json!({"query": {"status": {"option": "securable"}, "stats": [{"type": "and", "filters": []}]}, "sort": {"price": "asc"}});
        match crate::uniq::gem(name) {
            Some((gem, level)) => {
                // награда не осквернена, а осквернённые камни дешевле
                let mut f = json!({"corrupted": {"option": "false"}});
                if let Some(n) = level {
                    f["gem_level"] = json!({"min": n, "max": n});
                }
                q["query"]["type"] = json!(gem);
                q["query"]["filters"] = json!({"misc_filters": {"filters": f}});
            }
            None => q["query"]["name"] = json!(name),
        }
        let b = self.client.find(http, league, &q.to_string()).map_err(|e| self.trouble(e))?;
        let mut f = Found { id: b.id, total: b.total.max(b.result.len() as u64), host: self.client.host, rest: b.result, ..Default::default() };
        if f.more() {
            self.client.page(http, &mut f).map_err(|e| self.trouble(e))?;
        }
        Ok(f)
    }

    /// Ещё десять лотов по кнопке под таблицей.
    pub fn more(&mut self, http: &dyn Http, mut f: Found) -> Result<Found, Trouble> {
        self.client.fetch_warn = None;
        if let Some(t) = self.hold {
            return Err(Trouble::Limit(t));
        }
        match self.client.page(http, &mut f) {
            Ok(()) => Ok(f),
            Err(e) => Err(self.trouble(e)),
        }
    }
}

/// Поиск, который оборвал лимит: следующий клик продолжит его, а не начнёт с начала.
struct Part {
    key: String,
    when: Instant,
    /// С какой мягкости продолжать: на более точных лотов нет.
    level: u8,
    /// Поиск удался, не хватило только лотов.
    found: Option<Found>,
}
/// Дольше номеру поиска на trade2 не верим.
const PART: Duration = Duration::from_secs(300);

pub struct Client {
    pub(crate) search: Limiter,
    pub(crate) fetch: Limiter,
    /// Какой адрес ответил последним.
    host: usize,
    /// После этого момента новые запросы не начинаем: игрок уже увидел ошибку.
    pub until: Option<Instant>,
    /// Последний вызов упёрся в лимит: когда можно снова.
    pub limited: Option<Instant>,
    part: Option<Part>,
    /// Код последнего ответа; 0 — ответа не было.
    pub status: u32,
    /// Когда ушёл последний запрос поиска.
    asked: Option<Instant>,
    /// Лимиты поиска словами сервера, для журнала.
    pub state: String,
    /// Предупреждение по лимиту /fetch (только при ошибке или остатке <= 2 слотов), для журнала.
    pub fetch_warn: Option<String>,
}

impl Default for Client {
    fn default() -> Self {
        // Осторожные значения до первого ответа сервера, потом берутся настоящие.
        Client {
            search: Limiter::new(&[(5, 10), (15, 60), (30, 300), (600, 21600)]),
            fetch: Limiter::new(&[(12, 4), (16, 12)]),
            host: 0,
            until: None,
            limited: None,
            part: None,
            status: 0,
            asked: None,
            state: String::new(),
            fetch_warn: None,
        }
    }
}

/// Ошибка изолированного фонового шага помощника (`helper_find` / `helper_fetch`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelperErr {
    /// Недостаточно запаса лимитов (или лимиты ещё не выучены) — без штрафа/backoff.
    NotReady,
    /// HTTP 429 / 403 / 5xx / сетевой сбой — требует backoff (и `retry_after_secs`, если сервер указал).
    Backoff { status: u32, retry_after: Option<u64>, msg: String },
    /// Ошибка формата/отказа самого trade2 без бана (например 400).
    Rejected(String),
}

pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn web_link(russian: bool, league: &str, id: &str) -> String {
    format!("https://pathofexile2.com/{}trade/search/poe2/{}/{id}", if russian { "ru/" } else { "" }, encode(league))
}

/// "2026-12-24T01:02:03Z" -> секунды Unix.
pub fn unix(iso: &str) -> Option<u64> {
    let n: Vec<i64> = iso.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
    let [y, m, d, h, mi, s, ..] = n[..] else { return None };
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    Some((days * 86400 + h * 3600 + mi * 60 + s).max(0) as u64)
}

fn trouble(status: u32, api: Option<ApiError>) -> String {
    match (status, api) {
        (_, Some(e)) if e.message.contains("too complex") => "Сайт trade2 не принимает столько условий сразу, это его ограничение. Сними пару строк.".into(),
        (_, Some(e)) => format!("trade2: {}", e.message),
        (401 | 403, _) => "trade2 не пускает запрос (доступ закрыт). Попробуй позже или открой поиск на сайте.".into(),
        (s, _) if s >= 500 => "trade2 сейчас не отвечает, такое бывает при обслуживании.".into(),
        (s, _) => format!("trade2 ответил ошибкой {s}"),
    }
}

impl Client {
    fn tight(&self, now: Instant) -> bool {
        self.search.tight(now)
    }

    fn critical(&self, now: Instant) -> bool {
        self.search.critical(now)
    }

    /// Заблокирован ли сейчас лимитер загрузки лотов (`/fetch`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn fetch_blocked(&self, now: Instant) -> bool {
        self.fetch.is_blocked(now)
    }

    /// Сбросить лимиты поиска и загрузки лотов, а также отложенный незавершённый поиск.
    pub fn reset_limits(&mut self) {
        self.search.reset();
        self.fetch.reset();
        self.limited = None;
        self.asked = None;
        self.part = None;
        self.state.clear();
        self.fetch_warn = None;
    }

    fn is_refused_without_api_error(r: &Resp) -> bool {
        (r.status == 403 || r.status >= 500) && serde_json::from_slice::<SearchBody>(&r.body).map_or(true, |b| b.error.is_none())
    }

    fn parse_fetch(r: &Resp) -> Result<Vec<Listing>, String> {
        let b: FetchBody = serde_json::from_slice(&r.body).map_err(|_| trouble(r.status, None))?;
        if b.error.is_some() || r.status != 200 {
            return Err(trouble(r.status, b.error));
        }
        Ok(read_all(&b.result))
    }

    /// Записать предупреждение по лимиту `/fetch`, если ответ не 200 или осталось <= 2 слотов.
    /// Более серьёзное предупреждение (`status != 200`) не затирается мягким.
    fn record_fetch_warn(slot: &mut Option<String>, r: &Resp) {
        let mut parts = Vec::new();
        if let Some(names) = r.header("x-rate-limit-rules") {
            for n in names.split(',').map(str::trim) {
                let limit = r.header(&format!("x-rate-limit-{n}")).unwrap_or("");
                let state = r.header(&format!("x-rate-limit-{n}-state")).unwrap_or("");
                for (l, s) in limit.split(',').zip(state.split(',').chain(std::iter::repeat(""))) {
                    let v: Vec<u64> = l.split(':').filter_map(|x| x.trim().parse().ok()).collect();
                    let st: Vec<u64> = s.split(':').filter_map(|x| x.trim().parse().ok()).collect();
                    let [max, win, ..] = v[..] else { continue };
                    let used = st.first().copied().unwrap_or(0);
                    let pen = st.get(2).copied().unwrap_or(0);
                    if r.status != 200 || max.saturating_sub(used) <= 2 || pen > 0 {
                        if pen > 0 {
                            parts.push(format!("{used}/{max} за {win}с (бан {pen}с)"));
                        } else {
                            parts.push(format!("{used}/{max} за {win}с"));
                        }
                    }
                }
            }
        }
        if r.status == 200 && parts.is_empty() {
            return;
        }
        let msg = if r.status != 200 {
            let mut head = format!("status={}", r.status);
            if let Some(ra) = r.header("retry-after") {
                head.push_str(&format!(", retry-after={}с", ra.trim()));
            }
            if parts.is_empty() { head } else { format!("{head}, {}", parts.join(", ")) }
        } else {
            parts.join(", ")
        };
        if r.status != 200 || !slot.as_deref().is_some_and(|w| w.starts_with("status=")) {
            *slot = Some(msg);
        }
    }

    fn call(&mut self, http: &dyn Http, search: bool, method: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        self.status = 0;
        self.limited = None;
        let until = self.until;
        let late = |t: Instant| until.is_some_and(|u| t >= u);
        let lim = if search { &mut self.search } else { &mut self.fetch };
        let mut w = lim.wait(Instant::now());
        if w > Duration::from_secs(4) {
            self.limited = Some(Instant::now() + w);
            return Err(format!("Лимит запросов trade2. Подожди {} с.", w.as_secs() + 1));
        }
        let mut last = String::new();
        let mut refused: Option<Resp> = None;
        // если адрес молчит или не пускает (VPN, обслуживание), один раз пробуем второй
        for k in [self.host, 1 - self.host] {
            if late(Instant::now() + w) {
                last = "Поиск занял слишком много времени.".into();
                break;
            }
            std::thread::sleep(std::mem::take(&mut w));
            lim.hit(Instant::now());
            if search {
                self.asked = Some(Instant::now());
            }
            match http.send(method, HOSTS[k].0, &format!("{}{path}", HOSTS[k].1), body) {
                // отказ без объяснения от самого trade2: до него запрос не дошёл
                Ok(r) if refused.is_none() && Self::is_refused_without_api_error(&r) => refused = Some(r),
                Ok(r) => {
                    self.host = k;
                    self.status = r.status;
                    lim.learn(&r, Instant::now());
                    if search {
                        self.state = format!("{} из {}", r.header("x-rate-limit-ip-state").unwrap_or("?"), r.header("x-rate-limit-ip").unwrap_or("?"));
                    } else {
                        Self::record_fetch_warn(&mut self.fetch_warn, &r);
                    }
                    if r.status == 429 {
                        let w = lim.wait(Instant::now());
                        self.limited = Some(Instant::now() + w);
                        return Err(format!("Лимит запросов trade2. Подожди {} с.", w.as_secs() + 1));
                    }
                    return Ok(r);
                }
                Err(e) => last = e,
            }
        }
        if let Some(r) = refused {
            self.status = r.status;
            return Ok(r);
        }
        Err(if last.contains("VPN") { last } else { format!("trade2 не отвечает. {last} Проверь интернет или VPN и нажми «Повторить».") })
    }

    pub fn find(&mut self, http: &dyn Http, league: &str, body: &str) -> Result<SearchBody, String> {
        let r = self.call(http, true, "POST", &format!("/search/poe2/{}", encode(league)), Some(body))?;
        match serde_json::from_slice::<SearchBody>(&r.body) {
            Ok(b) if b.error.is_none() && r.status == 200 => Ok(b),
            Ok(b) => Err(trouble(r.status, b.error)),
            Err(_) => Err(trouble(r.status, None)),
        }
    }

    pub fn fetch(&mut self, http: &dyn Http, ids: &[String], query: &str) -> Result<Vec<Listing>, String> {
        Ok(read_all(&self.items(http, ids, query)?))
    }

    /// Узнали ли уже реальные лимиты `search` (включая >= 1 ч окно) и `fetch` от `trade2`.
    pub fn helper_learned(&self) -> bool {
        self.search.is_learned() && self.fetch.is_learned() && self.search.has_window_at_least(3600)
    }

    /// Узнали ли уже реальные лимиты `fetch` от `trade2`.
    pub fn helper_fetch_learned(&self) -> bool {
        self.fetch.is_learned()
    }

    /// Текущее заполнение `(used, max)` длинного окна (`>= 1 ч`) поиска для адаптивной квоты и статуса трея.
    pub fn helper_long_usage(&self, now: Instant) -> Option<(usize, usize)> {
        self.search.long_window_usage(now)
    }

    /// Проверка фазы `HelpFind` (старт шага): проверяет `search` (с учётом `steps_left`) и `fetch`.
    pub fn helper_ready_find(&self, steps_left: usize, now: Instant) -> bool {
        self.search.helper_search_ok(steps_left, now) && self.fetch.helper_fetch_ok(2, false, now)
    }

    /// Проверка фазы `HelpFetch1` (первые 10 лотов): проверяет ТОЛЬКО `fetch`.
    pub fn helper_ready_fetch1(&self, need_fetches: usize, now: Instant) -> bool {
        self.fetch.helper_fetch_ok(need_fetches, false, now)
    }

    /// Проверка фазы `HelpFetch2` (лоты 11..20): проверяет ТОЛЬКО `fetch`, допуская наш 1 хит из `HelpFetch1`.
    pub fn helper_ready_fetch2(&self, now: Instant) -> bool {
        self.fetch.helper_fetch_ok(1, true, now)
    }

    /// Одноразовый лёгкий поиск для получения реальных заголовков `X-Rate-Limit-*` поиска `trade2`
    /// без ожидания ручного `Alt+E`. Без ретраев и sleep.
    pub fn helper_learn_search(&mut self, http: &dyn Http, league: &str, body: &str) -> Result<SearchBody, HelperErr> {
        let now = Instant::now();
        if self.search.is_blocked(now) || !self.search.wait(now).is_zero() {
            return Err(HelperErr::NotReady);
        }
        self.search.hit(now);
        let (host, prefix) = HOSTS[self.host];
        let path = format!("{prefix}/search/poe2/{}", encode(league));
        let r = http.send("POST", host, &path, Some(body)).map_err(|msg| HelperErr::Backoff { status: 0, retry_after: None, msg })?;
        self.search.learn(&r, Instant::now());
        if r.status == 429 || r.status == 403 || r.status >= 500 {
            let ra = r.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()).map(|s| s.min(21_600));
            return Err(HelperErr::Backoff { status: r.status, retry_after: ra, msg: format!("trade2 status {}", r.status) });
        }
        match serde_json::from_slice::<SearchBody>(&r.body) {
            Ok(b) if b.error.is_none() && r.status == 200 => Ok(b),
            Ok(b) => Err(HelperErr::Rejected(trouble(r.status, b.error))),
            Err(_) => Err(HelperErr::Rejected(trouble(r.status, None))),
        }
    }

    /// Одноразовая загрузка 1 лота для получения реальных заголовков `X-Rate-Limit-*` `/fetch`.
    pub fn helper_learn_fetch(&mut self, http: &dyn Http, id: &str, query: &str) -> Result<(), HelperErr> {
        if id.is_empty() {
            return Ok(());
        }
        let now = Instant::now();
        if self.fetch.is_blocked(now) || !self.fetch.wait(now).is_zero() {
            return Err(HelperErr::NotReady);
        }
        self.fetch.hit(now);
        let (host, prefix) = HOSTS[self.host];
        let path = format!("{prefix}/fetch/{id}?query={}", encode(query));
        let r = http.send("GET", host, &path, None).map_err(|msg| HelperErr::Backoff { status: 0, retry_after: None, msg })?;
        self.fetch.learn(&r, Instant::now());
        if r.status == 429 || r.status == 403 || r.status >= 500 {
            let ra = r.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()).map(|s| s.min(21_600));
            return Err(HelperErr::Backoff { status: r.status, retry_after: ra, msg: format!("trade2 fetch status {}", r.status) });
        }
        if r.status != 200 {
            return Err(HelperErr::Rejected(trouble(r.status, None)));
        }
        Ok(())
    }

    /// Изолированный 1-запросный поиск помощника: строго текущий хост, 0 ретраев, 0 sleep,
    /// `lim.hit()` до отправки, `lim.learn()` на каждом ответе, НЕ трогает `Desk::hold`/`asked`/`host`/`state`/`part`.
    pub fn helper_find(&mut self, http: &dyn Http, league: &str, body: &str, steps_left: usize) -> Result<SearchBody, HelperErr> {
        let now = Instant::now();
        if !self.helper_ready_find(steps_left, now) {
            return Err(HelperErr::NotReady);
        }
        self.search.hit(now);
        let (host, prefix) = HOSTS[self.host];
        let path = format!("{prefix}/search/poe2/{}", encode(league));
        let r = http.send("POST", host, &path, Some(body)).map_err(|msg| HelperErr::Backoff { status: 0, retry_after: None, msg })?;
        self.search.learn(&r, Instant::now());
        if r.status == 429 || r.status == 403 || r.status >= 500 {
            let ra = r.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()).map(|s| s.min(21_600));
            return Err(HelperErr::Backoff { status: r.status, retry_after: ra, msg: format!("trade2 status {}", r.status) });
        }
        match serde_json::from_slice::<SearchBody>(&r.body) {
            Ok(b) if b.error.is_none() && r.status == 200 => Ok(b),
            Ok(b) => Err(HelperErr::Rejected(trouble(r.status, b.error))),
            Err(_) => Err(HelperErr::Rejected(trouble(r.status, None))),
        }
    }

    /// Изолированная 1-запросная загрузка лотов помощника (до 10 ID за фазу): строго текущий хост, 0 ретраев, 0 sleep.
    pub fn helper_fetch(&mut self, http: &dyn Http, ids: &[String], query: &str, second_chunk: bool, need_fetches: usize) -> Result<Vec<Value>, HelperErr> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let now = Instant::now();
        let ok = if second_chunk { self.helper_ready_fetch2(now) } else { self.helper_ready_fetch1(need_fetches, now) };
        if !ok {
            return Err(HelperErr::NotReady);
        }
        self.fetch.hit(now);
        let (host, prefix) = HOSTS[self.host];
        let path = format!("{prefix}/fetch/{}?query={}", ids.join(","), encode(query));
        let r = http.send("GET", host, &path, None).map_err(|msg| HelperErr::Backoff { status: 0, retry_after: None, msg })?;
        self.fetch.learn(&r, Instant::now());
        if r.status == 429 || r.status == 403 || r.status >= 500 {
            let ra = r.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()).map(|s| s.min(21_600));
            return Err(HelperErr::Backoff { status: r.status, retry_after: ra, msg: format!("trade2 fetch status {}", r.status) });
        }
        let b: FetchBody = serde_json::from_slice(&r.body).map_err(|_| HelperErr::Rejected(trouble(r.status, None)))?;
        if b.error.is_some() || r.status != 200 {
            return Err(HelperErr::Rejected(trouble(r.status, b.error)));
        }
        Ok(b.result)
    }

    /// Лоты как прислал trade2: вместе с границами значений.
    pub fn items(&mut self, http: &dyn Http, ids: &[String], query: &str) -> Result<Vec<Value>, String> {
        let r = self.call(http, false, "GET", &format!("/fetch/{}?query={}", ids.join(","), encode(query)), None)?;
        let b: FetchBody = serde_json::from_slice(&r.body).map_err(|_| trouble(r.status, None))?;
        if b.error.is_some() || r.status != 200 {
            return Err(trouble(r.status, b.error));
        }
        Ok(b.result)
    }

    /// Поиск вместе со второй страницей: двадцать лотов дают более ровную оценку.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn search(&mut self, http: &dyn Http, league: &str, plan: &Plan, it: &Item, shop: &Shop) -> Result<Found, String> {
        self.first_from(http, league, plan, it, shop, 0, None, true)
    }

    /// Поиск с первой страницей лотов: точный, а если лотов меньше трёх — всё мягче, пока не найдутся похожие.
    /// Если строки выбрал игрок, поиск только точный.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn first(&mut self, http: &dyn Http, league: &str, plan: &Plan, it: &Item, shop: &Shop) -> Result<Found, String> {
        self.first_from(http, league, plan, it, shop, 0, None, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn first_from(&mut self, http: &dyn Http, league: &str, plan: &Plan, it: &Item, shop: &Shop, start: u8, fallback: Option<Found>, fetch_two: bool) -> Result<Found, String> {
        let mut best: Option<(u8, SearchBody)> = None;
        let mut sent = String::new();
        let key = Recent::key(league, plan, it, shop);
        let mut from = start;
        if let Some(mut p) = self.part.take().filter(|p| p.key == key && p.when.elapsed() < PART) {
            from = p.level;
            if let Some(f) = &mut p.found {
                let res = if fetch_two { self.pages2(http, f) } else { self.page(http, f) };
                match res {
                    Ok(()) => return Ok(std::mem::take(f)),
                    Err(e) if self.limited.is_some() => {
                        self.part = Some(p);
                        return Err(e);
                    }
                    Err(_) => from = start, // номер поиска устарел: ищем заново
                }
            }
        }
        if from > 0 {
            sent = plan.query(it, shop, from - 1).to_string();
        }
        let floor = fallback.as_ref().map_or(0, |f| f.list.len());
        let has_slots = plan.has_open_slots();
        for level in from..plan.levels() {
            let eff_level = if has_slots { level.saturating_sub(1) } else { level };
            // Поиск по одному имени даёт цену худших экземпляров. Пара лотов с похожими значениями ближе к правде.
            if eff_level == 2 && it.rarity == Rarity::Unique && (best.as_ref().is_some_and(|x| !x.1.result.is_empty()) || floor > 0) {
                break;
            }
            let qv = plan.query(it, shop, level);
            // На униках, если все роллы < 0.5 и на eff_level == 1 не осталось ни статов, ни доп. фильтров
            // (гнёзда/качество/и т. д.), не делаем лишний запрос под relaxed == 1 — переходим сразу к имени.
            if it.rarity == Rarity::Unique && eff_level == 1 {
                let empty_stats = qv["query"]["stats"].as_array().is_some_and(|arr| {
                    arr.iter().all(|g| g["filters"].as_array().is_none_or(|f| f.is_empty()))
                });
                let only_corrupted = qv["query"]["filters"].as_object().is_none_or(|groups| {
                    groups.iter().all(|(g, v)| {
                        v["filters"].as_object().is_none_or(|fs| fs.iter().all(|(k, _)| g == "misc_filters" && k == "corrupted"))
                    })
                });
                if empty_stats && only_corrupted {
                    continue;
                }
            }
            let q = qv.to_string();
            if q == sent {
                continue;
            }
            match self.find(http, league, &q) {
                Ok(b) => {
                    if best.as_ref().map_or(true, |x| b.result.len() > x.1.result.len()) {
                        best = Some((level, b));
                    }
                }
                // мягкий поиск не удался, но точный уже что-то дал
                Err(_) if best.as_ref().is_some_and(|x| !x.1.result.is_empty()) => break,
                Err(_) if floor > 0 => return Ok(fallback.unwrap()),
                Err(e) => {
                    if self.limited.is_some() {
                        self.part = Some(Part { key, when: Instant::now(), level, found: None });
                    }
                    return Err(e);
                }
            }
            sent = q;
            if best.as_ref().is_some_and(|x| x.1.result.len() >= 3) {
                break;
            }
        }
        if let Some(fb) = fallback {
            if best.as_ref().is_none_or(|(_, b)| b.result.len() <= fb.list.len()) {
                return Ok(fb);
            }
        }
        let (relaxed, b) = best.ok_or("trade2 не ответил")?;
        let mut f = Found { id: b.id, total: b.total.max(b.result.len() as u64), list: vec![], relaxed, at: None, host: self.host, rest: b.result, unrevealed_min: it.unrevealed };
        if f.more() {
            let res = if fetch_two { self.pages2(http, &mut f) } else { self.page(http, &mut f) };
            if let Err(e) = res {
                if self.limited.is_some() {
                    self.part = Some(Part { key, when: Instant::now(), level: 0, found: Some(f) });
                }
                return Err(e);
            }
        }
        Ok(f)
    }

    /// Догрузить следующие двадцать лотов двумя параллельными `GET /fetch` (если лимиты известны и есть 2 слота),
    /// иначе безопасно откатиться на последовательную загрузку.
    pub fn pages2(&mut self, http: &dyn Http, f: &mut Found) -> Result<(), String> {
        self.host = f.host;
        self.limited = None;
        if f.rest.len() <= 10 {
            return self.page(http, f);
        }
        let mut now = Instant::now();
        let w = self.fetch.wait(now);
        if self.fetch.is_blocked(now) || w > Duration::from_secs(4) {
            self.limited = Some(now + w);
            return Err(format!("Лимит запросов trade2. Подожди {} с.", w.as_secs() + 1));
        }
        if !w.is_zero() {
            if self.until.is_some_and(|u| now + w >= u) {
                return Err("trade2 не отвечает. Поиск занял слишком много времени. Проверь интернет или VPN и нажми «Повторить».".into());
            }
            std::thread::sleep(w);
            now = Instant::now();
        }
        if self.until.is_some_and(|u| now >= u) {
            return Err("trade2 не отвечает. Поиск занял слишком много времени. Проверь интернет или VPN и нажми «Повторить».".into());
        }
        if !self.fetch.learned || !self.fetch.can_fit(2, now) {
            self.page(http, f)?;
            if f.more() {
                let _ = self.page(http, f);
            }
            self.status = 200;
            return Ok(());
        }
        let n = f.rest.len().min(20);
        let q = encode(&f.id);
        let p1 = format!("{}/fetch/{}?query={q}", HOSTS[f.host].1, f.rest[..10].join(","));
        let p2 = format!("{}/fetch/{}?query={q}", HOSTS[f.host].1, f.rest[10..n].join(","));
        self.fetch.hit(now);
        self.fetch.hit(now);
        let mut results = http.send_many(&[("GET", HOSTS[f.host].0, &p1, None), ("GET", HOSTS[f.host].0, &p2, None)]);
        if results.len() != 2 {
            return Err("trade2 не отвечает. Неполный ответ сервера.".into());
        }
        let r2 = results.pop().unwrap();
        let r1 = results.pop().unwrap();
        let recv_now = Instant::now();
        if let Ok(r) = &r1 {
            self.fetch.learn(r, recv_now);
            Self::record_fetch_warn(&mut self.fetch_warn, r);
        }
        if let Ok(r) = &r2 {
            self.fetch.learn(r, recv_now);
            Self::record_fetch_warn(&mut self.fetch_warn, r);
        }
        let p1_res = match &r1 {
            Ok(r) if r.status != 429 => Some(Self::parse_fetch(r)),
            _ => None,
        };
        let p2_res = match &r2 {
            Ok(r) if r.status != 429 => Self::parse_fetch(r),
            _ => Err(String::new()),
        };
        if let Some(Ok(got1)) = p1_res {
            f.list.extend(got1);
            if let Ok(got2) = p2_res {
                f.list.extend(got2);
                f.rest.drain(..n);
            } else {
                f.rest.drain(..10);
            }
            self.status = 200;
            return Ok(());
        }
        // r1 не удался: сначала проверяем, не выставил ли блок 429 любой из двух ответов
        let after = Instant::now();
        let r1_is_429 = matches!(&r1, Ok(r) if r.status == 429);
        let fw = self.fetch.wait(after);
        if r1_is_429 || self.fetch.is_blocked(after) || fw > Duration::from_secs(4) {
            self.limited = Some(after + fw);
            if let Ok(r) = &r1 {
                self.status = r.status;
            }
            return Err(format!("Лимит запросов trade2. Подожди {} с.", fw.as_secs() + 1));
        }
        let retryable = match &r1 {
            Err(_) => true,
            Ok(r) => Self::is_refused_without_api_error(r),
        };
        if retryable {
            if self.until.is_some_and(|u| after + fw >= u) {
                return Err("trade2 не отвечает. Поиск занял слишком много времени. Проверь интернет или VPN и нажми «Повторить».".into());
            }
            if !fw.is_zero() {
                std::thread::sleep(fw);
            }
            let alt = 1 - f.host;
            let alt_path = format!("{}/fetch/{}?query={q}", HOSTS[alt].1, f.rest[..10].join(","));
            self.fetch.hit(Instant::now());
            match http.send("GET", HOSTS[alt].0, &alt_path, None) {
                Ok(r) => {
                    let t = Instant::now();
                    self.fetch.learn(&r, t);
                    Self::record_fetch_warn(&mut self.fetch_warn, &r);
                    if r.status == 429 {
                        let w = self.fetch.wait(t);
                        self.status = 429;
                        self.limited = Some(t + w);
                        return Err(format!("Лимит запросов trade2. Подожди {} с.", w.as_secs() + 1));
                    }
                    match Self::parse_fetch(&r) {
                        Ok(got1) => {
                            self.host = alt;
                            f.host = alt;
                            f.list.extend(got1);
                            if let Ok(got2) = p2_res {
                                f.list.extend(got2);
                                f.rest.drain(..n);
                            } else {
                                f.rest.drain(..10);
                            }
                            self.status = 200;
                            return Ok(());
                        }
                        Err(e) => {
                            self.status = r.status;
                            return Err(e);
                        }
                    }
                }
                Err(e) => {
                    if let Ok(r) = &r1 {
                        self.status = r.status;
                        return Err(Self::parse_fetch(r).unwrap_err());
                    }
                    return Err(if e.contains("VPN") { e } else { format!("trade2 не отвечает. {e} Проверь интернет или VPN и нажми «Повторить».") });
                }
            }
        }
        match r1 {
            Ok(r) => {
                self.status = r.status;
                Err(Self::parse_fetch(&r).unwrap_err())
            }
            Err(e) => Err(if e.contains("VPN") { e } else { format!("trade2 не отвечает. {e} Проверь интернет или VPN и нажми «Повторить».") }),
        }
    }

    /// Догрузить следующие десять лотов.
    pub fn page(&mut self, http: &dyn Http, f: &mut Found) -> Result<(), String> {
        let n = f.rest.len().min(10);
        let ids: Vec<String> = f.rest[..n].to_vec();
        self.host = f.host;
        let got = self.fetch(http, &ids, &f.id)?;
        f.rest.drain(..n);
        f.list.extend(got);
        Ok(())
    }
}
