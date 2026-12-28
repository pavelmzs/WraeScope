//! Мгновенная примерная оценка путевых камней (карт) по данным сайта `/api/maps` (`P2MAP2`).
//!
//! Архитектура «Честный гибрид»:
//! - Хранит только 9 ликвидных якорей пола с разделением `corrupted: false / true`
//!   (T16 — по реальному `corrupted: true` рынку).
//! - Мгновенно оценивает только гарантированно простые карты (чистые T1..T13 ≤ пол T14,
//!   чистые T15 Normal/Magic, неопознанные T15/T16, редкие полы в пределах `FLOOR_CAPS` и `LOAD_CAP`).
//! - Любая карта с `Enchant`/`Desecrated`, `mirrored`, `sanctified`, любым статом выше `FLOOR_CAPS`,
//!   перегрузом `load > LOAD_CAP`, `it.map == [0;5]` на опознанной редкой, чистая T16,
//!   осквернённая T1..T14/Normal/Magic или `trust < 2` возвращает `None` — оверлей сразу
//!   запускает обычный точный живой поиск без ложных «≥ 4,6 ex».

use crate::parse::{Item, Kind, Rarity};
use std::fmt::Write;

const MAGIC: &str = "P2MAP2";
/// Старше 36 часов якоря не используются.
pub const EXPIRE: u64 = 36 * 3600;
const HOUR: u64 = 3600;
const FEW: u32 = 5;

const DEFAULT_FLOOR_CAPS: [f32; 5] = [50.0, 30.0, 45.0, 25.0, 115.0];
const DEFAULT_FLOOR_BASE: [f32; 5] = [20.0, 14.0, 20.0, 14.0, 95.0];
const DEFAULT_FLOOR_WEIGHTS: [f32; 5] = [1.0, 0.45, 1.05, 1.15, 0.30];
const DEFAULT_LOAD_CAP: f32 = 1.20;
const DEFAULT_LOAD_CAP_T16: f32 = 0.55;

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
    pub corrupted: bool,
    pub when: u64,
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    pub sellers: u32,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub league: String,
    pub when: u64,
    pub divine_ex: f32,
    pub floor_caps: [f32; 5],
    pub floor_base: [f32; 5],
    pub floor_weights: [f32; 5],
    pub load_cap: f32,
    pub load_cap_t16: f32,
    pub anchors: Vec<Anchor>,
}

impl Snapshot {
    fn new(league: String, when: u64, divine_ex: f32) -> Self {
        Self {
            league,
            when,
            divine_ex,
            floor_caps: DEFAULT_FLOOR_CAPS,
            floor_base: DEFAULT_FLOOR_BASE,
            floor_weights: DEFAULT_FLOOR_WEIGHTS,
            load_cap: DEFAULT_LOAD_CAP,
            load_cap_t16: DEFAULT_LOAD_CAP_T16,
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
    /// 2 — средняя, 3 — высокая (при < 2 возвращаем `None` -> живой поиск).
    pub trust: u8,
    /// Показываем «≤ X» (ориентир чистых T1..T13 по полу чистой T14 Rare).
    pub ceiling: bool,
    /// Время использованного якоря (Unix сек).
    pub when: u64,
    /// Курс божественной сферы для отображения (`live_divine`, либо фоллбек `snap.divine_ex`).
    pub divine: f32,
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
                ["F", lg, caps, load_cap] if !lg.is_empty() => {
                    let vals: Vec<f32> = caps.split(',').filter_map(finite).collect();
                    let Some(lc) = finite(load_cap).filter(|v| *v > 0.0) else { continue };
                    if vals.len() != 5 || vals.iter().any(|v| *v <= 0.0) {
                        continue;
                    }
                    let i = get_or(&mut st, lg);
                    st.leagues[i].floor_caps.copy_from_slice(&vals);
                    st.leagues[i].load_cap = lc;
                }
                ["G", lg, base, weights, lc15, lc16] if !lg.is_empty() => {
                    let bvals: Vec<f32> = base.split(',').filter_map(finite).collect();
                    let wvals: Vec<f32> = weights.split(',').filter_map(finite).collect();
                    let (Some(c15), Some(c16)) = (finite(lc15).filter(|v| *v > 0.0), finite(lc16).filter(|v| *v > 0.0)) else { continue };
                    if bvals.len() != 5 || wvals.len() != 5 || bvals.iter().any(|v| *v < 0.0) || wvals.iter().any(|v| *v < 0.0) {
                        continue;
                    }
                    let i = get_or(&mut st, lg);
                    st.leagues[i].floor_base.copy_from_slice(&bvals);
                    st.leagues[i].floor_weights.copy_from_slice(&wvals);
                    st.leagues[i].load_cap = c15;
                    st.leagues[i].load_cap_t16 = c16;
                }
                ["A", lg, tier, rar, id, cor, when, ex, lo, hi, sellers, total] if !lg.is_empty() => {
                    let (Some(tier), Some(rarity), Some(id), Some(cor), Some(when)) = (
                        tier.parse::<u8>().ok().filter(|t| (1..=16).contains(t)),
                        MapRarity::parse(rar),
                        id.parse::<u8>().ok().filter(|v| *v <= 1),
                        cor.parse::<u8>().ok().filter(|v| *v <= 1),
                        when.parse::<u64>().ok(),
                    ) else { continue };
                    let (Some(ex), Some(low), Some(high), Some(sellers), Some(total)) = (
                        finite(ex).filter(|v| *v > 0.0),
                        finite(lo).filter(|v| *v > 0.0),
                        finite(hi).filter(|v| *v > 0.0),
                        sellers.parse::<u32>().ok(),
                        total.parse::<u64>().ok(),
                    ) else { continue };
                    let i = get_or(&mut st, lg);
                    st.leagues[i].anchors.push(Anchor {
                        tier,
                        rarity,
                        identified: id == 1,
                        corrupted: cor == 1,
                        when,
                        ex,
                        low,
                        high,
                        sellers,
                        total,
                    });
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
            let caps: Vec<String> = s.floor_caps.iter().map(|v| fmt_num(*v, 2)).collect();
            let base: Vec<String> = s.floor_base.iter().map(|v| fmt_num(*v, 2)).collect();
            let weights: Vec<String> = s.floor_weights.iter().map(|v| fmt_num(*v, 2)).collect();
            let _ = writeln!(o, "F\t{}\t{}\t{}", s.league, caps.join(","), fmt_num(s.load_cap, 2));
            let _ = writeln!(o, "G\t{}\t{}\t{}\t{}\t{}", s.league, base.join(","), weights.join(","), fmt_num(s.load_cap, 2), fmt_num(s.load_cap_t16, 2));
            for a in &s.anchors {
                let _ = writeln!(
                    o,
                    "A\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    s.league,
                    a.tier,
                    a.rarity.as_str(),
                    a.identified as u8,
                    a.corrupted as u8,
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
    /// с удалением лиг без свежих якорей (`EXPIRE`).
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

/// Уровень путевого камня (1..=16): у реальных карт PoE 2 он стоит в `base_en` (`Waystone (Tier 15)`).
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

pub fn div_ramp(x: f64, snap_div: f64, live_div: f64) -> f64 {
    let r = live_div / snap_div;
    let alpha = ((x.max(1e-9) / (0.25 * snap_div)).ln() / 8.0f64.ln()).clamp(0.0, 1.0);
    x * r.powf(alpha)
}

/// Мгновенная оценка карты только при высокой/средней уверенности по чистому якорю пола.
/// Во всех остальных случаях возвращает `None`, и оверлей сразу запускает точный живой поиск.
pub fn estimate_map(store: &Store, league: &str, it: &Item, live_divine: f32, now: u64) -> Option<MapEstimate> {
    if it.category != "Map" || it.mirrored || it.sanctified {
        return None;
    }
    // Любая карта с зачарованием (Delirious) или очернением (Abyssal) всегда идёт в живой поиск.
    if it.lines.iter().any(|l| matches!(l.kind, Kind::Enchant | Kind::Desecrated)) {
        return None;
    }
    let rarity = MapRarity::from_item(it.rarity)?;
    let tier = tier_of(it)?;
    let snap = store.get(league)?;

    let snap_div = snap.divine_ex as f64;
    let live_div = live_divine as f64;
    let div_display = if live_divine > 0.0 { live_divine } else { snap.divine_ex };
    let div_ratio = if live_div > 0.0 && snap_div > 0.0 { live_div / snap_div } else { 1.0 };
    let div_drift = (div_ratio - 1.0).abs();
    let use_ramp = live_div > 0.0 && snap_div > 0.0 && div_ratio > 0.15;

    let find = |t: u8, r: MapRarity, ident: bool, cor: bool| -> Option<&Anchor> {
        snap.anchors.iter().find(|a| {
            a.tier == t
                && a.rarity == r
                && a.identified == ident
                && a.corrupted == cor
                && a.sellers >= FEW
                && now.saturating_sub(a.when) < EXPIRE
        })
    };

    let finish = |a: &Anchor, ceiling: bool| -> Option<MapEstimate> {
        let (ex, lo, hi) = if use_ramp {
            (div_ramp(a.ex as f64, snap_div, live_div), div_ramp(a.low as f64, snap_div, live_div), div_ramp(a.high as f64, snap_div, live_div))
        } else {
            (a.ex as f64, a.low as f64, a.high as f64)
        };
        let age = now.saturating_sub(a.when);
        let spread = hi / lo.max(1e-6);
        let trust = if div_ratio <= 0.15 || age >= 16 * HOUR || div_drift > 0.35 || spread > 3.2 {
            1
        } else if age < 8 * HOUR && div_drift <= 0.20 && spread <= 1.8 {
            3
        } else {
            2
        };
        if trust < 2 {
            return None;
        }
        Some(MapEstimate {
            ex: ex as f32,
            low: lo as f32,
            high: hi as f32,
            trust: if ceiling { 2 } else { trust },
            ceiling,
            when: a.when,
            divine: div_display,
        })
    };

    // T1..T13 (чистые и осквернённые, без Enchant/Desecrated/mirrored/sanctified) -> ориентир по полу чистой T14 Rare.
    if tier <= 13 {
        return finish(find(14, MapRarity::Rare, true, false)?, true);
    }

    // Неопознанные карты: T14 -> ≤ пол T14; T15 / T16 Rare -> раздельные якоря clean / corrupted.
    if it.unidentified {
        if tier == 14 {
            return finish(find(14, MapRarity::Rare, true, false)?, true);
        }
        if rarity != MapRarity::Rare || !matches!(tier, 15 | 16) {
            return None;
        }
        return finish(find(tier, MapRarity::Rare, false, it.corrupted)?, false);
    }

    // Обычные и волшебные карты:
    // - T14 -> ≤ пол T14;
    // - чистые T15 Normal / Magic -> их собственные крафтовые якоря (15 ex / 6 ex);
    // - осквернённые T15 Normal / Magic (крафтить уже нельзя) -> ≤ пол осквернённой T15 Rare.
    if matches!(rarity, MapRarity::Normal | MapRarity::Magic) {
        if tier == 14 {
            return finish(find(14, MapRarity::Rare, true, false)?, true);
        }
        if tier != 15 {
            return None;
        }
        if it.corrupted {
            return finish(find(15, MapRarity::Rare, true, true)?, true);
        }
        return finish(find(15, rarity, true, false)?, false);
    }

    // Опознанные T14 / T15 / T16 Rare — умный порог превышения над 1-модовым базовым фоном (`G` + `F`).
    if !matches!(tier, 14..=16) {
        return None;
    }
    if it.map.iter().all(|&v| v == 0.0) {
        return None; // Защита от сбоя парсинга шапки
    }
    if (0..5).any(|k| it.map[k] > snap.floor_caps[k]) {
        return None;
    }
    let excess: f64 = (0..5)
        .map(|k| {
            let num = (it.map[k] - snap.floor_base[k]).max(0.0) as f64;
            let den = ((snap.floor_caps[k] - snap.floor_base[k]).max(1.0)) as f64;
            snap.floor_weights[k] as f64 * (num / den)
        })
        .sum();
    let cap_load = if tier == 16 { snap.load_cap_t16 } else { snap.load_cap } as f64;
    if excess > cap_load {
        return None;
    }
    if tier == 14 && it.corrupted {
        return finish(find(14, MapRarity::Rare, true, false)?, true);
    }
    finish(find(tier, MapRarity::Rare, true, it.corrupted)?, false)
}
