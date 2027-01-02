//! Мгновенная оценка свежих плиток Предтеч (`TowerAugment`, 8 баз) по поверхности `/api/tablets/surface` (`P2TSURF1`).
//!
//! Инвертированное правило пола (§6.3):
//! - Пол `F` возвращается ТОЛЬКО если плитка чистая/свежая И каждый explicit-аффикс входит в явный `LOW_VALUE_TABLET_MODS`.
//! - Любой неизвестный мод вне allowlist -> немедленный `None` -> живой поиск `Alt+E`.
//! - Пара `P` (`<= 48 ч`) требует, чтобы все оставшиеся 1–2 explicit-мода входили в `LOW_VALUE_TABLET_MODS`.
//! - Одиночный `S` (`<= 72 ч`) поддерживает `ge`, `le` и `bool` (`val_thr = "0"`).

use crate::helper::TABLET_BASES;
use crate::maps::div_ramp;
use crate::pack::Pack;
use crate::parse::{Item, Kind, Rarity};

pub const MAGIC_TSURF: &str = "P2TSURF1";
pub const FLOOR_TTL_SECS: u64 = 72 * 3600;
pub const STAT_TTL_SECS: u64 = 72 * 3600;
pub const PAIR_TTL_SECS: u64 = 48 * 3600;

/// Явный список подтверждённых «мусорных» модов плиток (совпадает с `tablet_market.py::LOW_VALUE_TABLET_MODS`).
pub const LOW_VALUE_TABLET_MODS: [&str; 15] = [
    "explicit.stat_1276056105",
    "explicit.stat_1133965702",
    "explicit.stat_57434274",
    "explicit.stat_2975078312",
    "explicit.stat_3860150265",
    "explicit.stat_1539368271",
    "explicit.stat_3289828378",
    "explicit.stat_3039133122",
    "explicit.stat_2504358770",
    "explicit.stat_28208665",
    "explicit.stat_1031644647",
    "explicit.stat_1388221282",
    "explicit.stat_4157613372",
    "explicit.stat_2571125745",
    "explicit.stat_689816330",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModOp {
    Ge,
    Le,
    Bool,
}

impl ModOp {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "ge" => Some(Self::Ge),
            "le" => Some(Self::Le),
            "bool" => Some(Self::Bool),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Ge => "ge",
            Self::Le => "le",
            Self::Bool => "bool",
        }
    }

    fn matches(self, val: f64, thr: f64) -> bool {
        match self {
            Self::Ge => val >= thr - 1e-6,
            Self::Le => val <= thr + 1e-6,
            Self::Bool => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FloorRow {
    pub league: String,
    pub base_en: String,
    pub rarity: String,
    pub corrupted: bool,
    pub when: u64,
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    pub subnets: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatRow {
    pub league: String,
    pub base_en: String,
    pub rarity: String,
    pub corrupted: bool,
    pub stat_id: String,
    pub op: ModOp,
    pub val_thr: f32,
    pub when: u64,
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    pub subnets: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PairRow {
    pub league: String,
    pub base_en: String,
    pub rarity: String,
    pub corrupted: bool,
    pub stat_a: String,
    pub stat_b: String,
    pub op_a: ModOp,
    pub op_b: ModOp,
    pub thr_a: f32,
    pub thr_b: f32,
    pub when: u64,
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    pub subnets: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceStore {
    pub league: String,
    pub built_at: u64,
    pub snap_div: f32,
    pub floors: Vec<FloorRow>,
    pub stats: Vec<StatRow>,
    pub pairs: Vec<PairRow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabletEstimate {
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    pub trust: u8,
    pub when: u64,
    pub divine: f32,
    pub is_pair: bool,
}

fn fin(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite())
}

impl SurfaceStore {
    pub fn load(text: &str) -> SurfaceStore {
        let mut lines = text.lines();
        if lines.next() != Some(MAGIC_TSURF) {
            return SurfaceStore::default();
        }
        let mut st = SurfaceStore::default();
        for line in lines {
            let cols: Vec<&str> = line.split('\t').collect();
            match cols.first().copied() {
                Some("M") if cols.len() >= 4 => {
                    st.league = cols[1].to_string();
                    st.built_at = cols[2].parse().unwrap_or(0);
                    st.snap_div = fin(cols[3]).unwrap_or(0.0);
                }
                Some("F") if cols.len() >= 10 => {
                    let (Some(ex), Some(low), Some(high)) = (fin(cols[6]), fin(cols[7]), fin(cols[8])) else { continue };
                    if !(low > 0.0 && low <= ex && ex <= high) {
                        continue;
                    }
                    st.floors.push(FloorRow {
                        league: cols[1].to_string(),
                        base_en: cols[2].to_string(),
                        rarity: cols[3].to_string(),
                        corrupted: cols[4] == "1",
                        when: cols[5].parse().unwrap_or(0),
                        ex,
                        low,
                        high,
                        subnets: cols[9].parse().unwrap_or(0),
                    });
                }
                Some("S") if cols.len() >= 13 => {
                    let Some(op) = ModOp::parse(cols[6]) else { continue };
                    let (Some(thr), Some(ex), Some(low), Some(high)) = (fin(cols[7]), fin(cols[9]), fin(cols[10]), fin(cols[11])) else { continue };
                    if op == ModOp::Bool && thr.abs() > 1e-6 {
                        continue;
                    }
                    if !(low > 0.0 && low <= ex && ex <= high) {
                        continue;
                    }
                    st.stats.push(StatRow {
                        league: cols[1].to_string(),
                        base_en: cols[2].to_string(),
                        rarity: cols[3].to_string(),
                        corrupted: cols[4] == "1",
                        stat_id: cols[5].to_string(),
                        op,
                        val_thr: thr,
                        when: cols[8].parse().unwrap_or(0),
                        ex,
                        low,
                        high,
                        subnets: cols[12].parse().unwrap_or(0),
                    });
                }
                Some("P") if cols.len() >= 13 => {
                    let Some((sa, sb)) = cols[5].split_once('+') else { continue };
                    let Some((oa_s, ob_s)) = cols[6].split_once(',') else { continue };
                    let Some((ta_s, tb_s)) = cols[7].split_once(',') else { continue };
                    let (Some(op_a), Some(op_b)) = (ModOp::parse(oa_s), ModOp::parse(ob_s)) else { continue };
                    let (Some(thr_a), Some(thr_b)) = (fin(ta_s), fin(tb_s)) else { continue };
                    let (Some(ex), Some(low), Some(high)) = (fin(cols[9]), fin(cols[10]), fin(cols[11])) else { continue };
                    if (op_a == ModOp::Bool && thr_a.abs() > 1e-6) || (op_b == ModOp::Bool && thr_b.abs() > 1e-6) {
                        continue;
                    }
                    if !(low > 0.0 && low <= ex && ex <= high) {
                        continue;
                    }
                    st.pairs.push(PairRow {
                        league: cols[1].to_string(),
                        base_en: cols[2].to_string(),
                        rarity: cols[3].to_string(),
                        corrupted: cols[4] == "1",
                        stat_a: sa.to_string(),
                        stat_b: sb.to_string(),
                        op_a,
                        op_b,
                        thr_a,
                        thr_b,
                        when: cols[8].parse().unwrap_or(0),
                        ex,
                        low,
                        high,
                        subnets: cols[12].parse().unwrap_or(0),
                    });
                }
                _ => {}
            }
        }
        st
    }

    pub fn save(&self) -> String {
        let mut s = format!("{MAGIC_TSURF}\nM\t{}\t{}\t{:.3}\n", self.league, self.built_at, self.snap_div);
        for f in &self.floors {
            s.push_str(&format!(
                "F\t{}\t{}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{}\n",
                f.league, f.base_en, f.rarity, u8::from(f.corrupted), f.when, f.ex, f.low, f.high, f.subnets
            ));
        }
        for r in &self.stats {
            s.push_str(&format!(
                "S\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{}\n",
                r.league, r.base_en, r.rarity, u8::from(r.corrupted), r.stat_id, r.op.as_str(),
                if r.op == ModOp::Bool { "0".to_string() } else { format!("{}", r.val_thr) },
                r.when, r.ex, r.low, r.high, r.subnets
            ));
        }
        for p in &self.pairs {
            s.push_str(&format!(
                "P\t{}\t{}\t{}\t{}\t{}+{}\t{},{}\t{},{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{}\n",
                p.league, p.base_en, p.rarity, u8::from(p.corrupted), p.stat_a, p.stat_b,
                p.op_a.as_str(), p.op_b.as_str(),
                if p.op_a == ModOp::Bool { "0".to_string() } else { format!("{}", p.thr_a) },
                if p.op_b == ModOp::Bool { "0".to_string() } else { format!("{}", p.thr_b) },
                p.when, p.ex, p.low, p.high, p.subnets
            ));
        }
        s
    }
}

/// Оценка свежей плитки Предтеч с инвертированным правилом пола и проверкой TTL на клиенте.
pub fn estimate_tablet(
    pack: &Pack,
    store: &SurfaceStore,
    league: &str,
    it: &Item,
    live_divine: f32,
    now: u64,
) -> Option<TabletEstimate> {
    if it.category != "TowerAugment" || it.unique_en.is_some() {
        return None;
    }
    if it.unidentified || it.mirrored || it.sanctified || it.unrevealed > 0 {
        return None;
    }
    if it.lines.iter().any(|l| matches!(l.kind, Kind::Enchant | Kind::Desecrated)) {
        return None;
    }
    if !it.tablet_uses.is_some_and(|u| u >= 2) {
        return None;
    }
    let rarity = match it.rarity {
        Rarity::Magic => "magic",
        Rarity::Rare => "rare",
        _ => return None,
    };
    if !TABLET_BASES.contains(&it.base_en.as_str()) {
        return None;
    }
    if store.league != league || store.snap_div <= 0.0 {
        return None;
    }
    let snap_div = store.snap_div as f64;
    let live_div = live_divine as f64;
    let div_ratio = if live_div > 0.0 { live_div / snap_div } else { 1.0 };
    let div_drift = (div_ratio - 1.0).abs();
    if div_ratio <= 0.15 || div_drift > 0.35 {
        return None;
    }

    // Собираем explicit-моды плитки. Если какой-то аффикс не распознан -> None (живой поиск).
    let mut mods: Vec<(&str, f64)> = Vec::new();
    for l in &it.lines {
        if !l.kind.is_affix() {
            continue;
        }
        let Some(f) = &l.found else { return None };
        let Some(id) = pack.stat_at(f.off).id("explicit") else { return None };
        let val = f.value.unwrap_or(0.0) as f64;
        mods.push((id, val));
    }

    let finish = |ex_s: f32, lo_s: f32, hi_s: f32, when: u64, subnets: u32, is_pair: bool| -> TabletEstimate {
        let (ex, lo, hi) = if live_div > 0.0 && div_ratio > 0.15 {
            (div_ramp(ex_s as f64, snap_div, live_div), div_ramp(lo_s as f64, snap_div, live_div), div_ramp(hi_s as f64, snap_div, live_div))
        } else {
            (ex_s as f64, lo_s as f64, hi_s as f64)
        };
        let trust = if subnets >= 3 && div_drift <= 0.20 && (hi / lo.max(1e-6)) <= 2.0 { 3 } else { 2 };
        TabletEstimate {
            ex: ex as f32,
            low: lo as f32,
            high: hi as f32,
            trust,
            when,
            divine: if live_divine > 0.0 { live_divine } else { store.snap_div },
            is_pair,
        }
    };

    // 1. Свежая пара P (<= 48 ч), причём ВСЕ оставшиеся explicit-моды ∈ LOW_VALUE_TABLET_MODS.
    let mut best_pair: Option<&PairRow> = None;
    for p in &store.pairs {
        if p.league != league || p.base_en != it.base_en || p.rarity != rarity || p.corrupted != it.corrupted || p.subnets < 1 {
            continue;
        }
        if now.saturating_sub(p.when) > PAIR_TTL_SECS {
            continue;
        }
        let idx_a = mods.iter().position(|(id, v)| *id == p.stat_a && p.op_a.matches(*v, p.thr_a as f64));
        let idx_b = mods.iter().position(|(id, v)| *id == p.stat_b && p.op_b.matches(*v, p.thr_b as f64));
        if let (Some(ia), Some(ib)) = (idx_a, idx_b) {
            if ia == ib {
                continue;
            }
            let rest_low = mods.iter().enumerate().all(|(i, (id, _))| i == ia || i == ib || LOW_VALUE_TABLET_MODS.contains(id));
            if rest_low && best_pair.is_none_or(|bp| p.ex > bp.ex) {
                best_pair = Some(p);
            }
        }
    }
    if let Some(p) = best_pair {
        return Some(finish(p.ex, p.low, p.high, p.when, p.subnets, true));
    }

    // 2. Ровно 1 свежий мод S (<= 72 ч), причём все остальные explicit-моды ∈ LOW_VALUE_TABLET_MODS.
    let mut best_stat: Option<&StatRow> = None;
    for (i, (id, v)) in mods.iter().enumerate() {
        let rest_low = mods.iter().enumerate().all(|(j, (oid, _))| j == i || LOW_VALUE_TABLET_MODS.contains(oid));
        if !rest_low {
            continue;
        }
        for s in &store.stats {
            if s.league != league || s.base_en != it.base_en || s.rarity != rarity || s.corrupted != it.corrupted || s.subnets < 1 {
                continue;
            }
            if now.saturating_sub(s.when) > STAT_TTL_SECS {
                continue;
            }
            if s.stat_id == *id && s.op.matches(*v, s.val_thr as f64) && best_stat.is_none_or(|bs| s.ex > bs.ex) {
                best_stat = Some(s);
            }
        }
    }
    if let Some(s) = best_stat {
        return Some(finish(s.ex, s.low, s.high, s.when, s.subnets, false));
    }

    // 3. Инвертированное правило пола F (<= 72 ч): ТОЛЬКО если каждый explicit-мод ∈ LOW_VALUE_TABLET_MODS!
    if mods.iter().all(|(id, _)| LOW_VALUE_TABLET_MODS.contains(id)) {
        if let Some(f) = store.floors.iter().find(|f| {
            f.league == league
                && f.base_en == it.base_en
                && f.rarity == rarity
                && f.corrupted == it.corrupted
                && f.subnets >= 1
                && now.saturating_sub(f.when) <= FLOOR_TTL_SECS
        }) {
            return Some(finish(f.ex, f.low, f.high, f.when, f.subnets, false));
        }
    }

    None
}
