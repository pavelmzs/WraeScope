//! Цены уникальных вещей: от обычного экземпляра до удачного.
//!
//! Все цены берутся из готового файла сайта (`/api/uniques` в формате `P2UNIQ1` и `/api/uniques/v2`
//! в формате `P2UNIQ2`), сама программа trade2 о них не спрашивает при мгновенной оценке:
//! поиски игрока остаются игроку, а примерная оценка появляется сразу за 0 мс.
//!
//! База пополняется и отсюда: когда игрок сам проверил уникальную вещь в чистом точном поиске,
//! найденная цена (`clean: true`) уходит на сайт для кворумной проверки.

use crate::eval::{Plan, Shop, Target, LUCKY};
use crate::icons::Seen;
use crate::pack::{Ns, Pack};
use crate::parse::{Item, Kind, Rarity};
use crate::price::{estimate, Market};
use crate::trade::Found;
use serde_json::json;

const MAGIC: &str = "P2UNIQ1";
const MAGIC_V2: &str = "P2UNIQ2";
pub const MAGIC_PROFILES: &str = "P2UPROF1";
/// Профили старше 10 дней не используются (плавный откат на `P2UNIQ2`).
pub const PROFILE_EXPIRE: u64 = 10 * 86_400;
/// Старше этого цена уже не годится.
pub const FRESH: u64 = 7 * 86400;
/// Старше этого — показываем, но говорим сколько ей дней.
const OLD: u64 = 3 * 86400;
const HOUR: u64 = 3600;

/// Дороже обычного меньше чем на треть — это не разница из-за свойств.
const SPREAD: f32 = 1.3;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct QuoteV2 {
    pub checked: u64,
    pub snap_div: f32,
    pub mid: f32,
    pub total: u32,
    pub sellers: u32,
    pub want: u8,
    /// -1 — неизвестно / камень.
    pub usual_sockets: i8,
    pub trend_pct: Option<i16>,
    pub vaal_only: bool,
    pub has_mid: bool,
    pub has_random_mod: bool,
    pub clean: bool,
    pub high_missing: bool,
    pub high_noisy: bool,
    pub high_stale: bool,
}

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
    /// Расширенные данные `P2UNIQ2` (только из `/api/uniques/v2` и `uniques_v2.cache`).
    pub v2: Option<QuoteV2>,
}

impl Quote {
    /// Время «из будущего» бывает, если часы компьютера отстают от сайта.
    fn fresh(&self, now: u64) -> bool {
        now.saturating_sub(self.when) < FRESH
    }

    pub fn is_clean_v2(&self) -> bool {
        self.v2.as_ref().is_some_and(|v| v.clean)
    }
}

/// Известные цены по лигам.
#[derive(Default)]
pub struct Quotes(Vec<(String, String, Quote)>);

impl Quotes {
    pub fn load(text: &str) -> Quotes {
        let mut lines = text.lines();
        match lines.next() {
            Some(MAGIC) => Self::load_v1_lines(lines),
            Some(MAGIC_V2) => Self::load_v2_lines(lines),
            _ => Quotes::default(),
        }
    }

    fn load_v1_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Quotes {
        let price = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
        Quotes(
            lines
                .filter_map(|s| {
                    let c: Vec<&str> = s.split('\t').collect();
                    let [league, name, when, low, high, varied] = c[..] else { return None };
                    Some((
                        league.into(),
                        name.into(),
                        Quote {
                            low: price(low)?,
                            high: price(high)?,
                            varied: varied == "1",
                            when: when.parse().ok()?,
                            draft: varied == "2",
                            v2: None,
                        },
                    ))
                })
                .collect(),
        )
    }

    fn load_v2_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Quotes {
        let fnum = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
        let mut out = Vec::new();
        for s in lines {
            let c: Vec<&str> = s.split('\t').collect();
            let ["U", league, name, checked, snap_div, low, mid, high, total, sellers, want, usual_sockets, trend, flags] = c[..] else { continue };
            if league.is_empty() || name.is_empty() {
                continue;
            }
            let (Some(checked), Some(snap_div), Some(low), Some(mid), Some(high)) = (checked.parse::<u64>().ok(), fnum(snap_div), fnum(low), fnum(mid), fnum(high)) else { continue };
            let (Some(total), Some(sellers), Some(want), Some(usual_sockets), Some(flags)) = (
                total.parse::<u32>().ok(),
                sellers.parse::<u32>().ok(),
                want.parse::<u8>().ok(),
                usual_sockets.parse::<i8>().ok(),
                flags.parse::<u32>().ok(),
            ) else { continue };
            let trend_pct = if trend.is_empty() { None } else { trend.parse::<i16>().ok() };
            let v2 = QuoteV2 {
                checked,
                snap_div,
                mid,
                total,
                sellers,
                want,
                usual_sockets,
                trend_pct,
                vaal_only: (flags & 4) != 0,
                has_mid: (flags & 8) != 0,
                has_random_mod: (flags & 16) != 0,
                clean: (flags & 32) != 0,
                high_missing: (flags & 64) != 0,
                high_noisy: (flags & 128) != 0,
                high_stale: (flags & 256) != 0,
            };
            out.push((
                league.into(),
                name.into(),
                Quote { low, high, varied: (flags & 1) != 0, when: checked, draft: (flags & 2) != 0, v2: Some(v2) },
            ));
        }
        Quotes(out)
    }

    /// Сохранение в старом 6-колоночном формате `P2UNIQ1` (`uniques.cache`) для совместимости со `Stable`.
    pub fn save(&self) -> String {
        self.0.iter().fold(format!("{MAGIC}\n"), |s, (l, n, q)| {
            format!("{s}{l}\t{n}\t{}\t{}\t{}\t{}\n", q.when, q.low, q.high, if q.draft { 2 } else { q.varied as u8 })
        })
    }

    /// Сохранение расширенного формата `P2UNIQ2` (`uniques_v2.cache`).
    pub fn save_v2(&self) -> String {
        let mut out = format!("{MAGIC_V2}\n");
        for (l, n, q) in &self.0 {
            let Some(v) = &q.v2 else { continue };
            let mut flags = 0u32;
            if q.varied { flags |= 1; }
            if q.draft { flags |= 2; }
            if v.vaal_only { flags |= 4; }
            if v.has_mid { flags |= 8; }
            if v.has_random_mod { flags |= 16; }
            if v.clean { flags |= 32; }
            if v.high_missing { flags |= 64; }
            if v.high_noisy { flags |= 128; }
            if v.high_stale { flags |= 256; }
            let trend = v.trend_pct.map(|t| t.to_string()).unwrap_or_default();
            out.push_str(&format!(
                "U\t{l}\t{n}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{trend}\t{flags}\n",
                q.when, v.snap_div, q.low, v.mid, q.high, v.total, v.sellers, v.want, v.usual_sockets
            ));
        }
        out
    }

    pub fn has_v2(&self, league: &str) -> bool {
        self.0.iter().any(|(l, _, q)| l == league && q.v2.is_some())
    }

    /// Цена, если она не устарела.
    pub fn get(&self, league: &str, name: &str, now: u64) -> Option<&Quote> {
        self.0.iter().find(|x| x.0 == league && x.1 == name).map(|x| &x.2).filter(|q| q.fresh(now))
    }

    /// Запомнить у себя то, что игрок только что увидел; сайт поступает так же.
    pub fn learn(&mut self, league: &str, s: &Sight, now: u64) {
        let old = self.get(league, &s.name, now).filter(|q| q.low > 0.0).cloned();
        if let Some(ref o) = old {
            if o.is_clean_v2() && o.v2.as_ref().is_some_and(|v| v.high_stale) {
                if s.rolled || !s.clean || now.saturating_sub(o.when) < 48 * HOUR || s.price <= o.low * SPREAD {
                    return;
                }
                // Подтверждённый мета-спайк пола спустя >= 48 ч: сбрасываем устаревшую стену в draft от нового пола.
                self.put(league, &s.name, Quote { low: s.price, high: s.price, varied: false, when: now, draft: true, v2: None });
                return;
            }
        }
        let mut q = match old {
            None if s.rolled => return,
            None => Quote { low: s.price, high: s.price, varied: false, when: now, draft: true, v2: None },
            Some(q) if s.rolled && s.price <= q.high * SPREAD => return,
            Some(q) if s.rolled => Quote { high: s.price, ..q },
            Some(q) => Quote { low: s.price, high: if q.high <= q.low { s.price } else { q.high.max(s.price) }, when: now, ..q },
        };
        if let Some(v) = &mut q.v2 {
            v.clean = false;
            if v.has_mid && !(q.low <= v.mid && v.mid <= q.high) {
                v.mid = 0.0;
                v.has_mid = false;
            }
        }
        self.put(league, &s.name, q);
    }

    pub fn put(&mut self, league: &str, name: &str, q: Quote) {
        self.0.retain(|x| x.0 != league || x.1 != name);
        self.0.push((league.into(), name.into(), q));
    }

    /// Взять из файла сайта то, что новее нашего (с приоритетом чистых `P2UNIQ2` записей), и забыть устаревшее.
    pub fn merge(&mut self, other: Quotes, now: u64) {
        let mut all: std::collections::BTreeMap<(String, String), Quote> = Default::default();
        for (l, n, q) in self.0.drain(..).chain(other.0) {
            let key = (l, n);
            let replace = match all.get(&key) {
                None => true,
                Some(o) => {
                    let o_clean = o.is_clean_v2();
                    let q_clean = q.is_clean_v2();
                    match (o_clean, q_clean) {
                        (true, false) => {
                            let o_age = now.saturating_sub(o.when);
                            o_age >= 48 * HOUR && q.when > o.when.saturating_add(6 * HOUR)
                        }
                        (false, true) => {
                            let q_age = now.saturating_sub(q.when);
                            !(q_age >= 48 * HOUR && o.when > q.when.saturating_add(6 * HOUR))
                        }
                        _ => q.when > o.when,
                    }
                }
            };
            if replace {
                all.insert(key, q);
            }
        }
        self.0 = all.into_iter().filter(|x| x.1.fresh(now)).map(|((l, n), q)| (l, n, q)).collect();
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// Единая таблица ожидаемых Artificer-гнёзд по категориям предметов PoE 2.
pub fn category_usual_sockets(category: &str) -> i8 {
    match category {
        "Body Armour" | "Two Hand Sword" | "Two Hand Axe" | "Two Hand Mace" | "Bow" | "Crossbow" | "Staff" | "Warstaff" | "Talisman" => 2,
        "Helmet" | "Gloves" | "Boots" | "Shield" | "TowerShield" | "Targe" | "CrestShield" | "Buckler" | "Focus" | "Wand" | "Sceptre"
        | "One Hand Sword" | "One Hand Axe" | "One Hand Mace" | "Claw" | "Dagger" | "Spear" | "Flail" | "TrapTool" => 1,
        "Ring" | "Amulet" | "Belt" | "Quiver" | "Jewel" | "Flask" | "Charm" | "Relic" | "Map" | "TowerAugment" => 0,
        _ => -1,
    }
}

pub fn expected_sockets(it: &Item, v2_usual: Option<i8>) -> Option<u32> {
    if let Some(s) = v2_usual.filter(|&s| s >= 0) {
        return Some(s as u32);
    }
    match it.unique_en.as_deref() {
        Some("Eshtera's Path" | "Safrin's Resolve" | "Zaida's Longevity") => return Some(1),
        Some("Darkness Enthroned" | "Mahuxotl's Machination") => return Some(2),
        Some("Serle's Grit") => return Some(3),
        Some("Morior Invictus" | "Greymake" | "The Bringer of Rain") => return Some(4),
        Some("Tabula Rasa" | "Atziri's Splendour" | "Skin of the Loyal") => return Some(6),
        _ => {}
    }
    let c = category_usual_sockets(&it.category);
    (c >= 0).then_some(c as u32)
}

fn is_vaal_enchant(pack: &Pack, it: &Item) -> bool {
    it.corrupted
        && it.lines.iter().any(|l| {
            l.kind == Kind::Enchant
                && l.found.as_ref().map_or(true, |f| f.option == 0 && pack.stat_at(f.off).id("enchant").is_some())
        })
}

fn is_over_rolled(pack: &Pack, it: &Item) -> bool {
    if !it.corrupted || !it.detailed {
        return false;
    }
    for l in &it.lines {
        if !(l.kind.is_affix() || l.kind == Kind::Implicit) {
            continue;
        }
        let Some(f) = &l.found else { continue };
        if f.option != 0 {
            continue;
        }
        let Some(v) = f.value else { continue };
        let better = pack.stat_at(f.off).better;
        if f.hi - f.lo > 0.001 {
            let over = match better {
                1.. => v > f.hi + 0.01,
                ..=-1 => v < f.lo - 0.01,
                0 => v < f.lo - 0.01 || v > f.hi + 0.01,
            };
            if over {
                return true;
            }
        } else {
            let over = match better {
                1.. => v > f.lo + 0.01,
                ..=-1 => v < f.lo - 0.01,
                0 => (v - f.lo).abs() > 0.01,
            };
            if over {
                return true;
            }
        }
    }
    false
}

/// Биномиальная калибровка нижнего порога `u_0` для `r_(k)` через 25 итераций бисекции.
pub fn binomial_u0(n: usize, k: usize, total: u32) -> f64 {
    if n == 0 || k == 0 || k > n {
        return 0.15;
    }
    let total_eff = if total == 0 { 100.0 } else { (total as f64).max(10.0) };
    let q_rank = (2.5 / total_eff).clamp(0.0005, 0.25);
    let comb = |n: usize, j: usize| -> f64 {
        let mut r = 1.0f64;
        for i in 0..j {
            r = r * (n - i) as f64 / (i + 1) as f64;
        }
        r
    };
    // P(r_(k) <= u) = sum_{j=0}^{k-1} C(n, j) * (1 - u)^j * u^(n - j)
    let cdf = |u: f64| -> f64 {
        let mut s = 0.0f64;
        for j in 0..k {
            s += comb(n, j) * (1.0 - u).powi(j as i32) * u.powi((n - j) as i32);
        }
        s
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..25 {
        let mid = 0.5 * (lo + hi);
        if cdf(mid) < q_rank {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (0.5 * (lo + hi)).clamp(0.002, 0.30)
}

fn mid_eff_for(low: f64, high: f64, has_mid: bool, mid: f64) -> f64 {
    if has_mid {
        mid.clamp(low, high)
    } else if high > low * 5.0 {
        low.powf(0.65) * high.powf(0.35)
    } else {
        (low * high).sqrt()
    }
}

/// Монотонный кусочно-лог-линейный интерполятор по `(u_0 -> low, 0.50 -> mid_eff, 0.75 -> high)`.
pub fn interp_unique_price(u_k: f64, u_0: f64, low: f64, mid_eff: f64, high: f64) -> f64 {
    if high <= low || u_k <= u_0 {
        return low;
    }
    if u_k >= 0.75 {
        return high;
    }
    let (l_lo, l_md, l_hi) = (low.max(0.01).ln(), mid_eff.clamp(low, high).max(0.01).ln(), high.max(0.01).ln());
    let log_v = if u_k <= 0.50 {
        let t = ((u_k - u_0) / (0.50 - u_0).max(1e-6)).clamp(0.0, 1.0);
        l_lo + (l_md - l_lo) * t
    } else {
        let t = ((u_k - 0.50) / 0.25).clamp(0.0, 1.0);
        l_md + (l_hi - l_md) * t
    };
    log_v.exp().clamp(low, high)
}

/// Санация фиктивного потолка `1 div` (стена dump-вкладок) строго в координатах снапшота `snap_div`.
/// Возвращает `(eff_high_snap, ceiling_cut)`.
pub fn effective_ceiling(q: &Quote, snap_div: f64) -> (f64, bool) {
    let lo_base = q.low.max(0.0) as f64;
    let hi_base = q.high.max(q.low).max(0.0) as f64;
    let Some(v) = q.v2.as_ref() else {
        return (hi_base, false);
    };
    if snap_div <= 0.0 || lo_base <= 0.0 {
        return (hi_base, false);
    }
    let has_mid = v.has_mid && v.mid > 0.0;
    let mid_base = if has_mid { (v.mid as f64).clamp(lo_base, hi_base) } else { 0.0 };
    // Жёсткий abort guard: реальные ролловые уники с дорогим mid (Surrender, Covenant, Acuity, Spinehail, Alkem Eira)
    if has_mid && mid_base > 0.15 * snap_div {
        return (hi_base, false);
    }
    // Путь 1: сервер уже срезал стену 1 div до mid.max(low) с флагами high_stale + high_noisy + has_mid
    if v.high_stale
        && v.high_noisy
        && has_mid
        && lo_base <= 0.05 * snap_div
        && mid_base <= 0.08 * snap_div
        && hi_base <= 0.08 * snap_div * 1.05
        && hi_base <= mid_base.max(lo_base) * 1.05
    {
        return (hi_base, true);
    }
    // Путь 2: сырой необработанный 1 div потолок (Era-1 до перескана или !has_mid && high_stale)
    let in_1div = hi_base >= 0.95 * snap_div && hi_base <= 1.05 * snap_div;
    if in_1div && lo_base <= 0.05 * snap_div && ((has_mid && mid_base <= 0.08 * snap_div) || (!has_mid && v.high_stale)) {
        let eff = if has_mid { mid_base.max(lo_base) } else { lo_base };
        return (eff, true);
    }
    (hi_base, false)
}

#[derive(Clone, Debug, PartialEq)]
pub struct UniqueEstimate {
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    /// Нижняя и верхняя граница всего рынка (для строки 4).
    pub market_low: f32,
    pub market_high: f32,
    /// Верхняя граница рынка была срезана из-за залежавшейся стены `1 div` (рисовать `+` у потолка).
    pub market_ceiling_cut: bool,
    /// Когда `is_range == true` и верхняя граница диапазона срезана: рисовать `+` у `high`.
    pub disp_hi_plus: bool,
    /// Префикс главной цены: "≈ ", "≥ ", "≤ ", или "" (когда показываем диапазон `low – high`).
    pub prefix: &'static str,
    /// Когда true — главная строка показывает диапазон `low – high`.
    pub is_range: bool,
    /// 1 — низкая (золотая кнопка), 2 — средняя, 3 — высокая.
    pub trust: u8,
    pub when: u64,
    pub divine: f32,
    pub aged: bool,
    pub roll_pct: Option<u8>,
    pub roll_max_pct: Option<u8>,
    pub has_spike: bool,
    pub trend_pct: Option<i16>,
    pub total: u32,
    /// До 2 коротких чипов причин (например, `Осквернено ×2`, `+1 гнездо`, `Мало лотов (3)`).
    pub chips: Vec<String>,
}

/// Мгновенная примерная оценка уникального предмета (Итерация 6.1).
/// Возвращает `None` при `varied`, случайных свойствах, отсутствии в кэше, `low == 0` или возрасте > 7 дн.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileRow {
    pub league: String,
    pub name: String,
    pub updated_at: u64,
    pub snap_div: f32,
    pub q25_ex: f32,
    pub q50_ex: f32,
    pub q75_ex: f32,
    pub q90_ex: f32,
    pub cor_low_ex: f32,
    pub sock_low_ex: f32,
    pub subnets_min: u32,
    pub weights: Vec<(String, f32)>,
    pub flags: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profiles {
    pub league: String,
    pub built_at: u64,
    pub snap_div: f32,
    pub rows: Vec<ProfileRow>,
}

impl Profiles {
    pub fn load(text: &str) -> Profiles {
        let mut lines = text.lines();
        if lines.next() != Some(MAGIC_PROFILES) {
            return Profiles::default();
        }
        let mut out = Profiles::default();
        let pf = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0);
        for line in lines {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.first() == Some(&"M") && cols.len() >= 4 {
                out.league = cols[1].to_string();
                out.built_at = cols[2].parse().unwrap_or(0);
                out.snap_div = pf(cols[3]);
            } else if cols.first() == Some(&"U") && cols.len() >= 13 {
                let mut weights: Vec<(String, f32)> = Vec::new();
                if !cols[11].is_empty() {
                    for pair in cols[11].split(',') {
                        if let Some((sid, w_s)) = pair.split_once('=') {
                            let w = pf(w_s);
                            if !sid.is_empty() && w > 0.0 && w <= 1.01 {
                                weights.push((sid.to_string(), w));
                            }
                        }
                    }
                    weights.sort_by(|a, b| b.1.total_cmp(&a.1));
                }
                out.rows.push(ProfileRow {
                    league: cols[1].to_string(),
                    name: cols[2].to_string(),
                    updated_at: cols[3].parse().unwrap_or(0),
                    snap_div: out.snap_div,
                    q25_ex: pf(cols[4]),
                    q50_ex: pf(cols[5]),
                    q75_ex: pf(cols[6]),
                    q90_ex: pf(cols[7]),
                    cor_low_ex: pf(cols[8]),
                    sock_low_ex: pf(cols[9]),
                    subnets_min: cols[10].parse().unwrap_or(0),
                    weights,
                    flags: cols[12].parse().unwrap_or(0),
                });
            }
        }
        out
    }

    pub fn save(&self) -> String {
        let mut s = format!("{MAGIC_PROFILES}\nM\t{}\t{}\t{:.3}\n", self.league, self.built_at, self.snap_div);
        for r in &self.rows {
            let w_csv = r.weights.iter().map(|(k, w)| format!("{k}={w:.2}")).collect::<Vec<_>>().join(",");
            s.push_str(&format!(
                "U\t{}\t{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{}\t{}\t{}\n",
                r.league, r.name, r.updated_at, r.q25_ex, r.q50_ex, r.q75_ex, r.q90_ex, r.cor_low_ex, r.sock_low_ex, r.subnets_min, w_csv, r.flags
            ));
        }
        s
    }

    pub fn get(&self, league: &str, name: &str, now: u64) -> Option<&ProfileRow> {
        self.rows
            .iter()
            .find(|r| r.league == league && r.name == name && r.updated_at > 0 && now.saturating_sub(r.updated_at) <= PROFILE_EXPIRE)
    }
}

/// Интерполяция квантильной кривой строго по оси `u_k` (`0 -> q25 -> q50 -> q75 -> q90`).
fn interp_profile_uk(u_k: f64, pts: &[(f64, f64)]) -> Option<f64> {
    if pts.len() < 2 {
        return None;
    }
    let u = u_k.clamp(0.0, 1.0);
    if u <= pts[0].0 {
        return Some(pts[0].1);
    }
    for w in pts.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if u <= x1 {
            let t = if x1 > x0 { (u - x0) / (x1 - x0) } else { 0.0 };
            return Some(y0 + (y1 - y0) * t);
        }
    }
    Some(pts[pts.len() - 1].1)
}

pub fn estimate_unique(pack: &Pack, quotes: &Quotes, league: &str, plan: &Plan, it: &Item, live_divine: f32, now: u64) -> Option<UniqueEstimate> {
    estimate_unique_with_profiles(pack, quotes, None, league, plan, it, live_divine, now)
}

pub fn estimate_unique_with_profiles(
    pack: &Pack,
    quotes: &Quotes,
    profiles: Option<&Profiles>,
    league: &str,
    plan: &Plan,
    it: &Item,
    live_divine: f32,
    now: u64,
) -> Option<UniqueEstimate> {
    if it.rarity != Rarity::Unique || it.unrevealed > 0 {
        return None;
    }
    let name = it.unique_en.as_deref()?;
    if matches!(name, "Grand Spectrum" | "Megalomaniac") {
        return None;
    }
    let q = quotes.get(league, name, now)?;
    if q.low <= 0.0 || q.varied {
        return None;
    }
    if plan.rows.iter().any(|r| r.random && (r.kind != Kind::Enchant || it.category == "Jewel")) {
        return None;
    }
    let v2 = q.v2.as_ref();
    let ru = it.russian;
    let snap_div = v2.map_or(0.0, |v| v.snap_div as f64);
    let live_div = live_divine as f64;
    let (_r, div_drift, scale_ok) = if snap_div > 0.0 && live_div > 0.0 {
        let ratio = live_div / snap_div;
        (ratio, (ratio - 1.0).abs(), ratio > 0.15)
    } else {
        (1.0, 0.0, false)
    };
    let div_display = if !scale_ok && snap_div > 0.0 {
        snap_div as f32
    } else if live_divine > 0.0 {
        live_divine
    } else if snap_div > 0.0 {
        snap_div as f32
    } else {
        0.0
    };
    let div_ref = if scale_ok && live_div > 0.0 { live_div } else if snap_div > 0.0 { snap_div } else if live_div > 0.0 { live_div } else { 300.0 };
    let exp_thresh = (0.10 * div_ref).max(30.0);
    let cheap_thresh = (0.05 * div_ref).max(15.0);
    let scale = |x: f64| -> f64 {
        if scale_ok { crate::maps::div_ramp(x, snap_div, live_div) } else { x }
    };

    let low_snap = q.low as f64;
    let raw_high_snap = (q.high.max(q.low)) as f64;
    let (high_snap, ceiling_cut) = effective_ceiling(q, snap_div);
    let has_mid = v2.is_some_and(|v| v.has_mid && v.mid > 0.0);
    let mid_snap = if has_mid { (v2.unwrap().mid as f64).clamp(low_snap, high_snap) } else { 0.0 };

    let low = scale(low_snap);
    let raw_high = scale(raw_high_snap);
    let high = scale(high_snap);
    if it.unidentified && (ceiling_cut || crate::unid::is_lottery_name(name, &it.category) || raw_high > low * 1.3 || raw_high >= exp_thresh) {
        return None;
    }
    let mid_live = if has_mid { scale(mid_snap).clamp(low, high) } else { 0.0 };
    let mid_eff = mid_eff_for(low, high, has_mid, mid_live);
    let mid_snap_eff = mid_eff_for(low_snap, high_snap, has_mid, mid_snap);

    let (lo_base, mid_base, hi_base, div_base) = if snap_div > 0.0 {
        (low_snap, mid_snap, high_snap, snap_div)
    } else {
        (low, mid_live, high, div_ref)
    };
    let div_cliff = div_base > 0.0 && lo_base <= 0.02 * div_base.max(250.0) && hi_base >= 0.90 * div_base && hi_base >= lo_base * 20.0;

    let vaal_only = v2.is_some_and(|v| v.vaal_only);
    let has_random_mod = v2.is_some_and(|v| v.has_random_mod);
    let high_missing = v2.is_some_and(|v| v.high_missing);
    let high_noisy = v2.is_some_and(|v| v.high_noisy);
    let high_stale = v2.is_some_and(|v| v.high_stale);
    let clean = v2.is_some_and(|v| v.clean);
    let total = v2.map_or(0, |v| v.total);
    let trend_pct = v2.and_then(|v| v.trend_pct).filter(|p| p.abs() >= 10 && total >= 15);
    let exp_sock = expected_sockets(it, v2.map(|v| v.usual_sockets));
    let extra_sockets = exp_sock.is_some_and(|s| it.sockets > s);
    let vaal_enchant = is_vaal_enchant(pack, it);
    let over_rolled = is_over_rolled(pack, it);
    let high_quality = it.quality > 20.5;
    let high_skill = it.skill_level >= 19 || (it.skill_level == 18 && high > low * 1.3 && high >= exp_thresh);
    let danger_spec = extra_sockets
        || vaal_enchant
        || it.double_corrupted
        || over_rolled
        || it.sanctified
        || it.mirrored
        || it.exceptional
        || high_quality
        || high_skill
        || has_random_mod
        || high_missing;
    let plain_corrupted = it.corrupted
        && it.detailed
        && !it.double_corrupted
        && !extra_sockets
        && !vaal_enchant
        && !over_rolled
        && !high_quality
        && !high_skill
        && !it.sanctified
        && !it.mirrored
        && !it.exceptional;

    let mut raw_chips: Vec<(u8, String)> = Vec::new();
    let mut push_chip = |prio: u8, a: &str, b: &str| {
        let s = if ru { a } else { b }.to_string();
        if !raw_chips.iter().any(|(_, t)| *t == s) {
            raw_chips.push((prio, s));
        }
    };
    if ceiling_cut {
        push_chip(59, "Стена 1 div", "1 div wall");
    } else if high_stale {
        push_chip(59, "Залежались", "Stale lots");
    } else if high_noisy {
        push_chip(57, "Верх шумит", "Noisy high");
    }
    if it.unidentified {
        push_chip(80, "Неопознано", "Unidentified");
    }
    if it.double_corrupted {
        push_chip(78, "Осквернено ×2", "Double corrupt");
    }
    if extra_sockets {
        push_chip(76, "+1 гнездо", "+1 socket");
    }
    if vaal_enchant {
        push_chip(74, "Ваал-чары", "Vaal enchant");
    }
    if over_rolled {
        push_chip(72, "Сверхролл", "Over-rolled");
    }
    if it.exceptional {
        push_chip(70, "Образцовая база", "Exceptional");
    }
    if it.sanctified {
        push_chip(68, "Освящено", "Sanctified");
    }
    if it.mirrored {
        push_chip(66, "Зеркало", "Mirrored");
    }
    if high_quality {
        push_chip(64, "Качество >20%", "Quality >20%");
    }
    if high_skill {
        push_chip(62, "Высок. умение", "High skill");
    }
    if high_missing {
        push_chip(60, "Топ-роллов мало", "Few top rolls");
    }
    if has_random_mod {
        push_chip(58, "Случайный мод", "Random mod");
    }

    // Профиль роллов (только при Ctrl+Alt+C и опознанном предмете; включает роллимые Implicit и Sect::Total без дублей merged)
    let mut affix_lucks: Vec<f32> = if it.detailed && !it.unidentified {
        plan.rows
            .iter()
            .filter(|r| r.own && !r.fixed && !r.random && (r.kind.is_affix() || r.kind == Kind::Implicit) && !r.merged && r.roll.is_some())
            .filter_map(|r| r.luck())
            .collect()
    } else {
        vec![]
    };
    affix_lucks.sort_by(|a, b| b.total_cmp(a));
    let profile = if affix_lucks.is_empty() {
        None
    } else {
        let n = affix_lucks.len();
        let v2_want = v2.map_or(0, |v| v.want) as usize;
        let k = if v2_want > 0 { v2_want.clamp(1, n) } else { (n * 3 + 3) / 4 };
        let u_k = affix_lucks[k - 1] as f64;
        let u_max = affix_lucks[0] as f64;
        let has_spike = n >= 2 && u_max >= 0.75 && u_k < 0.55;
        let u_0 = binomial_u0(n, k, total);
        let p_uk = interp_unique_price(u_k, u_0, low, mid_eff, high);
        let p_uk_snap = interp_unique_price(u_k, u_0, low_snap, mid_snap_eff, high_snap);
        let roll_pct = (u_k.clamp(0.0, 1.0) * 100.0).round() as u8;
        let roll_max_pct = (u_max.clamp(0.0, 1.0) * 100.0).round() as u8;
        Some((u_k, has_spike, p_uk, p_uk_snap, roll_pct, roll_max_pct))
    };

    let (ex, disp_lo, disp_hi, prefix, is_range, disp_hi_plus, mut trust, est_snap, roll_pct_out, roll_max_out, spike_out): (
        f64,
        f64,
        f64,
        &'static str,
        bool,
        bool,
        u8,
        f64,
        Option<u8>,
        Option<u8>,
        bool,
    );

    let prof = profiles.and_then(|ps| ps.get(league, name, now));
    let prof_scale = |val_ex: f32| -> f64 {
        let v = val_ex as f64;
        if !(v.is_finite() && v > 0.0) {
            return 0.0;
        }
        let pd = prof.map_or(0.0, |p| p.snap_div as f64);
        if pd > 0.0 && live_div > 0.0 && (live_div / pd) > 0.15 {
            crate::maps::div_ramp(v, pd, live_div)
        } else {
            v
        }
    };
    let clean_base_state = it.detailed
        && !it.unidentified
        && !it.double_corrupted
        && !it.sanctified
        && !it.mirrored
        && !it.exceptional
        && !over_rolled
        && !high_quality
        && !high_skill
        && !vaal_enchant;
    let prof_cor_ok = clean_base_state && it.corrupted && exp_sock.is_some_and(|u| it.sockets <= u);
    let prof_sock_ok = clean_base_state && it.corrupted && exp_sock.is_some_and(|u| it.sockets == u + 1);
    let prof_cor_ex = if prof_cor_ok { prof.map_or(0.0, |p| prof_scale(p.cor_low_ex)) } else { 0.0 };
    let prof_sock_ex = if prof_sock_ok { prof.map_or(0.0, |p| prof_scale(p.sock_low_ex)) } else { 0.0 };

    // Ветка 1a: подтверждённый пол простого осквернения или ваал `+1` гнезда из `P2UPROF1`
    if prof_cor_ex > 0.0 && !vaal_only {
        push_chip(55, "Осквернено", "Corrupted");
        push_chip(48, "По профилю", "From profile");
        ex = prof_cor_ex;
        disp_lo = prof_cor_ex;
        disp_hi = high.max(prof_cor_ex);
        prefix = "≈ ";
        is_range = false;
        disp_hi_plus = false;
        trust = 2;
        est_snap = prof_cor_ex;
        roll_pct_out = None;
        roll_max_out = None;
        spike_out = false;
    } else if prof_sock_ex > 0.0 && !vaal_only {
        push_chip(76, "+1 гнездо", "+1 socket");
        push_chip(48, "По профилю", "From profile");
        let roll_est = profile.map_or(low, |pr| pr.2);
        let p_best = roll_est.max(prof_sock_ex);
        ex = p_best;
        disp_lo = p_best;
        disp_hi = high.max(p_best);
        prefix = "≈ ";
        is_range = false;
        disp_hi_plus = false;
        trust = 2;
        est_snap = p_best;
        roll_pct_out = profile.map(|pr| pr.4);
        roll_max_out = profile.map(|pr| pr.5);
        spike_out = false;
    // Ветка 1: опасное спец-состояние или рискованное осквернение
    } else if danger_spec || (it.corrupted && !vaal_only && (!plain_corrupted || high > low * 1.3 || high >= exp_thresh)) {
        if it.corrupted && !it.detailed && !vaal_only && !danger_spec {
            if it.unidentified {
                push_chip(55, "Осквернено", "Corrupted");
            } else {
                push_chip(55, "Осквернено (Ctrl+Alt+C)", "Corrupted (Ctrl+Alt+C)");
            }
        }
        let use_profile = (over_rolled || high_quality) && profile.is_some() && !(high_noisy && !high_stale) && !div_cliff;
        let (base_p, base_snap) = if use_profile {
            let pr = profile.unwrap();
            (pr.2, pr.3)
        } else {
            (low, low_snap)
        };
        ex = base_p;
        disp_lo = base_p;
        disp_hi = high.max(base_p);
        prefix = "≈ ";
        is_range = false;
        disp_hi_plus = false;
        trust = 1;
        est_snap = base_snap;
        roll_pct_out = None;
        roll_max_out = None;
        spike_out = false;
    } else if plain_corrupted && !vaal_only && !ceiling_cut && high <= low * 1.3 && high < exp_thresh {
        // Ветка 2: дешёвый плоский предмет с простым осквернением
        push_chip(55, "Осквернено", "Corrupted");
        ex = low;
        disp_lo = low;
        disp_hi = low;
        prefix = "≤ ";
        is_range = false;
        disp_hi_plus = false;
        trust = 2;
        est_snap = low_snap;
        roll_pct_out = None;
        roll_max_out = None;
        spike_out = false;
    } else if high <= low * 1.3 && (!it.unidentified || high < exp_thresh) && (!vaal_only || it.detailed || high < exp_thresh) {
        // Ветка 3: плоский уник (или срез стены 1 div до пола)
        if ceiling_cut && it.corrupted {
            push_chip(55, "Осквернено", "Corrupted");
        }
        ex = low;
        disp_lo = low;
        disp_hi = high;
        prefix = "≈ ";
        is_range = false;
        disp_hi_plus = false;
        trust = if ceiling_cut {
            1
        } else if !vaal_only && !it.unidentified && it.detailed && clean && total >= 10 {
            3
        } else {
            2
        };
        est_snap = low_snap;
        roll_pct_out = None;
        roll_max_out = None;
        spike_out = false;
    // Ветка 4: широкий/дорогой, но без профиля роллов
    } else if it.unidentified || !it.detailed || profile.is_none() {
        if it.unidentified {
            ex = low;
            disp_lo = low;
            disp_hi = high;
            prefix = "≈ ";
            is_range = false;
            disp_hi_plus = false;
        } else {
            if !it.detailed {
                push_chip(50, "Ctrl+Alt+C для роллов", "Ctrl+Alt+C for rolls");
            }
            ex = low;
            disp_lo = low;
            disp_hi = high;
            prefix = "";
            is_range = true;
            disp_hi_plus = false;
        }
        trust = 1;
        est_snap = high_snap;
        roll_pct_out = None;
        roll_max_out = None;
        spike_out = false;
    } else {
        // Ветка 5: роллозависимый уник с профилем роллов (и приоритетом кривой `P2UPROF1` по оси `u_k`)
        let (u_k, has_spike, mut p_uk, p_uk_snap, roll_pct, roll_max_pct) = profile.unwrap();
        let mut used_profile_curve = false;
        if let Some(pr) = prof {
            let mut pts: Vec<(f64, f64)> = vec![(0.0, low)];
            let cap_ceil = |v: f64| if ceiling_cut { v.min(high) } else { v };
            let mut prev_y = low;
            for (x_q, raw_y) in [(0.25, pr.q25_ex), (0.50, pr.q50_ex), (0.75, pr.q75_ex), (0.90, pr.q90_ex)] {
                let sy = prof_scale(raw_y);
                if sy > 0.0 {
                    let cy = cap_ceil(sy).max(prev_y);
                    pts.push((x_q, cy));
                    prev_y = cy;
                }
            }
            if pts.len() >= 2 {
                if let Some(v) = interp_profile_uk(u_k, &pts) {
                    p_uk = v;
                    used_profile_curve = true;
                }
            }
        }
        if used_profile_curve {
            push_chip(45, "По профилю", "From profile");
        }
        roll_pct_out = Some(roll_pct);
        roll_max_out = Some(roll_max_pct);
        spike_out = has_spike;
        if div_cliff && u_k < 0.50 && has_mid && mid_base >= 0.90 * div_base {
            // Экстремальный перекос (например, Sands of Silk / Alkem Eira): показываем честную вилку low – mid
            push_chip(90, "Сильный разброс", "Wide spread");
            ex = low;
            disp_lo = low;
            disp_hi = mid_live;
            prefix = "";
            is_range = true;
            disp_hi_plus = false;
            trust = 1;
            est_snap = low_snap;
        } else {
            est_snap = p_uk_snap;
            if div_cliff && u_k > 0.35 {
                push_chip(90, "Сильный разброс", "Wide spread");
            }
            if has_spike {
                // 5a
                ex = p_uk;
                disp_lo = p_uk;
                disp_hi = high;
                prefix = "";
                is_range = true;
                disp_hi_plus = false;
                trust = if ceiling_cut || high >= exp_thresh || high > low * 2.5 || vaal_only { 1 } else { 2 };
            } else if u_k >= 0.85 {
                // 5b (при наличии профиля `P2UPROF1` используем точку `q90` по кривой `u_k`)
                let top_p = if used_profile_curve { p_uk } else { high };
                ex = top_p;
                disp_lo = top_p;
                disp_hi = top_p;
                is_range = false;
                disp_hi_plus = false;
                prefix = "≈ ";
                trust = if ceiling_cut || high >= exp_thresh || high > low * 2.5 || vaal_only { 1 } else { 2 };
            } else if u_k >= 0.65 {
                // 5c (плавное снижение доверия на верхнем сегменте, без скачка 0.749 -> 0.750)
                ex = p_uk;
                disp_lo = p_uk;
                disp_hi = high;
                prefix = "≈ ";
                is_range = false;
                disp_hi_plus = false;
                trust = if ceiling_cut || high >= exp_thresh || vaal_only { 1 } else if has_mid && total >= 15 { 2 } else { 1 };
            } else if u_k > 0.35 {
                // 5d (плавный переход 3 -> 2 -> 1)
                ex = p_uk;
                disp_lo = low;
                disp_hi = high;
                prefix = "≈ ";
                is_range = false;
                disp_hi_plus = false;
                trust = if !ceiling_cut && (has_mid || high <= low * 3.0) && total >= 15 && !vaal_only { 2 } else { 1 };
            } else {
                // 5e
                ex = p_uk;
                disp_lo = low;
                disp_hi = high;
                prefix = "≈ ";
                is_range = false;
                disp_hi_plus = false;
                let good_curve = !ceiling_cut && total >= 15 && (has_mid || high <= low * 3.0) && !vaal_only;
                trust = if good_curve && low < cheap_thresh && mid_eff < exp_thresh && clean {
                    3
                } else if good_curve {
                    2
                } else {
                    1
                };
            }
        }
    }

    // Пост-коррекции надёжности
    if ceiling_cut || high_stale || high_noisy || high > low * 10.0 {
        trust = 1;
    }
    if div_cliff && profile.is_some_and(|pr| pr.0 > 0.35) {
        trust = 1;
    }
    let age = now.saturating_sub(q.when);
    let high_tier_thresh = (0.35 * div_ref).max(100.0);
    let (mid_age, old_age) = if high >= high_tier_thresh {
        (36 * HOUR, 60 * HOUR)
    } else if high >= 10.0 {
        (84 * HOUR, 108 * HOUR)
    } else {
        (108 * HOUR, 132 * HOUR)
    };
    let mut aged = false;
    if age >= old_age {
        aged = true;
        trust = 1;
    } else if age >= mid_age {
        trust = trust.min(2);
    }

    if total > 0 && total < 5 {
        trust = 1;
        push_chip(85, &format!("Мало лотов ({total})"), &format!("Few lots ({total})"));
    }
    if prof.is_some_and(|p| p.subnets_min < 3) {
        trust = trust.min(2);
    }
    if !clean {
        trust = if high > low * 3.0 || high >= exp_thresh { 1 } else { trust.min(2) };
    }
    if snap_div > 0.0 && live_div > 0.0 {
        if !scale_ok {
            trust = 1;
        } else {
            let alpha = ((est_snap.max(1e-9) / (0.25 * snap_div)).ln() / 8.0_f64.ln()).clamp(0.0, 1.0);
            if alpha > 0.10 {
                if div_drift > 0.35 {
                    trust = 1;
                } else if div_drift > 0.20 {
                    trust = trust.min(2);
                }
            }
        }
    }
    raw_chips.sort_by(|a, b| b.0.cmp(&a.0));
    let chips: Vec<String> = raw_chips.into_iter().take(2).map(|(_, s)| s).collect();
    Some(UniqueEstimate {
        ex: ex as f32,
        low: disp_lo as f32,
        high: disp_hi as f32,
        market_low: low as f32,
        market_high: high as f32,
        market_ceiling_cut: ceiling_cut,
        disp_hi_plus,
        prefix,
        is_range,
        trust,
        when: q.when,
        divine: div_display,
        aged,
        roll_pct: roll_pct_out,
        roll_max_pct: roll_max_out,
        has_spike: spike_out,
        trend_pct,
        total,
        chips,
    })
}

/// Цена, которую игрок увидел, проверив уникальную вещь.
#[derive(Clone, Debug, PartialEq)]
pub struct Sight {
    pub name: String,
    pub price: f32,
    /// Искали по числам: это цена хорошего экземпляра, а не обычного.
    pub rolled: bool,
    /// Чистый точный поиск без спец-состояний — можно учитывать в кворуме сервера.
    pub clean: bool,
}

/// Что рассказать сайту об этом поиске. None — цена ничего не говорит о вещи вообще.
pub fn sight(plan: &Plan, it: &Item, shop: &Shop, found: &Found, usual_sockets: Option<u8>) -> Option<Sight> {
    if it.unidentified || it.unrevealed > 0 {
        return None;
    }
    let name = it.unique_en.clone()?;
    if name == "Grand Spectrum" {
        return None;
    }
    if shop.status != Shop::default().status {
        return None;
    }
    let q = plan.query(it, shop, found.relaxed);
    let filters_obj = q["query"]["filters"].as_object()?;
    let has_corrupted_false = filters_obj
        .get("misc_filters")
        .and_then(|g| g["filters"].as_object())
        .and_then(|f| f.get("corrupted"))
        .is_some_and(|v| v["option"] == "false");
    let plain_filters = has_corrupted_false
        && filters_obj.iter().all(|(g, f)| {
            f["filters"].as_object().is_some_and(|f| f.iter().all(|(k, v)| g == "misc_filters" && k == "corrupted" && v["option"] == "false"))
        });
    let mut rolled = q["query"]["stats"].as_array()?.iter().any(|g| g["filters"].as_array().is_some_and(|f| !f.is_empty()));
    if rolled {
        let on: Vec<_> = plan.rows.iter().filter(|r| r.on && !r.fixed && r.kind != Kind::Skill && matches!(r.target, Target::Stat(_))).collect();
        if on.iter().any(|r| r.random || !r.own || r.luck().is_none()) {
            return None;
        }
        // Кворум считаем по ВСЕМ неслитым роллимым собственным аффиксам/имплиситам предмета (включая Sect::Total).
        let luck: Vec<f32> = plan
            .rows
            .iter()
            .filter(|r| r.own && !r.fixed && !r.random && (r.kind.is_affix() || r.kind == Kind::Implicit) && !r.merged && r.roll.is_some())
            .filter_map(|r| r.luck())
            .collect();
        if luck.is_empty() {
            return None;
        }
        let good = luck.iter().filter(|l| **l >= LUCKY).count();
        if luck.iter().all(|l| *l <= 1.0 - LUCKY) && !plan.chosen {
            rolled = false;
        } else if good * 4 < luck.len() * 3 {
            return None;
        }
    }
    let honest: Vec<_> = found
        .list
        .iter()
        .filter(|l| {
            !l.item.mirrored
                && !l.item.twice_corrupted
                && !l.item.sanctified
                && matches!(l.currency.as_str(), "exalted" | "divine")
        })
        .cloned()
        .collect();
    if !plain_filters || (rolled && found.relaxed > 0) || honest.len() < if rolled { 3 } else { 2 } {
        return None;
    }
    let price = estimate(&honest[..honest.len().min(10)], found.total, 0)?.ex;
    let exp_s = expected_sockets(it, usual_sockets.map(|s| s as i8));
    let extra_sockets = exp_s.is_some_and(|s| it.sockets > s);
    let has_skill_filter = plan.rows.iter().any(|r| r.on && r.kind == Kind::Skill);
    let has_enchant = it.corrupted && it.lines.iter().any(|l| l.kind == Kind::Enchant);
    let clean = !it.corrupted
        && !it.double_corrupted
        && !it.sanctified
        && !it.mirrored
        && !it.unidentified
        && !it.exceptional
        && it.quality <= 20.5
        && !extra_sockets
        && !has_enchant
        && it.skill_level < 18
        && !has_skill_filter;
    Some(Sight { name, price, rolled, clean })
}

/// Письмо сайту: что игрок увидел и о чём сайт ещё не знает.
pub fn letter(league: &str, seen: &[Sight], want: &[String]) -> String {
    let seen: Vec<_> = seen.iter().map(|s| json!({"name": s.name, "price": s.price, "rolled": s.rolled, "clean": s.clean})).collect();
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
pub fn found(name: &str, list: &[crate::price::Listing], total: u64) -> Option<(Sight, bool)> {
    let price = match estimate(&list[..list.len().min(10)], total, 0) {
        Some(e) => e.ex,
        None if total == 0 => 0.0,
        None => return None,
    };
    Some((Sight { name: name.into(), price, rolled: false, clean: false }, price > 0.0 && list.len() >= 2))
}

/// Одна вещь, на которую похож значок.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Guess {
    pub name: String,
    pub price: Option<(f32, f32)>,
    pub varied: bool,
    pub draft: bool,
    pub unsold: bool,
    pub thin: bool,
    pub noisy: bool,
    /// Потолок `1 div` срезан из-за залежавшейся стены (рисовать `+`, без `от`).
    pub ceiling_cut: bool,
    /// Верхние лоты залежались (`high_stale`).
    pub stale: bool,
    pub days: u64,
}

/// Строка списка наград.
#[derive(Clone, Debug, PartialEq)]
pub struct Reward {
    pub place: String,
    pub at: (usize, usize, usize, usize),
    pub guesses: Vec<Guess>,
    pub each: bool,
}

impl Reward {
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
            let mut r = Reward { place: s.place(), at: (s.col, s.row, s.w, s.h), guesses: vec![], each: false };
            for n in &s.names {
                let unique = pack.item(Ns::Unique, n);
                let name = unique.or_else(|| pack.item(Ns::Item, n)).map_or(n.as_str(), |e| e.ru).to_string();
                let guess = if unique.is_some() {
                    match quotes.get(league, n, now) {
                        Some(q) => {
                            let v2 = q.v2.as_ref();
                            let market_ok = market.league == league && market.divine > 0.0;
                            let scale = |x: f32| -> f32 {
                                if let Some(v) = v2 {
                                    if v.snap_div > 0.0 && market_ok && (market.divine / v.snap_div) > 0.15 {
                                        return crate::maps::div_ramp(x as f64, v.snap_div as f64, market.divine as f64) as f32;
                                    }
                                }
                                x
                            };
                            let snap_div = v2.map_or(0.0, |v| v.snap_div as f64);
                            let (eff_high_snap, ceiling_cut) = effective_ceiling(q, snap_div);
                            let low = if q.low > 0.0 { scale(q.low) } else { 0.0 };
                            let high = if q.low > 0.0 { scale(eff_high_snap as f32) } else { 0.0 };
                            let age = now.saturating_sub(q.when);
                            let old_age = if let Some(v) = v2 {
                                let div_ref = if market_ok { market.divine } else if v.snap_div > 0.0 { v.snap_div } else { 300.0 };
                                let high_tier = (0.35 * div_ref).max(100.0);
                                if high >= high_tier {
                                    60 * HOUR
                                } else if high >= 10.0 {
                                    108 * HOUR
                                } else {
                                    132 * HOUR
                                }
                            } else {
                                OLD
                            };
                            let stale = v2.is_some_and(|v| v.high_stale);
                            Guess {
                                name,
                                price: (q.low > 0.0).then_some((low, high)),
                                varied: q.varied,
                                draft: q.draft && q.low > 0.0,
                                unsold: q.low <= 0.0,
                                thin: v2.is_some_and(|v| v.total > 0 && v.total < 5),
                                noisy: !ceiling_cut && !stale && v2.is_some_and(|v| v.high_noisy || v.has_random_mod || v.high_missing),
                                ceiling_cut,
                                stale,
                                days: if age >= old_age { (age / 86400).max(1) } else { 0 },
                            }
                        }
                        None => Guess { name, ..Default::default() },
                    }
                } else {
                    r.each |= !n.starts_with("Omen of");
                    Guess { name, price: market.get(n).map(|p| (p, p)), thin: market.thin(n), ..Default::default() }
                };
                r.guesses.push(guess);
            }
            r
        })
        .collect();
    out.sort_by(|a, b| b.worth().total_cmp(&a.worth()));
    out
}
