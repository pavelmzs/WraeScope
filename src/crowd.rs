//! Пассивное крауд-обучение от чистых ручных `Alt+E` проверок (Источник A):
//! 0 лишних сетевых запросов, проверка реального `plan.query()`, единый снайпер-фильтр
//! (`unique_market.py:253-261`), очередь `<= 64`, FIFO-дедуп `<= 2048`, без `client_id`.

use crate::eval::{Plan, Preset, Shop};
use crate::lot::Part;
use crate::maps;
use crate::parse::{Item, Kind, Rarity};
use crate::price::{self, Liquidity, Listing};
use crate::trade::Found;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

pub const QUEUE_MAX: usize = 64;
pub const DEDUP_MAX: usize = 2048;
pub const SEND_INTERVAL_SECS: u64 = 60;
pub const HTTP_TIMEOUT_SECS: u64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Domain {
    Uniq,
    Map,
    Tablet,
}

impl Domain {
    pub fn endpoint(self) -> &'static str {
        match self {
            Domain::Uniq => "/api/uniques/observe",
            Domain::Map => "/api/maps/observe",
            Domain::Tablet => "/api/tablets/observe",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum ObsItem {
    Unique {
        name: String,
        kind: &'static str,
        roll_bucket: &'static str,
        price_ex: f64,
        sellers: usize,
        total: u64,
        stat_ids: Vec<String>,
    },
    Map {
        regime: &'static str,
        q: [f32; 5],
        price_ex: f64,
        sellers: usize,
        total: u64,
    },
    Tablet {
        bucket_key: String,
        price_ex: f64,
        sellers: usize,
        total: u64,
    },
}

#[derive(Clone, Debug)]
pub struct ObsEntry {
    pub domain: Domain,
    pub league: String,
    pub bucket_key: String,
    pub client_div: f64,
    pub item: ObsItem,
}

pub struct ObsBatch {
    pub domain: Domain,
    pub body: String,
}

/// Единая очистка ведущих снайперов (`unique_market.py:253-261`).
/// Вход: отсортированные по цене `Listing`, уже прошедшие точный предикат `l.item.*`.
pub fn clean_slice(mut valid: Vec<Listing>, div_ex: f64) -> Vec<Listing> {
    valid.sort_by(|a, b| a.ex.unwrap_or(f32::INFINITY).total_cmp(&b.ex.unwrap_or(f32::INFINITY)));
    let mut seen: HashSet<String> = HashSet::new();
    let mut dedup: Vec<Listing> = Vec::with_capacity(valid.len().min(20));
    for l in valid {
        let s = l.seller.trim();
        if !s.is_empty() && !seen.insert(s.to_string()) {
            continue;
        }
        dedup.push(l);
        if dedup.len() >= 20 {
            break;
        }
    }
    let prices: Vec<f64> = dedup.iter().filter_map(|l| l.ex.map(f64::from)).collect();
    let mut skip = 0usize;
    for k in [3usize, 2, 1] {
        if prices.len() >= k * 2 + 2 {
            let lo = prices[k];
            let hi = prices[(k + 2).min(prices.len() - 1)];
            if prices[k - 1] < lo * 0.25 && hi <= lo * 2.0 {
                skip = k;
                break;
            }
        }
    }
    let _ = div_ex;
    dedup.into_iter().skip(skip).collect()
}

pub struct CleanPrice {
    pub price_ex: f64,
    pub sellers: usize,
}

/// Пересчёт чистой цены строго по `found.list` с точным предикатом `l.item.*` и снайпер-фильтром.
pub fn compute_clean_price(
    found: &Found,
    want_corrupted: bool,
    div_ex: f64,
    min_total: u64,
    now_unix: u64,
) -> Option<CleanPrice> {
    if !(div_ex.is_finite() && div_ex > 0.0) || found.total < min_total {
        return None;
    }
    let mut valid: Vec<Listing> = Vec::new();
    for l in &found.list {
        let ok = !l.item.mirrored
            && !l.item.twice_corrupted
            && !l.item.sanctified
            && !l.item.mods.iter().any(|m| m.part == Part::Enchant)
            && !l.item.desecrated
            && l.item.unrevealed == 0
            && !l.item.unidentified
            && l.item.corrupted == want_corrupted
            && matches!(l.currency.as_str(), "exalted" | "divine")
            && l.ex.is_some_and(|p| p.is_finite() && p > 0.0);
        if ok {
            valid.push(l.clone());
        }
    }
    let s = clean_slice(valid, div_ex);
    if s.len() < 5 {
        return None;
    }
    // Прямой float расчёт `median_age_h` и `one_div_share` по очищенной выборке `s`.
    let mut ages: Vec<f64> = s
        .iter()
        .filter(|l| l.indexed > 0 && now_unix >= l.indexed)
        .map(|l| (now_unix - l.indexed) as f64 / 3600.0)
        .collect();
    ages.sort_by(|a, b| a.total_cmp(b));
    let median_age_h = if ages.len() >= 3 {
        let m = ages.len() / 2;
        if ages.len() % 2 == 1 { ages[m] } else { (ages[m - 1] + ages[m]) * 0.5 }
    } else {
        0.0
    };
    let one_div_cnt = s
        .iter()
        .filter(|l| l.currency == "divine" && (l.amount - 1.0).abs() < 1e-4)
        .count();
    let one_div_share = one_div_cnt as f64 / s.len() as f64;
    // Усиленная защита от стены 1 div: >= 70% лотов за 1 div и медианный возраст >= 36 ч.
    if one_div_share >= 0.70 && median_age_h >= 36.0 {
        return None;
    }
    let est = price::estimate_at(&s, found.total, 0, now_unix)?;
    if est.exact_1div_wall || est.clearing_low.is_some() || est.trust < 2 {
        return None;
    }
    if !matches!(est.liquidity, Some(Liquidity::Fast | Liquidity::Normal)) {
        return None;
    }
    let px = est.ex as f64;
    if !(px.is_finite() && (0.5..=100_000.0).contains(&px)) {
        return None;
    }
    Some(CleanPrice { price_ex: px, sellers: s.len() })
}

fn query_corrupted(q: &Value) -> Option<&str> {
    q["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"].as_str()
}

fn query_stats_filters(q: &Value) -> Option<&Vec<Value>> {
    let arr = q["query"]["stats"].as_array()?;
    if arr.len() != 1 {
        return None;
    }
    arr[0]["filters"].as_array()
}

fn has_unexpected_filters(q: &Value, allow_rune_sockets: bool) -> bool {
    let misc = q["query"]["filters"]["misc_filters"]["filters"].as_object();
    if let Some(m) = misc {
        for k in m.keys() {
            if !matches!(k.as_str(), "corrupted" | "mirrored" | "identified") {
                return true;
            }
        }
    }
    let equip = q["query"]["filters"]["equipment_filters"]["filters"].as_object();
    if let Some(e) = equip {
        for k in e.keys() {
            if !(allow_rune_sockets && k == "rune_sockets") {
                return true;
            }
        }
    }
    false
}

/// Извлечь анонимное наблюдение из чистого ручного `Alt+E` поиска (0 доп. запросов).
pub fn observe_from_search(
    league: &str,
    site_league: &str,
    market_league: &str,
    live_div: f64,
    plan: &Plan,
    it: &Item,
    shop: &Shop,
    found: &Found,
    usual_sockets: Option<i8>,
    now_unix: u64,
) -> Option<ObsEntry> {
    if league.is_empty() || site_league.is_empty() || league != site_league || market_league != league {
        return None;
    }
    if !(live_div.is_finite() && live_div > 0.0) {
        return None;
    }
    if plan.similar {
        return None;
    }
    if shop.status != "securable" || !shop.listed.is_empty() || found.relaxed != 0 {
        return None;
    }
    if !shop.currency.is_empty() && !matches!(shop.currency, "exalted" | "divine") {
        return None;
    }
    if it.unidentified || it.mirrored || it.sanctified || it.double_corrupted || it.exceptional {
        return None;
    }
    if it.unrevealed > 0 || it.lines.iter().any(|l| matches!(l.kind, Kind::Desecrated | Kind::Enchant)) {
        return None;
    }

    let q = plan.query(it, shop, found.relaxed);

    // Домен 1: Уникальные предметы
    if it.rarity == Rarity::Unique {
        if plan.chosen || plan.preset != Preset::Exact {
            return None;
        }
        let name = it.unique_en.as_deref()?;
        if matches!(name, "Grand Spectrum" | "Megalomaniac") {
            return None;
        }
        if !it.detailed || it.quality > 20.5 || it.skill_level >= 18 {
            return None;
        }
        let usual = usual_sockets?;
        if usual < 0 {
            return None;
        }
        let u = usual as u32;
        let cor_opt = query_corrupted(&q)?;
        let rs_min = q["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"].as_u64();

        let lucks: Vec<f32> = plan.rows.iter().filter(|r| r.on && r.luck().is_some()).filter_map(|r| r.luck()).collect();
        let u_max = lucks.iter().copied().reduce(f32::max).unwrap_or(0.0);

        let (kind, roll_bucket, want_cor, allow_rs): (&'static str, &'static str, bool, bool) =
            if !it.corrupted && it.sockets <= u && cor_opt == "false" {
                if has_unexpected_filters(&q, true) || lucks.is_empty() {
                    return None;
                }
                let u_k = lucks.iter().copied().reduce(f32::min).unwrap_or(0.0);
                let bk = if (0.15..=0.35).contains(&u_k) {
                    "q25"
                } else if (0.40..=0.60).contains(&u_k) {
                    "q50"
                } else if (0.68..=0.82).contains(&u_k) {
                    "q75"
                } else if (0.85..=1.00).contains(&u_k) {
                    "q90"
                } else {
                    return None;
                };
                ("roll", bk, false, true)
            } else if it.corrupted && !it.double_corrupted && it.sockets <= u && cor_opt == "true" {
                if !(lucks.is_empty() || u_max <= 0.45) {
                    return None;
                }
                ("corrupted", "", true, true)
            } else if it.corrupted && it.sockets == u + 1 && rs_min == Some((u + 1) as u64) && cor_opt == "true" {
                if !(lucks.is_empty() || u_max <= 0.45) {
                    return None;
                }
                ("extra_socket", "", true, true)
            } else {
                return None;
            };
        if has_unexpected_filters(&q, allow_rs) {
            return None;
        }
        let cp = compute_clean_price(found, want_cor, live_div, 15, now_unix)?;
        let stat_ids: Vec<String> = query_stats_filters(&q)
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f["id"].as_str().map(str::to_string))
                    .take(10)
                    .collect()
            })
            .unwrap_or_default();
        let bkey = match kind {
            "roll" => format!("r|{roll_bucket}|{name}"),
            "corrupted" => format!("c|{name}"),
            _ => format!("s|{name}"),
        };
        return Some(ObsEntry {
            domain: Domain::Uniq,
            league: league.to_string(),
            bucket_key: bkey,
            client_div: live_div,
            item: ObsItem::Unique {
                name: name.to_string(),
                kind,
                roll_bucket,
                price_ex: cp.price_ex,
                sellers: cp.sellers,
                total: found.total,
                stat_ids,
            },
        });
    }

    // Домен 2: Путевые камни (карты T15–T16 Rare)
    if it.category == "Map" && it.rarity == Rarity::Rare {
        if plan.preset != Preset::Exact {
            return None;
        }
        // На картах игрок часто вручную включает только фильтр `Осквернено`, что ставит `plan.chosen = true`.
        // Разрешаем наблюдение, если в `stats` нет ручных фильтров и оси `map_filters` не превышают статы самой карты.
        let flts = query_stats_filters(&q)?;
        if !flts.is_empty() {
            return None;
        }
        if let Some(mf) = q["query"]["filters"]["map_filters"]["filters"].as_object() {
            for (k, v) in mf {
                let idx = match k.as_str() {
                    "map_iir" => 0,
                    "map_packsize" => 1,
                    "map_rare_monsters" => 2,
                    "map_magic_monsters" => 3,
                    "map_bonus" => 4,
                    _ => return None,
                };
                if let Some(m) = v["min"].as_f64() {
                    if m > it.map[idx] as f64 + 0.5 || m < (it.map[idx] as f64) * 0.85 - 1.0 {
                        return None;
                    }
                }
            }
        }
        let tier = maps::tier_of(it)?;
        if !matches!(tier, 15 | 16) || it.map.iter().all(|&v| v == 0.0) {
            return None;
        }
        const CAPS: [f32; 5] = [120.0, 55.0, 90.0, 55.0, 160.0];
        if (0..5).any(|k| !it.map[k].is_finite() || it.map[k] < 0.0 || it.map[k] > CAPS[k]) {
            return None;
        }
        // Карты тоже просматривают быстро без ручного переключения `Осквернено`:
        // при отсутствии `corrupted` в `query` фильтруем лоты строго по `l.item.corrupted == it.corrupted`.
        let (regime, want_cor) = match (tier, query_corrupted(&q)) {
            (15, Some("false")) if !it.corrupted => ("t15_clean", false),
            (15, Some("true")) if it.corrupted => ("t15_cor", true),
            (15, None) if !it.corrupted => ("t15_clean", false),
            (15, None) if it.corrupted => ("t15_cor", true),
            (16, Some("true")) if it.corrupted => ("t16_cor", true),
            (16, None) if it.corrupted => ("t16_cor", true),
            _ => return None,
        };
        if has_unexpected_filters(&q, false) {
            return None;
        }
        let cp = compute_clean_price(found, want_cor, live_div, 15, now_unix)?;
        let bkey = format!(
            "{regime}|{},{},{},{},{}",
            it.map[0] as u32, it.map[1] as u32, it.map[2] as u32, it.map[3] as u32, it.map[4] as u32
        );
        return Some(ObsEntry {
            domain: Domain::Map,
            league: league.to_string(),
            bucket_key: bkey,
            client_div: live_div,
            item: ObsItem::Map {
                regime,
                q: it.map,
                price_ex: cp.price_ex,
                sellers: cp.sellers,
                total: found.total,
            },
        });
    }

    // Домен 3: Плитки Предтеч (`TowerAugment`, только свежие с известными зарядами!)
    if it.category == "TowerAugment" && matches!(it.rarity, Rarity::Magic | Rarity::Rare) && it.unique_en.is_none() {
        if !matches!(plan.preset, Preset::Exact | Preset::Quick) {
            return None;
        }
        let uses = it.tablet_uses?;
        if uses < 2 {
            return None;
        }
        if !crate::helper::TABLET_BASES.contains(&it.base_en.as_str()) {
            return None;
        }
        // Плитки просматривают быстро без переключения фильтра `Осквернено`,
        // поэтому при отсутствии `corrupted` в `query` фильтруем лоты напрямую по `l.item.corrupted == it.corrupted`.
        let want_cor = match query_corrupted(&q) {
            Some("false") if !it.corrupted => false,
            Some("true") if it.corrupted => true,
            None => it.corrupted,
            _ => return None,
        };
        if has_unexpected_filters(&q, false) {
            return None;
        }
        let rar_s = if it.rarity == Rarity::Magic { "magic" } else { "rare" };
        let cor_bit = if want_cor { 1 } else { 0 };
        let flts = query_stats_filters(&q)?;
        let bkey = if flts.is_empty() {
            format!("f|{}|{rar_s}|{cor_bit}", it.base_en)
        } else if flts.len() == 1 {
            let (sid, op, tier) = tablet_filter_key(&flts[0])?;
            format!("s|{}|{rar_s}|{cor_bit}|{sid}|{op}|{tier}", it.base_en)
        } else if flts.len() == 2 {
            let a = tablet_filter_key(&flts[0])?;
            let b = tablet_filter_key(&flts[1])?;
            if a.0 == b.0 {
                return None;
            }
            let (p1, p2) = if a.0 < b.0 { (a, b) } else { (b, a) };
            format!("p|{}|{rar_s}|{cor_bit}|{}+{}|{}:{},{}:{}", it.base_en, p1.0, p2.0, p1.1, p1.2, p2.1, p2.2)
        } else {
            return None;
        };
        if bkey.len() > 128 {
            return None;
        }
        let cp = compute_clean_price(found, want_cor, live_div, 12, now_unix)?;
        return Some(ObsEntry {
            domain: Domain::Tablet,
            league: league.to_string(),
            bucket_key: bkey.clone(),
            client_div: live_div,
            item: ObsItem::Tablet {
                bucket_key: bkey,
                price_ex: cp.price_ex,
                sellers: cp.sellers,
                total: found.total,
            },
        });
    }

    None
}

/// Дискретный маппинг фильтра `trade2` плитки в `(stat_id, op, tier)` (синхронизирован с `tablet_market.py`).
fn tablet_filter_key(flt: &Value) -> Option<(&str, &'static str, &'static str)> {
    let sid = flt["id"].as_str()?;
    let val = &flt["value"];
    let (op, t1, t2): (&'static str, f64, f64) = match sid {
        "explicit.stat_2390685262" => ("ge", 5.0, 8.0),
        "explicit.stat_2306002879" => ("ge", 8.0, 11.0), // real PoE 2 Collector's 8-12%
        "explicit.stat_2017682521" => ("ge", 5.0, 7.0),
        "explicit.stat_3793155082" => ("ge", 25.0, 32.0),
        "explicit.stat_3873704640" => ("ge", 30.0, 38.0),
        "explicit.stat_1458461453" => ("ge", 1.0, 2.0),
        "explicit.stat_3049505189" => ("ge", 25.0, 45.0),
        "explicit.stat_624534143" => ("ge", 15.0, 25.0),
        "explicit.stat_1210760818" => ("ge", 10.0, 15.0),
        "explicit.stat_2895378479" => ("ge", 10.0, 18.0),
        "explicit.stat_472809816" => ("ge", 35.0, 50.0),
        "explicit.stat_4219853180" => ("ge", 40.0, 60.0),
        "explicit.stat_1345835998" => ("le", -20.0, -28.0),
        "explicit.stat_2282052746" => ("le", -20.0, -28.0),
        "explicit.stat_159726667" => ("ge", 20.0, 26.0),
        "explicit.stat_937291386" => ("ge", 3.0, 5.0),
        "explicit.stat_3836551197" => ("ge", 18.0, 26.0),
        "explicit.stat_3465791711" => ("ge", 18.0, 26.0),
        "explicit.stat_2890355696" => ("ge", 25.0, 35.0),
        "explicit.stat_243380454" => ("ge", 2.0, 3.0),
        "explicit.stat_2722831300" => ("ge", 12.0, 18.0),
        "explicit.stat_1083387327" => ("ge", 18.0, 23.0),
        "explicit.stat_4219583418" => ("ge", 18.0, 25.0),
        "explicit.stat_2694800111" => ("ge", 18.0, 25.0),
        "explicit.stat_3119172063" => ("ge", 15.0, 18.0),
        "explicit.stat_4255069232" => ("ge", 40.0, 55.0),
        "explicit.stat_1457896329" => ("ge", 20.0, 28.0),
        "explicit.stat_1653625239"
        | "explicit.stat_120737942"
        | "explicit.stat_2500154144"
        | "explicit.stat_1084853859"
        | "explicit.stat_2323782229"
        | "explicit.stat_1070816711"
        | "explicit.stat_2278777540"
        | "explicit.stat_2852112245" => ("bool", 0.0, 0.0),
        _ => return None,
    };
    let tier = match op {
        "bool" => "t0",
        "ge" => {
            let v = val["min"].as_f64()?;
            if v >= t2 { "t2" } else if v >= t1 { "t1" } else { return None }
        }
        "le" => {
            let v = val["max"].as_f64()?;
            if v <= t2 { "t2" } else if v <= t1 { "t1" } else { return None }
        }
        _ => return None,
    };
    Some((sid, op, tier))
}

/// Исходящая очередь `Observe` с FIFO-дедупом (`<= 2048`), жёстким лимитом (`<= 64`),
/// интервалом отправки (`>= 60 с`) и защитным backoff на `4xx`/`429`/`5xx`.
pub struct ObserveQueue {
    queue: VecDeque<ObsEntry>,
    dedup: HashSet<(Domain, String)>,
    dedup_order: VecDeque<(Domain, String)>,
    next_send_at: Instant,
    backoff_step: u8,
}

impl ObserveQueue {
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            dedup: HashSet::new(),
            dedup_order: VecDeque::new(),
            next_send_at: Instant::now(),
            backoff_step: 0,
        }
    }

    pub fn clear(&mut self) {
        self.queue.clear();
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn push(&mut self, entry: ObsEntry) -> bool {
        let key = (entry.domain, entry.bucket_key.clone());
        if self.dedup.contains(&key) {
            return false;
        }
        if self.dedup.len() >= DEDUP_MAX {
            if let Some(old) = self.dedup_order.pop_front() {
                self.dedup.remove(&old);
            }
        }
        self.dedup.insert(key.clone());
        self.dedup_order.push_back(key);

        if self.queue.len() >= QUEUE_MAX {
            self.queue.pop_front();
        }
        self.queue.push_back(entry);
        true
    }

    /// Сформировать не более 1 батча (до 10 записей одного домена/лиги), если прошёл интервал.
    pub fn take_batch(&mut self, now: Instant) -> Option<ObsBatch> {
        if now < self.next_send_at || self.queue.is_empty() {
            return None;
        }
        let first = self.queue.front()?;
        let domain = first.domain;
        let league = first.league.clone();
        let client_div = first.client_div;
        let mut items: Vec<ObsItem> = Vec::new();
        let mut rest: VecDeque<ObsEntry> = VecDeque::new();
        while let Some(e) = self.queue.pop_front() {
            if items.len() < 10 && e.domain == domain && e.league == league {
                items.push(e.item);
            } else {
                rest.push_back(e);
            }
        }
        self.queue = rest;
        self.next_send_at = now + Duration::from_secs(SEND_INTERVAL_SECS);
        let body = json!({
            "league": league,
            "client_div": client_div,
            "items": items,
        })
        .to_string();
        Some(ObsBatch { domain, body })
    }

    /// Обработка HTTP-ответа `observe` по правилам §3.1:
    /// - `2xx`: сброс `backoff_step`
    /// - `400`/`422`: батч сброшен без повтора
    /// - `403`/`404`/`405`/`501`: батч сброшен + кулдаун 30 мин
    /// - `429`: `Retry-After >= 300 с`
    /// - `5xx` / ошибка сети: `5 → 15 → 30 мин`
    pub fn on_result(&mut self, status: Option<u16>, retry_after_secs: Option<u64>, now: Instant) {
        match status {
            Some(200..=299) => {
                self.backoff_step = 0;
                self.next_send_at = self.next_send_at.max(now + Duration::from_secs(SEND_INTERVAL_SECS));
            }
            Some(400 | 422) => {
                self.next_send_at = self.next_send_at.max(now + Duration::from_secs(SEND_INTERVAL_SECS));
            }
            Some(403 | 404 | 405 | 501) => {
                self.next_send_at = now + Duration::from_secs(1800);
            }
            Some(429) => {
                let wait = retry_after_secs.unwrap_or(300).max(300).min(3600);
                self.next_send_at = now + Duration::from_secs(wait);
            }
            _ => {
                let wait = match self.backoff_step {
                    0 => 300,
                    1 => 900,
                    _ => 1800,
                };
                self.backoff_step = self.backoff_step.saturating_add(1).min(2);
                self.next_send_at = now + Duration::from_secs(wait);
            }
        }
    }
}
