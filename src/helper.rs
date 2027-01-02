//! Распределённый помощник обновления базы уников: типизированная allowlist-спецификация,
//! локальная сборка запросов `trade2`, компактный срез лотов и персистентное состояние `helper_state.json`.

use crate::pack::{fnv, Ns, Pack};
use crate::trade::unix;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub const PROTO: u32 = 2;
/// Максимум поисковых запросов помощника за скользящие 6 часов (12% от лимита IP 600/6ч).
pub const SELF_CAP_6H: usize = 72;
pub const WINDOW_6H: u64 = 21_600;
/// Базы не-уникальных плиток Предтеч (`TowerAugment`, 8 шт.).
pub const TABLET_BASES: [&str; 8] = [
    "Abyss Tablet",
    "Breach Tablet",
    "Delirium Tablet",
    "Expedition Tablet",
    "Irradiated Tablet",
    "Overseer Tablet",
    "Ritual Tablet",
    "Temple Tablet",
];
/// Статический allowlist boolean/фиксированных модов плиток (освобождён от проверки `min/max` в `validate_step`).
/// Клиент никогда не доверяет присланному сервером `op`.
pub const TABLET_BOOL_MODS: [&str; 8] = [
    "explicit.stat_1653625239", // breaches spawn an additional rare monster
    "explicit.stat_120737942",  // ritual altars allow rerolling favours an additional time
    "explicit.stat_2500154144", // can reroll favours twice as many times
    "explicit.stat_1084853859", // delirium fog never dissipates
    "explicit.stat_2323782229", // slaying rare monsters pauses delirium mirror timer
    "explicit.stat_1070816711", // area contains an additional abyss
    "explicit.stat_2278777540", // abysses lead to an abyssal depths
    "explicit.stat_2852112245", // expeditions contain 1 vaal relic
];
/// Потолки 5 осей сетки карт T15–T16 (`map_iir`, `map_packsize`, `map_rare_monsters`, `map_magic_monsters`, `map_bonus`).
pub const MAP_MAX_CAPS: [u16; 5] = [120, 55, 90, 55, 160];
pub const MAP_FILTER_KEYS: [&str; 5] = [
    "map_iir",
    "map_packsize",
    "map_rare_monsters",
    "map_magic_monsters",
    "map_bonus",
];

pub fn is_p5_slot(slot: &str) -> bool {
    slot.starts_with("p5_")
}
/// Минимум тишины после последнего действия игрока перед стартом фоновой задачи.
pub const USER_IDLE_SECS: u64 = 90;
/// Минимальная пауза между шагами внутри одной задачи (`low` -> `high` -> `mid`).
pub const STEP_GAP_SECS: u64 = 15;
/// Минимальный остаток жизни аренды для запуска следующего шага.
pub const MIN_LEASE_REM_SECS: u64 = 30;
/// Базовая пауза между задачами (ровный расход бюджета 72/6ч без всплесков).
pub const MIN_TASK_DELAY_SECS: u64 = 360;
pub const MAX_HISTORY: usize = 40;
pub const STATE_FILE: &str = "helper_state.json";

/// Минимальный запрос для одноразового определения реальных заголовков лимитов `trade2`.
pub fn build_limit_probe_query() -> String {
    json!({
        "query": {
            "status": { "option": "securable" },
            "stats": [{ "type": "and", "filters": [] }],
            "filters": { "type_filters": { "filters": { "rarity": { "option": "unique" } } } }
        },
        "sort": { "price": "asc" }
    })
    .to_string()
}

/// Пауза между шагами внутри задачи: до первого Alt+E игрока в 2 раза медленнее (`30 с` вместо `15 с`).
pub fn step_gap_secs(user_seen: bool) -> u64 {
    if user_seen { STEP_GAP_SECS } else { STEP_GAP_SECS * 2 }
}

/// Пауза между задачами: до первого Alt+E игрока в 2 раза медленнее (`>= 720 с` вместо `>= 360 с`, потолок `3600 с`).
pub fn task_delay_secs(base: Option<u64>, user_seen: bool) -> u64 {
    let raw = base.unwrap_or(MIN_TASK_DELAY_SECS);
    if user_seen {
        raw.clamp(MIN_TASK_DELAY_SECS, 3600)
    } else {
        raw.saturating_mul(2).clamp(MIN_TASK_DELAY_SECS * 2, 3600)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FilterSpec {
    pub id: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct StepSpec {
    pub slot: String,
    #[serde(default)]
    pub corrupted: Option<bool>,
    #[serde(default)]
    pub sockets_min: Option<u8>,
    #[serde(default)]
    pub sockets_max: Option<u8>,
    #[serde(default)]
    pub uses_min: Option<u8>,
    #[serde(default)]
    pub map_filters: Option<[u16; 5]>,
    #[serde(default)]
    pub filters: Vec<FilterSpec>,
    #[serde(default)]
    pub count_min: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TaskSpec {
    pub lease_id: String,
    pub expires_in: u64,
    pub league: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub item_name: Option<String>,
    #[serde(rename = "type", default)]
    pub item_type: Option<String>,
    #[serde(default)]
    pub map_tier: Option<u8>,
    #[serde(default)]
    pub rarity: Option<String>,
    pub steps: Vec<StepSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CompactLot {
    pub a: f64,
    pub c: String,
    pub t: u64,
    pub s: String,
    pub sk: u8,
    pub fl: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StepReport {
    pub slot: String,
    pub total: u64,
    pub fetched: usize,
    pub lots: Vec<CompactLot>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ReportReply {
    #[serde(default)]
    pub accepted: bool,
    #[serde(default)]
    pub need_mid: Option<StepSpec>,
    #[serde(default)]
    pub expires_in: Option<u64>,
    #[serde(default)]
    pub next_delay_secs: Option<u64>,
}

/// Краткая сводка по одному выполненному шагу помощника (`low` / `high` / `mid` / `p5_*`) для меню.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HelperStepInfo {
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub fetched: usize,
    #[serde(default)]
    pub sellers: usize,
    #[serde(default)]
    pub corrupted: bool,
    #[serde(default)]
    pub filters: usize,
    #[serde(default)]
    pub min_price: String,
    #[serde(default)]
    pub p25_price: String,
    #[serde(default)]
    pub max_price: String,
}

/// Запись об одной проверенной задаче в журнале помощника (`helper_state.json`, макс. `MAX_HISTORY`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HelperLogEntry {
    #[serde(default)]
    pub ts: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub steps: Vec<HelperStepInfo>,
}

/// Персистентное состояние помощника (`%LOCALAPPDATA%\WraeScope\helper_state.json`),
/// независимое от `settings.ini` (сохраняется при переключениях `Beta <-> Stable`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HelperState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub helper_hits_unix: Vec<u64>,
    #[serde(default)]
    pub p5_hits_unix: Vec<u64>,
    #[serde(default)]
    pub backoff_until_unix: u64,
    #[serde(default)]
    pub backoff_step: u8,
    #[serde(default)]
    pub today_day: u64,
    #[serde(default)]
    pub today_count: u32,
    #[serde(default)]
    pub history: Vec<HelperLogEntry>,
}

impl Default for HelperState {
    fn default() -> Self {
        HelperState {
            enabled: false,
            client_id: gen_client_id(),
            helper_hits_unix: Vec::new(),
            p5_hits_unix: Vec::new(),
            backoff_until_unix: 0,
            backoff_step: 0,
            today_day: 0,
            today_count: 0,
            history: Vec::new(),
        }
    }
}

fn gen_client_id() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let pid = std::process::id() as u128;
    let a = fnv(&format!("ws-cid-a-{t}-{pid}"));
    let b = fnv(&format!("ws-cid-b-{t}-{pid}-{a}"));
    format!("{a:016x}{b:016x}")
}

impl HelperState {
    pub fn load(dir: &Path) -> HelperState {
        let mut st = std::fs::read_to_string(dir.join(STATE_FILE))
            .ok()
            .and_then(|s| serde_json::from_str::<HelperState>(&s).ok())
            .unwrap_or_default();
        if st.client_id.len() < 8 {
            st.client_id = gen_client_id();
        }
        st
    }

    pub fn save(&self, dir: &Path) {
        let _ = std::fs::create_dir_all(dir);
        let dst = dir.join(STATE_FILE);
        let tmp = dir.join(format!("{STATE_FILE}.{}.tmp", std::process::id()));
        if let Ok(body) = serde_json::to_string_pretty(self) {
            if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, &dst).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    /// Убрать устаревшие (> 6 ч) и будущие (`t > now`, при откате часов) метки.
    pub fn prune(&mut self, now: u64) {
        self.helper_hits_unix.retain(|&t| t <= now && now.saturating_sub(t) < WINDOW_6H);
        self.p5_hits_unix.retain(|&t| t <= now && now.saturating_sub(t) < WINDOW_6H);
        let day = now / 86_400;
        if self.today_day != day {
            self.today_day = day;
            self.today_count = 0;
        }
    }

    /// Адаптивная 6-часовая квота помощника: ~12% от реального длинного лимита GGG (`300 -> 36`, `600 -> 72`).
    pub fn effective_cap_6h(ip_max_6h: Option<usize>) -> usize {
        match ip_max_6h {
            Some(m) if m > 0 => (m * 12 / 100).clamp(12, SELF_CAP_6H),
            _ => SELF_CAP_6H,
        }
    }

    pub fn can_spend(&mut self, steps: usize, now: u64) -> bool {
        self.can_spend_cap(steps, SELF_CAP_6H, now)
    }

    pub fn can_spend_cap(&mut self, steps: usize, cap: usize, now: u64) -> bool {
        self.prune(now);
        now >= self.backoff_until_unix && self.helper_hits_unix.len() + steps.max(1) <= cap.min(SELF_CAP_6H)
    }

    pub fn hits_in_6h(&self, now: u64) -> usize {
        self.helper_hits_unix.iter().filter(|&&t| t <= now && now.saturating_sub(t) < WINDOW_6H).count()
    }

    pub fn record_hit(&mut self, now: u64) {
        self.prune(now);
        self.helper_hits_unix.push(now);
    }

    pub fn p5_hits_in_6h(&self, now: u64) -> usize {
        self.p5_hits_unix.iter().filter(|&&t| t <= now && now.saturating_sub(t) < WINDOW_6H).count()
    }

    pub fn record_p5_hit(&mut self, now: u64) {
        self.prune(now);
        self.p5_hits_unix.push(now);
    }

    /// Клиентский флаг `allow_p5`: не более 50% от адаптивной 6ч квоты (`18` при `300/6ч`, `36` при `600/6ч`).
    pub fn can_allow_p5(&self, cap: usize, now: u64) -> bool {
        let p5_cap = cap.min(SELF_CAP_6H) / 2;
        self.p5_hits_in_6h(now) + 1 <= p5_cap
    }

    pub fn apply_backoff(&mut self, retry_after: Option<u64>, now: u64) -> u64 {
        let step_secs = match self.backoff_step {
            0 => 900,  // 15 мин
            1 => 1800, // 30 мин
            _ => 3600, // 60 мин
        };
        let wait = retry_after.unwrap_or(0).min(WINDOW_6H).max(step_secs);
        self.backoff_until_unix = self.backoff_until_unix.max(now.saturating_add(wait));
        self.backoff_step = self.backoff_step.saturating_add(1).min(2);
        wait
    }

    pub fn record_success(&mut self, now: u64) {
        self.prune(now);
        self.backoff_step = 0;
        self.today_count = self.today_count.saturating_add(1);
    }

    pub fn today(&self, now: u64) -> u32 {
        if self.today_day == now / 86_400 { self.today_count } else { 0 }
    }

    pub fn push_history(&mut self, entry: HelperLogEntry) {
        self.history.insert(0, entry);
        self.history.truncate(MAX_HISTORY);
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }
}

/// Короткий относительный возраст (`только что`, `5м`, `2ч`, `1д`).
pub fn format_rel_age(ts: u64, now: u64) -> String {
    if ts == 0 || now <= ts {
        return "только что".into();
    }
    let diff = now - ts;
    if diff < 60 {
        "только что".into()
    } else if diff < 3600 {
        format!("{}м", diff / 60)
    } else if diff < 86_400 {
        format!("{}ч", diff / 3600)
    } else {
        format!("{}д", diff / 86_400)
    }
}

/// Считает компактную сводку шага помощника для показа в меню (мин / p25 / макс, продавцы).
pub fn summarize_step(market: Option<&crate::price::Market>, pack: &Pack, step: &StepSpec, rep: &StepReport) -> HelperStepInfo {
    let divine = market.map_or(0.0, |m| m.divine);
    let mut ranked: Vec<(f32, &str)> = rep
        .lots
        .iter()
        .filter_map(|l| {
            if !l.a.is_finite() || l.a <= 0.0 {
                return None;
            }
            let ex = if let Some(m) = market {
                m.to_ex(pack, l.a as f32, &l.c)
            } else {
                match l.c.as_str() {
                    "exalted" => Some(l.a as f32),
                    _ => None,
                }
            }?;
            (ex.is_finite() && ex > 0.0).then_some((ex, l.s.as_str()))
        })
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut seen: Vec<&str> = Vec::new();
    let mut prices: Vec<f32> = Vec::new();
    for (ex, seller) in ranked {
        if seller.is_empty() || !seen.contains(&seller) {
            if !seller.is_empty() {
                seen.push(seller);
            }
            prices.push(ex);
        }
    }
    let fmt = |ex: f32| {
        let (v, u) = crate::price::pretty(ex, divine);
        format!("{v} {u}")
    };
    let (min_price, p25_price, max_price) = if prices.is_empty() {
        (String::new(), String::new(), String::new())
    } else {
        let lo = prices[0];
        let hi = prices[prices.len() - 1];
        let pos = 0.25 * (prices.len() - 1) as f32;
        let idx = pos as usize;
        let next = prices[(idx + 1).min(prices.len() - 1)];
        let p25 = prices[idx] + (next - prices[idx]) * pos.fract();
        (fmt(lo), fmt(p25), fmt(hi))
    };

    HelperStepInfo {
        slot: step.slot.clone(),
        total: rep.total,
        fetched: rep.fetched,
        sellers: prices.len(),
        corrupted: step.corrupted.unwrap_or(false),
        filters: step.filters.len(),
        min_price,
        p25_price,
        max_price,
    }
}

/// Проверяет допустимость синтаксиса ID стата:
/// `^(explicit|implicit|enchant)\.stat_\d+(\|\d+)?$` или `^pseudo\.pseudo_[a-z0-9_]+$`.
pub fn valid_stat_id_syntax(id: &str) -> bool {
    if let Some(rest) = id.strip_prefix("pseudo.pseudo_") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    }
    let Some((prefix, tail)) = id.split_once(".stat_") else { return false };
    if !matches!(prefix, "explicit" | "implicit" | "enchant") {
        return false;
    }
    match tail.split_once('|') {
        Some((digits, opt)) => !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) && !opt.is_empty() && opt.bytes().all(|b| b.is_ascii_digit()),
        None => !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()),
    }
}

pub fn validate_step(pack: &Pack, step: &StepSpec, is_gem: bool, allow_mid: bool) -> Result<(), String> {
    let slot = step.slot.as_str();
    if is_p5_slot(slot) {
        if allow_mid {
            return Err("need_mid запрещён для P5".into());
        }
        return validate_p5_step(pack, step);
    }
    let slot_ok = if allow_mid { slot == "mid" } else { matches!(slot, "low" | "high") };
    if !slot_ok {
        return Err(format!("недопустимый slot: {}", step.slot));
    }
    if step.sockets_min.is_some() || step.sockets_max.is_some() || step.uses_min.is_some() || step.map_filters.is_some() {
        return Err("P5-поля запрещены в P0..P4 шаге".into());
    }
    if is_gem && !step.filters.is_empty() {
        return Err("фильтры для камня запрещены".into());
    }
    if step.filters.len() > 8 {
        return Err("слишком много фильтров".into());
    }
    validate_filters(pack, &step.filters, step.count_min, false)
}

fn validate_filters(pack: &Pack, filters: &[FilterSpec], count_min: usize, allow_tablet_bool: bool) -> Result<(), String> {
    if filters.is_empty() {
        if count_min != 0 {
            return Err("count_min != 0 при пустых фильтрах".into());
        }
        return Ok(());
    }
    if count_min == 0 || count_min > filters.len() {
        return Err("недопустимый count_min".into());
    }
    for f in filters {
        if !valid_stat_id_syntax(&f.id) || !pack.has_stat_id(&f.id) {
            return Err(format!("неизвестный stat id: {}", f.id));
        }
        let is_bool_ok = allow_tablet_bool && TABLET_BOOL_MODS.contains(&f.id.as_str());
        if f.min.is_none() && f.max.is_none() {
            if !is_bool_ok {
                return Err("фильтр без min/max".into());
            }
            continue;
        }
        for v in [f.min, f.max].into_iter().flatten() {
            if !v.is_finite() || v.abs() > 1e6 {
                return Err("значение фильтра вне диапазона".into());
            }
        }
        if let (Some(lo), Some(hi)) = (f.min, f.max) {
            if lo > hi {
                return Err("min > max в фильтре".into());
            }
        }
    }
    Ok(())
}

fn validate_p5_step(pack: &Pack, step: &StepSpec) -> Result<(), String> {
    match step.slot.as_str() {
        "p5_stat" => {
            if step.corrupted != Some(false) || step.sockets_min.is_some() || step.uses_min.is_some() || step.map_filters.is_some() {
                return Err("некорректные поля p5_stat".into());
            }
            if step.sockets_max.is_some_and(|s| s > 6) {
                return Err("некорректный sockets_max".into());
            }
            if step.filters.len() != 1 || step.count_min != 1 {
                return Err("p5_stat требует ровно 1 фильтр".into());
            }
            let f = &step.filters[0];
            if f.min.is_some() == f.max.is_some() {
                return Err("p5_stat требует min XOR max".into());
            }
            validate_filters(pack, &step.filters, step.count_min, false)
        }
        "p5_q90" => {
            if step.corrupted != Some(false) || step.sockets_min.is_some() || step.uses_min.is_some() || step.map_filters.is_some() {
                return Err("некорректные поля p5_q90".into());
            }
            if step.sockets_max.is_some_and(|s| s > 6) {
                return Err("некорректный sockets_max".into());
            }
            if !(1..=2).contains(&step.filters.len()) || (step.count_min != step.filters.len() && step.count_min != 1) {
                return Err("некорректные фильтры p5_q90".into());
            }
            validate_filters(pack, &step.filters, step.count_min, false)
        }
        "p5_cor" => {
            if step.corrupted != Some(true) || step.sockets_min.is_some() || step.uses_min.is_some() || step.map_filters.is_some() || !step.filters.is_empty() || step.count_min != 0 {
                return Err("некорректные поля p5_cor".into());
            }
            if step.sockets_max.is_some_and(|s| s > 6) {
                return Err("некорректный sockets_max".into());
            }
            Ok(())
        }
        "p5_sock" => {
            if step.corrupted != Some(true) || step.sockets_max.is_some() || step.uses_min.is_some() || step.map_filters.is_some() || !step.filters.is_empty() || step.count_min != 0 {
                return Err("некорректные поля p5_sock".into());
            }
            if !step.sockets_min.is_some_and(|s| (1..=6).contains(&s)) {
                return Err("p5_sock требует sockets_min 1..=6".into());
            }
            Ok(())
        }
        "p5_map" => {
            if step.corrupted.is_none() || step.sockets_min.is_some() || step.sockets_max.is_some() || step.uses_min.is_some() || !step.filters.is_empty() || step.count_min != 0 {
                return Err("некорректные поля p5_map".into());
            }
            let Some(mf) = step.map_filters else {
                return Err("p5_map требует map_filters".into());
            };
            let active = mf.iter().filter(|&&v| v > 0).count();
            if active == 0 || active > 2 {
                return Err("p5_map требует 1..=2 ненулевые оси".into());
            }
            if (0..5).any(|k| mf[k] > MAP_MAX_CAPS[k]) {
                return Err("p5_map ось выше потолка".into());
            }
            Ok(())
        }
        "p5_tablet" => {
            if step.sockets_min.is_some() || step.sockets_max.is_some() || step.map_filters.is_some() {
                return Err("некорректные поля p5_tablet".into());
            }
            if !step.uses_min.is_some_and(|u| (2..=30).contains(&u)) {
                return Err("p5_tablet требует uses_min 2..=30".into());
            }
            if step.filters.len() > 1 || step.count_min != step.filters.len() {
                return Err("p5_tablet допускает 0..=1 фильтр".into());
            }
            if let Some(f) = step.filters.first() {
                if !f.id.starts_with("explicit.stat_") {
                    return Err("p5_tablet допускает только explicit.stat_*".into());
                }
            }
            validate_filters(pack, &step.filters, step.count_min, true)
        }
        other => Err(format!("неизвестный P5 slot: {other}")),
    }
}

pub fn validate_task(pack: &Pack, task: &TaskSpec, active_league: &str, site_league: &str) -> Result<(), String> {
    if site_league.is_empty() || task.league != active_league || task.league != site_league {
        return Err("лига задания не совпадает".into());
    }
    if task.lease_id.is_empty() || task.lease_id.len() > 128 {
        return Err("некорректный lease_id".into());
    }
    if !(30..=600).contains(&task.expires_in) {
        return Err("некорректный expires_in".into());
    }
    let has_p5 = task.steps.iter().any(|s| is_p5_slot(&s.slot));
    let is_gem = match task.kind.as_str() {
        "unique" => {
            let real_name = task.item_name.as_deref().unwrap_or(&task.name);
            if has_p5 && !task.name.starts_with("p5u:") {
                return Err("p5u: префикс обязателен для P5 unique".into());
            }
            if pack.item(Ns::Unique, real_name).is_none() {
                return Err("неизвестный уник".into());
            }
            if real_name == "Grand Spectrum" {
                if !matches!(task.item_type.as_deref(), Some("Ruby" | "Sapphire" | "Emerald")) {
                    return Err("некорректный type для Grand Spectrum".into());
                }
            } else if task.item_type.is_some() {
                return Err("type разрешён только для Grand Spectrum".into());
            }
            false
        }
        "gem" => {
            if has_p5 {
                return Err("P5 для камней запрещён".into());
            }
            let Some((gem_base, opt_lvl)) = crate::uniq::gem(&task.name) else {
                return Err("некорректный камень".into());
            };
            if task.item_type.is_some()
                || pack.item(Ns::Gem, gem_base).is_none()
                || opt_lvl.is_some_and(|l| !(1..=30).contains(&l))
            {
                return Err("неизвестный камень".into());
            }
            true
        }
        "map" => {
            if !task.name.starts_with("p5m:") || task.steps.len() != 1 || task.steps[0].slot != "p5_map" {
                return Err("некорректная задача map".into());
            }
            let Some(tier) = task.map_tier.filter(|&t| matches!(t, 15 | 16)) else {
                return Err("недопустимый map_tier".into());
            };
            if tier == 16 && task.steps[0].corrupted != Some(true) {
                return Err("чистая T16 карта запрещена".into());
            }
            false
        }
        "tablet" => {
            if !task.name.starts_with("p5t:") || task.steps.len() != 1 || task.steps[0].slot != "p5_tablet" {
                return Err("некорректная задача tablet".into());
            }
            let Some(base) = task.item_type.as_deref() else {
                return Err("отсутствует база плитки".into());
            };
            if !TABLET_BASES.contains(&base) {
                return Err("неизвестная база плитки".into());
            }
            if !matches!(task.rarity.as_deref(), Some("magic" | "rare")) {
                return Err("недопустимая редкость плитки".into());
            }
            false
        }
        _ => return Err("неизвестный kind".into()),
    };
    if has_p5 {
        if task.steps.len() != 1 {
            return Err("P5 задача должна содержать ровно 1 шаг".into());
        }
        return validate_step(pack, &task.steps[0], false, false);
    }
    if task.steps.is_empty() || task.steps.len() > 2 {
        return Err("недопустимое число шагов".into());
    }
    let mut has_low = false;
    let mut seen: Vec<&str> = Vec::new();
    for s in &task.steps {
        if seen.contains(&s.slot.as_str()) {
            return Err("дубликат slot".into());
        }
        seen.push(&s.slot);
        if s.slot == "low" {
            has_low = true;
        }
        validate_step(pack, s, is_gem, false)?;
    }
    if !has_low {
        return Err("отсутствует шаг low".into());
    }
    Ok(())
}

/// Локальная сборка строгого GGG trade2 JSON из проверенной типизированной спецификации.
pub fn build_trade_query(task: &TaskSpec, step: &StepSpec) -> String {
    let stats_group = if step.filters.is_empty() {
        json!({"type": "and", "filters": []})
    } else {
        let flt: Vec<Value> = step
            .filters
            .iter()
            .map(|f| {
                let mut val = serde_json::Map::new();
                if let Some(lo) = f.min {
                    val.insert("min".into(), json!(lo));
                }
                if let Some(hi) = f.max {
                    val.insert("max".into(), json!(hi));
                }
                json!({"id": f.id, "value": Value::Object(val)})
            })
            .collect();
        if step.count_min == step.filters.len() {
            json!({"type": "and", "filters": flt})
        } else {
            json!({"type": "count", "value": {"min": step.count_min}, "filters": flt})
        }
    };

    if task.kind == "gem" {
        let (gem_base, opt_lvl) = crate::uniq::gem(&task.name).unwrap_or((&task.name, None));
        let mut misc = serde_json::Map::new();
        misc.insert("corrupted".into(), json!({"option": "false"}));
        if let Some(lvl) = opt_lvl {
            misc.insert("gem_level".into(), json!({"min": lvl, "max": lvl}));
        }
        return json!({
            "query": {
                "status": {"option": "securable"},
                "type": gem_base,
                "stats": [stats_group],
                "filters": {
                    "misc_filters": {"filters": Value::Object(misc)},
                    "trade_filters": {"filters": {"price": {"option": "exalted_divine"}}}
                }
            },
            "sort": {"price": "asc"}
        })
        .to_string();
    }

    if task.kind == "map" {
        let tier = task.map_tier.unwrap_or(15);
        let mut misc = serde_json::Map::new();
        misc.insert("identified".into(), json!({"option": "true"}));
        misc.insert("mirrored".into(), json!({"option": "false"}));
        if let Some(cor) = step.corrupted {
            misc.insert("corrupted".into(), json!({"option": if cor { "true" } else { "false" }}));
        }
        let mut map_f = serde_json::Map::new();
        if let Some(mf) = step.map_filters {
            for (k, v) in mf.iter().enumerate() {
                if *v > 0 {
                    map_f.insert(MAP_FILTER_KEYS[k].into(), json!({"min": v}));
                }
            }
        }
        return json!({
            "query": {
                "status": {"option": "securable"},
                "type": format!("Waystone (Tier {tier})"),
                "stats": [{"type": "and", "filters": []}],
                "filters": {
                    "type_filters": {"filters": {"rarity": {"option": "rare"}}},
                    "misc_filters": {"filters": Value::Object(misc)},
                    "map_filters": {"filters": Value::Object(map_f)},
                    "trade_filters": {"filters": {"price": {"option": "exalted_divine"}}}
                }
            },
            "sort": {"price": "asc"}
        })
        .to_string();
    }

    if task.kind == "tablet" {
        let mut type_f = serde_json::Map::new();
        type_f.insert("category".into(), json!({"option": "map.tablet"}));
        if let Some(rar) = &task.rarity {
            type_f.insert("rarity".into(), json!({"option": rar}));
        }
        let mut misc = serde_json::Map::new();
        misc.insert("identified".into(), json!({"option": "true"}));
        misc.insert("mirrored".into(), json!({"option": "false"}));
        if let Some(cor) = step.corrupted {
            misc.insert("corrupted".into(), json!({"option": if cor { "true" } else { "false" }}));
        }
        // TODO(Этап 0 live check): подставить точный ключ `uses_min` после проверки live trade2!
        let mut query = serde_json::Map::new();
        query.insert("status".into(), json!({"option": "securable"}));
        if let Some(tp) = &task.item_type {
            query.insert("type".into(), json!(tp));
        }
        query.insert("stats".into(), json!([stats_group]));
        query.insert(
            "filters".into(),
            json!({
                "type_filters": {"filters": Value::Object(type_f)},
                "misc_filters": {"filters": Value::Object(misc)},
                "trade_filters": {"filters": {"price": {"option": "exalted_divine"}}}
            }),
        );
        return json!({"query": Value::Object(query), "sort": {"price": "asc"}}).to_string();
    }

    let real_name = task.item_name.as_deref().unwrap_or(&task.name);
    let mut misc = serde_json::Map::new();
    misc.insert("mirrored".into(), json!({"option": "false"}));
    if let Some(cor) = step.corrupted {
        misc.insert("corrupted".into(), json!({"option": if cor { "true" } else { "false" }}));
    }
    let mut filters = serde_json::Map::new();
    filters.insert("misc_filters".into(), json!({"filters": Value::Object(misc)}));
    if step.sockets_min.is_some() || step.sockets_max.is_some() {
        let mut rs = serde_json::Map::new();
        if let Some(lo) = step.sockets_min {
            rs.insert("min".into(), json!(lo));
        }
        if let Some(hi) = step.sockets_max {
            rs.insert("max".into(), json!(hi));
        }
        filters.insert("equipment_filters".into(), json!({"filters": {"rune_sockets": Value::Object(rs)}}));
    }
    filters.insert("trade_filters".into(), json!({"filters": {"price": {"option": "exalted_divine"}}}));
    let mut query = serde_json::Map::new();
    query.insert("status".into(), json!({"option": "securable"}));
    query.insert("name".into(), json!(real_name));
    if let Some(tp) = &task.item_type {
        query.insert("type".into(), json!(tp));
    }
    query.insert("stats".into(), json!([stats_group]));
    query.insert("filters".into(), Value::Object(filters));
    json!({"query": Value::Object(query), "sort": {"price": "asc"}}).to_string()
}

/// Солёный 8-символьный хеш продавца (нулевая межотчётная корреляция; пустой аккаунт остаётся `""`).
pub fn salt_seller(lease_id: &str, account: &str) -> String {
    let trimmed = account.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let h = fnv(&format!("{lease_id}:{trimmed}"));
    format!("{h:016x}")[..8].to_string()
}

/// Извлечь компактный срез до 20 лотов из сырого JSON `/fetch` (сохраняя флаги и гнёзда).
pub fn extract_lots(raw_items: &[Value], lease_id: &str) -> Vec<CompactLot> {
    let mut out = Vec::with_capacity(raw_items.len().min(20));
    for v in raw_items.iter().take(20) {
        let Some(listing) = v.get("listing") else { continue };
        let Some(item) = v.get("item") else { continue };
        let Some(price) = listing.get("price") else { continue };
        let Some(amount) = price.get("amount").and_then(Value::as_f64).filter(|a| a.is_finite() && *a > 0.0 && *a < 100_000.0) else { continue };
        let Some(currency) = price.get("currency").and_then(Value::as_str).filter(|c| !c.is_empty() && c.len() <= 32) else { continue };
        let Some(indexed) = listing.get("indexed").and_then(Value::as_str).and_then(unix) else { continue };
        let account = listing["account"]["name"].as_str().unwrap_or("");
        let sockets = item["sockets"].as_array().map_or(0, |a| a.len().min(6) as u8);
        let mut fl = 0u8;
        if item["mirrored"].as_bool().unwrap_or(false) || item["duplicated"].as_bool().unwrap_or(false) {
            fl |= 1;
        }
        if item["twiceCorrupted"].as_bool().unwrap_or(false) || item["doubleCorrupted"].as_bool().unwrap_or(false) {
            fl |= 2;
        }
        if item["sanctified"].as_bool().unwrap_or(false) {
            fl |= 4;
        }
        if item["corrupted"].as_bool().unwrap_or(false) {
            fl |= 8;
        }
        let has_special_mod = ["enchantMods", "desecratedMods", "veiledMods"]
            .iter()
            .any(|k| item[k].as_array().is_some_and(|a| !a.is_empty()))
            || ["explicitMods", "implicitMods", "desecratedMods", "enchantMods"].iter().any(|k| {
                item[k].as_array().is_some_and(|arr| {
                    arr.iter().any(|m| {
                        m["flags"]["veiled"].as_bool().unwrap_or(false)
                            || m.as_str().is_some_and(crate::parse::unrevealed_affix)
                            || m["description"].as_str().is_some_and(crate::parse::unrevealed_affix)
                    })
                })
            });
        if has_special_mod {
            fl |= 16;
        }
        if item["identified"].as_bool() == Some(false) {
            fl |= 32;
        }
        out.push(CompactLot {
            a: amount,
            c: currency.to_string(),
            t: indexed,
            s: salt_seller(lease_id, account),
            sk: sockets,
            fl,
        });
    }
    out
}
