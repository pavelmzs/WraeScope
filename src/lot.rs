//! Карточка чужого лота: всё, что игра показывает о вещи, из уже полученного ответа trade2.
//! Ни одного запроса сверх поиска: здесь только разбор и готовые русские подписи.

use crate::eval::{attribute, ele_res, num};
use crate::pack::{Ns, Pack};
use crate::parse::translate;
use serde_json::Value;

/// Свойство вещи: «Броня: 1247». `up` — число улучшено качеством или аффиксами.
#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    pub name: String,
    pub value: String,
    pub up: bool,
}

/// Что за строка: от этого зависят место, цвет и подпись слева.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Enchant,
    Rune,
    Implicit,
    Affix,
}

#[derive(Clone, Debug)]
pub struct Mod {
    pub part: Part,
    /// «P1», «S3», «P4+P1», пусто — тира нет.
    pub tier: String,
    pub text: String,
}

/// Вещь из лота как она пришла с trade2, по-английски.
#[derive(Clone, Debug, Default)]
pub struct Lot {
    pub base: String,
    /// Собственное имя уникальной вещи.
    pub unique: String,
    pub rarity: String,
    /// Вид вещи, как его пишет trade2: «Tower Shield».
    pub kind: String,
    /// Путь картинки на сервере игры, вида /gen/image/…
    pub icon: String,
    /// Размер вещи в клетках.
    pub cells: (u32, u32),
    pub ilvl: u32,
    /// Требования: «Level» 65, «Strength» 91.
    pub needs: Vec<(String, String)>,
    pub sockets: usize,
    pub props: Vec<Prop>,
    pub skills: Vec<String>,
    pub mods: Vec<Mod>,
    /// УВС: всего, физический, стихии.
    pub dps: [f32; 3],
    /// Броня, уклонение и щит, как их сравнивает trade2: у неосквернённых вещей пересчитаны на качество 20%.
    pub full: [f32; 4],
    pub corrupted: bool,
    pub twice_corrupted: bool,
    pub mirrored: bool,
    pub sanctified: bool,
    pub unidentified: bool,
    pub desecrated: bool,
    pub unrevealed: usize,
}

/// «[Physical|Physical] Damage» -> «Physical Damage»
fn clean(s: &str) -> String {
    let mut o = String::new();
    let mut r = s;
    while let Some(a) = r.find('[') {
        o.push_str(&r[..a]);
        let Some(b) = r[a..].find(']') else { break };
        o.push_str(r[a + 1..a + b].rsplit('|').next().unwrap_or(""));
        r = &r[a + b + 1..];
    }
    (o + r).replace('\n', " ")
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// Свойство или требование: имя, значения через запятую, улучшено ли.
fn pair(v: &Value) -> Prop {
    let values: Vec<&str> = list(&v["values"]).filter_map(|x| x[0].as_str()).collect();
    let mut name = clean(v["name"].as_str().unwrap_or(""));
    let mut value = values.join(", ");
    if v["displayMode"].as_u64() == Some(3) {
        // значения стоят внутри текста: «Recovers {0} Life over {1} Seconds»
        for (i, x) in values.iter().enumerate() {
            name = name.replace(&format!("{{{i}}}"), x);
        }
        value.clear();
    }
    Prop { name, value: clean(&value), up: list(&v["values"]).any(|x| x[1].as_u64() == Some(1)) }
}

/// Ключ конкретного аффикса из ответа trade2, чтобы объединять строки одного гибрида (например, `P7` урон + меткость).
fn mod_key(bucket: &str, x: &Value) -> Option<(String, String, String, u64)> {
    let name = x["name"].as_str().unwrap_or("").trim();
    let tier = x["tier"].as_str().unwrap_or("").trim();
    if name.is_empty() || tier.is_empty() || name.eq_ignore_ascii_case("of the Essence") || name.eq_ignore_ascii_case("Veiled") {
        return None;
    }
    Some((bucket.to_string(), name.to_string(), tier.to_string(), x["level"].as_u64().unwrap_or(0)))
}

impl Lot {
    pub fn read(i: &Value) -> Lot {
        let text = |k: &str| i[k].as_str().unwrap_or("").to_string();
        let flag = |k: &str| i[k].as_bool().unwrap_or(false);
        let mut mods: Vec<Mod> = vec![];
        let mut hidden = 0;
        let mut seen: Vec<(String, String, String, u64)> = vec![];
        let mut single: Vec<((String, String, String, u64), usize)> = vec![];
        for (k, part) in [
            ("enchantMods", Part::Enchant),
            ("runeMods", Part::Rune),
            ("implicitMods", Part::Implicit),
            ("explicitMods", Part::Affix),
            ("fracturedMods", Part::Affix),
            ("desecratedMods", Part::Affix),
            ("craftedMods", Part::Affix),
        ] {
            for m in list(&i[k]) {
                let text = clean(m["description"].as_str().or(m.as_str()).unwrap_or(""));
                if part == Part::Affix && (m["flags"]["veiled"] == true || crate::parse::unrevealed_affix(&text)) {
                    hidden += 1;
                    continue;
                }
                if text.is_empty() {
                    continue;
                }
                if part != Part::Affix {
                    let tier = list(&m["mods"]).filter_map(|x| x["tier"].as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("+");
                    mods.push(Mod { part, tier, text });
                    continue;
                }
                let raw: Vec<(&str, Option<(String, String, String, u64)>)> = list(&m["mods"])
                    .filter_map(|x| {
                        let t = x["tier"].as_str().filter(|t| !t.is_empty())?;
                        Some((t, mod_key(k, x)))
                    })
                    .collect();
                if raw.len() == 1 {
                    if let Some(key) = &raw[0].1 {
                        if let Some((_, idx)) = single.iter().find(|(sk, _)| sk == key) {
                            mods[*idx].text.push('\n');
                            mods[*idx].text.push_str(&text);
                            continue;
                        }
                        if seen.iter().any(|sk| sk == key) {
                            mods.push(Mod { part, tier: String::new(), text });
                            continue;
                        }
                        seen.push(key.clone());
                        single.push((key.clone(), mods.len()));
                        mods.push(Mod { part, tier: raw[0].0.into(), text });
                        continue;
                    }
                }
                let mut tiers: Vec<&str> = vec![];
                for (t, key) in raw {
                    match key {
                        Some(key) => {
                            if !seen.iter().any(|sk| sk == &key) {
                                seen.push(key);
                                tiers.push(t);
                            }
                        }
                        None => tiers.push(t),
                    }
                }
                mods.push(Mod { part, tier: tiers.join("+"), text });
            }
        }
        let e = |k: &str| i["extended"][k].as_f64().unwrap_or(0.0) as f32;
        let cell = |k: &str| i[k].as_u64().unwrap_or(1).clamp(1, 4) as u32;
        // чужие адреса не открываем: только картинки с сервера игры
        let icon = i["icon"].as_str().and_then(|u| u.strip_prefix("https://web.poecdn.com")).filter(|p| p.starts_with("/gen/image/"));
        let rarity = text("rarity");
        let twice_corrupted = flag("doubleCorrupted") || flag("twiceCorrupted");
        Lot {
            base: text("baseType"),
            kind: list(&i["properties"]).map(pair).next().filter(|p| p.value.is_empty()).map_or(String::new(), |p| p.name),
            unique: if rarity == "Unique" { text("name") } else { String::new() },
            rarity,
            icon: icon.unwrap_or("").into(),
            cells: (cell("w"), cell("h")),
            ilvl: i["ilvl"].as_u64().unwrap_or(0) as u32,
            needs: list(&i["requirements"]).map(pair).filter(|p| !p.value.is_empty()).map(|p| (p.name, p.value)).collect(),
            sockets: list(&i["sockets"]).count(),
            // свойство без значения — это вид вещи, его пишем сами
            props: list(&i["properties"]).map(pair).filter(|p| !p.value.is_empty() || p.name.contains(' ') && p.name.chars().any(|c| c.is_ascii_digit())).take(12).collect(),
            skills: list(&i["grantedSkills"]).map(|s| pair(s).value).filter(|s| !s.is_empty()).collect(),
            mods,
            dps: [e("dps"), e("pdps"), e("edps")],
            full: [e("ar"), e("ev"), e("es"), e("ward")],
            corrupted: flag("corrupted") || twice_corrupted,
            twice_corrupted,
            mirrored: flag("mirrored") || flag("duplicated"),
            sanctified: flag("sanctified"),
            unidentified: i["identified"].as_bool() == Some(false),
            desecrated: list(&i["desecratedMods"]).next().is_some(),
            // Отдельный список и флаги могут описывать одни и те же свойства.
            unrevealed: hidden.max(list(&i["veiledMods"]).count()),
        }
    }

    /// Без подробностей лота известна лишь нижняя граница из запроса.
    pub fn unrevealed_label(&self, minimum: u8) -> Option<String> {
        if self.unrevealed < usize::from(minimum) {
            Some(format!("≥{minimum}"))
        } else {
            (self.unrevealed > 0).then(|| self.unrevealed.to_string())
        }
    }

    /// Суммы по всей вещи вместе с рунами: сопротивление стихиям и характеристики. None — складывать нечего.
    pub fn sums(&self) -> (Option<f32>, Option<f32>) {
        let (mut res, mut attr) = ((0.0, 0), (0.0, 0));
        for m in &self.mods {
            for text in m.text.lines() {
                // «+38% to Cold Resistance» -> 38 и «#% to Cold Resistance»; у «Bonded: …» числа впереди нет
                let end = text.char_indices().find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || *i == 0 && matches!(c, '+' | '-'))).map_or(text.len(), |x| x.0);
                let Ok(v) = text[..end].trim_start_matches('+').parse::<f32>() else { continue };
                let form = format!("#{}", &text[end..]);
                for (sum, k) in [(&mut res, ele_res(&form)), (&mut attr, attribute(&form))] {
                    if k > 0.0 {
                        sum.0 += v * k;
                        sum.1 += 1;
                    }
                }
            }
        }
        let out = |s: (f32, u32)| (s.1 > 1).then_some(s.0);
        (out(res), out(attr))
    }

    pub fn title(&self, pack: &Pack, ru: bool) -> (String, String) {
        let say = |ns, s: &str| pack.item(ns, s).filter(|_| ru).map_or(s.to_string(), |e| e.ru.to_string());
        (say(Ns::Unique, &self.unique), say(Ns::Item, &self.base))
    }

    /// Вид вещи: «Ростовой щит». В базе он бывает общим («Щит»), поэтому сначала слово trade2.
    pub fn class(&self, pack: &Pack, ru: bool) -> &str {
        let c = pack.item(Ns::Item, &self.base).map_or("", |e| e.category);
        let named = CLASSES.iter().find(|x| x.1.eq_ignore_ascii_case(&self.kind)).or_else(|| CLASSES.iter().find(|x| x.0 == c));
        named.map_or("", |x| if ru { x.2 } else { x.1 })
    }

    /// «Требует: уровень 65, 91 сила».
    pub fn requires(&self, ru: bool) -> String {
        let one = |(n, v): &(String, String)| {
            let short = |s: &'static str| format!("{v} {s}");
            match (n.as_str(), ru) {
                ("Level", true) => format!("уровень {v}"),
                ("Level", false) => format!("Level {v}"),
                ("Str" | "Strength", true) => short("силы"),
                ("Dex" | "Dexterity", true) => short("ловкости"),
                ("Int" | "Intelligence", true) => short("интеллекта"),
                _ => format!("{v} {n}"),
            }
        };
        self.needs.iter().map(one).collect::<Vec<_>>().join(", ")
    }

    /// «Поднять щит», «Искра 18 уровня». Имени нет в базе — остаётся английское.
    pub fn skill(pack: &Pack, s: &str, ru: bool) -> String {
        if !ru {
            return s.into();
        }
        let (level, name) = match s.strip_prefix("Level ").and_then(|r| r.split_once(' ')) {
            Some((n, name)) if n.chars().all(|c| c.is_ascii_digit()) => (Some(n), name),
            _ => (None, s),
        };
        let name = match name {
            "Raise Shield" => "Поднять щит".into(),
            _ => pack.item(Ns::Gem, name).map_or(name.to_string(), |e| e.ru.to_string()),
        };
        level.map_or(name.clone(), |n| format!("{name} {n} уровня"))
    }

    pub fn say(pack: &Pack, s: &str, ru: bool) -> String {
        if !ru {
            return s.into();
        }
        if s.contains('\n') {
            s.lines().map(|l| translate(pack, l)).collect::<Vec<_>>().join("\n")
        } else {
            translate(pack, s)
        }
    }

    /// Состояние вещи: осквернена, дважды осквернена, отражена, освящена, неопознана.
    pub fn marks(&self, ru: bool) -> Vec<&'static str> {
        let mut out = vec![];
        if self.unidentified {
            out.push(if ru { "Неопознано" } else { "Unidentified" });
        }
        if self.twice_corrupted {
            out.push(if ru { "Дважды осквернено" } else { "Twice Corrupted" });
        } else if self.corrupted {
            out.push(if ru { "Осквернено" } else { "Corrupted" });
        }
        if self.mirrored {
            out.push(if ru { "Отражено" } else { "Mirrored" });
        }
        if self.sanctified {
            out.push(if ru { "Освящено" } else { "Sanctified" });
        }
        out
    }

    /// Короткая пометка для строки таблицы лотов: видна сразу, без раскрытия.
    pub fn badge(&self, ru: bool) -> Option<&'static str> {
        if self.unidentified && self.corrupted {
            Some(if ru { "неоп·оскв" } else { "unid·corr" })
        } else if self.twice_corrupted {
            Some(if ru { "оскв×2" } else { "2×corr" })
        } else if self.corrupted {
            Some(if ru { "оскв" } else { "corr" })
        } else if self.sanctified {
            Some(if ru { "освящ" } else { "sanc" })
        } else if self.mirrored {
            Some(if ru { "отраж" } else { "mirr" })
        } else if self.unidentified {
            Some(if ru { "неоп" } else { "unid" })
        } else {
            None
        }
    }

    /// Итоговые строки под свойствами.
    pub fn totals(&self, ru: bool) -> Vec<String> {
        let sign = |v: f32| format!("{}{}", if v < 0.0 { "" } else { "+" }, num(v));
        let (res, attr) = self.sums();
        let mut out = vec![];
        if let Some(v) = res {
            out.push(if ru { format!("Всего {}% сопротивления стихиям", sign(v)) } else { format!("{}% total Elemental Resistance", sign(v)) });
        }
        if let Some(v) = attr {
            out.push(if ru { format!("Всего {} к характеристикам", sign(v)) } else { format!("{} total to Attributes", sign(v)) });
        }
        out
    }

    /// Значение свойства. Броня и урон всегда такие, какими будут при качестве 20%: по этим числам лот и нашёлся.
    /// Осквернённые вещи и вещи с качеством выше trade2 не пересчитывает, у них остаётся своё число.
    pub fn value(&self, p: &Prop) -> String {
        let k = match p.name.as_str() {
            "Armour" => 0,
            "Evasion Rating" | "Evasion" => 1,
            "Energy Shield" => 2,
            "Runic Ward" => 3,
            "Physical Damage" => return self.phys_range(&p.value).unwrap_or_else(|| p.value.clone()),
            _ => return p.value.clone(),
        };
        match p.value.parse::<f32>() {
            Ok(v) if self.full[k] > v + 1.0 => format!("{:.0}", self.full[k]),
            _ => p.value.clone(),
        }
    }

    /// «198-375» с качеством 20%. Скорость атаки на вещи округлена, поэтому разницу меньше процента не считаем.
    fn phys_range(&self, own: &str) -> Option<String> {
        let up = self.dps[1] / self.phys_now().filter(|p| *p > 0.0)?;
        let (a, b) = own.split_once('-')?;
        let (a, b) = (a.trim().parse::<f32>().ok()?, b.trim().parse::<f32>().ok()?);
        (up > 1.01).then(|| format!("{:.0}-{:.0}", a * up, b * up))
    }

    /// Физический УВС с настоящим качеством вещи: средний урон на скорость атаки.
    fn phys_now(&self) -> Option<f32> {
        let get = |n: &str| self.props.iter().find(|p| p.name == n).map(|p| p.value.as_str());
        let (a, b) = get("Physical Damage")?.split_once('-')?;
        Some((a.trim().parse::<f32>().ok()? + b.trim().parse::<f32>().ok()?) / 2.0 * get("Attacks per Second")?.parse::<f32>().ok()?)
    }

    /// «УВС: 651» и из чего он состоит, с качеством 20%.
    pub fn power(&self, ru: bool) -> Option<(String, String)> {
        let [all, phys, ele] = self.dps;
        if all <= 0.0 {
            return None;
        }
        let part = |v: f32, r: &str, e: &str| (v > 0.0 && v < all).then(|| format!("{} {v:.0}", if ru { r } else { e }));
        let parts: Vec<String> = [part(phys, "физ.", "phys"), part(ele, "стихии", "elemental")].into_iter().flatten().collect();
        let total = format!("{all:.0}");
        Some((if ru { "УВС" } else { "DPS" }.into(), if parts.is_empty() { total } else { format!("{total}  ·  {}", parts.join(", ")) }))
    }
}

/// Название свойства по-русски, как в игре. Незнакомое остаётся английским.
pub fn label(name: &str) -> &str {
    PROPS.iter().find(|x| x.0.eq_ignore_ascii_case(name)).map_or(name, |x| x.1)
}

const PROPS: [(&str, &str); 28] = [
    ("Quality", "Качество"),
    ("Armour", "Броня"),
    ("Evasion Rating", "Уклонение"),
    ("Evasion", "Уклонение"),
    ("Energy Shield", "Энергетический щит"),
    ("Runic Ward", "Рунический барьер"),
    ("Block chance", "Шанс блока"),
    ("Chance to Block", "Шанс блока"),
    ("Spirit", "Дух"),
    ("Physical Damage", "Физический урон"),
    ("Elemental Damage", "Урон от стихий"),
    ("Fire Damage", "Урон от огня"),
    ("Cold Damage", "Урон от холода"),
    ("Lightning Damage", "Урон от молнии"),
    ("Chaos Damage", "Урон хаосом"),
    ("Critical Hit Chance", "Шанс крит. попадания"),
    ("Attacks per Second", "Атак в секунду"),
    ("Reload Time", "Время перезарядки"),
    ("Level", "Уровень"),
    ("Monster Level", "Уровень монстров"),
    ("Item Rarity", "Редкость предметов"),
    ("Pack Size", "Размер групп монстров"),
    ("Magic Monsters", "Волшебные монстры"),
    ("Rare Monsters", "Редкие монстры"),
    ("Monster Rarity", "Редкость монстров"),
    ("Monster Effectiveness", "Эффективность монстров"),
    ("Stack Size", "Размер стопки"),
    ("Limited to", "Не больше"),
];

/// Класс в базе, по-английски, по-русски.
const CLASSES: [(&str, &str, &str); 45] = [
    ("Amulet", "Amulet", "Амулет"),
    ("Belt", "Belt", "Пояс"),
    ("Ring", "Ring", "Кольцо"),
    ("Body Armour", "Body Armour", "Нательный доспех"),
    ("Helmet", "Helmet", "Шлем"),
    ("Gloves", "Gloves", "Перчатки"),
    ("Boots", "Boots", "Сапоги"),
    ("Shield", "Shield", "Щит"),
    ("TowerShield", "Tower Shield", "Ростовой щит"),
    ("CrestShield", "Crest Shield", "Гербовый щит"),
    ("Buckler", "Buckler", "Баклер"),
    ("Targe", "Targe", "Тарджет"),
    ("Focus", "Focus", "Фокус"),
    ("Quiver", "Quiver", "Колчан"),
    ("Bow", "Bow", "Лук"),
    ("Crossbow", "Crossbow", "Самострел"),
    ("Wand", "Wand", "Жезл"),
    ("Staff", "Staff", "Посох"),
    ("Warstaff", "Quarterstaff", "Боевой посох"),
    ("One Hand Mace", "One Hand Mace", "Одноручная булава"),
    ("Two Hand Mace", "Two Hand Mace", "Двуручная булава"),
    ("One Hand Sword", "One Hand Sword", "Одноручный меч"),
    ("Two Hand Sword", "Two Hand Sword", "Двуручный меч"),
    ("One Hand Axe", "One Hand Axe", "Одноручный топор"),
    ("Two Hand Axe", "Two Hand Axe", "Двуручный топор"),
    ("Dagger", "Dagger", "Кинжал"),
    ("Claw", "Claw", "Коготь"),
    ("Flail", "Flail", "Кистень"),
    ("Spear", "Spear", "Копьё"),
    ("Sceptre", "Sceptre", "Скипетр"),
    ("Talisman", "Talisman", "Талисман"),
    ("TrapTool", "Trap", "Ловушка"),
    ("Jewel", "Jewel", "Самоцвет"),
    ("Map", "Waystone", "Путевой камень"),
    ("TowerAugment", "Tablet", "Плитка"),
    ("Flask", "Flask", "Флакон"),
    ("Charm", "Charm", "Оберег"),
    ("UtilityFlask", "Charm", "Оберег"),
    ("Relic", "Relic", "Реликвия"),
    ("ExpeditionLogbook", "Logbook", "Журнал экспедиции"),
    ("MiscMapItem", "Trial Key", "Ключ испытания"),
    ("Active Skill Gem", "Skill Gem", "Камень умения"),
    ("MetaSkillGem", "Skill Gem", "Камень умения"),
    ("SkillGem", "Skill Gem", "Камень умения"),
    ("Support Skill Gem", "Support Gem", "Камень поддержки"),
];

/// Короткое название класса для интерфейса.
pub fn class_label(cat: &str, ru: bool) -> &str {
    CLASSES
        .iter()
        .find(|x| x.0 == cat)
        .map(|x| if ru { x.2 } else { x.1 })
        .unwrap_or(cat)
}
