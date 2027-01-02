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
    /// «Неопознан»: искать только неопознанные экземпляры или любые.
    Unidentified,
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
    /// Свободные слоты префиксов и суффиксов.
    Slots,
    Total,
    State,
}

/// Занятые и максимально допустимые слоты префиксов и суффиксов.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AffixSlots {
    pub used_p: u8,
    pub max_p: u8,
    pub used_s: u8,
    pub max_s: u8,
}

impl AffixSlots {
    pub fn open_total(&self) -> u8 {
        self.max_p.saturating_add(self.max_s).saturating_sub(self.used_p.saturating_add(self.used_s))
    }
    #[cfg(test)]
    pub fn open_p(&self) -> u8 {
        self.max_p.saturating_sub(self.used_p).min(self.open_total())
    }
    #[cfg(test)]
    pub fn open_s(&self) -> u8 {
        self.max_s.saturating_sub(self.used_s).min(self.open_total())
    }
}

/// Разброс, с которым свойство уникальной вещи выпадает: «56(50-70)%».
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Roll {
    pub lo: f32,
    pub hi: f32,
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
    /// Идентификатор `{ ... }`-аффикса (0 — без группировки): одинаковый у строк одного гибрида.
    pub mod_id: u16,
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
    /// Собственное свойство уникальной вещи: отмечаем все такие, как Overwolf (решение пользователя).
    pub own: bool,
    /// Из них постоянное: есть у каждого экземпляра, поэтому в точном поиске безвредно, а в мягком ничего не значит.
    pub fixed: bool,
    /// Вещь осквернена: любое её число, даже постоянное, могло измениться и выйти за обычный разброс.
    pub shaken: bool,
    pub decimal: bool,
    /// Уже учтён в DPS, защите или сумме сопротивлений.
    pub merged: bool,
    /// Спрятан под «Показать скрытые».
    pub hidden: bool,
}

pub const STRONG: f32 = 50.0;
/// Значение уникальной вещи считается удачным, если оно в верхней четверти разброса. На выбор строк не влияет,
/// только на то, чья это цена в общей базе: обычной вещи или удачной.
pub const LUCKY: f32 = 0.75;

impl Row {
    fn new(sect: Sect, text: String, target: Target) -> Row {
        Row { sect, text, val: String::new(), target, kind: Kind::Explicit, tier: None, suffix: None, mod_id: 0, value: None, score: -1.0, lift: None, on: false, min: None, max: None, upper: false, roll: None, random: false, own: false, fixed: false, shaken: false, decimal: false, merged: false, hidden: false }
    }

    /// Сумма по всей вещи: сопротивления или характеристики.
    pub fn is_sum(&self) -> bool {
        matches!(&self.target, Target::Stat(i) if i[0].starts_with("pseudo.pseudo_total_"))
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

    /// Строка уникальной вещи для мягкого поиска: границы шире на четверть разброса. None — число постоянное или слабое, цену оно
    /// не держит, а при поиске «хотя бы половина» под него подошла бы любая вещь.
    fn softer(&self) -> Option<(Option<f32>, Option<f32>)> {
        if self.fixed {
            return None;
        }
        let Some(r) = self.roll else { return Some((self.min, self.max)) };
        if !self.random && self.luck().is_some_and(|l| l < 0.5) {
            return None;
        }
        let gap = (r.hi - r.lo) * 0.25;
        let (lo, hi) = self.limits(r);
        let near = |x: f32| if self.decimal { (x * 100.0).round() / 100.0 } else { x.round() };
        Some((self.min.map(|m| near((m - gap).max(lo)).min(m)), self.max.map(|m| near((m + gap).min(hi)).max(m))))
    }

    /// Худшее и лучшее, что бывает у этого числа. Осквернение меняет числа до 22% в обе стороны.
    fn limits(&self, r: Roll) -> (f32, f32) {
        let k = if self.shaken { 0.22 } else { 0.0 };
        (r.lo - r.lo.abs() * k, r.hi + r.hi.abs() * k)
    }

    /// Поставить границу от значения предмета с запасом: 0.1 — от 90%.
    /// У уникальных запас двойной и считается от разброса: 90% от «56(50-70)» пропустило бы почти любую вещь.
    fn bound(&mut self, slack: f32) {
        let Some(v) = self.value else { return };
        // постоянное число у всех одинаковое, пока вещь не осквернена
        let slack = if self.fixed && !self.shaken { 0.0 } else { slack };
        if let Some(r) = self.roll {
            let gap = (r.hi - r.lo) * slack * 2.0;
            let (lo, hi) = self.limits(r);
            let near = |x: f32| if self.decimal { (x * 100.0).round() / 100.0 } else { x.round() };
            // граница не выходит за разброс и не отсекает сам предмет
            (self.min, self.max) = if self.upper { (None, Some(near((v + gap).min(hi)).max(v))) } else { (Some(near((v - gap).max(lo)).min(v)), None) };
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

/// Насколько близкие числа искать. Какие строки выбраны, режим не меняет.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Preset {
    /// Половина запаса: от 95% значений. Если точных лотов мало, ищем мягче сами.
    #[default]
    Quick,
    /// Не хуже этого предмета.
    Exact,
    /// Весь запас из настроек: от 90% значений.
    Wide,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub rows: Vec<Row>,
    pub slots: Option<AffixSlots>,
    pub preset: Preset,
    pub category: Option<&'static str>,
    pub type_en: Option<String>,
    pub name_en: Option<String>,
    corrupted: bool,
    /// Запас из настроек: 0.1 — «Расширенный» ищет от 90%.
    pub slack: f32,
    /// Обычное число гнёзд из `/api/uniques/v2` (если доступно).
    pub v2_usual: Option<i8>,
    /// Строки или числа менял игрок.
    pub chosen: bool,
    /// Игрок попросил показать похожие.
    pub similar: bool,
}

/// Что показывать в списке лотов.
#[derive(Clone, Debug, PartialEq)]
pub struct Shop {
    /// securable — мгновенный выкуп; online — личный обмен с продавцом, который в сети: отдельный режим на один предмет.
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

/// Такие вещи продают на бирже, а не лотами.
pub fn on_exchange(it: &Item) -> bool {
    it.unique_en.is_none() && (!it.is_gem || it.category.contains("Support")) && trade_category(&it.category).is_none()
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

/// Вклад в сумму характеристик. Сайт считает так же: «ко всем характеристикам» идёт за три.
pub fn attribute(en: &str) -> f32 {
    match en {
        "# to all Attributes" => 3.0,
        "# to Strength and Dexterity" | "# to Strength and Intelligence" | "# to Dexterity and Intelligence" => 2.0,
        "# to Strength" | "# to Dexterity" | "# to Intelligence" => 1.0,
        _ => 0.0,
    }
}

/// Стат, который уже сидит в итоговом числе вверху: какое это поле trade2.
fn inside(en: &str, it: &Item, attack: bool) -> Option<&'static str> {
    match en {
        "#% increased Block chance" if it.block > 0.0 => Some("block"),
        "#% increased Runic Ward" if it.ward > 0.0 => Some("ward"),
        "#% to Critical Hit Chance" if attack && it.crit > 0.0 => Some("crit"),
        "#% increased Spirit" | "# to Spirit" if it.spirit > 0.0 => Some("spirit"),
        _ => None,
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
fn res_score(class: Option<&Class>, name: Option<&str>, sum: f32) -> f32 {
    const RES: [&str; 3] = ["stat_3372524247", "stat_4220027924", "stat_1671376347"];
    let w = RES.iter().map(|id| importance(class, name, id, "#% to Fire Resistance").0).sum::<f32>() / 3.0;
    ((w + 0.12) * (sum / 75.0).sqrt().clamp(0.35, 1.25) * 100.0).clamp(15.0, 92.0)
}

/// Сумма характеристик: 60 — хорошее число для одной вещи.
fn attr_score(class: Option<&Class>, name: Option<&str>, sum: f32) -> f32 {
    const ATTR: [&str; 3] = ["stat_4080418644", "stat_3261801346", "stat_328541901"];
    let w = ATTR.iter().map(|id| importance(class, name, id, "# to Strength").0).sum::<f32>() / 3.0;
    (w * (sum / 60.0).sqrt().clamp(0.35, 1.25) * 100.0).clamp(15.0, 85.0)
}

/// Подставляет сумму вместо числа первого аффикса.
fn sum_text(s: &str, one: f32, sum: f32) -> String {
    let n = num(one.abs());
    if s.matches(&n).count() == 1 { s.replacen(&n, &num(sum.abs()), 1) } else { format!("{s} (Σ {})", num(sum)) }
}

/// Разброс свойства вместе с уже накопленным. None — число постоянное или больше не значит лучше.
fn roll_of(st: Stat, f: &Found, lo: f32, hi: f32) -> Option<Roll> {
    let (lo, hi) = (lo + f.lo, hi + f.hi);
    (hi - lo > 0.001 && st.better != 0).then(|| Roll { lo, hi })
}

/// `slack` — полный запас: 0.1 значит, что «Расширенный» ищет от 90% значения предмета, а «Быстрая цена» от 95%.
/// `class` — данные рынка по этому классу вещей; None, пока они не собраны.
pub fn plan(pack: &Pack, it: &Item, slack: f32, class: Option<&Class>) -> Plan {
    plan_with_sockets(pack, it, slack, class, None)
}

/// То же, что `plan()`, но с известным числом обычных гнёзд из `/api/uniques/v2`.
pub fn plan_with_sockets(pack: &Pack, it: &Item, slack: f32, class: Option<&Class>, v2_usual: Option<i8>) -> Plan {
    let ru = it.russian;
    let t = |r: &str, e: &str| if ru { r.to_string() } else { e.to_string() };
    let unique = it.rarity == Rarity::Unique;
    let category = trade_category(&it.category);
    let gear = category.is_some();
    let weapon = is_weapon(&it.category);
    let attack = weapon && !is_caster(&it.category) && it.aps > 0.0;
    // trade2 сравнивает неосквернённые вещи так, будто их довели до качества 20%, и числа здесь всегда такие же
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
    // Цену камня держат итоги из шапки, а не отдельные свойства. Эффективность на сайте лежит в поле map_magic_monsters.
    for (v, ru, en, key) in [
        (it.map[0], "Редкость предметов:", "Item rarity:", "map_iir"),
        (it.map[1], "Размер групп монстров:", "Pack size:", "map_packsize"),
        (it.map[2], "Редкость монстров:", "Monster rarity:", "map_rare_monsters"),
        (it.map[3], "Эффективность монстров:", "Monster effectiveness:", "map_magic_monsters"),
        (it.map[4], "Шанс выпадения камня:", "Waystone drop chance:", "map_bonus"),
    ] {
        if v > 0.0 {
            rows.push(num_row(Sect::Props, t(ru, en), format!("+{}%", num(v)), "map_filters", key, v));
        }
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
            let mut r = num_row(Sect::Props, text, format!("{}{unit}", if decimal { format!("{v:.2}") } else if v >= 100.0 { num(v.round()) } else { num(v) }), "equipment_filters", key, v);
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
        // барьер даёт сама основа, поэтому виден, но сам не отмечается; сайт тоже пересчитывает его на качество 20%
        prop(t("Рунический барьер:", "Runic ward:"), "ward", it.ward * q20, "", false, -1.0);
        prop(t("Шанс блока:", "Block chance:"), "block", it.block, "%", false, -1.0);
    }
    prop(t("Дух:", "Spirit:"), "spirit", it.spirit, "", false, -1.0);

    // ---------------------------------------------------------------- свойства
    let (mut res_sum, mut attr_sum) = (0.0, 0.0);
    // оценка итогов, в которых сидят аффиксы: «Шанс блока» важен настолько, насколько важен его аффикс
    let mut lent: Vec<(&str, f32)> = vec![];
    // дополнительные T1–T2 аффиксы, слившиеся в уже существующую строку (например, Merciless + Dictator's)
    let (mut extra_top, mut extra_merged_top) = ((0u8, 0u8), (0u8, 0u8));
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
        (r.kind, r.suffix, r.tier, r.mod_id) = (l.kind, l.suffix, l.tier.map(|t| (t, 0)), l.mod_id);
        let Some(f) = &l.found else {
            r.hidden = true;
            rows.push(r);
            continue;
        };
        let st = pack.stat_at(f.off);
        let mut ids: Vec<String> = vec![];
        // Код explicit на сайте сам находит и ремесленные, и расколотые, и очернённые свойства (проверено на живом trade2).
        // Добавлять их отдельными кодами нельзя: одно свойство засчитается дважды.
        let id_of = |off: u32| {
            let s = pack.stat_at(off);
            s.id("explicit").filter(|_| l.kind.is_affix()).or(s.id(l.kind.id()))
        };
        for id in [id_of(f.off), f.twin.and_then(id_of)].into_iter().flatten() {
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
        // Руны сайт тоже кладёт в эти суммы. Но у уникальной вещи ищем её собственные числа, а руну вставит любой:
        // с ней в сумме отсеялись бы все такие же вещи без руны.
        if let Some(v) = f.value.filter(|_| !(unique && l.kind == Kind::Rune)) {
            res_sum += ele_res(st.en) * v;
            attr_sum += attribute(st.en) * v;
        }

        // одинаковые статы из двух аффиксов на сайте складываются в одно число
        if l.kind.is_affix() && f.option == 0 {
            if let Some(old) = rows.iter_mut().find(|r| r.kind.is_affix() && matches!(&r.target, Target::Stat(o) if o[0] == ids[0])) {
                if let (Some(a), Some(b)) = (old.value, f.value) {
                    old.value = Some(a + b);
                    old.text = sum_text(&old.text, a, a + b);
                    old.decimal |= f.decimal;
                    old.score = (old.score + 6.0).min(100.0);
                    if !unique && l.tier.is_some_and(|t| t <= 2) {
                        let target = if old.score >= 58.0 { Some(&mut extra_top) } else if old.merged { Some(&mut extra_merged_top) } else { None };
                        if let Some(cnt) = target {
                            match l.suffix {
                                Some(false) => cnt.0 = cnt.0.saturating_add(1),
                                Some(true) => cnt.1 = cnt.1.saturating_add(1),
                                None => {}
                            }
                        }
                    }
                    if unique {
                        // разброс складывается вместе с числами; у строки без разброса он нулевой
                        let (lo, hi) = old.roll.map_or((a, a), |r| (r.lo, r.hi));
                        old.roll = roll_of(st, f, lo, hi);
                        old.random |= l.suffix.is_some();
                        old.fixed = old.fixed && l.suffix.is_none() && f.hi - f.lo <= 0.001;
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
        let (w, lift) = if l.kind.is_affix() { importance(class, category, &ids[0], st.en) } else { (importance(None, category, &ids[0], st.en).0, None) };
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
        let part = inside(st.en, it, attack).filter(|_| !unique && l.kind != Kind::Skill);
        if let Some(k) = part.filter(|_| l.kind.is_affix()) {
            lent.push((k, r.score));
        }
        r.merged = part.is_some() || !unique && l.kind != Kind::Skill && ((attack && local_attack(st.en)) || (gear && !weapon && local_defence(st.en)));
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
            r.own = true;
            r.fixed = it.detailed && !r.random && f.hi - f.lo <= 0.001;
        } else if unique && l.kind == Kind::Enchant && (f.option == 0 && it.corrupted || it.category == "Jewel") && st.id("enchant").is_some() {
            // добавлено осквернением или собственные чары самоцвета (Allocates на Megalomaniac).
            // Помазание амулета (option != 0 на Amulet) может сделать любой, его не отмечаем.
            (r.own, r.random, r.score) = (true, true, -1.0);
        } else if unique && l.kind == Kind::Skill {
            // умение дарует сама вещь, а его уровень у разных экземпляров разный
            (r.own, r.score) = (true, -1.0);
        }
        rows.push(r);
    }

    // ---------------------------------------------------------------- итоги
    for (k, score) in lent {
        for r in rows.iter_mut().filter(|r| matches!(r.target, Target::Num(_, x) if x == k)) {
            r.score = r.score.max(score);
        }
    }
    let totals: [(f32, fn(&str) -> bool, String, &str, &str, f32); 2] = [
        // «огонь и хаос» остаётся отдельно: хаос в сумму стихий не входит
        (res_sum, |en| ele_res(en) > 0.0 && !en.contains("Chaos"), t("Сумма сопротивлений стихиям:", "Total elemental resistance:"), "pseudo.pseudo_total_elemental_resistance", "%", res_score(class, category, res_sum)),
        (attr_sum, |en| attribute(en) > 0.0, t("Сумма характеристик:", "Total attributes:"), "pseudo.pseudo_total_attributes", "", attr_score(class, category, attr_sum)),
    ];
    for (sum, part, text, id, unit, score) in totals {
        if sum <= 0.0 {
            continue;
        }
        let weigh = |en: &str| if unit.is_empty() { attribute(en) } else { ele_res(en) };
        let mut roll = None;
        if unique {
            // У уникальной вещи сумма нужна, только когда она складывается из нескольких строк: «+7» базы и «+86»
            // свойства дают 279 характеристик. Одну строку точнее искать саму по себе, случайную — по её наличию.
            let of = |r: &Row| matches!(&r.target, Target::Stat(i) if it.lines.iter().filter_map(|l| l.found.as_ref()).map(|f| pack.stat_at(f.off)).any(|st| part(st.en) && st.ids.split(' ').any(|x| i[0] == x)));
            let parts: Vec<&Row> = rows.iter().filter(|r| r.sect != Sect::Total && r.kind != Kind::Rune && of(r)).collect();
            // При частичном раскрытии сумма не заменяет конкретные выпавшие свойства Бездны.
            if parts.len() < 2 || parts.iter().any(|r| r.random || (it.unrevealed > 0 && r.kind == Kind::Desecrated)) {
                continue;
            }
            let (lo, hi) = it.lines.iter().filter(|l| l.kind != Kind::Rune).filter_map(|l| l.found.as_ref()).map(|f| (weigh(pack.stat_at(f.off).en), f)).fold((0.0, 0.0), |(a, b), (k, f)| (a + k * f.lo, b + k * f.hi));
            roll = (hi - lo > 0.001).then_some(Roll { lo, hi });
        }
        let mut r = Row::new(Sect::Total, text, Target::Stat(vec![id.into()]));
        r.val = format!("{}{unit}", num(sum));
        r.value = Some(sum);
        r.roll = roll;
        r.own = unique;
        r.fixed = unique && it.detailed && roll.is_none();
        r.score = if unique { r.luck().map_or(-1.0, |x| x * 100.0) } else { score };
        rows.push(r);
        for l in it.lines.iter().filter_map(|l| l.found.as_ref()) {
            let st = pack.stat_at(l.off);
            if part(st.en) {
                for r in rows.iter_mut().filter(|r| r.sect != Sect::Total && !(unique && r.kind == Kind::Rune)) {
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
    let slots = affix_slots(pack, it);
    if let Some(sl) = slots {
        let open = sl.open_total();
        if open > 0 {
            let mut r = Row::new(Sect::Slots, t("Свободные аффиксы", "Open affixes"), Target::Stat(vec!["pseudo.pseudo_number_of_empty_affix_mods".into()]));
            r.value = Some(open as f32);
            r.min = Some(open as f32);
            rows.push(r);
        }
    }
    if gear || it.is_gem || unique {
        rows.push(Row::new(Sect::State, if it.corrupted { t("Осквернён", "Corrupted") } else { t("Можно изменить", "Modifiable") }, Target::Corrupted));
    }
    if it.unidentified {
        rows.push(Row::new(Sect::State, t("Неопознан", "Unidentified"), Target::Unidentified));
    }
    rows.sort_by_key(|r| r.sect); // порядок внутри части остаётся как в игре

    if unique && it.corrupted {
        rows.iter_mut().for_each(|r| r.shaken = r.own);
    }
    let mut p = Plan { rows, slots, preset: Preset::Quick, category, type_en: None, name_en: it.unique_en.clone(), corrupted: it.corrupted, slack, v2_usual, chosen: false, similar: false };
    p.type_en = if !it.base_en.is_empty() { Some(it.base_en.clone()) } else if it.is_gem && it.base.is_ascii() { Some(it.base.clone()) } else { None };
    p.pick(it, extra_top, extra_merged_top);
    // у уникальных и путевых камней пара единиц меняет цену в разы, поэтому первой идёт точная цена (решение пользователя)
    p.range(if unique || it.category == "Map" { Preset::Exact } else { Preset::Quick });
    p
}

/// Расклад занятых и свободных слотов для изменяемого волшебного или редкого предмета.
fn affix_slots(pack: &Pack, it: &Item) -> Option<AffixSlots> {
    if !it.detailed || it.corrupted || it.mirrored || it.sanctified || it.unidentified {
        return None;
    }
    let (used_p, used_s) = (it.prefixes?, it.suffixes?);
    trade_category(&it.category)?;
    if by_type(&it.category) {
        return None;
    }
    let (mut max_p, mut max_s) = match it.rarity {
        Rarity::Magic => (1i32, 1i32),
        Rarity::Rare if matches!(it.category.as_str(), "Jewel" | "TowerAugment" | "Relic") => (2i32, 2i32),
        Rarity::Rare => (3i32, 3i32),
        _ => return None,
    };
    for l in &it.lines {
        let Some(f) = &l.found else { continue };
        let Some(v) = f.value else { continue };
        let ids = pack.stat_at(f.off).ids;
        if ids.split(' ').any(|id| id.ends_with(".stat_3182714256")) {
            max_p += v.round() as i32;
        } else if ids.split(' ').any(|id| id.ends_with(".stat_718638445")) {
            max_s += v.round() as i32;
        }
    }
    Some(AffixSlots {
        used_p,
        max_p: max_p.clamp(0, u8::MAX as i32) as u8,
        used_s,
        max_s: max_s.clamp(0, u8::MAX as i32) as u8,
    })
}

/// Дешёвые расходники ищем просто по типу, аффиксы почти не влияют на цену.
fn by_type(c: &str) -> bool {
    matches!(c, "Map" | "Charm" | "Flask")
}

/// Какие строки программа выбрала у недавних предметов: тот же предмет не должен искаться по-разному
/// только потому, что за это время доизучился рынок.
#[derive(Default)]
pub struct Picks(Vec<(String, std::time::Instant, Vec<bool>)>);

impl Picks {
    pub fn settle(&mut self, key: String, p: &mut Plan, now: std::time::Instant) {
        self.0.retain(|x| now.duration_since(x.1) < crate::trade::Recent::KEEP);
        match self.0.iter().find(|x| x.0 == key) {
            Some(x) => p.mark(&x.2),
            None => self.0.push((key, now, p.marks())),
        }
    }
}

/// Скользящий срок действия временной памяти выбора (15 минут без обращений к группе).
pub const MEM_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Область действия запомненного выбора.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemScope {
    /// Только этот уникальный предмет (`unique_en`).
    Unique,
    /// Все предметы на той же базе (`base_en`, напр. все 3 вида Дланей на `Shrine Sceptre`).
    Base,
    /// Весь класс целиком (`category`, напр. все плитки `TowerAugment` или все путевые камни `Map`).
    Class,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemRarity {
    Unique,
    UniqueUnid,
    Gear,
    Gem,
}

impl MemRarity {
    fn of(it: &Item) -> Self {
        if it.is_gem || it.rarity == Rarity::Gem {
            Self::Gem
        } else if it.rarity == Rarity::Unique && it.unidentified {
            Self::UniqueUnid
        } else if it.rarity == Rarity::Unique {
            Self::Unique
        } else {
            Self::Gear
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MemTarget {
    Base,
    Rarity,
    /// Отдельно для осквернённых (`true`) и чистых (`false`) предметов.
    Corrupted(bool),
    Unidentified,
    Num(&'static str, &'static str),
    Stat(Vec<String>),
}

impl MemTarget {
    fn of(r: &Row, corrupted: bool) -> Option<Self> {
        match &r.target {
            Target::Base => Some(Self::Base),
            Target::Rarity => Some(Self::Rarity),
            Target::Corrupted => Some(Self::Corrupted(corrupted)),
            Target::Unidentified => Some(Self::Unidentified),
            Target::Num(g, k) => Some(Self::Num(g, k)),
            Target::Stat(ids) if !ids.is_empty() => Some(Self::Stat(ids.clone())),
            Target::Stat(_) | Target::Unknown => None,
        }
    }
}

/// Исходный автовыбор плана до наложения памяти выбора (чтобы считать дельту и уметь откатиться).
#[derive(Clone, Debug)]
pub struct Baseline {
    pub marks: Vec<bool>,
    pub preset: Preset,
}

impl Baseline {
    pub fn of(p: &Plan) -> Self {
        Self { marks: p.marks(), preset: p.preset }
    }
}

/// Снимок активного правила памяти выбора для отображения в интерфейсе.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemSnap {
    pub scope: MemScope,
    pub can_cycle: bool,
    pub pinned: bool,
    /// Осталось минут до автосброса (1..=15), если не закреплено.
    pub mins_left: u8,
    /// Изменило ли правило хотя бы одну строку или режим на текущем предмете.
    pub applied: bool,
}

#[derive(Clone, Debug)]
struct MemRule {
    league: String,
    rarity: MemRarity,
    scope: MemScope,
    key: String,
    /// Явные отклонения от автовыбора: (цель строки, нужное состояние on/off).
    rows: Vec<(MemTarget, bool)>,
    /// Явно выбранный режим диапазона, если отличается от стандартного.
    preset: Option<Preset>,
    used: std::time::Instant,
    pinned: bool,
}

/// Временная память выбора пользователя (только в RAM): запоминает дельту строк и режим
/// для однотипных предметов (по базе для уников/вещей, по классу для плиток/карт/флаконов).
#[derive(Default)]
pub struct ChoiceMemory {
    rules: Vec<MemRule>,
}

impl ChoiceMemory {
    /// Единый ключ класса для `MemScope::Class`: объединяет технические синонимы в `pack.bin`.
    pub fn class_key(cat: &str) -> &str {
        match cat {
            "TowerShield" => "Shield",
            "UtilityFlask" => "Charm",
            "Active Skill Gem" | "MetaSkillGem" => "SkillGem",
            other => other,
        }
    }

    fn has_filters(plan: &Plan) -> bool {
        plan.rows.iter().any(|r| !matches!(r.target, Target::Base | Target::Unknown))
    }

    pub fn default_scope(it: &Item) -> Option<MemScope> {
        let by_class = matches!(
            it.category.as_str(),
            "TowerAugment" | "Map" | "Flask" | "Charm" | "UtilityFlask" | "Relic" | "MiscMapItem" | "Active Skill Gem" | "MetaSkillGem"
        ) || (it.category == "Jewel" && it.rarity != Rarity::Unique)
            || it.is_gem;
        if by_class && !it.category.is_empty() {
            return Some(MemScope::Class);
        }
        if !it.base_en.is_empty() {
            return Some(MemScope::Base);
        }
        if !it.category.is_empty() {
            return Some(MemScope::Class);
        }
        if it.rarity == Rarity::Unique && it.unique_en.as_deref().is_some_and(|s| !s.is_empty()) {
            return Some(MemScope::Unique);
        }
        None
    }

    pub fn scopes_for(it: &Item) -> Vec<MemScope> {
        let mut out = Vec::with_capacity(3);
        if it.rarity == Rarity::Unique && it.unique_en.as_deref().is_some_and(|s| !s.is_empty()) {
            out.push(MemScope::Unique);
        }
        if !it.base_en.is_empty() {
            out.push(MemScope::Base);
        }
        if !it.category.is_empty() {
            out.push(MemScope::Class);
        }
        out
    }

    fn scope_key(it: &Item, scope: MemScope) -> Option<&str> {
        match scope {
            MemScope::Unique if it.rarity == Rarity::Unique => it.unique_en.as_deref().filter(|s| !s.is_empty()),
            MemScope::Unique => None,
            MemScope::Base => (!it.base_en.is_empty()).then_some(it.base_en.as_str()),
            MemScope::Class => (!it.category.is_empty()).then(|| Self::class_key(&it.category)),
        }
    }

    fn prune(&mut self, now: std::time::Instant) {
        self.rules.retain(|r| r.pinned || now.saturating_duration_since(r.used) < MEM_TTL);
    }

    fn mins_left(rule: &MemRule, now: std::time::Instant) -> u8 {
        if rule.pinned {
            return 0;
        }
        let rem = MEM_TTL.saturating_sub(now.saturating_duration_since(rule.used)).as_secs();
        ((rem + 59) / 60).clamp(1, 15) as u8
    }

    fn snap(rule: &MemRule, it: &Item, now: std::time::Instant, applied: bool) -> MemSnap {
        MemSnap {
            scope: rule.scope,
            can_cycle: Self::scopes_for(it).len() > 1,
            pinned: rule.pinned,
            mins_left: Self::mins_left(rule, now),
            applied,
        }
    }

    fn find_exact(&self, league: &str, rarity: MemRarity, scope: MemScope, key: &str) -> Option<usize> {
        self.rules.iter().position(|r| r.league == league && r.rarity == rarity && r.scope == scope && r.key == key)
    }

    fn find_best(&self, league: &str, it: &Item) -> Option<usize> {
        let rarity = MemRarity::of(it);
        for scope in [MemScope::Unique, MemScope::Base, MemScope::Class] {
            if let Some(key) = Self::scope_key(it, scope) {
                if let Some(i) = self.find_exact(league, rarity, scope, key) {
                    return Some(i);
                }
            }
        }
        None
    }

    /// Применить подходящее правило к новому плану (если оно есть). Продлевает скользящий таймер.
    pub fn apply(&mut self, league: &str, it: &Item, baseline: &Baseline, plan: &mut Plan, now: std::time::Instant) -> Option<MemSnap> {
        self.prune(now);
        if !Self::has_filters(plan) || plan.rows.len() != baseline.marks.len() {
            return None;
        }
        let idx = self.find_best(league, it)?;
        self.rules[idx].used = now;
        let mut changed_rows = false;
        for (row, &base_on) in plan.rows.iter_mut().zip(&baseline.marks) {
            if let Some(t) = MemTarget::of(row, it.corrupted) {
                if let Some((_, want)) = self.rules[idx].rows.iter().find(|(k, _)| k == &t) {
                    row.on = *want;
                    if row.on != base_on {
                        changed_rows = true;
                    }
                }
            }
        }
        let mut changed_preset = false;
        if let Some(preset) = self.rules[idx].preset {
            if preset != plan.preset {
                plan.range(preset);
                changed_preset = true;
            }
        }
        if changed_rows {
            plan.chosen = true;
            plan.clamp_slots();
        }
        Some(Self::snap(&self.rules[idx], it, now, changed_rows || changed_preset))
    }

    /// Обновить правило на лету по текущему состоянию `plan` относительно `baseline`.
    /// Если все правки возвращены к исходным и у правила нет других строк — правило удаляется.
    pub fn sync(
        &mut self,
        league: &str,
        it: &Item,
        baseline: &Baseline,
        plan: &Plan,
        active_scope: Option<MemScope>,
        now: std::time::Instant,
    ) -> Option<MemSnap> {
        self.prune(now);
        if !Self::has_filters(plan) || plan.rows.len() != baseline.marks.len() {
            return None;
        }
        let mut seen: Vec<MemTarget> = Vec::new();
        let mut overrides: Vec<(MemTarget, bool)> = Vec::new();
        for (row, &base_on) in plan.rows.iter().zip(&baseline.marks) {
            let Some(t) = MemTarget::of(row, it.corrupted) else { continue };
            if !seen.contains(&t) {
                seen.push(t.clone());
            }
            if row.on != base_on {
                if let Some(e) = overrides.iter_mut().find(|(k, _)| k == &t) {
                    e.1 = row.on;
                } else {
                    overrides.push((t, row.on));
                }
            }
        }
        let preset_diff = (plan.preset != baseline.preset).then_some(plan.preset);
        let rarity = MemRarity::of(it);
        let existing = active_scope
            .and_then(|sc| Self::scope_key(it, sc).and_then(|k| self.find_exact(league, rarity, sc, k)))
            .or_else(|| self.find_best(league, it));

        if let Some(idx) = existing {
            let rule = &mut self.rules[idx];
            rule.rows.retain(|(k, _)| !seen.contains(k));
            rule.rows.extend(overrides.clone());
            rule.preset = preset_diff;
            rule.used = now;
            if rule.rows.is_empty() && rule.preset.is_none() {
                self.rules.remove(idx);
                return None;
            }
            let applied = !overrides.is_empty() || preset_diff.is_some();
            return Some(Self::snap(&self.rules[idx], it, now, applied));
        }

        if overrides.is_empty() && preset_diff.is_none() {
            return None;
        }
        let scope = active_scope
            .filter(|&sc| Self::scope_key(it, sc).is_some())
            .or_else(|| Self::default_scope(it))?;
        let key = Self::scope_key(it, scope)?.to_string();
        if let Some(dup) = self.find_exact(league, rarity, scope, &key) {
            self.rules.remove(dup);
        }
        self.rules.push(MemRule {
            league: league.to_string(),
            rarity,
            scope,
            key,
            rows: overrides,
            preset: preset_diff,
            used: now,
            pinned: false,
        });
        let rule = self.rules.last().unwrap();
        Some(Self::snap(rule, it, now, true))
    }

    /// Переключить область активного правила на следующую доступную для этого предмета.
    pub fn cycle_scope(&mut self, league: &str, it: &Item, current: MemScope, was_applied: bool, now: std::time::Instant) -> Option<MemSnap> {
        self.prune(now);
        let rarity = MemRarity::of(it);
        let cur_key = Self::scope_key(it, current)?;
        let idx = self.find_exact(league, rarity, current, cur_key)?;
        let scopes = Self::scopes_for(it);
        if scopes.len() < 2 {
            self.rules[idx].used = now;
            return Some(Self::snap(&self.rules[idx], it, now, was_applied));
        }
        let pos = scopes.iter().position(|&s| s == current).unwrap_or(0);
        let next = scopes[(pos + 1) % scopes.len()];
        let next_key = Self::scope_key(it, next)?.to_string();
        let mut rule = self.rules.remove(idx);
        if let Some(dup) = self.find_exact(league, rarity, next, &next_key) {
            self.rules.remove(dup);
        }
        rule.scope = next;
        rule.key = next_key;
        rule.used = now;
        self.rules.push(rule);
        let r = self.rules.last().unwrap();
        Some(Self::snap(r, it, now, was_applied))
    }

    /// Закрепить правило до выхода/сброса или вернуть автосброс по таймеру.
    pub fn toggle_pin(&mut self, league: &str, it: &Item, current: MemScope, was_applied: bool, now: std::time::Instant) -> Option<MemSnap> {
        self.prune(now);
        let rarity = MemRarity::of(it);
        let key = Self::scope_key(it, current)?;
        let idx = self.find_exact(league, rarity, current, key)?;
        self.rules[idx].pinned = !self.rules[idx].pinned;
        self.rules[idx].used = now;
        Some(Self::snap(&self.rules[idx], it, now, was_applied))
    }

    /// Удалить активное правило.
    pub fn reset(&mut self, league: &str, it: &Item, current: MemScope) -> bool {
        let rarity = MemRarity::of(it);
        let Some(key) = Self::scope_key(it, current) else { return false };
        let Some(idx) = self.find_exact(league, rarity, current, key) else { return false };
        self.rules.remove(idx);
        true
    }
}

pub fn num(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 { format!("{}", v.round() as i64) } else { format!("{v:.1}") }
}

impl Plan {
    /// Выбрать строки, по которым искать: самое ценное.
    fn pick(&mut self, it: &Item, extra_top: (u8, u8), extra_merged_top: (u8, u8)) {
        let plain = matches!(it.rarity, Rarity::Normal | Rarity::Magic);
        let unique = it.rarity == Rarity::Unique;
        // вещи, у которых база сама по себе определяет, что это такое
        let narrow = plain || unique || it.unidentified || self.category.is_none() || matches!(it.category.as_str(), "Jewel" | "Charm" | "Flask" | "TowerAugment" | "Map" | "Relic");
        let limit = match it.rarity {
            _ if unique || by_type(&it.category) => 0,
            Rarity::Magic => 2,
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
            // все её свойства, какими бы они ни выпали: цена по одному имени — это цена худших
            best = (0..self.rows.len()).filter(|i| self.rows[*i].own && !self.rows[*i].merged && matches!(self.rows[*i].target, Target::Stat(_))).collect();
        }

        for (i, r) in self.rows.iter_mut().enumerate() {
            r.on = match &r.target {
                Target::Unknown => false,
                Target::Base => narrow,
                Target::Rarity => !unique,
                // осквернённую вещь ищем среди всех: одних осквернённых бывает слишком мало (решение пользователя)
                Target::Corrupted => !it.corrupted && it.category != "Map",
                // неопознанные уники: для лотерейных ищем unid-рынок по умолчанию, для обычных — весь рынок
                Target::Unidentified => !unique || it.unique_en.is_none() || crate::unid::is_lottery_name(it.unique_en.as_deref().unwrap_or(""), &it.category),
                Target::Num(_, "ilvl") => (it.rarity == Rarity::Normal && it.ilvl >= 80) || (it.unidentified && it.unique_en.as_deref() == Some("Prism of Belief") && it.ilvl >= 80),
                Target::Num(_, "rune_sockets") => {
                    if unique {
                        let guarded = self.v2_usual.is_some() || it.exceptional || it.corrupted || it.sockets > 2;
                        guarded && crate::uniq::expected_sockets(it, self.v2_usual).is_some_and(|e| it.sockets > e)
                    } else {
                        it.sockets > 2
                    }
                }
                Target::Num(_, "gem_sockets") => it.sockets >= 4,
                Target::Num(_, "gem_level") => it.gem_level >= 18,
                Target::Num(_, "quality") => if it.is_gem { it.quality >= 20.0 } else { it.quality > 20.5 && (plain || unique) },
                Target::Num(_, "map_tier") => it.base_en.is_empty(),
                Target::Num("map_filters", _) => true, // и шанс выпадения: Overwolf его тоже отмечает (PoE Overlay II 1.47.0)
                Target::Num(..) => best.contains(&i),
                Target::Stat(_) if r.sect == Sect::Slots => false,
                Target::Stat(_) => best.contains(&i),
            };
        }
        self.pick_slots(it, extra_top, extra_merged_top);
    }

    /// Умный автовыбор свободных аффиксов: только на реальных крафтовых базах и высокотировых полуготовых вещах.
    fn pick_slots(&mut self, it: &Item, extra_top: (u8, u8), extra_merged_top: (u8, u8)) {
        let Some(sl) = self.slots else { return };
        if sl.open_total() == 0 || matches!(it.category.as_str(), "TowerAugment" | "Relic") {
            return;
        }
        if it.category != "Jewel" && it.ilvl < 75 {
            return;
        }
        let magic = it.rarity == Rarity::Magic;
        let prop_floor = if magic { 55.0 } else { 60.0 };
        let strong_prop = self.rows.iter().any(|r| {
            r.on && r.score >= prop_floor
                && (matches!(r.target, Target::Num("equipment_filters", "dps" | "pdps" | "edps" | "ar" | "ev" | "es" | "block" | "spirit")) || r.is_sum())
        });
        let mut top_mods = extra_top.0.saturating_add(extra_top.1);
        if strong_prop {
            top_mods = top_mods.saturating_add(extra_merged_top.0).saturating_add(extra_merged_top.1);
        }
        let mut good_fracture = false;
        let mut active_picked = 0usize;
        for r in &self.rows {
            if r.on && r.sect != Sect::Slots && matches!(r.target, Target::Stat(_) | Target::Num(..)) {
                active_picked += 1;
            }
            if !r.kind.is_affix() || r.sect == Sect::Slots || r.target == Target::Unknown {
                continue;
            }
            let direct_top = r.score >= 58.0 && r.tier.is_none_or(|(t, _)| t <= 2);
            let merged_top = r.merged && strong_prop && r.tier.is_some_and(|(t, _)| t <= 2);
            let is_top = direct_top || merged_top;
            if is_top {
                top_mods = top_mods.saturating_add(1);
            }
            if r.kind == Kind::Fractured && (is_top || (r.tier.is_some_and(|(t, _)| t == 1) && (r.score >= 45.0 || r.merged))) {
                good_fracture = true;
            }
        }
        let auto = if magic {
            sl.used_p.saturating_add(sl.used_s) == 1 && top_mods >= 1 && active_picked >= 1
        } else {
            (top_mods >= 2 || good_fracture) && active_picked >= 1
        };
        for r in &mut self.rows {
            if r.sect == Sect::Slots {
                r.on = auto;
            }
        }
    }

    /// Поставить границы всех строк по режиму. Выбор строк остаётся как есть.
    pub fn range(&mut self, preset: Preset) {
        self.preset = preset;
        self.similar = false;
        let slack = self.slack * match preset {
            Preset::Exact => 0.0,
            Preset::Quick => 0.5,
            Preset::Wide => 1.0,
        };
        for r in &mut self.rows {
            match r.target {
                // эти числа без запаса: гнёзда, уровни, качество и свободные слоты либо есть, либо нет
                Target::Num(_, "ilvl" | "rune_sockets" | "gem_sockets" | "gem_level" | "quality" | "lvl" | "map_tier") => {}
                _ if r.sect == Sect::Slots => {}
                // у уникальной вещи умение своё, а уровень у экземпляров разный: он расширяется, как другие числа
                _ if r.sect == Sect::Skill && !r.own => r.bound(0.0),
                _ => r.bound(slack),
            }
        }
    }

    /// Удерживает `min` свободных слотов строго в пределах `1..=open` после восстановления выбора.
    fn clamp_slots(&mut self) {
        for r in &mut self.rows {
            if r.sect == Sect::Slots {
                let hi = r.value.unwrap_or(1.0).max(1.0);
                r.min = Some(r.min.unwrap_or(hi).clamp(1.0, hi).round());
                r.max = None;
            }
        }
    }

    pub fn marks(&self) -> Vec<bool> {
        self.rows.iter().map(|r| r.on).collect()
    }

    pub fn mark(&mut self, on: &[bool]) {
        if on.len() == self.rows.len() {
            self.rows.iter_mut().zip(on).for_each(|(r, on)| r.on = *on);
            self.clamp_slots();
        }
    }

    /// Рынок доизучен, оценки строк новые, а всё, что уже выбрано на экране, остаётся прежним.
    pub fn keep(&mut self, old: &Plan) {
        if old.rows.len() != self.rows.len() {
            return;
        }
        for (r, o) in self.rows.iter_mut().zip(&old.rows) {
            (r.on, r.min, r.max) = (o.on, o.min, o.max);
        }
        (self.preset, self.chosen, self.similar) = (old.preset, old.chosen, old.similar);
        self.clamp_slots();
    }

    /// Искать ровно по отмеченному и мягче самим не делать.
    pub fn strict(&self) -> bool {
        !self.similar && (self.chosen || self.preset == Preset::Exact)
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

    /// Включён ли хотя бы один фильтр по свободным слотам аффиксов.
    pub fn has_open_slots(&self) -> bool {
        self.rows.iter().any(|r| r.on && r.sect == Sect::Slots)
    }

    /// Сколько ступеней мягкости разрешено этому поиску.
    pub fn levels(&self) -> u8 {
        if self.strict() { 1 } else if self.has_open_slots() { 4 } else { 3 }
    }

    /// `level` — насколько мягко искать: 0 — всё как отмечено; если включён свободный слот, 1 сначала снимает только его,
    /// сохраняя все реальные статы в `and`; далее — можно без одного стата и без гнёзд, УВС и защита от 85%;
    /// у уникальной вещи 1 — хотя бы половина её неслабых чисел, границы шире на четверть разброса;
    /// последний шаг — только два главных стата, УВС и защита от 70%, а уникальная вещь — просто по имени, без значений.
    pub fn query(&self, it: &Item, shop: &Shop, level: u8) -> Value {
        let mut filters: Vec<Value> = vec![];
        // Стат, у которого несколько ID (одинаковый текст у местного и общего). Каждому своя группа «хотя бы один»,
        // но группа стоит около 12 единиц сложности из примерно 50, поэтому от трёх и больше лежат в одной общей.
        let mut either: Vec<Value> = vec![];
        let mut pairs = 0;
        let many = rows_with_twins(&self.rows) > 2;
        let mut groups: Vec<Value> = vec![];
        let mut f: Map<String, Value> = Map::new();
        let mut put = |g: &str, k: &str, v: Value| {
            f.entry(g).or_insert_with(|| json!({"filters": {}}))["filters"][k] = v;
        };
        let unique = it.rarity == Rarity::Unique;
        let slot_step = self.has_open_slots();
        let keep_slots = level == 0;
        let eff_level = if slot_step { level.saturating_sub(1) } else { level };
        let mut rows: Vec<&Row> = self.rows.iter().filter(|r| r.on).collect();
        if eff_level == 2 {
            rows.sort_by(|a, b| b.score.total_cmp(&a.score));
        }
        for r in rows {
            if r.sect == Sect::Slots && !keep_slots {
                continue;
            }
            let mut range = Map::new();
            let (min, max) = if unique && eff_level == 1 && matches!(r.target, Target::Stat(_)) {
                let Some(b) = r.softer() else { continue };
                b
            } else {
                (r.min, r.max)
            };
            for (k, v) in [("min", min), ("max", max)] {
                if let Some(v) = v {
                    range.insert(k.into(), number(v));
                }
            }
            match &r.target {
                Target::Num(g, "rune_sockets") if eff_level == 1 && unique && !it.is_gem && crate::uniq::expected_sockets(it, self.v2_usual).is_some_and(|e| it.sockets > e) => {
                    if !range.is_empty() {
                        put(g, "rune_sockets", Value::Object(range));
                    }
                }
                Target::Num(..) if eff_level > 0 && r.sect == Sect::Sockets && !it.is_gem => {}
                Target::Num(g, k) if eff_level > 0 && r.sect == Sect::Props && !it.is_gem && *k != "quality" => {
                    // УВС и защиту не выбрасываем совсем: иначе к мечу на 700 подмешиваются мечи на 200
                    if let Some(v) = r.min {
                        put(g, k, json!({"min": number(round_min(v * if eff_level == 1 { 0.85 } else { 0.7 }, r.decimal))}));
                    }
                }
                Target::Num(g, k) => {
                    if !range.is_empty() {
                        put(g, k, Value::Object(range))
                    }
                }
                Target::Stat(_) if eff_level == 2 && unique => {}
                Target::Stat(_) if eff_level == 2 && filters.len() + pairs >= 2 => {}
                Target::Stat(ids) if ids.len() == 1 => filters.push(json!({"id": ids[0], "value": range})),
                Target::Stat(ids) => {
                    pairs += 1;
                    let f = ids.iter().map(|i| json!({"id": i, "value": range}));
                    if many || eff_level == 1 {
                        either.extend(f);
                    } else {
                        groups.push(json!({"type": "count", "value": {"min": 1}, "filters": f.collect::<Vec<_>>()}));
                    }
                }
                _ => {}
            }
        }
        let all = filters.len() + pairs;
        let mut stats = if eff_level == 1 && all >= 2 {
            filters.append(&mut either);
            // у уникальной вещи отмечены все числа, и все сразу повторяются редко: хватит половины
            let need = if unique { all - all / 2 } else { all - 1 };
            vec![json!({"type": "count", "value": {"min": need}, "filters": filters})]
        } else {
            let mut s = vec![json!({"type": "and", "filters": filters})];
            s.append(&mut groups);
            if !either.is_empty() {
                s.push(json!({"type": "count", "value": {"min": pairs}, "filters": either}));
            }
            s
        };

        // Обязательное условие даже при поиске похожих. В группе count его можно было бы пропустить.
        if it.unrevealed > 0 {
            let required = json!({"id": "pseudo.pseudo_number_of_unrevealed_mods", "value": {"min": it.unrevealed}});
            if stats[0]["type"] == "and" {
                stats[0]["filters"].as_array_mut().unwrap().push(required);
            } else {
                stats.push(json!({"type": "and", "filters": [required]}));
            }
        }

        // На trade2 валюта и товары обмена Альвы не выставляются в Instant Buyout (`securable` всегда даёт 0 лотов),
        // поэтому для них по умолчанию ищем `available` (выкуп + в сети).
        let status = if on_exchange(it) && shop.status == "securable" { "available" } else { shop.status };
        let mut q = json!({"status": {"option": status}, "stats": stats});
        if let Some(n) = &self.name_en {
            q["name"] = json!(n);
        }
        // У распознанного уника имя однозначно задаёт предмет на trade2 (включая Runemastered/Runeforged версии
        // и уники со сменившейся базой вроде Zerphi's Serape). Исключение — Grand Spectrum, у которого Ruby /
        // Sapphire / Emerald имеют одно имя, но разную цену: для него `type` обязателен всегда.
        let need_type = self.name_en.as_deref() == Some("Grand Spectrum");
        let by_base = need_type || (self.name_en.is_none() && (self.category.is_none() || self.on(Target::Base)));
        match (&self.type_en, by_base, self.category) {
            (Some(b), true, _) => q["type"] = json!(b),
            (_, _, Some(c)) if self.name_en.is_none() => put("type_filters", "category", json!({"option": c})),
            _ => {}
        }
        if self.category.is_some() && !unique && !it.is_gem {
            // Отмеченная редкость строгая на всех ступенях мягкости: белая и синяя вещь это база для крафта, у неё своя цена.
            // Если игрок снял отметку, подходит любая редкость, кроме уникальной.
            let r = match it.rarity {
                _ if !self.on(Target::Rarity) => "nonunique",
                Rarity::Normal => "normal",
                Rarity::Magic => "magic",
                Rarity::Rare => "rare",
                _ => "nonunique",
            };
            put("type_filters", "rarity", json!({"option": r}));
            if !it.mirrored {
                put("misc_filters", "mirrored", json!({"option": "false"}));
            }
        }
        if unique && self.name_en.is_none() {
            // новая уникальная вещь, имени которой ещё нет в базе: ищем её по базе и свойствам, но среди уникальных
            put("type_filters", "rarity", json!({"option": "unique"}));
        }
        if self.on(Target::Corrupted) {
            put("misc_filters", "corrupted", json!({"option": if self.corrupted { "true" } else { "false" }}));
        }
        if self.on(Target::Unidentified) {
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

fn rows_with_twins(rows: &[Row]) -> usize {
    rows.iter().filter(|r| r.on && matches!(&r.target, Target::Stat(i) if i.len() > 1)).count()
}

fn number(v: f32) -> Value {
    if v.fract() == 0.0 { json!(v as i64) } else { json!((v as f64 * 100.0).round() / 100.0) }
}
