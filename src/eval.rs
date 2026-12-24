//! Предмет -> список строк-фильтров в том же порядке, что и в игре: свойства, гнёзда, руны,
//! умение, свойство базы, префиксы, суффиксы. Каждая строка — это фильтр trade2 с полями «мин» и «макс».

use crate::meta::{importance, shape, Class, Shape};
use crate::pack::{Pack, Stat};
use crate::parse::{is_weapon, Found, Item, Kind, Rarity};
use serde_json::{json, Map, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Тип предмета: точная база или любая вещь этого класса.
    Base,
    Rarity,
    /// «Можно изменить» / «Осквернён».
    Corrupted,
    /// Числовое поле trade2: группа фильтров и имя.
    Num(&'static str, &'static str),
    /// Один или несколько ID одного и того же стата (обычный / расколотый / очернённый).
    Stat(Vec<String>),
    /// Строка не распознана, искать по ней нельзя.
    Unknown,
}

/// Часть предмета. Порядок здесь — порядок на экране.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sect {
    Base,
    Info,
    Sockets,
    Props,
    Rune,
    Skill,
    Implicit,
    Prefix,
    Suffix,
    /// Свойства, у которых не известно, префикс это или суффикс (уникальные, обычное Ctrl+C).
    Other,
    Total,
    State,
}

/// Разброс, с которым свойство уникальной вещи выпадает: «56(50-70)%».
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Roll {
    pub lo: f32,
    pub hi: f32,
    /// Уровень умений: здесь важна каждая единица.
    pub level: bool,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub sect: Sect,
    pub text: String,
    /// Для строк вида «Качество: +20%» значение выделяется отдельно.
    pub val: String,
    pub target: Target,
    pub kind: Kind,
    pub tier: Option<(u32, u32)>,
    pub suffix: Option<bool>,
    pub value: Option<f32>,
    /// Важность 0..100, на экране показана как 0–10. Отрицательная — оценки нет.
    pub score: f32,
    pub lift: Option<f32>,
    pub on: bool,
    pub min: Option<f32>,
    pub max: Option<f32>,
    /// Меньше — лучше: по умолчанию ограничиваем сверху.
    pub upper: bool,
    /// Только у уникальных вещей и только если игра показала разброс (Ctrl+Alt+C).
    pub roll: Option<Roll>,
    /// Случайное свойство уникальной вещи (префикс, суффикс или вариант из списка): важно само его наличие.
    pub random: bool,
    pub decimal: bool,
    /// Уже учтён в DPS, защите или сумме сопротивлений.
    pub merged: bool,
    /// Спрятан под «Показать скрытые».
    pub hidden: bool,
}

pub const STRONG: f32 = 50.0;
/// Значение уникальной вещи считается удачным, если оно в верхней четверти разброса.
pub const LUCKY: f32 = 0.75;
/// Разброс меньше десятой части числа («98(95-100)») на цену не влияет.
const NARROW: f32 = 0.1;

impl Row {
    fn new(sect: Sect, text: String, target: Target) -> Row {
        Row { sect, text, val: String::new(), target, kind: Kind::Explicit, tier: None, suffix: None, value: None, score: -1.0, lift: None, on: false, min: None, max: None, upper: false, roll: None, random: false, decimal: false, merged: false, hidden: false }
    }

    pub fn is_mod(&self) -> bool {
        matches!(self.sect, Sect::Prefix | Sect::Suffix | Sect::Other)
    }

    pub fn strong(&self) -> bool {
        self.score >= STRONG && !self.merged && self.target != Target::Unknown
    }

    /// Насколько удачно выпало число: 0 — худшее из возможных, 1 — лучшее.
    pub fn luck(&self) -> Option<f32> {
        let (r, v) = (self.roll?, self.value?);
        let x = ((v - r.lo) / (r.hi - r.lo)).clamp(0.0, 1.0);
        Some(if self.upper { 1.0 - x } else { x })
    }

    /// Чем уникальная вещь отличается от других таких же. None — ничем, искать по строке незачем.
    fn stands_out(&self) -> Option<f32> {
        if !matches!(self.target, Target::Stat(_)) {
            return None;
        }
        let luck = self.luck();
        if self.random {
            return Some(1.0 + luck.unwrap_or(0.5));
        }
        let r = self.roll?;
        let spread = if r.level { 1.0 } else { ((r.hi - r.lo) / r.lo.abs().max(r.hi.abs())).min(1.0) };
        luck.filter(|l| *l >= LUCKY && spread >= NARROW).map(|l| l * (0.5 + 0.5 * spread))
    }

    /// Поставить границу от значения предмета с запасом: 0.1 — от 90%.
    /// У уникальных запас считается от разброса: 90% от «56(50-70)» пропустило бы почти любую вещь.
    fn bound(&mut self, slack: f32) {
        let Some(v) = self.value else { return };
        if let Some(r) = self.roll {
            let gap = (r.hi - r.lo) * slack;
            let near = |x: f32| if self.decimal { (x * 100.0).round() / 100.0 } else { x.round() };
            // граница не выходит за разброс и не отсекает сам предмет
            (self.min, self.max) = if self.upper { (None, Some(near((v + gap).min(r.hi)).max(v))) } else { (Some(near((v - gap).max(r.lo)).min(v)), None) };
            return;
        }
        if self.upper {
            self.max = Some((v + v.abs() * slack).ceil());
            self.min = None;
        } else {
            // у маленьких целых (+3 к уровню) запас отнял бы целый уровень, поэтому берём как есть
            self.min = Some(if !self.decimal && v.abs() <= 10.0 { v.floor() } else { round_min(v - v.abs() * slack, self.decimal) });
            self.max = None;
        }
    }

    /// На сколько меняет число один щелчок колеса.
    pub fn step(&self) -> f32 {
        let v = self.value.unwrap_or(1.0).abs();
        if self.decimal && v < 20.0 { 0.1 } else if v >= 400.0 { 10.0 } else if v >= 100.0 { 5.0 } else { 1.0 }
    }
}

/// Готовые режимы поиска.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Preset {
    /// Самое ценное по рынку, от 90% значений.
    #[default]
    Quick,
    /// Та же база, уровень предмета, гнёзда и всё, что нельзя получить обычным крафтом.
    Craft,
    /// Все аффиксы, не хуже этого предмета.
    Exact,
    /// Главное от 80% значений.
    Wide,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub rows: Vec<Row>,
    pub preset: Preset,
    pub category: Option<&'static str>,
    pub type_en: Option<String>,
    pub name_en: Option<String>,
    corrupted: bool,
    /// Строки выбрал игрок: ищем ровно по ним и мягче сами не делаем.
    pub strict: bool,
}

/// Что показывать в списке лотов.
#[derive(Clone, Debug, PartialEq)]
pub struct Shop {
    /// securable — мгновенный выкуп, online — продавец в сети, any — все.
    pub status: &'static str,
    /// Валюта цены: "" — любая.
    pub currency: &'static str,
    /// Когда выставлено: "" — в любое время.
    pub listed: &'static str,
}

impl Default for Shop {
    fn default() -> Self {
        Shop { status: "securable", currency: "", listed: "" }
    }
}

pub fn trade_category(c: &str) -> Option<&'static str> {
    Some(match c {
        "Amulet" => "accessory.amulet",
        "Belt" => "accessory.belt",
        "Ring" => "accessory.ring",
        "Body Armour" => "armour.chest",
        "Boots" => "armour.boots",
        "Gloves" => "armour.gloves",
        "Helmet" => "armour.helmet",
        "Quiver" => "armour.quiver",
        "Shield" | "TowerShield" => "armour.towershield",
        "Targe" => "armour.targe",
        "CrestShield" => "armour.crestshield",
        "Focus" => "armour.focus",
        "Buckler" => "armour.buckler",
        "Bow" => "weapon.bow",
        "Crossbow" => "weapon.crossbow",
        "Claw" => "weapon.claw",
        "Dagger" => "weapon.dagger",
        "One Hand Axe" => "weapon.oneaxe",
        "One Hand Mace" => "weapon.onemace",
        "One Hand Sword" => "weapon.onesword",
        "Two Hand Axe" => "weapon.twoaxe",
        "Two Hand Mace" => "weapon.twomace",
        "Two Hand Sword" => "weapon.twosword",
        "Spear" => "weapon.spear",
        "Flail" => "weapon.flail",
        "Sceptre" => "weapon.sceptre",
        "Staff" => "weapon.staff",
        "Warstaff" => "weapon.warstaff",
        "Wand" => "weapon.wand",
        "Talisman" => "weapon.talisman",
        "TrapTool" => "weapon.trap",
        "Jewel" => "jewel",
        "Flask" => "flask",
        "Charm" => "flask.charm",
        "TowerAugment" => "map.tablet",
        "Map" => "map.waystone",
        "Relic" => "sanctum.relic",
        _ => return None,
    })
}

fn is_caster(c: &str) -> bool {
    matches!(c, "Wand" | "Staff" | "Sceptre" | "Focus")
}

/// Вклад в сумму сопротивлений стихиям: сколько стихий покрывает стат.
pub fn ele_res(en: &str) -> f32 {
    match en {
        "#% to all Elemental Resistances" | "#% to All Resistances" => 3.0,
        "#% to Fire Resistance" | "#% to Cold Resistance" | "#% to Lightning Resistance" => 1.0,
        "#% to Fire and Lightning Resistances" | "#% to Fire and Cold Resistances" | "#% to Cold and Lightning Resistances" => 2.0,
        "#% to Fire and Chaos Resistances" | "#% to Cold and Chaos Resistances" | "#% to Lightning and Chaos Resistances" => 1.0,
        _ => 0.0,
    }
}

fn local_attack(en: &str) -> bool {
    matches!(
        en,
        "Adds # to # Physical Damage" | "Adds # to # Fire Damage" | "Adds # to # Cold Damage" | "Adds # to # Lightning Damage" | "Adds # to # Chaos Damage"
            | "#% increased Physical Damage" | "#% increased Attack Speed"
    )
}

fn local_defence(en: &str) -> bool {
    matches!(
        en,
        "# to Armour" | "# to Evasion Rating" | "# to maximum Energy Shield" | "#% increased Armour" | "#% increased Evasion Rating" | "#% increased Energy Shield"
            | "#% increased Armour and Energy Shield" | "#% increased Armour and Evasion" | "#% increased Evasion and Energy Shield" | "#% increased Armour, Evasion and Energy Shield"
    )
}

pub fn round_min(v: f32, decimal: bool) -> f32 {
    if decimal && v.abs() < 20.0 { (v * 10.0).floor() / 10.0 } else { v.floor() }
}

/// Текст аффикса без диапазонов: "34(30-39)%" -> "34%".
pub fn tidy(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(p) = rest.find('(') {
        let after_num = rest[..p].ends_with(|c: char| c.is_ascii_digit());
        match rest[p..].find(')') {
            Some(q) if after_num && rest[p + 1..p + q].chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | ',' | '+')) => {
                out.push_str(&rest[..p]);
                rest = &rest[p + q + 1..];
            }
            _ => {
                out.push_str(&rest[..=p]);
                rest = &rest[p + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Сумма сопротивлений стихиям важна настолько, насколько рынок ценит сами сопротивления.
fn res_score(class: Option<&Class>, sum: f32) -> f32 {
    const RES: [&str; 3] = ["stat_3372524247", "stat_4220027924", "stat_1671376347"];
    let w = RES.iter().map(|id| importance(class, id, "#% to Fire Resistance").0).sum::<f32>() / 3.0;
    ((w + 0.12) * (sum / 90.0).clamp(0.35, 1.25) * 100.0).clamp(15.0, 92.0)
}

/// Подставляет сумму вместо числа первого аффикса.
fn sum_text(s: &str, one: f32, sum: f32) -> String {
    let n = num(one.abs());
    if s.matches(&n).count() == 1 { s.replacen(&n, &num(sum.abs()), 1) } else { format!("{s} (Σ {})", num(sum)) }
}

/// Разброс свойства вместе с уже накопленным. None — число постоянное или больше не значит лучше.
fn roll_of(st: Stat, f: &Found, lo: f32, hi: f32) -> Option<Roll> {
    let (lo, hi) = (lo + f.lo, hi + f.hi);
    (hi - lo > 0.001 && st.better != 0).then(|| Roll { lo, hi, level: shape(st.en) == Shape::Level })
}

/// `slack` — запас: 0.1 значит искать от 90% значения предмета.
/// `class` — данные рынка по этому классу вещей; None, пока они не собраны.
pub fn plan(pack: &Pack, it: &Item, slack: f32, class: Option<&Class>) -> Plan {
    let ru = it.russian;
    let t = |r: &str, e: &str| if ru { r.to_string() } else { e.to_string() };
    let unique = it.rarity == Rarity::Unique;
    let category = trade_category(&it.category);
    let gear = category.is_some();
    let weapon = is_weapon(&it.category);
    let attack = weapon && !is_caster(&it.category) && it.aps > 0.0;
    let q20 = if it.corrupted || it.quality >= 20.0 { 1.0 } else { 1.2 / (1.0 + it.quality / 100.0) };
    let mut rows: Vec<Row> = vec![];

    // ---------------------------------------------------------------- шапка предмета
    if !it.base_en.is_empty() || it.unique_en.is_some() {
        rows.push(Row::new(Sect::Base, if unique { it.name.clone() } else { it.base.clone() }, Target::Base));
    }
    let num_row = |sect, text: String, val: String, group, key, v: f32| {
        let mut r = Row::new(sect, text, Target::Num(group, key));
        r.val = val;
        r.value = Some(v);
        r.min = Some(v);
        r
    };
    if gear && !it.is_gem {
        let mut r = Row::new(Sect::Info, t("Редкость предмета:", "Item rarity:"), Target::Rarity);
        r.val = match it.rarity {
            Rarity::Normal => t("Обычный", "Normal"),
            Rarity::Magic => t("Волшебный", "Magic"),
            Rarity::Rare => t("Редкий", "Rare"),
            Rarity::Unique => t("Уникальный", "Unique"),
            _ => String::new(),
        };
        rows.push(r);
    }
    if it.ilvl > 0 && it.category != "Map" {
        rows.push(num_row(Sect::Info, t("Уровень предмета:", "Item level:"), it.ilvl.to_string(), "type_filters", "ilvl", it.ilvl as f32));
    }
    if it.req_level > 0 {
        let mut r = num_row(Sect::Info, t("Требует уровень:", "Requires level:"), it.req_level.to_string(), "req_filters", "lvl", it.req_level as f32);
        (r.max, r.min, r.upper) = (r.min, None, true);
        rows.push(r);
    }
    if it.map_tier > 0 {
        let mut r = num_row(Sect::Info, t("Уровень путевого камня:", "Waystone tier:"), it.map_tier.to_string(), "map_filters", "map_tier", it.map_tier as f32);
        r.max = r.min;
        rows.push(r);
    }
    if it.gem_level > 0 {
        rows.push(num_row(Sect::Info, t("Уровень камня:", "Gem level:"), it.gem_level.to_string(), "misc_filters", "gem_level", it.gem_level as f32));
    }
    if it.sockets > 0 {
        let (g, k) = if it.is_gem { ("misc_filters", "gem_sockets") } else { ("equipment_filters", "rune_sockets") };
        rows.push(num_row(Sect::Sockets, t("Гнёзда:", "Sockets:"), it.sockets.to_string(), g, k, it.sockets as f32));
    }

    // ---------------------------------------------------------------- характеристики
    if it.quality > 0.0 {
        rows.push(num_row(Sect::Props, t("Качество:", "Quality:"), format!("+{}%", num(it.quality)), "type_filters", "quality", it.quality));
    }
    let mut prop = |text: String, key: &'static str, v: f32, unit: &str, decimal: bool, score: f32| {
        if v > 0.0 {
            let mut r = num_row(Sect::Props, text, format!("{}{unit}", if decimal { format!("{v:.2}") } else { num(v) }), "equipment_filters", key, v);
            r.decimal = decimal || v < 20.0;
            r.score = score;
            rows.push(r);
        }
    };
    if attack && !it.unidentified {
        let (p, e) = (it.phys * it.aps * q20, it.ele * it.aps);
        let all = p + e + it.chaos * it.aps;
        let lead = if p >= all * 0.7 { "pdps" } else if e >= all * 0.7 { "edps" } else { "dps" };
        // насколько DPS похож на дорогие вещи этого класса
        let rank = class.and_then(|c| c.power_at(all)).map_or(60.0, |x| (38.0 + 34.0 * x).clamp(20.0, 92.0));
        let sc = |k: &str| if k == lead { rank } else { rank * 0.6 };
        prop(t("УВС:", "DPS:"), "dps", all, "", false, sc("dps"));
        prop(t("Физический УВС:", "Physical DPS:"), "pdps", p, "", false, sc("pdps"));
        prop(t("Стихийный УВС:", "Elemental DPS:"), "edps", e, "", false, sc("edps"));
        prop(t("Шанс крит. попадания:", "Critical hit chance:"), "crit", it.crit, "%", true, -1.0);
        prop(t("Атак в секунду:", "Attacks per second:"), "aps", it.aps, "", true, -1.0);
    }
    if gear && !weapon {
        let sum = (it.armour + it.evasion + it.es) * q20;
        let rank = class.and_then(|c| c.power_at(sum)).map(|x| (38.0 + 34.0 * x).clamp(20.0, 90.0));
        for (key, v, base, name) in [
            ("ar", it.armour, it.base_armour[0], t("Броня:", "Armour:")),
            ("ev", it.evasion, it.base_armour[1], t("Уклонение:", "Evasion:")),
            ("es", it.es, it.base_armour[2], t("Энергетический щит:", "Energy shield:")),
        ] {
            // чистая база при 20% качества даёт 1.2, хороший крафт от 2
            let gain = if base > 0.0 { v * q20 / (base * 1.2) } else { 1.0 };
            prop(name, key, v * q20, "", false, rank.unwrap_or((30.0 + (gain - 1.0) * 32.0).clamp(18.0, 88.0)));
        }
        prop(t("Шанс блока:", "Block chance:"), "block", it.block, "%", false, -1.0);
    }
    prop(t("Дух:", "Spirit:"), "spirit", it.spirit, "", false, -1.0);

    // ---------------------------------------------------------------- свойства
    let (mut res_sum, mut res_parts) = (0.0, 0);
    for l in &it.lines {
        let sect = match (l.kind, l.suffix) {
            (Kind::Rune, _) => Sect::Rune,
            (Kind::Skill, _) => Sect::Skill,
            (Kind::Implicit | Kind::Enchant, _) => Sect::Implicit,
            (_, Some(false)) => Sect::Prefix,
            (_, Some(true)) => Sect::Suffix,
            _ => Sect::Other,
        };
        let mut r = Row::new(sect, tidy(&l.text), Target::Unknown);
        (r.kind, r.suffix, r.tier) = (l.kind, l.suffix, l.tier.map(|t| (t, 0)));
        let Some(f) = &l.found else {
            r.hidden = true;
            rows.push(r);
            continue;
        };
        let st = pack.stat_at(f.off);
        let mut ids: Vec<String> = vec![];
        if l.kind.is_affix() {
            ids.extend(st.id("explicit").map(str::to_string));
        }
        for id in [st.id(l.kind.id()), f.twin.and_then(|t| pack.stat_at(t).id(l.kind.id()))].into_iter().flatten() {
            if !ids.iter().any(|i| i == id) {
                ids.push(id.into())
            }
        }
        if ids.is_empty() {
            ids.extend(st.ids.split(' ').next().map(str::to_string));
        }
        if f.option != 0 {
            ids.iter_mut().filter(|i| !i.contains('|')).for_each(|i| *i = format!("{i}|{}", f.option));
        }
        if let (Some(v), k) = (f.value, ele_res(st.en)) {
            if k > 0.0 && l.kind != Kind::Rune {
                res_sum += k * v;
                res_parts += 1;
            }
        }

        // одинаковые статы из двух аффиксов на сайте складываются в одно число
        if l.kind.is_affix() && f.option == 0 {
            if let Some(old) = rows.iter_mut().find(|r| r.kind.is_affix() && matches!(&r.target, Target::Stat(o) if o[0] == ids[0])) {
                if let (Some(a), Some(b)) = (old.value, f.value) {
                    old.value = Some(a + b);
                    old.text = sum_text(&old.text, a, a + b);
                    old.score = (old.score + 6.0).min(100.0);
                    if unique {
                        // разброс складывается вместе с числами; у строки без разброса он нулевой
                        let (lo, hi) = old.roll.map_or((a, a), |r| (r.lo, r.hi));
                        old.roll = roll_of(st, f, lo, hi);
                        old.random |= l.suffix.is_some();
                        old.score = old.luck().map_or(-1.0, |x| x * 100.0);
                    }
                    continue;
                }
            }
        }

        let tiers = if l.kind.is_affix() && !unique { pack.tiers(it.tagset, &ids[0]) } else { vec![] };
        let count = tiers.len() as u32;
        let tier = l.tier.or_else(|| {
            // обычное Ctrl+C тира не показывает, определяем по числу
            let v = f.value?;
            tiers.iter().position(|r| v >= r.0 - 0.01).map(|p| p as u32 + 1)
        });
        // Важность задаёт рынок, тир её только немного поправляет.
        let (w, lift) = if l.kind.is_affix() { importance(class, &ids[0], st.en) } else { (importance(None, &ids[0], st.en).0, None) };
        let q = match (tier, count) {
            (Some(t), n) if n > 1 => 1.0 - (t.min(n) - 1) as f32 / (n - 1) as f32,
            (Some(1), _) => 1.0,
            (Some(t), _) => (1.0 - (t - 1) as f32 * 0.14).max(0.0),
            _ if shape(st.en) != Shape::Number => 1.0,
            _ => 0.6,
        };
        r.score = w * (0.72 + 0.28 * q) * 100.0;
        match l.kind {
            Kind::Implicit => r.score *= 0.55,
            Kind::Skill => r.score = 46.0,
            Kind::Rune => r.score *= 0.3, // руну может вставить любой
            _ => {}
        }
        r.merged = !unique && l.kind.is_affix() && ((attack && local_attack(st.en)) || (gear && !weapon && local_defence(st.en)));
        r.target = Target::Stat(ids);
        r.tier = tier.map(|t| (t, count));
        r.lift = lift;
        r.upper = st.better < 0;
        r.decimal = f.decimal;
        r.value = f.value.filter(|_| f.option == 0);
        if unique && (l.kind.is_affix() || l.kind == Kind::Implicit && st.id("implicit").is_some()) {
            // у уникальной вещи набор свойств известен заранее, оценка строки — насколько удачно выпало число
            r.roll = r.value.and_then(|_| roll_of(st, f, 0.0, 0.0));
            // свойство с вариантом («Наследие золота») тоже выпадает случайно из списка
            r.random = l.kind.is_affix() && (l.suffix.is_some() || f.option != 0);
            r.score = r.luck().map_or(-1.0, |x| x * 100.0);
        }
        rows.push(r);
    }

    // ---------------------------------------------------------------- итоги
    if !unique && res_parts >= 2 && res_sum > 0.0 {
        let mut r = Row::new(Sect::Total, t("Сумма сопротивлений стихиям:", "Total elemental resistance:"), Target::Stat(vec!["pseudo.pseudo_total_elemental_resistance".into()]));
        r.val = format!("{}%", num(res_sum));
        r.value = Some(res_sum);
        r.score = res_score(class, res_sum);
        rows.push(r);
        // «огонь и хаос» остаётся отдельно: хаос в сумму стихий не входит
        for l in it.lines.iter().filter_map(|l| l.found.as_ref()) {
            let st = pack.stat_at(l.off);
            if ele_res(st.en) > 0.0 && !st.en.contains("Chaos") {
                for r in rows.iter_mut().filter(|r| r.is_mod()) {
                    if matches!(&r.target, Target::Stat(i) if st.ids.split(' ').any(|x| i[0] == x)) {
                        r.merged = true
                    }
                }
            }
        }
    }
    let crafted = it.lines.iter().filter(|l| l.kind == Kind::Crafted).count();
    if crafted > 0 {
        let mut r = Row::new(Sect::Total, t("Ремесленных свойств:", "Crafted modifiers:"), Target::Stat(vec!["pseudo.pseudo_number_of_crafted_mods".into()]));
        r.val = crafted.to_string();
        r.value = Some(crafted as f32);
        rows.push(r);
    }
    if gear || it.is_gem || unique {
        rows.push(Row::new(Sect::State, if it.corrupted { t("Осквернён", "Corrupted") } else { t("Можно изменить", "Modifiable") }, Target::Corrupted));
    }
    rows.sort_by_key(|r| r.sect); // порядок внутри части остаётся как в игре

    let mut p = Plan { rows, preset: Preset::Quick, category, type_en: None, name_en: it.unique_en.clone(), corrupted: it.corrupted, strict: false };
    p.type_en = if !it.base_en.is_empty() { Some(it.base_en.clone()) } else if it.is_gem && it.base.is_ascii() { Some(it.base.clone()) } else { None };
    p.apply(it, Preset::Quick, slack);
    p
}

/// Дешёвые расходники ищем просто по типу, аффиксы почти не влияют на цену.
fn by_type(c: &str) -> bool {
    matches!(c, "Map" | "Charm" | "Flask")
}

pub fn num(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 { format!("{}", v.round() as i64) } else { format!("{v:.1}") }
}

impl Plan {
    /// Включить режим: заново выбрать строки и границы.
    pub fn apply(&mut self, it: &Item, preset: Preset, slack: f32) {
        self.preset = preset;
        self.strict = preset == Preset::Exact;
        let slack = match preset {
            Preset::Exact => 0.0,
            Preset::Wide => slack.max(0.1) * 2.0,
            _ => slack,
        };
        let plain = matches!(it.rarity, Rarity::Normal | Rarity::Magic);
        let unique = it.rarity == Rarity::Unique;
        let simple = by_type(&it.category);
        // вещи, у которых база сама по себе определяет, что это такое
        let narrow = plain || unique || it.unidentified || self.category.is_none() || matches!(it.category.as_str(), "Jewel" | "Charm" | "Flask" | "TowerAugment" | "Map" | "Relic");
        let limit = match (preset, it.rarity) {
            (_, Rarity::Unique) | (Preset::Craft, _) => 0,
            _ if simple => 0,
            (Preset::Wide, _) => 3,
            (_, Rarity::Magic) => 2,
            _ => 5,
        };

        // У вещи с несколькими особыми свойствами цену делают они, а не DPS: с ним почти ничего не найдётся.
        let special = self.rows.iter().filter(|r| r.strong() && matches!(r.target, Target::Stat(_)) && r.score >= 68.0).count();
        let mut best: Vec<usize> = (0..self.rows.len())
            .filter(|i| {
                let r = &self.rows[*i];
                r.strong() && !(r.sect == Sect::Props && special >= 3)
            })
            .collect();
        best.sort_by(|a, b| self.rows[*b].score.total_cmp(&self.rows[*a].score));
        best.truncate(limit);
        if best.is_empty() && limit > 0 && !it.unidentified && matches!(it.rarity, Rarity::Rare | Rarity::Magic) {
            let mut any: Vec<usize> = (0..self.rows.len()).filter(|i| self.rows[*i].score > 0.0 && !self.rows[*i].merged && self.rows[*i].kind != Kind::Rune).collect();
            any.sort_by(|a, b| self.rows[*b].score.total_cmp(&self.rows[*a].score));
            any.truncate(2);
            best = any;
        }

        if unique {
            // Обычный экземпляр ищем по имени, удачный — ещё и по тем числам, которые у него лучше, чем у других.
            let mut out: Vec<(usize, f32)> = match preset {
                Preset::Craft => vec![],
                Preset::Exact => (0..self.rows.len()).filter(|i| self.rows[*i].roll.is_some() || self.rows[*i].random).map(|i| (i, 0.0)).collect(),
                _ => self.rows.iter().enumerate().filter_map(|(i, r)| Some((i, r.stands_out()?))).collect(),
            };
            if preset != Preset::Exact {
                out.sort_by(|a, b| b.1.total_cmp(&a.1));
                out.truncate(3);
            }
            best = out.into_iter().map(|x| x.0).collect();
        }

        for (i, r) in self.rows.iter_mut().enumerate() {
            let exact_mod = preset == Preset::Exact && !unique && !simple;
            r.on = match &r.target {
                Target::Unknown => false,
                Target::Base => narrow || matches!(preset, Preset::Craft | Preset::Exact),
                Target::Rarity => !unique,
                Target::Corrupted => it.corrupted && preset == Preset::Exact || !it.corrupted && it.category != "Map",
                Target::Num(_, "ilvl") => matches!(preset, Preset::Craft | Preset::Exact) || (it.rarity == Rarity::Normal && it.ilvl >= 80),
                Target::Num(_, "rune_sockets") => it.sockets > 2 && preset != Preset::Wide,
                Target::Num(_, "gem_sockets") => it.sockets >= 4,
                Target::Num(_, "gem_level") => it.gem_level >= 18 || preset == Preset::Exact,
                Target::Num(_, "quality") => if it.is_gem { it.quality >= 20.0 } else { it.quality > 20.0 && (plain || preset != Preset::Quick) },
                Target::Num(_, "map_tier") => it.base_en.is_empty(),
                Target::Num(_, "pdps" | "edps" | "ar" | "ev" | "es") if exact_mod => true,
                Target::Num(..) => best.contains(&i),
                Target::Stat(_) if exact_mod => r.is_mod() && !r.merged,
                // для крафта важно то, чего самому не сделать: расколотое, особые эффекты, умение, свойство базы
                Target::Stat(ids) if preset == Preset::Craft => {
                    r.kind == Kind::Fractured || matches!(r.sect, Sect::Skill | Sect::Implicit) || (r.is_mod() && r.score >= 68.0 && r.value.is_none() && !ids.is_empty())
                }
                Target::Stat(_) => best.contains(&i),
            };
            match r.target {
                // эти числа без запаса: гнёзда, уровни и качество либо есть, либо нет
                Target::Num(_, "ilvl" | "rune_sockets" | "gem_sockets" | "gem_level" | "quality" | "lvl" | "map_tier") => {}
                _ if r.sect == Sect::Skill || (preset == Preset::Craft && r.sect == Sect::Implicit) => r.bound(0.0),
                _ => r.bound(slack),
            }
        }
    }

    pub fn active(&self) -> usize {
        self.rows.iter().filter(|r| r.on && matches!(r.target, Target::Stat(_) | Target::Num(..))).count()
    }

    fn on(&self, t: Target) -> bool {
        self.rows.iter().any(|r| r.on && r.target == t)
    }

    /// Нечего отправлять: предмет не опознан ни по имени, ни по типу.
    pub fn searchable(&self) -> bool {
        self.name_en.is_some() || self.type_en.is_some() || (self.category.is_some() && self.active() > 0)
    }

    /// Сколько ступеней мягкости разрешено этому поиску.
    pub fn levels(&self) -> u8 {
        if self.strict { 1 } else { 3 }
    }

    /// `level` — насколько мягко искать: 0 — всё как отмечено; 1 — можно без одного стата и без гнёзд, УВС и защита от 85%;
    /// 2 — только два главных стата, УВС и защита от 70%, а уникальная вещь — просто по имени, без значений.
    pub fn query(&self, it: &Item, shop: &Shop, level: u8) -> Value {
        let mut filters: Vec<Value> = vec![];
        // Стат, у которого несколько ID (обычный или ремесленный). Все они лежат в одной группе «не меньше стольких-то»:
        // отдельная группа на каждый стоит на trade2 около 12 единиц сложности из примерно 50 разрешённых.
        let mut either: Vec<Value> = vec![];
        let mut pairs = 0;
        let mut f: Map<String, Value> = Map::new();
        let mut put = |g: &str, k: &str, v: Value| {
            f.entry(g).or_insert_with(|| json!({"filters": {}}))["filters"][k] = v;
        };
        let mut rows: Vec<&Row> = self.rows.iter().filter(|r| r.on).collect();
        if level == 2 {
            rows.sort_by(|a, b| b.score.total_cmp(&a.score));
        }
        for r in rows {
            let mut range = Map::new();
            for (k, v) in [("min", r.min), ("max", r.max)] {
                if let Some(v) = v {
                    range.insert(k.into(), number(v));
                }
            }
            match &r.target {
                Target::Num(..) if level > 0 && r.sect == Sect::Sockets && !it.is_gem => {}
                Target::Num(g, k) if level > 0 && r.sect == Sect::Props && !it.is_gem => {
                    // УВС и защиту не выбрасываем совсем: иначе к мечу на 700 подмешиваются мечи на 200
                    if let Some(v) = r.min {
                        put(g, k, json!({"min": number(round_min(v * if level == 1 { 0.85 } else { 0.7 }, r.decimal))}));
                    }
                }
                Target::Num(g, k) => {
                    if !range.is_empty() {
                        put(g, k, Value::Object(range))
                    }
                }
                Target::Stat(_) if level == 2 && it.rarity == Rarity::Unique => {}
                Target::Stat(_) if level == 2 && filters.len() + pairs >= 2 => {}
                Target::Stat(ids) if ids.len() == 1 => filters.push(json!({"id": ids[0], "value": range})),
                Target::Stat(ids) => {
                    pairs += 1;
                    either.extend(ids.iter().map(|i| json!({"id": i, "value": range})));
                }
                _ => {}
            }
        }
        let all = filters.len() + pairs;
        let stats = if level == 1 && all >= 2 {
            filters.append(&mut either);
            vec![json!({"type": "count", "value": {"min": all - 1}, "filters": filters})]
        } else {
            let mut s = vec![json!({"type": "and", "filters": filters})];
            if pairs > 0 {
                s.push(json!({"type": "count", "value": {"min": pairs}, "filters": either}));
            }
            s
        };

        let mut q = json!({"status": {"option": shop.status}, "stats": stats});
        if let Some(n) = &self.name_en {
            q["name"] = json!(n);
        }
        let by_base = self.name_en.is_some() || self.category.is_none() || self.on(Target::Base);
        match (&self.type_en, by_base, self.category) {
            (Some(b), true, _) => q["type"] = json!(b),
            (_, _, Some(c)) => put("type_filters", "category", json!({"option": c})),
            _ => {}
        }
        let unique = it.rarity == Rarity::Unique;
        if self.category.is_some() && !unique && !it.is_gem {
            // обычные, волшебные и редкие вещи сравнимы между собой, но не с уникальными
            let r = if self.on(Target::Rarity) && it.rarity == Rarity::Rare { "rare" } else { "nonunique" };
            put("type_filters", "rarity", json!({"option": r}));
            if !it.mirrored {
                put("misc_filters", "mirrored", json!({"option": "false"}));
            }
        }
        if self.on(Target::Corrupted) {
            put("misc_filters", "corrupted", json!({"option": if self.corrupted { "true" } else { "false" }}));
        }
        if it.unidentified {
            put("misc_filters", "identified", json!({"option": "false"}));
        }
        if !shop.currency.is_empty() {
            put("trade_filters", "price", json!({"option": shop.currency}));
        }
        if !shop.listed.is_empty() {
            put("trade_filters", "indexed", json!({"option": shop.listed}));
        }
        q["filters"] = Value::Object(f);
        json!({"query": q, "sort": {"price": "asc"}})
    }
}

fn number(v: f32) -> Value {
    if v.fract() == 0.0 { json!(v as i64) } else { json!((v as f64 * 100.0).round() / 100.0) }
}
