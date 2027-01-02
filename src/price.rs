//! Цены: таблица биржи (сайт Wraeclast Market, запасной вариант — почасовая биржа GGG)
//! и оценка предмета по списку лотов.

use crate::pack::{fnv, norm, Pack};
use serde::Deserialize;

/// Цены биржевых товаров в сферах возвышения. Имена хранятся хешами: 12 байт на товар.
#[derive(Clone, Default, Debug)]
pub struct Market {
    pub league: String,
    pub epoch: u64,
    pub divine: f32,
    pub chaos: f32,
    /// Курсы пришли из запасного источника (часовой срез GGG), а не с сайта.
    /// Не сохраняется в `prices.cache` ради обратной совместимости формата `P2M1`.
    pub fallback: bool,
    /// Знак минус у цены: штук продано так мало, что верить ей нельзя.
    items: Vec<(u64, f32)>,
}

/// Меньше стольких проданных штук — сделок мало.
const THIN_SITE: f32 = 20.0;
const THIN_HOUR: f64 = 5.0;

#[derive(Deserialize)]
struct SiteItem<'a> {
    #[serde(borrow)]
    name: std::borrow::Cow<'a, str>,
    price_ex: f32,
    /// Оборот в ex. Старый сайт мог его не присылать.
    total_vol_ex: Option<f32>,
}
#[derive(Deserialize)]
struct SiteBody<'a> {
    #[serde(borrow)]
    league: Option<std::borrow::Cow<'a, str>>,
    latest_epoch: Option<f64>,
    #[serde(borrow)]
    items: Vec<SiteItem<'a>>,
}

#[derive(Deserialize)]
struct GggMarket<'a> {
    #[serde(borrow)]
    league: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    volume_traded: std::collections::BTreeMap<std::borrow::Cow<'a, str>, f64>,
}
#[derive(Deserialize)]
struct GggBody<'a> {
    #[serde(borrow)]
    markets: Vec<GggMarket<'a>>,
}

const EX: &str = "Metadata/Items/Currency/CurrencyAddModToRare";
const DIV: &str = "Metadata/Items/Currency/CurrencyModValues";
const CHAOS: &str = "Metadata/Items/Currency/CurrencyRerollRare";

/// Цена, по которой ушла средняя по счёту штука: так же считает сайт. Все сделки (штук, цена) учитываются сразу,
/// главной пары валют нет, поэтому перевес в пару штук цену не меняет. Между соседними сделками цена плавная.
fn typical(mut all: Vec<(f64, f64)>) -> f64 {
    all.sort_by(|a, b| a.1.total_cmp(&b.1));
    let half = all.iter().map(|o| o.0).sum::<f64>() / 2.0;
    let (mut passed, mut prev) = (0.0, None::<(f64, f64)>);
    for (n, p) in all {
        let middle = passed + n / 2.0;
        if middle >= half {
            let Some((m, l)) = prev else { return p };
            return (l + (p.ln() - l) * (half - m) / (middle - m)).exp();
        }
        prev = Some((middle, p.ln()));
        passed += n;
    }
    prev.map_or(0.0, |x| x.1.exp())
}

impl Market {
    fn finish(mut self) -> Result<Market, String> {
        self.items.sort_by_key(|x| x.0);
        self.items.dedup_by_key(|x| x.0);
        self.divine = self.get("Divine Orb").unwrap_or(0.0);
        self.chaos = self.get("Chaos Orb").unwrap_or(0.0);
        if self.items.is_empty() || self.divine <= 0.0 {
            return Err("в ответе нет цен".into());
        }
        Ok(self)
    }

    /// Ответ сайта `/api/market-prices`.
    pub fn from_site(body: &[u8]) -> Result<Market, String> {
        let b: SiteBody = serde_json::from_slice(body).map_err(|e| e.to_string())?;
        let mut m = Market { league: b.league.unwrap_or_default().into_owned(), epoch: b.latest_epoch.unwrap_or(0.0) as u64, ..Default::default() };
        m.items = b.items.iter().filter(|i| i.price_ex > 0.0).map(|i| (fnv(&norm(&i.name)), if i.total_vol_ex.is_some_and(|v| v < i.price_ex * THIN_SITE) { -i.price_ex } else { i.price_ex })).collect();
        if !m.items.iter().any(|x| x.0 == fnv("exalted orb")) {
            m.items.push((fnv("exalted orb"), 1.0));
        }
        m.finish()
    }

    /// Час биржи GGG. Цена = сколько отдали / сколько получили за весь час.
    pub fn from_ggg(pack: &Pack, body: &[u8], league: &str, epoch: u64) -> Result<Market, String> {
        let b: GggBody = serde_json::from_slice(body).map_err(|e| e.to_string())?;
        let pairs: Vec<(&str, f64, &str, f64)> = b
            .markets
            .iter()
            .filter(|m| m.league.eq_ignore_ascii_case(league) && m.volume_traded.len() == 2)
            .filter_map(|m| {
                let mut i = m.volume_traded.iter();
                let (a, b) = (i.next()?, i.next()?);
                (*a.1 > 0.0 && *b.1 > 0.0).then_some((a.0.as_ref(), *a.1, b.0.as_ref(), *b.1))
            })
            .collect();
        let rate = |x: &str, y: &str| {
            pairs.iter().find_map(|p| if p.0 == x && p.2 == y { Some(p.3 / p.1) } else if p.2 == x && p.0 == y { Some(p.1 / p.3) } else { None })
        };
        let div = rate(DIV, EX).ok_or("нет курса божественной сферы")?;
        let chaos = rate(CHAOS, EX).or_else(|| rate(CHAOS, DIV).map(|r| r * div)).unwrap_or(0.0);
        let core = [(EX, 1.0), (DIV, div), (CHAOS, chaos)];
        let worth = |x: &str| core.iter().find(|c| c.0 == x).map(|c| c.1).filter(|v| *v > 0.0);
        // имя товара -> (продано штук, цена штуки); алиасы с общим именем объединяются детерминированно
        let mut offers: std::collections::HashMap<&str, Vec<(f64, f64)>> = Default::default();
        for &(a, va, b, vb) in &pairs {
            for (what, n, by, paid) in [(a, va, b, vb), (b, vb, a, va)] {
                if let (None, Some(w)) = (worth(what), worth(by)) {
                    if let Some(name) = pack.meta_name(what) {
                        offers.entry(name).or_default().push((n, paid * w / n));
                    }
                }
            }
        }
        let best = offers.into_iter().map(|(name, all)| {
            let sold: f64 = all.iter().map(|o| o.0).sum();
            let p = typical(all);
            (name, if sold < THIN_HOUR { -p } else { p })
        });
        let mut m = Market { league: league.into(), epoch, fallback: true, ..Default::default() };
        let core_named = core.iter().filter_map(|&(k, p)| Some((pack.meta_name(k)?, p)));
        m.items = core_named.chain(best).map(|(name, p)| (fnv(&norm(name)), p as f32)).collect();
        m.finish()
    }

    pub fn get(&self, name_en: &str) -> Option<f32> {
        let h = fnv(&norm(name_en));
        self.items.binary_search_by_key(&h, |x| x.0).ok().map(|i| self.items[i].1.abs()).filter(|v| *v > 0.0)
    }

    /// Цена есть, но сделок почти не было.
    pub fn thin(&self, name_en: &str) -> bool {
        let h = fnv(&norm(name_en));
        self.items.binary_search_by_key(&h, |x| x.0).is_ok_and(|i| self.items[i].1 < 0.0)
    }

    /// Курсы старше шести часов: биржа обновляется раз в час, значит, ни сайт, ни GGG давно не отвечали.
    pub fn old(&self, now: u64) -> bool {
        self.epoch > 0 && now.saturating_sub(self.epoch) > 6 * 3600
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Валюта лота trade2 -> сферы возвышения.
    pub fn to_ex(&self, pack: &Pack, amount: f32, currency: &str) -> Option<f32> {
        let one = match currency {
            "exalted" => 1.0,
            "divine" => self.divine,
            "chaos" => self.chaos,
            _ => self.get(pack.item(crate::pack::Ns::Item, &format!("tag:{currency}"))?.en)?,
        };
        (one > 0.0 && amount > 0.0).then_some(amount * one)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = format!("P2M1\n{}\n{}\n", self.league, self.epoch).into_bytes();
        for (h, p) in &self.items {
            v.extend(h.to_le_bytes());
            v.extend(p.to_le_bytes());
        }
        v
    }

    pub fn from_bytes(b: &[u8]) -> Option<Market> {
        let mut parts = b.splitn(4, |c| *c == b'\n');
        if parts.next()? != b"P2M1" {
            return None;
        }
        let league = String::from_utf8(parts.next()?.to_vec()).ok()?;
        let epoch = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
        let body = parts.next()?;
        if body.len() % 12 != 0 {
            return None;
        }
        let items = body.chunks_exact(12).map(|c| (u64::from_le_bytes(c[..8].try_into().unwrap()), f32::from_le_bytes(c[8..].try_into().unwrap()))).collect();
        Market { league, epoch, items, ..Default::default() }.finish().ok()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub amount: f32,
    pub currency: String,
    pub ex: Option<f32>,
    pub seller: String,
    /// Когда выставлен, секунды Unix.
    pub indexed: u64,
    pub ilvl: u32,
    pub dps: f32,
    /// Броня + уклонение + щит.
    pub defence: f32,
    /// Номера статов вещи.
    #[cfg_attr(not(test), allow(dead_code))]
    pub stats: Vec<u32>,
    /// Вся вещь — для просмотра лота.
    pub item: crate::lot::Lot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liquidity {
    /// Медианный возраст самых дешёвых лотов < 3 ч — активный рынок.
    Fast,
    /// 3–48 ч — обычный темп продаж.
    Normal,
    /// 48–72 ч — медленный рынок.
    Slow,
    /// >= 72 ч — лоты залежались.
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub ex: f32,
    pub low: f32,
    pub high: f32,
    /// Сколько разных продавцов в оценке.
    pub sellers: usize,
    /// Продавцов меньше `FEW`: это не оценка, а просто цены нескольких лотов от `low` до `high`.
    pub few: bool,
    /// 1 — низкая надёжность, 2 — средняя, 3 — высокая.
    pub trust: u8,
    /// Медианный возраст самых дешёвых лотов в часах (`None`, если нет данных `indexed` / `now == 0`).
    pub age_h: Option<u32>,
    /// Ступень скорости рынка по возрасту лотов.
    pub liquidity: Option<Liquidity>,
    /// >= 80% лотов стоят ровно за `1 div` и висят >= 48 ч при неоднородном рынке (стена заглушек).
    pub exact_1div_wall: bool,
    /// Самый дешёвый свежий лот (< 2 ч) заметно ниже залежавшейся стены (>= 12 ч): реальная нижняя граница сделки.
    pub clearing_low: Option<f32>,
}

/// С таким числом продавцов уже можно говорить о цене.
pub const FEW: usize = 5;
/// Оценка всегда считается по стольким самым дешёвым лотам: «Показать ещё» её не сдвигает.
pub const BASIS: usize = 20;

/// Точка на отсортированном списке: 0 — самый дешёвый, 1 — самый дорогой.
fn quantile(s: &[f32], q: f32) -> f32 {
    let p = q * (s.len() - 1) as f32;
    let i = p as usize;
    let next = s[(i + 1).min(s.len() - 1)];
    s[i] + (next - s[i]) * p.fract()
}

fn median_f32(vals: &mut [f32]) -> f32 {
    vals.sort_by(f32::total_cmp);
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        0.5 * (vals[mid - 1] + vals[mid])
    }
}

/// Оценка по самым дешёвым лотам (без учёта возраста `indexed`, для совместимости и тестов).
pub fn estimate(list: &[Listing], total: u64, relaxed: u8) -> Option<Estimate> {
    estimate_at(list, total, relaxed, 0)
}

/// Оценка по самым дешёвым лотам с анализом ликвидности по `Listing.indexed` относительно `now` (Unix сек).
/// 1. От одного продавца берём только самый дешёвый лот: иначе один человек задаёт цену.
/// 2. Цена — четверть списка снизу: по ней вещь реально купят, а не будут держать неделями.
/// 3. Возраст самых дешёвых лотов определяет ликвидность, стену заглушек `1 div` и сигнал `clearing_low`.
pub fn estimate_at(list: &[Listing], total: u64, relaxed: u8, now: u64) -> Option<Estimate> {
    struct Entry<'a> {
        ex: f32,
        age_h: Option<f32>,
        is_1div: bool,
        currency: &'a str,
    }
    // Сначала сортируем по цене, чтобы от каждого продавца гарантированно брать самый дешёвый лот.
    let mut ranked: Vec<(f32, &Listing)> = list.iter().filter_map(|l| l.ex.filter(|x| x.is_finite() && *x > 0.0).map(|x| (x, l))).collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut seen: Vec<&str> = vec![];
    let mut entries: Vec<Entry<'_>> = vec![];
    for (ex, l) in ranked {
        if l.seller.is_empty() || !seen.contains(&l.seller.as_str()) {
            if !l.seller.is_empty() {
                seen.push(&l.seller);
            }
            let age_h = if now > 0 && l.indexed > 0 && now.saturating_add(300) >= l.indexed {
                Some(now.saturating_sub(l.indexed) as f32 / 3600.0)
            } else {
                None
            };
            let is_1div = l.currency == "divine" && (l.amount - 1.0).abs() < 1e-6;
            entries.push(Entry { ex, age_h, is_1div, currency: l.currency.as_str() });
            if entries.len() >= BASIS {
                break;
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    let p: Vec<f32> = entries.iter().map(|e| e.ex).collect();
    let s = &p[..];
    let few = s.len() < FEW;
    let ex = quantile(s, 0.25);
    let (mut low, high) = if few { (s[0], s[s.len() - 1]) } else { (quantile(s, 0.1), quantile(s, 0.4)) };
    let spread = quantile(s, 0.6) / low.max(1e-6);
    let mut trust = match (s.len(), total) {
        _ if few || relaxed > 0 => 1, // это цена похожих вещей, а не такой же
        (8.., _) if spread <= 2.5 => 3,
        (5.., _) if spread <= 8.0 => 2,
        _ => 1,
    };

    let mut ages: Vec<f32> = entries.iter().filter_map(|e| e.age_h).collect();
    let (age_h, liquidity) = if ages.len() >= 3 {
        let med = median_f32(&mut ages);
        let liq = if med < 3.0 {
            Liquidity::Fast
        } else if med < 48.0 {
            Liquidity::Normal
        } else if med < 72.0 {
            Liquidity::Slow
        } else {
            Liquidity::Stale
        };
        (Some(med.round() as u32), Some(liq))
    } else {
        (None, None)
    };

    let one_div_share = entries.iter().filter(|e| e.is_1div).count() as f32 / entries.len() as f32;
    let has_ex_below = entries.iter().any(|e| e.currency == "exalted");
    // Стена заглушек `1 div` (не трогает честные 100/105/110 div и узкие однородные рынки без ex-лотов)
    let exact_1div_wall = one_div_share >= 0.80 && age_h.is_some_and(|h| h >= 48) && (spread > 1.5 || has_ex_below);

    // Сигнал `fresh_under_stale`: самый дешёвый лот свежий (< 2 ч), а стена от p25 и выше висит >= 12 ч.
    let mut clearing_low = None;
    let above: Vec<&Entry<'_>> = entries.iter().filter(|e| e.ex >= ex * 0.99).collect();
    if above.len() >= 2 {
        let mut above_prices: Vec<f32> = above.iter().map(|e| e.ex).collect();
        let above_ref = median_f32(&mut above_prices);
        let mut above_ages: Vec<f32> = above.iter().filter_map(|e| e.age_h).collect();
        if let Some(a0) = entries[0].age_h {
            if a0 < 2.0 && above_ages.len() >= 2 && median_f32(&mut above_ages) >= 12.0 {
                let p0 = entries[0].ex;
                if p0 >= 0.40 * above_ref && p0 < 0.85 * above_ref {
                    clearing_low = Some(p0);
                    low = low.min(p0);
                    trust = trust.min(2);
                }
            }
        }
    }

    if exact_1div_wall {
        trust = 1;
    } else if liquidity == Some(Liquidity::Stale) {
        trust = trust.min(2);
    }

    Some(Estimate {
        ex,
        low,
        high,
        sellers: s.len(),
        few,
        trust,
        age_h,
        liquidity,
        exact_1div_wall,
        clearing_low,
    })
}

/// 1234.5 -> "1235", 12.34 -> "12.3", 0.034 -> "0.034"
pub fn money(v: f32) -> String {
    let s = if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else if v >= 0.1 {
        format!("{v:.2}")
    } else {
        format!("{v:.4}")
    };
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').replace('.', ",") } else { s }
}

/// Крупная цена в удобной валюте: от одной божественной показываем в них.
pub fn pretty(ex: f32, divine: f32) -> (String, &'static str) {
    if divine > 0.0 && ex >= divine * 0.95 { (money(ex / divine), "div") } else { (money(ex), "ex") }
}

/// Диапазон цен в согласованной валюте: если верх >= 0,95 div и низ >= 0,50 div — обе границы в div (`0,9 – 1,1 div`).
pub fn pretty_pair(low: f32, high: f32, divine: f32) -> ((String, &'static str), (String, &'static str)) {
    let mut lo = if low.is_finite() { low.max(0.0) } else { 0.0 };
    let mut hi = if high.is_finite() { high.max(0.0) } else { 0.0 };
    if lo > hi {
        std::mem::swap(&mut lo, &mut hi);
    }
    if divine > 0.0 && hi >= divine * 0.95 && lo >= divine * 0.50 {
        ((money(lo / divine), "div"), (money(hi / divine), "div"))
    } else {
        (pretty(lo, divine), pretty(hi, divine))
    }
}
