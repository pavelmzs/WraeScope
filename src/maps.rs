//! Мгновенная примерная оценка путевых камней (карт) по данным сайта `/api/maps` (`P2MAP1`).
//!
//! Чистый модуль без Win32 и сети: разбор/сохранение `maps.cache`, строго монотонная
//! 21-параметровая оценка + однотировые Парето-границы и тир-локальная калибровка надёжности,
//! а также строгий гвард `sight()` для отправки чистых наблюдений в `POST /api/maps`.
//! Формат и математика совпадают с `map_market.py` сайта до `1e-4`.

use crate::eval::{Plan, Preset, Shop};
use crate::lot::Part;
use crate::parse::{Item, Kind, Rarity};
use crate::price::{estimate, Market, BASIS};
use crate::trade::Found;
use serde_json::json;
use std::fmt::Write;

const MAGIC: &str = "P2MAP1";
/// Старше 36 часов якоря не используются — оверлей откатывается на живой поиск.
pub const EXPIRE: u64 = 36 * 3600;
const HOUR: u64 = 3600;
const FEW: u32 = 5;

const STAT_KEYS: [&str; 5] = [
    "map_iir",
    "map_packsize",
    "map_rare_monsters",
    "map_magic_monsters",
    "map_bonus",
];
const PAIRS: [(usize, usize); 7] = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3), (0, 4)];
const HINGE_COUNTS: [usize; 5] = [3, 2, 2, 2, 2];
const Q_STEPS: [f32; 5] = [10.0, 5.0, 5.0, 5.0, 25.0];
const DEFAULT_KNOTS: [[f32; 3]; 5] = [
    [40.0, 80.0, 120.0],
    [20.0, 35.0, 0.0],
    [30.0, 55.0, 0.0],
    [30.0, 55.0, 0.0],
    [150.0, 250.0, 0.0],
];
const DEFAULT_DEAD: [f32; 5] = [30.0, 15.0, 20.0, 20.0, 120.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapRarity {
    Normal,
    Magic,
    Rare,
}

impl MapRarity {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "normal" => Some(Self::Normal),
            "magic" => Some(Self::Magic),
            "rare" => Some(Self::Rare),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Magic => "magic",
            Self::Rare => "rare",
        }
    }

    fn from_item(r: Rarity) -> Option<Self> {
        match r {
            Rarity::Normal => Some(Self::Normal),
            Rarity::Magic => Some(Self::Magic),
            Rarity::Rare => Some(Self::Rare),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    pub tier: u8,
    pub rarity: MapRarity,
    pub identified: bool,
    /// 0 — серверный якорь, 1 — подтверждённый кворумом crowd.
    pub src: u8,
    pub when: u64,
    pub q: [f32; 5],
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    pub sellers: u32,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// Свободные члены ln(floor_T) для T14, T15, T16. `None` кодируется в P2MAP1 как `-`.
    pub betas: [Option<f32>; 3],
    pub w: [f32; 11],
    pub c: [f32; 7],
    pub rmse: f32,
    pub n_anchors: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub league: String,
    pub when: u64,
    pub divine_ex: f32,
    pub knots: [[f32; 3]; 5],
    pub dead: [f32; 5],
    pub has_knots: bool,
    pub model: Option<Model>,
    pub anchors: Vec<Anchor>,
}

impl Snapshot {
    fn new(league: String, when: u64, divine_ex: f32) -> Self {
        Self {
            league,
            when,
            divine_ex,
            knots: DEFAULT_KNOTS,
            dead: DEFAULT_DEAD,
            has_knots: false,
            model: None,
            anchors: vec![],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Store {
    pub leagues: Vec<Snapshot>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapEstimate {
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    /// 1 — низкая, 2 — средняя, 3 — высокая.
    pub trust: u8,
    /// Показываем «≥ X» (Парето-граница, экстраполяция, скрытые моды или джекпот без верхнего якоря).
    pub lower_only: bool,
    /// Показываем «≤ X» (ориентир T1..T13 по полу T14 Rare).
    pub ceiling: bool,
    /// На карте есть зачарование или очернённое свойство (модель видит только шапку).
    pub has_extra: bool,
    /// Время самого старого реально использованного якоря (Unix сек).
    pub when: u64,
    /// Курс божественной сферы для отображения (`live_divine`, либо фоллбек `snap.divine_ex`).
    pub divine: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MapSight {
    pub tier: u8,
    pub identified: bool,
    pub q: [f32; 5],
    pub price_ex: f32,
    pub low_ex: f32,
    pub high_ex: f32,
    pub sellers: usize,
    pub total: u64,
}

impl MapSight {
    pub fn letter(&self, league: &str) -> String {
        json!({
            "league": league,
            "tier": self.tier,
            "rarity": "rare",
            "identified": self.identified,
            "enchanted": false,
            "q": self.q,
            "price_ex": (self.price_ex as f64 * 1000.0).round() / 1000.0,
            "low_ex": (self.low_ex as f64 * 1000.0).round() / 1000.0,
            "high_ex": (self.high_ex as f64 * 1000.0).round() / 1000.0,
            "sellers": self.sellers,
            "total": self.total,
        })
        .to_string()
    }

    /// Канонический не-JSON ключ дедупликации для `App::told` (не пересекается с JSON-письмами).
    pub fn dedup_key(&self, league: &str) -> String {
        let mut qbin = [0i32; 5];
        for k in 0..5 {
            qbin[k] = ((self.q[k].max(0.0) / Q_STEPS[k]).floor() * Q_STEPS[k]) as i32;
        }
        format!(
            "map:{league}:{}:{}:{},{},{},{},{}",
            self.tier, self.identified as u8, qbin[0], qbin[1], qbin[2], qbin[3], qbin[4]
        )
    }
}

fn finite(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn fmt_num(v: f32, prec: usize) -> String {
    let s = format!("{v:.prec$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}

impl Store {
    pub fn load(text: &str) -> Store {
        let mut lines = text.lines();
        if lines.next() != Some(MAGIC) {
            return Store::default();
        }
        let mut st = Store::default();
        let get_or = |st: &mut Store, lg: &str| -> usize {
            if let Some(i) = st.leagues.iter().position(|s| s.league == lg) {
                i
            } else {
                st.leagues.push(Snapshot::new(lg.into(), 0, 0.0));
                st.leagues.len() - 1
            }
        };
        for line in lines {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["M", lg, when, div] if !lg.is_empty() => {
                    let (Some(when), Some(div)) = (when.parse::<u64>().ok(), finite(div).filter(|v| *v >= 0.0)) else { continue };
                    let i = get_or(&mut st, lg);
                    st.leagues[i].when = when;
                    st.leagues[i].divine_ex = div;
                }
                ["K", lg, c0, c1, c2, c3, c4] if !lg.is_empty() => {
                    let cols = [c0, c1, c2, c3, c4];
                    let mut knots = DEFAULT_KNOTS;
                    let mut dead = DEFAULT_DEAD;
                    let mut ok = true;
                    for (k, col) in cols.iter().enumerate() {
                        let nums: Vec<f32> = col.split(',').filter_map(finite).collect();
                        let mc = HINGE_COUNTS[k];
                        if nums.len() != mc + 1 || nums.iter().any(|v| *v <= 0.0) {
                            ok = false;
                            break;
                        }
                        for m in 0..mc {
                            if m > 0 && nums[m] <= nums[m - 1] {
                                ok = false;
                            }
                            knots[k][m] = nums[m];
                        }
                        dead[k] = nums[mc];
                    }
                    if ok {
                        let i = get_or(&mut st, lg);
                        st.leagues[i].knots = knots;
                        st.leagues[i].dead = dead;
                        st.leagues[i].has_knots = true;
                    }
                }
                ["W", lg, bs, ws, cs, rmse, n_anc] if !lg.is_empty() => {
                    let b_toks: Vec<&str> = bs.split(',').collect();
                    if b_toks.len() != 3 {
                        continue;
                    }
                    let mut betas = [None; 3];
                    let mut b_ok = true;
                    for (idx, tok) in b_toks.iter().enumerate() {
                        if *tok == "-" || tok.is_empty() {
                            betas[idx] = None;
                        } else if let Some(v) = finite(tok) {
                            betas[idx] = Some(v);
                        } else {
                            b_ok = false;
                            break;
                        }
                    }
                    let w_vec: Vec<f32> = ws.split(',').filter_map(finite).collect();
                    let c_vec: Vec<f32> = cs.split(',').filter_map(finite).collect();
                    let (Some(rmse), Some(n_anchors)) = (finite(rmse).filter(|v| *v >= 0.0), n_anc.parse::<u32>().ok()) else { continue };
                    if !b_ok || w_vec.len() != 11 || c_vec.len() != 7 || w_vec.iter().any(|v| *v < 0.0) || c_vec.iter().any(|v| *v < 0.0) {
                        continue;
                    }
                    let mut w = [0.0; 11];
                    let mut c = [0.0; 7];
                    w.copy_from_slice(&w_vec);
                    c.copy_from_slice(&c_vec);
                    let i = get_or(&mut st, lg);
                    st.leagues[i].model = Some(Model { betas, w, c, rmse, n_anchors });
                }
                ["A", lg, tier, rar, id, src, when, qs, ex, lo, hi, sellers, total] if !lg.is_empty() => {
                    let (Some(tier), Some(rarity), Some(id), Some(src), Some(when)) = (
                        tier.parse::<u8>().ok().filter(|t| (1..=16).contains(t)),
                        MapRarity::parse(rar),
                        id.parse::<u8>().ok().filter(|v| *v <= 1),
                        src.parse::<u8>().ok().filter(|v| *v <= 1),
                        when.parse::<u64>().ok(),
                    ) else { continue };
                    let q_vec: Vec<f32> = qs.split(',').filter_map(finite).collect();
                    let (Some(ex), Some(low), Some(high), Some(sellers), Some(total)) = (
                        finite(ex).filter(|v| *v > 0.0),
                        finite(lo).filter(|v| *v > 0.0),
                        finite(hi).filter(|v| *v > 0.0),
                        sellers.parse::<u32>().ok(),
                        total.parse::<u64>().ok(),
                    ) else { continue };
                    if q_vec.len() != 5 || q_vec.iter().any(|v| *v < 0.0) {
                        continue;
                    }
                    let mut q = [0.0; 5];
                    q.copy_from_slice(&q_vec);
                    let i = get_or(&mut st, lg);
                    st.leagues[i].anchors.push(Anchor { tier, rarity, identified: id == 1, src, when, q, ex, low, high, sellers, total });
                }
                _ => {}
            }
        }
        st.leagues.retain(|s| !s.anchors.is_empty());
        st
    }

    pub fn save(&self) -> String {
        let mut o = format!("{MAGIC}\n");
        for s in &self.leagues {
            if s.anchors.is_empty() {
                continue;
            }
            let _ = writeln!(o, "M\t{}\t{}\t{}", s.league, s.when, fmt_num(s.divine_ex, 3));
            if s.has_knots {
                let _ = write!(o, "K\t{}", s.league);
                for k in 0..5 {
                    let mc = HINGE_COUNTS[k];
                    let mut parts: Vec<String> = (0..mc).map(|m| fmt_num(s.knots[k][m], 2)).collect();
                    parts.push(fmt_num(s.dead[k], 3));
                    let _ = write!(o, "\t{}", parts.join(","));
                }
                o.push('\n');
            }
            if let Some(m) = &s.model {
                let bs = m.betas.iter().map(|b| b.map_or("-".into(), |v| fmt_num(v, 5))).collect::<Vec<_>>().join(",");
                let ws = m.w.iter().map(|v| fmt_num(*v, 5)).collect::<Vec<_>>().join(",");
                let cs = m.c.iter().map(|v| fmt_num(*v, 5)).collect::<Vec<_>>().join(",");
                let _ = writeln!(o, "W\t{}\t{bs}\t{ws}\t{cs}\t{}\t{}", s.league, fmt_num(m.rmse, 5), m.n_anchors);
            }
            for a in &s.anchors {
                let qs = a.q.iter().map(|v| fmt_num(*v, 2)).collect::<Vec<_>>().join(",");
                let _ = writeln!(
                    o,
                    "A\t{}\t{}\t{}\t{}\t{}\t{}\t{qs}\t{}\t{}\t{}\t{}\t{}",
                    s.league,
                    a.tier,
                    a.rarity.as_str(),
                    a.identified as u8,
                    a.src,
                    a.when,
                    fmt_num(a.ex, 3),
                    fmt_num(a.low, 3),
                    fmt_num(a.high, 3),
                    a.sellers,
                    a.total
                );
            }
        }
        o
    }

    pub fn get(&self, league: &str) -> Option<&Snapshot> {
        self.leagues.iter().find(|s| s.league == league)
    }

    /// Атомарное слияние срезов по лигам (принимаем, если `incoming.when >= existing.when`),
    /// с удалением лиг без свежих якорей (`EXPIRE`). Возвращает число обновлённых лиг.
    pub fn merge(&mut self, other: Store, now: u64) -> usize {
        let mut taken = 0;
        for snap in other.leagues {
            let has_fresh = snap.anchors.iter().any(|a| now.saturating_sub(a.when) < EXPIRE);
            if !has_fresh {
                continue;
            }
            match self.leagues.iter().position(|s| s.league == snap.league) {
                Some(i) if snap.when >= self.leagues[i].when => {
                    self.leagues[i] = snap;
                    taken += 1;
                }
                None => {
                    self.leagues.push(snap);
                    taken += 1;
                }
                _ => {}
            }
        }
        self.leagues.retain(|s| s.anchors.iter().any(|a| now.saturating_sub(a.when) < EXPIRE));
        taken
    }

    pub fn len(&self) -> usize {
        self.leagues.len()
    }
}

/// Уровень путевого камня (1..=16): у реальных карт PoE 2 он стоит в `base_en` (`Waystone (Tier 15)`),
/// а не в отдельной строке свойства `Waystone Tier:`.
pub fn tier_of(it: &Item) -> Option<u8> {
    if let Some(rest) = it.base_en.strip_prefix("Waystone (Tier ").and_then(|s| s.strip_suffix(')')) {
        if let Ok(n) = rest.trim().parse::<u8>() {
            if (1..=16).contains(&n) {
                return Some(n);
            }
        }
    }
    if (1..=16).contains(&it.map_tier) {
        return Some(it.map_tier as u8);
    }
    None
}

// ------------------------------------------------------------------ 21-параметровая монотонная модель
fn phi(g: &[f64; 5]) -> f64 {
    let m = g.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if m < 1.0 {
        g.iter().map(|&x| x.exp_m1()).sum::<f64>().ln_1p()
    } else {
        let sum: f64 = g.iter().map(|&x| (x - m).exp()).sum();
        m + (sum - 4.0 * (-m).exp()).ln()
    }
}

fn eval_reg(snap: &Snapshot, model: &Model, tier: u8, s: &[f32; 5]) -> Option<f64> {
    let idx = (tier as usize).checked_sub(14)?;
    let b_t = (*model.betas.get(idx)?)? as f64;
    let mut g = [0.0f64; 5];
    let mut pos = 0usize;
    for k in 0..5 {
        let mc = HINGE_COUNTS[k];
        let sv = s[k] as f64;
        let mut t = [0.0f64; 4];
        for m in 0..mc {
            t[m + 1] = snap.knots[k][m] as f64;
        }
        let mut h = [0.0f64; 3];
        for m in 0..mc {
            let span = (t[m + 1] - t[m]).max(1.0);
            h[m] = ((sv - t[m]) / span).clamp(0.0, 1.0);
        }
        let top = t[mc];
        if sv > top {
            let tail_span = (top - t[mc - 1]).max(1.0);
            h[mc - 1] += ((sv - top) / tail_span).ln_1p();
        }
        let mut gk = 0.0;
        for m in 0..mc {
            gk += model.w[pos + m] as f64 * h[m];
        }
        g[k] = gk;
        pos += mc;
    }
    let mut psi = [0.0f64; 5];
    for k in 0..5 {
        let top = snap.knots[k][HINGE_COUNTS[k] - 1] as f64;
        let dk = snap.dead[k] as f64;
        let span = (top - dk).max(1.0);
        psi[k] = ((s[k] as f64 - dk) / span).clamp(0.0, 1.5);
    }
    let mut syn = 0.0f64;
    for (p, &(j, k)) in PAIRS.iter().enumerate() {
        syn += model.c[p] as f64 * psi[j] * psi[k];
    }
    Some(b_t + phi(&g) + syn)
}

fn div_ramp(x: f64, snap_div: f64, live_div: f64) -> f64 {
    let r = live_div / snap_div;
    let alpha = ((x.max(1e-9) / (0.25 * snap_div)).ln() / 8.0f64.ln()).clamp(0.0, 1.0);
    x * r.powf(alpha)
}

/// Мгновенная оценка карты по локальному кэшу сайта. `None` — нет свежих данных (нужен живой поиск).
pub fn estimate_map(store: &Store, league: &str, it: &Item, live_divine: f32, now: u64) -> Option<MapEstimate> {
    if it.category != "Map" {
        return None;
    }
    let rarity = MapRarity::from_item(it.rarity)?;
    let tier = tier_of(it)?;
    let snap = store.get(league)?;

    let fresh: Vec<&Anchor> = snap.anchors.iter().filter(|a| now.saturating_sub(a.when) < EXPIRE).collect();
    if fresh.is_empty() {
        return None;
    }
    let has_extra = it.lines.iter().any(|l| matches!(l.kind, Kind::Enchant | Kind::Desecrated));
    let snap_div = snap.divine_ex as f64;
    let live_div = live_divine as f64;
    let div_display = if live_divine > 0.0 { live_divine } else { snap.divine_ex };
    let div_ratio = if live_div > 0.0 && snap_div > 0.0 { live_div / snap_div } else { 1.0 };
    let div_drift = (div_ratio - 1.0).abs();
    let use_ramp = live_div > 0.0 && snap_div > 0.0 && div_ratio > 0.15;

    let apply_ramp = |ex: f64, lo: f64, hi: f64| -> (f64, f64, f64) {
        if use_ramp {
            (div_ramp(ex, snap_div, live_div), div_ramp(lo, snap_div, live_div), div_ramp(hi, snap_div, live_div))
        } else {
            (ex, lo, hi)
        }
    };

    let site_base = |t: u8, r: MapRarity, ident: bool| -> Option<&Anchor> {
        fresh
            .iter()
            .copied()
            .find(|a| a.tier == t && a.rarity == r && a.identified == ident && a.src == 0 && a.sellers >= FEW && a.q.iter().all(|&v| v == 0.0))
    };

    // T1..T13: верхняя граница по полу T14 Rare (id)
    if tier <= 13 {
        let b14 = site_base(14, MapRarity::Rare, true)?;
        let (ex, lo, hi) = apply_ramp(b14.ex as f64, b14.low as f64, b14.high as f64);
        return Some(MapEstimate {
            ex: ex as f32,
            low: lo as f32,
            high: hi as f32,
            trust: 1,
            lower_only: false,
            ceiling: true,
            has_extra,
            when: b14.when,
            divine: div_display,
        });
    }

    // Неопознанные T15 / T16 Rare
    if it.unidentified {
        if rarity != MapRarity::Rare || !matches!(tier, 15 | 16) {
            return None;
        }
        let bu = site_base(tier, MapRarity::Rare, false)?;
        let (ex, lo, hi) = apply_ramp(bu.ex as f64, bu.low as f64, bu.high as f64);
        let age = now.saturating_sub(bu.when);
        let spread = hi / lo.max(1e-6);
        let trust = if has_extra || div_ratio <= 0.15 || age >= 16 * HOUR || div_drift > 0.35 || spread > 3.2 {
            1
        } else if age < 8 * HOUR && div_drift <= 0.20 && spread <= 1.8 {
            3
        } else {
            2
        };
        return Some(MapEstimate {
            ex: ex as f32,
            low: lo as f32,
            high: hi as f32,
            trust,
            lower_only: has_extra,
            ceiling: false,
            has_extra,
            when: bu.when,
            divine: div_display,
        });
    }

    // Обычные / волшебные T15 (только чистые базы)
    if matches!(rarity, MapRarity::Normal | MapRarity::Magic) {
        if it.corrupted || tier != 15 {
            return None;
        }
        let bn = site_base(15, rarity, true)?;
        let (ex, lo, hi) = apply_ramp(bn.ex as f64, bn.low as f64, bn.high as f64);
        let age = now.saturating_sub(bn.when);
        let spread = hi / lo.max(1e-6);
        let trust = if has_extra || div_ratio <= 0.15 || age >= 16 * HOUR || div_drift > 0.35 || spread > 3.2 {
            1
        } else if age < 8 * HOUR && div_drift <= 0.20 && spread <= 1.8 {
            3
        } else {
            2
        };
        return Some(MapEstimate {
            ex: ex as f32,
            low: lo as f32,
            high: hi as f32,
            trust,
            lower_only: has_extra,
            ceiling: false,
            has_extra,
            when: bn.when,
            divine: div_display,
        });
    }

    // Редкие опознанные T14 / T15 / T16
    let base = site_base(tier, MapRarity::Rare, true)?;
    let tier_site: Vec<&Anchor> = fresh
        .iter()
        .copied()
        .filter(|a| a.tier == tier && a.rarity == MapRarity::Rare && a.identified && a.src == 0 && a.sellers >= FEW)
        .collect();
    let s = it.map;

    // Шаг 1 — Монотонные однотировые Парето-границы (только серверные якоря src == 0)
    let mut best_lb_ex = base;
    let mut best_lb_lo = base;
    for &a in &tier_site {
        if (0..5).all(|k| a.q[k] <= s[k]) {
            if a.ex > best_lb_ex.ex {
                best_lb_ex = a;
            }
            if a.low > best_lb_lo.low {
                best_lb_lo = a;
            }
        }
    }
    let lb_ex = best_lb_ex.ex as f64;
    let lb_low = best_lb_lo.low as f64;

    let mut s_act = [0.0f32; 5];
    let mut floor_load = 0.0f64;
    for k in 0..5 {
        let dk = snap.dead[k];
        s_act[k] = if s[k] < dk { 0.0 } else { s[k] };
        floor_load += s[k] as f64 / (dk as f64).max(1.0);
    }
    let pure_floor = floor_load <= 1.0;

    let ub_mono_a: Option<&Anchor> = tier_site
        .iter()
        .copied()
        .filter(|a| a.q.iter().any(|&v| v > 0.0) && (0..5).all(|k| a.q[k] >= s_act[k]))
        .min_by(|a, b| a.high.total_cmp(&b.high));
    let ub_mono = ub_mono_a.map(|a| a.high as f64);
    let (ub_pareto, ub_anchor): (Option<f64>, Option<&Anchor>) = if pure_floor {
        let base_cap = base.high as f64 * 1.25;
        match ub_mono {
            Some(u) if u < base_cap => (Some(u), ub_mono_a),
            _ => (Some(base_cap), Some(base)),
        }
    } else {
        (ub_mono, ub_mono_a)
    };

    // Шаг 2 — Точечная оценка строго монотонной 21-параметровой модели
    let reg_log = snap.model.as_ref().and_then(|m| eval_reg(snap, m, tier, &s));
    let has_reg = reg_log.is_some();
    let y_hat = reg_log.unwrap_or_else(|| lb_ex.ln());

    // Шаг 3 — Зажим ex ДО расчёта [low, high] (гарантия монотонности и low <= ex <= high)
    let inconsistent = ub_pareto.is_some_and(|ub| lb_low > ub || lb_ex * 0.92 > ub * 1.05);
    let n_act = s_act.iter().filter(|&&v| v > 0.0).count();

    let mut nearest_res = 0.0f64;
    let mut d_min = f64::INFINITY;
    if let (true, Some(m)) = (has_reg, snap.model.as_ref()) {
        let tops: [f64; 5] = std::array::from_fn(|k| (snap.knots[k][HINGE_COUNTS[k] - 1] as f64).max(1.0));
        for &a in &tier_site {
            let d = (0..5).map(|k| ((s[k] as f64 - a.q[k] as f64) / tops[k]).powi(2)).sum::<f64>().sqrt();
            let res_a = eval_reg(snap, m, tier, &a.q).map_or(0.0, |p| ((a.ex as f64).ln() - p).abs());
            if d < d_min - 1e-12 || ((d - d_min).abs() <= 1e-12 && res_a > nearest_res) {
                d_min = d;
                nearest_res = res_a;
            }
        }
    }

    let rmse = snap.model.as_ref().filter(|_| has_reg).map_or(0.22, |m| m.rmse as f64);
    let res_term = if d_min.is_finite() { 0.5 * nearest_res * (-(d_min * d_min) / 0.125).exp() } else { 0.0 };
    let delta = rmse.max(0.22) + 0.06 * n_act.saturating_sub(1) as f64 + res_term;

    let ex_floor = lb_ex * 0.92;
    let ex_ceil = ub_pareto.map_or(f64::INFINITY, |ub| (ub * 1.05).max(ex_floor));
    let ex_v = y_hat.exp().max(ex_floor).min(ex_ceil);
    let mut lo_v = (ex_v * (-delta).exp()).max(lb_low * 0.90).min(ex_v);
    let mut hi_v = (ex_v * delta.exp()).max(ex_v);
    if !inconsistent {
        if let Some(ub) = ub_pareto {
            hi_v = hi_v.min((ub * 1.15).max(ex_v));
        }
    } else if let Some(ub) = ub_pareto {
        lo_v = lo_v.min(lb_low.min(ub)).min(ex_v);
        hi_v = hi_v.max(ub.max(lb_ex)).max(ex_v);
    }

    let (ex_v, lo_v, hi_v) = apply_ramp(ex_v, lo_v, hi_v);

    // Шаг 4 — Тир-локальная калибровка trust и lower_only
    let mut oldest_when = base.when.min(best_lb_ex.when).min(best_lb_lo.when);
    if let Some(ua) = ub_anchor {
        oldest_when = oldest_when.min(ua.when);
    }
    let age = now.saturating_sub(oldest_when);

    let mut max_q_tier = [0.0f32; 5];
    for &a in &tier_site {
        for k in 0..5 {
            max_q_tier[k] = max_q_tier[k].max(a.q[k]);
        }
    }
    let has_tier_pair = |j: usize, k: usize| tier_site.iter().any(|a| a.q[j] > 0.0 && a.q[k] > 0.0);
    let extrap = (0..5).any(|k| s[k] > snap.knots[k][HINGE_COUNTS[k] - 1]);
    let tier_extrap = (0..5).any(|k| s_act[k] > 0.0 && s[k] > max_q_tier[k]);
    let mut all_pairs_in_tier = true;
    for j in 0..5 {
        for k in (j + 1)..5 {
            if s_act[j] > 0.0 && s_act[k] > 0.0 && !has_tier_pair(j, k) {
                all_pairs_in_tier = false;
            }
        }
    }
    let pair_supported = has_reg && !extrap && !tier_extrap && tier == 15 && n_act <= 3 && all_pairs_in_tier;
    let jackpot_unbracketed = ub_pareto.is_none() && ex_v >= 1.5 * (div_display as f64).max(1.0);
    let phase1_unmodeled = !has_reg && !pure_floor;
    let lower_only = has_extra || extrap || tier_extrap || inconsistent || jackpot_unbracketed || phase1_unmodeled || (ub_pareto.is_none() && !pair_supported);

    let spread = hi_v / lo_v.max(1e-6);
    let ub_ratio = ub_pareto.map_or(f64::INFINITY, |ub| ub / lb_low.max(1e-6));
    let trust = if !lower_only && ub_pareto.is_some() && age < 8 * HOUR && div_drift <= 0.20 && div_ratio > 0.15 && ub_ratio <= 2.2 && spread <= 1.8 {
        3
    } else if !lower_only && (ub_pareto.is_some() || pair_supported) && age < 16 * HOUR && div_drift <= 0.35 && div_ratio > 0.15 && spread <= 3.2 && (ub_pareto.is_none() || ub_ratio <= 4.0) {
        2
    } else {
        1
    };

    Some(MapEstimate {
        ex: ex_v as f32,
        low: lo_v as f32,
        high: hi_v as f32,
        trust,
        lower_only,
        ceiling: false,
        has_extra,
        when: oldest_when,
        divine: div_display,
    })
}

/// Строгий гвард отправки чистого живого поиска карты в `POST /api/maps` (только Rare, без правок и спец-модов).
pub fn sight(plan: &Plan, it: &Item, shop: &Shop, found: &Found, market: &Market, now: u64) -> Option<MapSight> {
    if plan.chosen || plan.similar || plan.preset != Preset::Exact || found.relaxed > 0 || *shop != Shop::default() {
        return None;
    }
    if it.category != "Map" || it.rarity != Rarity::Rare || it.mirrored || it.sanctified {
        return None;
    }
    let tier = tier_of(it)?;
    if !(14..=16).contains(&tier) {
        return None;
    }
    if it.lines.iter().any(|l| matches!(l.kind, Kind::Enchant | Kind::Desecrated)) {
        return None;
    }
    if market.len() == 0 || market.old(now) {
        return None;
    }

    let q = plan.query(it, shop, found.relaxed);
    let query = q.get("query")?;
    if query.get("type").and_then(|v| v.as_str()) != Some(it.base_en.as_str()) {
        return None;
    }
    let stats = query.get("stats")?.as_array()?;
    if stats.len() != 1 || !stats[0].get("filters").and_then(|v| v.as_array()).is_some_and(|a| a.is_empty()) {
        return None;
    }
    let filters = query.get("filters")?.as_object()?;
    if filters.contains_key("trade_filters") {
        return None;
    }
    if let Some(misc) = filters.get("misc_filters").and_then(|v| v.get("filters")).and_then(|v| v.as_object()) {
        if misc.contains_key("corrupted") {
            return None;
        }
        if it.unidentified {
            if misc.get("identified").and_then(|v| v.get("option")).and_then(|v| v.as_str()) != Some("false") {
                return None;
            }
        }
    } else if it.unidentified {
        return None;
    }

    let map_flt = filters.get("map_filters").and_then(|v| v.get("filters")).and_then(|v| v.as_object());
    if it.unidentified {
        if it.map.iter().any(|&v| v > 0.0) || map_flt.is_some() {
            return None;
        }
    } else {
        let non_zero = it.map.iter().filter(|&&v| v > 0.0).count();
        if non_zero == 0 {
            return None;
        }
        let mf = map_flt?;
        if mf.len() != non_zero {
            return None;
        }
        for (k, key) in STAT_KEYS.iter().enumerate() {
            if it.map[k] > 0.0 {
                let entry = mf.get(*key)?.as_object()?;
                if entry.contains_key("max") {
                    return None;
                }
                let got = entry.get("min")?.as_f64()? as f32;
                if (got - it.map[k]).abs() > 1e-2 {
                    return None;
                }
            }
        }
    }

    // Отфильтровываем чистые лоты ДО `.take(BASIS)`
    let clean: Vec<_> = found
        .list
        .iter()
        .filter(|l| {
            !l.item.mirrored
                && l.item.unidentified == it.unidentified
                && !l.item.desecrated
                && !l.item.mods.iter().any(|m| m.part == Part::Enchant)
        })
        .take(BASIS)
        .cloned()
        .collect();
    if clean.len() < FEW as usize || clean.iter().any(|l| l.ex.is_none()) {
        return None;
    }
    let e = estimate(&clean, found.total, 0)?;
    if e.few || found.total < e.sellers as u64 || !e.ex.is_finite() || e.ex <= 0.0 {
        return None;
    }

    Some(MapSight {
        tier,
        identified: !it.unidentified,
        q: if it.unidentified { [0.0; 5] } else { it.map },
        price_ex: e.ex,
        low_ex: e.low,
        high_ex: e.high,
        sellers: e.sellers,
        total: found.total,
    })
}
