//! Распределённый помощник обновления базы уников: типизированная allowlist-спецификация,
//! локальная сборка запросов `trade2`, компактный срез лотов и персистентное состояние `helper_state.json`.

use crate::pack::{fnv, Ns, Pack};
use crate::trade::unix;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub const PROTO: u32 = 1;
/// Максимум поисковых запросов помощника за скользящие 6 часов (12% от лимита IP 600/6ч).
pub const SELF_CAP_6H: usize = 72;
pub const WINDOW_6H: u64 = 21_600;
/// Минимум тишины после последнего действия игрока перед стартом фоновой задачи.
pub const USER_IDLE_SECS: u64 = 90;
/// Минимальная пауза между шагами внутри одной задачи (`low` -> `high` -> `mid`).
pub const STEP_GAP_SECS: u64 = 15;
/// Минимальный остаток жизни аренды для запуска следующего шага.
pub const MIN_LEASE_REM_SECS: u64 = 30;
/// Базовая пауза между задачами (ровный расход бюджета 72/6ч без всплесков).
pub const MIN_TASK_DELAY_SECS: u64 = 360;
pub const STATE_FILE: &str = "helper_state.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FilterSpec {
    pub id: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StepSpec {
    pub slot: String,
    #[serde(default)]
    pub corrupted: Option<bool>,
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
    #[serde(rename = "type", default)]
    pub item_type: Option<String>,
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
    pub backoff_until_unix: u64,
    #[serde(default)]
    pub backoff_step: u8,
    #[serde(default)]
    pub today_day: u64,
    #[serde(default)]
    pub today_count: u32,
}

impl Default for HelperState {
    fn default() -> Self {
        HelperState {
            enabled: false,
            client_id: gen_client_id(),
            helper_hits_unix: Vec::new(),
            backoff_until_unix: 0,
            backoff_step: 0,
            today_day: 0,
            today_count: 0,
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
    let slot_ok = if allow_mid { step.slot == "mid" } else { matches!(step.slot.as_str(), "low" | "high") };
    if !slot_ok {
        return Err(format!("недопустимый slot: {}", step.slot));
    }
    if is_gem && !step.filters.is_empty() {
        return Err("фильтры для камня запрещены".into());
    }
    if step.filters.len() > 8 {
        return Err("слишком много фильтров".into());
    }
    if step.filters.is_empty() {
        if step.count_min != 0 {
            return Err("count_min != 0 при пустых фильтрах".into());
        }
    } else if step.count_min == 0 || step.count_min > step.filters.len() {
        return Err("недопустимый count_min".into());
    }
    for f in &step.filters {
        if !valid_stat_id_syntax(&f.id) || !pack.has_stat_id(&f.id) {
            return Err(format!("неизвестный stat id: {}", f.id));
        }
        if f.min.is_none() && f.max.is_none() {
            return Err("фильтр без min/max".into());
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
    let is_gem = match task.kind.as_str() {
        "unique" => {
            if pack.item(Ns::Unique, &task.name).is_none() {
                return Err("неизвестный уник".into());
            }
            if task.name == "Grand Spectrum" {
                if !matches!(task.item_type.as_deref(), Some("Ruby" | "Sapphire" | "Emerald")) {
                    return Err("некорректный type для Grand Spectrum".into());
                }
            } else if task.item_type.is_some() {
                return Err("type разрешён только для Grand Spectrum".into());
            }
            false
        }
        "gem" => {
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
        _ => return Err("неизвестный kind".into()),
    };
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

    let mut misc = serde_json::Map::new();
    misc.insert("mirrored".into(), json!({"option": "false"}));
    if let Some(cor) = step.corrupted {
        misc.insert("corrupted".into(), json!({"option": if cor { "true" } else { "false" }}));
    }
    let mut query = serde_json::Map::new();
    query.insert("status".into(), json!({"option": "securable"}));
    query.insert("name".into(), json!(task.name));
    if let Some(tp) = &task.item_type {
        query.insert("type".into(), json!(tp));
    }
    query.insert("stats".into(), json!([stats_group]));
    query.insert(
        "filters".into(),
        json!({
            "misc_filters": {"filters": Value::Object(misc)},
            "trade_filters": {"filters": {"price": {"option": "exalted_divine"}}}
        }),
    );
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
