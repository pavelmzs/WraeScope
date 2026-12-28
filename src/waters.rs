//! Распознавание и оценка карточки «Неизведанные воды» («Слухи об острове») на Атласе PoE 2.
//! Чистая логика без Win32/WinRT: детектор пергамента, 2-полосный препроцессинг, полуглобальные
//! якоря заголовка, 2-ступенчатый матчер закрытого словаря из 20 островов, кластерный вердикт и прайсинг.

use crate::pack::{Ns, Pack};
use crate::price::Market;
use crate::scan::{ocr_distance, ocr_pair_cost, ocr_skeleton, percentile_u8, scale_bilinear, Gray, Word};
use crate::uniq::Quotes;
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    S,
    A,
    BPlus,
    B,
    C,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Tier::S => "S",
            Tier::A => "A",
            Tier::BPlus => "B+",
            Tier::B => "B",
            Tier::C => "C",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Boss,
    Unique,
    Expedition,
}

impl Kind {
    pub fn label(self, ru: bool) -> &'static str {
        match (self, ru) {
            (Kind::Boss, true) => "Босс",
            (Kind::Boss, false) => "Boss",
            (Kind::Unique, true) => "Уник. карта",
            (Kind::Unique, false) => "Unique map",
            (Kind::Expedition, true) => "Экспедиция",
            (Kind::Expedition, false) => "Expedition",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    None,
    NoXpLoss,
    FreeReveal,
    XpOnly,
    GoldOnly,
}

impl Tag {
    pub fn badge(self, ru: bool) -> Option<&'static str> {
        match (self, ru) {
            (Tag::None, _) => None,
            (Tag::NoXpLoss, true) => Some("Опыт не теряется"),
            (Tag::NoXpLoss, false) => Some("No XP loss"),
            (Tag::FreeReveal, true) => Some("Бесплатный регион"),
            (Tag::FreeReveal, false) => Some("Free region reveal"),
            (Tag::XpOnly, true) => Some("Без дропа"),
            (Tag::XpOnly, false) => Some("No item drops"),
            (Tag::GoldOnly, true) => Some("Дроп → Золото"),
            (Tag::GoldOnly, false) => Some("Drops → Gold"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Island {
    #[allow(dead_code)]
    pub id: &'static str,
    pub rumour_ru: &'static str,
    pub rumour_en: &'static str,
    pub name_ru: &'static str,
    pub name_en: &'static str,
    pub kind: Kind,
    pub tier: Tier,
    pub tag: Tag,
    pub summary_ru: &'static str,
    pub summary_en: &'static str,
    pub drops: &'static [&'static str],
}

impl Island {
    pub fn name(&self, ru: bool) -> &'static str {
        if ru { self.name_ru } else { self.name_en }
    }

    pub fn summary(&self, ru: bool) -> &'static str {
        if ru { self.summary_ru } else { self.summary_en }
    }
}

/// Полный официальный словарь всех 20 областей океана (`poe2db.tw/us/Maps` + `poe2db.tw/ru/*`).
pub const ISLANDS: [Island; 20] = [
    Island {
        id: "Obscure_Island",
        rumour_ru: "Исток падения...",
        rumour_en: "Origin of the fall...",
        name_ru: "Неясный остров",
        name_en: "Obscure Island",
        kind: Kind::Boss,
        tier: Tier::S,
        tag: Tag::NoXpLoss,
        summary_ru: "Босс: Олрот. Опыт не теряется; ценный трискелион, уникальная фляга и линейные камни.",
        summary_en: "Boss: Olroth. No XP loss; drops Shattered Triskelion, Olroth's Resolve & lineage supports.",
        drops: &[
            "Shattered Triskelion",
            "Olroth's Resolve",
            "Olroth's Crest of the Sun",
            "Olroth's Saga",
            "Olroth's Conviction",
            "Olroth's Hubris",
        ],
    },
    Island {
        id: "Moor_of_Fallen_Skies",
        rumour_ru: "Упавшие звёзды...",
        rumour_en: "Fallen stars...",
        name_ru: "Причал Падших небес",
        name_en: "Moor of Fallen Skies",
        kind: Kind::Expedition,
        tier: Tier::S,
        tag: Tag::None,
        summary_ru: "Особая Великая экспедиция с мощнейшими остатками (включая 10-рунный) и рунами Алдура.",
        summary_en: "Special Grand Expedition with top-tier remnants (incl. 10-rune) and Aldur runes.",
        drops: &["Aldur's Legacy", "Breath of Aldur", "Passion of Aldur", "Ire of Aldur", "Betrayal of Aldur"],
    },
    Island {
        id: "Exhumed_Ruins",
        rumour_ru: "Неизвестные руины...",
        rumour_en: "Unknown ruins...",
        name_ru: "Разрытые руины",
        name_en: "Exhumed Ruins",
        kind: Kind::Unique,
        tier: Tier::S,
        tag: Tag::FreeReveal,
        summary_ru: "Маяк Предтеч (3 лей-линии) — бесплатно открывает соседний регион океана, окупает журнал.",
        summary_en: "Precursor Beacon (3 ley lines) — reveals an adjacent ocean region for free, paying back the Logbook.",
        drops: &[],
    },
    Island {
        id: "The_Jade_Isles",
        rumour_ru: "Обезумевший вождь...",
        rumour_en: "Crazed Chieftain...",
        name_ru: "Нефритовые острова",
        name_en: "The Jade Isles",
        kind: Kind::Boss,
        tier: Tier::S,
        tag: Tag::None,
        summary_ru: "Уникальный босс: Маноки. Шанс дропа топ-камня поддержки Поток Ракиаты.",
        summary_en: "Unique boss: Manoki. Chance to drop the chase lineage support gem Rakiata's Flow.",
        drops: &["Rakiata's Flow"],
    },
    Island {
        id: "Secluded_Temple",
        rumour_ru: "Пьющий звёзды...",
        rumour_en: "Stardrinker...",
        name_ru: "Уединённый храм",
        name_en: "Secluded Temple",
        kind: Kind::Boss,
        tier: Tier::A,
        tag: Tag::NoXpLoss,
        summary_ru: "Босс: Утред. Опыт не теряется; линейные камни Утреда, знак Чаши и уникальная фляга.",
        summary_en: "Boss: Uhtred. No XP loss; drops Uhtred lineage supports, Crest of the Chalice & Uhtred's Chalice.",
        drops: &[
            "Uhtred's Augury",
            "Uhtred's Constellation",
            "Uhtred's Exodus",
            "Uhtred's Omen",
            "Uhtred's Rite",
            "Uhtred's Crest of the Chalice",
            "Uhtred's Saga",
            "Uhtred's Sidereus",
            "Uhtred's Chalice",
        ],
    },
    Island {
        id: "Mournful_Cliffside",
        rumour_ru: "Последняя из павших...",
        rumour_en: "The last to fall...",
        name_ru: "Скорбный утёс",
        name_en: "Mournful Cliffside",
        kind: Kind::Boss,
        tier: Tier::A,
        tag: Tag::NoXpLoss,
        summary_ru: "Босс: Ворана. Опыт не теряется; знак Косы, сага, руна резни и линейный камень осады.",
        summary_en: "Boss: Vorana. No XP loss; drops Vorana's Crest of the Scythe, Saga, Carnage & Siege.",
        drops: &["Vorana's Crest of the Scythe", "Vorana's Saga", "Vorana's Carnage", "Vorana's Siege"],
    },
    Island {
        id: "Sprawling_Jungle",
        rumour_ru: "Конец круга...",
        rumour_en: "End of the circle...",
        name_ru: "Разросшиеся джунгли",
        name_en: "Sprawling Jungle",
        kind: Kind::Boss,
        tier: Tier::A,
        tag: Tag::NoXpLoss,
        summary_ru: "Босс: Медвед. Опыт не теряется; знак Круга, сага, руна ухода и линейный камень вырубки.",
        summary_en: "Boss: Medved. No XP loss; drops Medved's Crest of the Circle, Saga, Tending & Felling.",
        drops: &["Medved's Crest of the Circle", "Medved's Saga", "Medved's Tending", "Medved's Felling"],
    },
    Island {
        id: "The_Fractured_Lake",
        rumour_ru: "Отражающие воды...",
        rumour_en: "Reflective waters...",
        name_ru: "Расколотое озеро",
        name_en: "The Fractured Lake",
        kind: Kind::Unique,
        tier: Tier::A,
        tag: Tag::None,
        summary_ru: "Редкие монстры отзеркалены, +150–300% редкости, в конце ценная отзеркаленная база кольца или амулета.",
        summary_en: "Mirrored rare monsters, +150–300% rarity, rewards a mirrored ring or amulet base at the end.",
        drops: &[],
    },
    Island {
        id: "Untainted_Paradise",
        rumour_ru: "Почти рай.",
        rumour_en: "Almost paradise.",
        name_ru: "Нетронутый рай",
        name_en: "Untainted Paradise",
        kind: Kind::Unique,
        tier: Tier::A,
        tag: Tag::XpOnly,
        summary_ru: "+200–400% к опыту, но предметы с монстров не выпадают — топ-карта чисто под прокачку.",
        summary_en: "+200–400% experience gained, monsters drop no items — top leveling map only.",
        drops: &[],
    },
    Island {
        id: "Frigid_Bluffs",
        rumour_ru: "Холодна как лёд...",
        rumour_en: "Cold as ice...",
        name_ru: "Холодные скалы",
        name_en: "Frigid Bluffs",
        kind: Kind::Expedition,
        tier: Tier::A,
        tag: Tag::None,
        summary_ru: "Сильные остатки на бафф монстров и замороженные боссы — лучший обычный остров для сильных билдов.",
        summary_en: "Strong monster-buff remnants and frozen bosses — best regular Expedition island for strong builds.",
        drops: &[],
    },
    Island {
        id: "Scorched_Cay",
        rumour_ru: "Сульфит!",
        rumour_en: "Sulphite!",
        name_ru: "Выжженный островок",
        name_en: "Scorched Cay",
        kind: Kind::Expedition,
        tier: Tier::A,
        tag: Tag::None,
        summary_ru: "Открытая планировка, остатки на редкость предметов и скрытый босс у залежей сульфита.",
        summary_en: "Open layout, item rarity remnants and a hidden boss near sulphite veins.",
        drops: &[],
    },
    Island {
        id: "Moment_of_Zen",
        rumour_ru: "Славный малый...",
        rumour_en: "A good fellow...",
        name_ru: "Безмятежность",
        name_en: "Moment of Zen",
        kind: Kind::Unique,
        tier: Tier::BPlus,
        tag: Tag::None,
        summary_ru: "Безымянный провидец — торговец бесплатным уникальным предметом на выбор.",
        summary_en: "Nameless Seer — offers a free unique item of your choice.",
        drops: &[],
    },
    Island {
        id: "Craggy_Peninsula",
        rumour_ru: "Бескрайние скалы...",
        rumour_en: "Endless cliffs...",
        name_ru: "Скалистый мыс",
        name_en: "Craggy Peninsula",
        kind: Kind::Expedition,
        tier: Tier::BPlus,
        tag: Tag::None,
        summary_ru: "Открытая планировка, остатки на редкость, тотемы рода и доп. бродячие изгнанники на арене босса.",
        summary_en: "Open layout, rarity remnants, lineage totems and extra rogue exiles in the boss arena.",
        drops: &[],
    },
    Island {
        id: "Castaway",
        rumour_ru: "Всё что блестит...",
        rumour_en: "All that glitters...",
        name_ru: "Изгой",
        name_en: "Castaway",
        kind: Kind::Unique,
        tier: Tier::B,
        tag: Tag::GoldOnly,
        summary_ru: "Босс: Торрек. Дроп конвертируется в золото, закопанные сокровища — карта для фарма золота.",
        summary_en: "Boss: Torrek. Item drops convert into gold with buried treasure — gold-farming map.",
        drops: &[],
    },
    Island {
        id: "Stagnant_Basin",
        rumour_ru: "Нечего пить...",
        rumour_en: "Nothin' to drink...",
        name_ru: "Застойный водоём",
        name_en: "Stagnant Basin",
        kind: Kind::Expedition,
        tier: Tier::B,
        tag: Tag::None,
        summary_ru: "Открытая планировка с нефтяными вышками и массовыми цепными взрывами.",
        summary_en: "Open layout with oil derricks and chain explosions.",
        drops: &[],
    },
    Island {
        id: "Barren_Atoll",
        rumour_ru: "Что-то нечисто...",
        rumour_en: "Somethin' fishy...",
        name_ru: "Бесплодный риф",
        name_en: "Barren Atoll",
        kind: Kind::Expedition,
        tier: Tier::B,
        tag: Tag::None,
        summary_ru: "Фокус на сундуках, золоте и валютных остатках.",
        summary_en: "Focused on chests, gold and currency remnants.",
        drops: &[],
    },
    Island {
        id: "Bleached_Shoals",
        rumour_ru: "Мрачна и ужасна...",
        rumour_en: "Bleak and awful...",
        name_ru: "Выбеленная отмель",
        name_en: "Bleached Shoals",
        kind: Kind::Expedition,
        tier: Tier::B,
        tag: Tag::None,
        summary_ru: "Открытая планировка с закопанными ларцами и тайниками контрабандистов.",
        summary_en: "Open layout with buried strongboxes and smuggler's caches.",
        drops: &[],
    },
    Island {
        id: "Lush_Isle",
        rumour_ru: "Дикие бродят на воле...",
        rumour_en: "Wild roaming free...",
        name_ru: "Зелёный островок",
        name_en: "Lush Isle",
        kind: Kind::Expedition,
        tier: Tier::B,
        tag: Tag::None,
        summary_ru: "Духи Азмери, плотные орды монстров и повышенный опыт.",
        summary_en: "Azmeri wisps, dense monster packs and increased experience.",
        drops: &[],
    },
    Island {
        id: "Grazed_Prairie",
        rumour_ru: "Тепло, но опасно...",
        rumour_en: "Warm but risky...",
        name_ru: "Травянистые прерии",
        name_en: "Grazed Prairie",
        kind: Kind::Expedition,
        tier: Tier::B,
        tag: Tag::None,
        summary_ru: "Равнинная вариация экспедиции с духами Азмери.",
        summary_en: "Open-plains Expedition variant with Azmeri wisps.",
        drops: &[],
    },
    Island {
        id: "Sloughed_Gully",
        rumour_ru: "Хотя бы сухо...",
        rumour_en: "It's dry at least...",
        name_ru: "Осыпавшийся овраг",
        name_en: "Sloughed Gully",
        kind: Kind::Expedition,
        tier: Tier::C,
        tag: Tag::None,
        summary_ru: "Слабейший вариант: остатки на +20% эффективности монстров и сундуки дровосека.",
        summary_en: "Weakest option: +20% monster effectiveness remnants and lumberjack chests.",
        drops: &[],
    },
];

/// Прямоугольник в координатах пикселей снимка игры (независимо от Win32 `RECT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxRect {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl BoxRect {
    pub fn w(self) -> usize {
        self.x1.saturating_sub(self.x0)
    }

    pub fn h(self) -> usize {
        self.y1.saturating_sub(self.y0)
    }
}

/// Найденная карточка «Неизведанные воды»: точный пергамент и вся внешняя рамка (для `beside_card`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardBox {
    pub parchment: BoxRect,
    pub card: BoxRect,
}

/// Подготовленный 2-полосный лист Gray8 для одного вызова WinRT OCR.
pub struct WatersSheet {
    pub gray: Gray,
    /// Граница Y между Полосой 1 (якоря заголовка) и Полосой 2 (слухи).
    pub rumours_y0: f32,
    /// Масштабированная высота Полосы 2 (фоллбек для `median_line_h`).
    pub band2_h: f32,
}

/// Кластерный вердикт по всем найденным островам.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    TopS,
    StrongA,
    GoodA,
    XpAndBPlusA,
    XpOnlyA,
    GoldB,
    Average,
    Weak { has_gold: bool },
    Unreadable,
}

impl Verdict {
    pub fn accent_tier(self) -> Tier {
        match self {
            Verdict::TopS => Tier::S,
            Verdict::StrongA | Verdict::GoodA | Verdict::XpAndBPlusA | Verdict::XpOnlyA => Tier::A,
            Verdict::GoldB | Verdict::Average => Tier::B,
            Verdict::Weak { .. } | Verdict::Unreadable => Tier::C,
        }
    }

    pub fn text(self, ru: bool) -> &'static str {
        match (self, ru) {
            (Verdict::TopS, true) => "Топ-кластер (S) · обязательно открыть",
            (Verdict::TopS, false) => "Top cluster (S) · worth opening",
            (Verdict::StrongA, true) => "Сильный кластер (A) · стоит открыть",
            (Verdict::StrongA, false) => "Strong cluster (A) · worth opening",
            (Verdict::GoodA, true) => "Хороший кластер (A) · окупается",
            (Verdict::GoodA, false) => "Good cluster (A) · solid value",
            (Verdict::XpAndBPlusA, true) => "Кластер на опыт + B+ (A) · стоит открыть",
            (Verdict::XpAndBPlusA, false) => "XP + B+ cluster (A) · worth opening",
            (Verdict::XpOnlyA, true) => "Кластер на опыт (A) · без дропа, только прокачка",
            (Verdict::XpOnlyA, false) => "XP cluster (A) · no drops, leveling only",
            (Verdict::GoldB, true) => "Кластер на золото (B) · фарм золота",
            (Verdict::GoldB, false) => "Gold cluster (B) · gold farming",
            (Verdict::Average, true) => "Средний кластер · по желанию",
            (Verdict::Average, false) => "Average cluster · optional",
            (Verdict::Weak { has_gold: true }, true) => "Слабый кластер · пропустить (есть Изгой на золото)",
            (Verdict::Weak { has_gold: true }, false) => "Weak cluster · skip (has Castaway for gold)",
            (Verdict::Weak { has_gold: false }, true) => "Слабый кластер · лучше пропустить",
            (Verdict::Weak { has_gold: false }, false) => "Weak cluster · skip",
            (Verdict::Unreadable, true) => "Не удалось прочитать слухи",
            (Verdict::Unreadable, false) => "Could not read rumours",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchedIsland {
    pub idx: usize,
    pub count: u8,
    pub matched_ru: bool,
}

impl MatchedIsland {
    pub fn island(&self) -> &'static Island {
        &ISLANDS[self.idx]
    }
}

/// Сырой результат распознавания одного прохода OCR.
#[derive(Clone, Debug)]
pub struct Report {
    pub header_ok: bool,
    pub header_ru: Option<bool>,
    pub russian: bool,
    pub rumour_lines: usize,
    pub matched_lines: usize,
    pub stage1_lines: usize,
    pub total_cost: usize,
    pub islands: Vec<MatchedIsland>,
    pub verdict: Verdict,
}

impl Report {
    /// Кортеж приоритета для выбора лучшего из двух проходов WinRT (RU vs EN).
    pub fn score(&self) -> (bool, usize, usize, i32) {
        (self.header_ok, self.matched_lines, self.stage1_lines, -(self.total_cost as i32))
    }

    /// Язык сматченного словаря (или `header_ru` при 0 совпадений).
    pub fn matched_lang_idx(&self) -> Option<usize> {
        if self.matched_lines > 0 {
            Some(if self.russian { 0 } else { 1 })
        } else {
            self.header_ru.map(|ru| if ru { 0 } else { 1 })
        }
    }
}

/// Оценённый предмет дропа для вывода на карточке острова.
#[derive(Clone, Debug)]
pub struct PricedDrop {
    #[allow(dead_code)]
    pub en: &'static str,
    pub name: String,
    pub ex: f32,
    pub lots: bool,
}

#[derive(Clone, Debug)]
pub struct PricedIsland {
    pub matched: MatchedIsland,
    pub drops: Vec<PricedDrop>,
}

/// Готовый отчёт с живыми ценами журнала и топ-дропа (пересчитывается при обновлении Market/Quotes).
#[derive(Clone, Debug)]
pub struct PricedReport {
    pub report: Report,
    pub logbook_ex: Option<f32>,
    pub logbook_old: bool,
    pub islands: Vec<PricedIsland>,
}

// ------------------------------------------------------------------ 1. Адаптивный детектор карточки

#[inline]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((77u32 * r as u32 + 150u32 * g as u32 + 29u32 * b as u32) >> 8) as u8
}

/// Быстрый адаптивный детектор пергамента «Неизведанные воды» вокруг курсора `at` (`< 0.5 мс`).
/// Инвариантен к яркости (`0.5×..1.5×`), гамме (`0.65..1.45`), HDR, разрешению и 4:3 (`ui_h`).
pub fn find_card(bgra: &[u8], w: usize, h: usize, at: (f32, f32)) -> Option<CardBox> {
    if w < 120 || h < 120 || bgra.len() < w * h * 4 {
        return None;
    }
    let ui_h = (h as f32).min(w as f32 * 9.0 / 16.0);
    let rx0 = (at.0 - 0.38 * ui_h).floor().max(0.0) as usize;
    let rx1 = (at.0 + 0.38 * ui_h).ceil().min(w as f32) as usize;
    let ry0 = (at.1 - 0.46 * ui_h).floor().max(0.0) as usize;
    let ry1 = (at.1 + 0.46 * ui_h).ceil().min(h as f32) as usize;
    if rx1 <= rx0 + 32 || ry1 <= ry0 + 32 {
        return None;
    }

    let step = if w.min(h) < 400 { 2usize } else { 4usize };
    let gw = (rx1 - rx0).div_ceil(step);
    let gh = (ry1 - ry0).div_ceil(step);
    if gw < 8 || gh < 8 {
        return None;
    }

    let mut mxs = Vec::with_capacity(gw * gh);
    for gy in 0..gh {
        let y = (ry0 + gy * step).min(h - 1);
        let row = y * w * 4;
        for gx in 0..gw {
            let x = (rx0 + gx * step).min(w - 1);
            let i = row + x * 4;
            let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
            mxs.push(r.max(g).max(b));
        }
    }
    let p25 = percentile_u8(&mut mxs, 25, 100);
    // Пергамент занимает ~7.3% площади ROI (минимум ~4.4% при меньшем масштабе UI),
    // поэтому `p96` гарантированно попадает в пергамент даже посреди абсолютно пустого тёмного океана.
    let p96 = percentile_u8(&mut mxs, 96, 100);
    if p96 < (p25 as u16 + 30).max(50).min(255) as u8 {
        return None;
    }

    let lum_thr = (p25 as f32 + 0.45 * (p96 - p25) as f32).max(45.0) as u8;
    let mut mask = vec![false; gw * gh];
    for gy in 0..gh {
        let y = (ry0 + gy * step).min(h - 1);
        let row = y * w * 4;
        for gx in 0..gw {
            let x = (rx0 + gx * step).min(w - 1);
            let i = row + x * 4;
            let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            let sat_lim = ((mx as u16 * 32) / 100).max(22).min(255) as u8;
            if mx >= lum_thr && mx - mn <= sat_lim && b.saturating_sub(r) <= 18 && g.saturating_sub(r) <= 18 {
                mask[gy * gw + gx] = true;
            }
        }
    }

    // 4-связные компоненты на сетке `step`.
    let mut seen = vec![false; gw * gh];
    let mut queue = VecDeque::new();
    let mut best: Option<(f32, BoxRect)> = None;

    for sy in 0..gh {
        for sx in 0..gw {
            let start = sy * gw + sx;
            if !mask[start] || seen[start] {
                continue;
            }
            seen[start] = true;
            queue.push_back((sx, sy));
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (sx, sx, sy, sy);
            let mut count = 0usize;
            while let Some((x, y)) = queue.pop_front() {
                count += 1;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                for (nx, ny) in [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ] {
                    if nx < gw && ny < gh {
                        let idx = ny * gw + nx;
                        if mask[idx] && !seen[idx] {
                            seen[idx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            let cc_w = max_x - min_x + 1;
            let cc_h = max_y - min_y + 1;
            let fill = count as f32 / (cc_w * cc_h) as f32;
            if fill < 0.55 {
                continue;
            }
            let x0 = rx0 + min_x * step;
            let x1 = (rx0 + (max_x + 1) * step).min(w);
            let y0 = ry0 + min_y * step;
            let y1 = (ry0 + (max_y + 1) * step).min(h);
            let bw = (x1 - x0) as f32;
            let bh = (y1 - y0) as f32;
            let aspect = bw / bh.max(1.0);
            if !(0.16 * ui_h..=0.42 * ui_h).contains(&bw)
                || !(0.10 * ui_h..=0.30 * ui_h).contains(&bh)
                || !(1.15..=2.35).contains(&aspect)
            {
                continue;
            }

            let parch = BoxRect { x0, y0, x1, y1 };
            if !validate_card_contrast(bgra, w, h, ui_h, parch) {
                continue;
            }
            let cx = x0 as f32 + 0.5 * bw;
            let cy = y0 as f32 + 0.75 * bh;
            let dist2 = (cx - at.0).powi(2) + (cy - at.1).powi(2);
            if best.is_none_or(|(bd, _)| dist2 < bd) {
                best = Some((dist2, parch));
            }
        }
    }

    let (_, parchment) = best?;
    let card = BoxRect {
        x0: (parchment.x0 as f32 - 0.03 * ui_h).max(0.0).floor() as usize,
        y0: (parchment.y0 as f32 - 0.08 * ui_h).max(0.0).floor() as usize,
        x1: (parchment.x1 as f32 + 0.03 * ui_h).min(w as f32).ceil() as usize,
        y1: (parchment.y1 as f32 + 0.11 * ui_h).min(h as f32).ceil() as usize,
    };
    Some(CardBox { parchment, card })
}

fn strip_median_luma(bgra: &[u8], w: usize, x0: usize, x1: usize, y0: usize, y1: usize, stride: usize) -> Option<u8> {
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut vals = Vec::with_capacity(((x1 - x0) / stride + 1) * ((y1 - y0) / stride + 1));
    let mut y = y0;
    while y < y1 {
        let row = y * w * 4;
        let mut x = x0;
        while x < x1 {
            let i = row + x * 4;
            vals.push(luma(bgra[i + 2], bgra[i + 1], bgra[i]));
            x += stride;
        }
        y += stride;
    }
    if vals.is_empty() {
        return None;
    }
    Some(percentile_u8(&mut vals, 50, 100))
}

fn validate_card_contrast(bgra: &[u8], w: usize, h: usize, ui_h: f32, r: BoxRect) -> bool {
    let mut inside = Vec::with_capacity((r.w() / 2 + 1) * (r.h() / 2 + 1));
    let mut y = r.y0;
    while y < r.y1 {
        let row = y * w * 4;
        let mut x = r.x0;
        while x < r.x1 {
            let i = row + x * 4;
            inside.push(luma(bgra[i + 2], bgra[i + 1], bgra[i]));
            x += 2;
        }
        y += 2;
    }
    if inside.len() < 32 {
        return false;
    }
    let p_med = percentile_u8(&mut inside, 65, 100);
    let p_ink = percentile_u8(&mut inside, 15, 1000);
    let min_ink_gap = ((p_med as u16 * 40) / 100).max(30).min(255) as u8;
    if p_med < 45 || p_med.saturating_sub(p_ink) < min_ink_gap {
        return false;
    }

    let bt = (0.018 * ui_h).round().max(3.0) as usize;
    let ty0 = r.y0.saturating_sub(bt);
    let by1 = (r.y1 + bt).min(h);
    let lx0 = r.x0.saturating_sub(bt);
    let rx1 = (r.x1 + bt).min(w);
    if r.y0 < ty0 + 2 || by1 < r.y1 + 2 || r.x0 < lx0 + 2 || rx1 < r.x1 + 2 {
        return false;
    }

    let Some(top_m) = strip_median_luma(bgra, w, r.x0, r.x1, ty0, r.y0, 2) else { return false };
    let Some(bot_m) = strip_median_luma(bgra, w, r.x0, r.x1, r.y1, by1, 2) else { return false };
    let Some(lef_m) = strip_median_luma(bgra, w, lx0, r.x0, r.y0, r.y1, 2) else { return false };
    let Some(rig_m) = strip_median_luma(bgra, w, r.x1, rx1, r.y0, r.y1, 2) else { return false };

    let hi_lim = (p_med as f32 * 0.62).round() as u8;
    let lo_lim = (p_med as f32 * 0.45).round() as u8;
    let borders = [top_m, bot_m, lef_m, rig_m];
    borders.iter().all(|&m| m <= hi_lim) && borders.iter().filter(|&&m| m <= lo_lim).count() >= 3
}

// ------------------------------------------------------------------ 2. Двухполосный препроцессинг

struct Strip {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

/// Инверсия светлого текста (золотая шапка или белая плашка) на тёмном/сером фоне → чёрный на белом.
fn invert_band(bgra: &[u8], w: usize, x0: usize, x1: usize, y0: usize, y1: usize) -> Option<Strip> {
    if x1 <= x0 + 8 || y1 <= y0 + 6 {
        return None;
    }
    let sw = x1 - x0;
    let sh = y1 - y0;
    let mut lum = Vec::with_capacity(sw * sh);
    for y in y0..y1 {
        let row = y * w * 4;
        for x in x0..x1 {
            let i = row + x * 4;
            lum.push(luma(bgra[i + 2], bgra[i + 1], bgra[i]));
        }
    }
    let mut sorted = lum.clone();
    let bg = percentile_u8(&mut sorted, 30, 100) as f32;
    let fg = percentile_u8(&mut sorted, 992, 1000) as f32;
    let span = (fg - bg).max(1.0);
    let px = lum
        .into_iter()
        .map(|v| ((1.0 - ((v as f32 - bg) / span).clamp(0.0, 1.0)) * 255.0).round() as u8)
        .collect();
    Some(Strip { w: sw, h: sh, px })
}

/// Полоса 2 (слухи): относительная маска чата (безопасна при HDR `1.5×`) + разделяемый 2D-фон `bg(x, y)`.
fn normalize_rumours_band(bgra: &[u8], w: usize, x0: usize, x1: usize, y0: usize, y1: usize) -> Option<Strip> {
    if x1 <= x0 + 16 || y1 <= y0 + 12 {
        return None;
    }
    let sw = x1 - x0;
    let sh = y1 - y0;
    let n = sw * sh;
    let mut lum = Vec::with_capacity(n);
    let mut mins = Vec::with_capacity(n);
    for y in y0..y1 {
        let row = y * w * 4;
        for x in x0..x1 {
            let i = row + x * 4;
            let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
            lum.push(luma(r, g, b));
            mins.push(r.min(g).min(b));
        }
    }
    let pb = percentile_u8(&mut mins, 65, 100);
    drop(mins);

    // 1. Относительная маска чата (цветной чат всегда, белый чат — строго при `pb <= 190`).
    let mut is_color = vec![false; n];
    let mut is_white = vec![false; n];
    let mut white_cnt = 0usize;
    let w_thr = pb.saturating_add(35).max(165);
    let check_white = pb <= 190;
    for gy in 0..sh {
        let row = (y0 + gy) * w * 4;
        for gx in 0..sw {
            let i = row + (x0 + gx) * 4;
            let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            let sat = mx - mn;
            let idx = gy * sw + gx;
            if sat >= 45 && (b > r.saturating_add(10) || g > r.saturating_add(10) || g.saturating_add(10) < b || r.saturating_sub(b) >= 85) {
                is_color[idx] = true;
            } else if check_white && mn >= w_thr && sat <= 10 {
                is_white[idx] = true;
                white_cnt += 1;
            }
        }
    }
    let use_white = check_white && white_cnt * 10 <= n;
    let mut chat = vec![false; n];
    let mut queue = VecDeque::new();
    for i in 0..n {
        if is_color[i] || (use_white && is_white[i]) {
            chat[i] = true;
            queue.push_back((i % sw, i / sw, 0u8));
        }
    }
    let outline_thr = (pb as f32 * 0.55) as u8;
    while let Some((x, y, dist)) = queue.pop_front() {
        if dist >= 2 {
            continue;
        }
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < sw && (ny as usize) < sh {
                    let ni = ny as usize * sw + nx as usize;
                    if !chat[ni] && lum[ni] < outline_thr {
                        chat[ni] = true;
                        queue.push_back((nx as usize, ny as usize, dist + 1));
                    }
                }
            }
        }
    }

    // Общая медиана немаскированных пикселей (фоллбек для редких полностью закрытых строк/столбцов).
    let mut global_unmasked: Vec<u8> = (0..n).filter(|&i| !chat[i]).map(|i| lum[i]).collect();
    if global_unmasked.len() < 32 {
        global_unmasked = lum.clone();
    }
    let global_med = percentile_u8(&mut global_unmasked, 65, 100).max(1);

    // 2. Разделяемый 2D-фон: row_p85(y) * col_p80_smooth(x) / median(col_p80_smooth).
    let mut row_p85 = vec![global_med; sh];
    let mut buf = Vec::with_capacity(sw.max(sh));
    for y in 0..sh {
        buf.clear();
        let base = y * sw;
        for x in 0..sw {
            if !chat[base + x] {
                buf.push(lum[base + x]);
            }
        }
        if buf.len() >= 8 {
            row_p85[y] = percentile_u8(&mut buf, 85, 100).max(1);
        }
    }
    let mut col_p80 = vec![global_med; sw];
    for x in 0..sw {
        buf.clear();
        for y in 0..sh {
            let idx = y * sw + x;
            if !chat[idx] {
                buf.push(lum[idx]);
            }
        }
        if buf.len() >= 6 {
            col_p80[x] = percentile_u8(&mut buf, 80, 100).max(1);
        }
    }
    let rad = (sw / 25).max(5);
    let mut prefix = vec![0u32; sw + 1];
    for x in 0..sw {
        prefix[x + 1] = prefix[x] + col_p80[x] as u32;
    }
    let mut col_smooth = vec![global_med; sw];
    for x in 0..sw {
        let a = x.saturating_sub(rad);
        let b = (x + rad + 1).min(sw);
        col_smooth[x] = ((prefix[b] - prefix[a]) / (b - a) as u32).max(1) as u8;
    }
    let col_med = percentile_u8(&mut col_smooth.clone(), 50, 100).max(1) as f32;

    // 3. Отношение lum / bg(x, y) и мягкая растяжка с зажатым диапазоном `>= 0.45`.
    let mut ratios = vec![1.0f32; n];
    let mut valid_ratios = Vec::with_capacity(n);
    for y in 0..sh {
        let rp = row_p85[y] as f32;
        let base = y * sw;
        for x in 0..sw {
            let idx = base + x;
            if chat[idx] {
                ratios[idx] = 1.0;
            } else {
                let bg = (rp * col_smooth[x] as f32 / col_med).max(1.0);
                let r = (lum[idx] as f32 / bg).clamp(0.0, 1.15);
                ratios[idx] = r;
                valid_ratios.push(r);
            }
        }
    }
    if valid_ratios.is_empty() {
        return None;
    }
    let idx_lo = ((valid_ratios.len() - 1) * 5 / 1000).min(valid_ratios.len() - 1);
    let p0_5 = *valid_ratios.select_nth_unstable_by(idx_lo, |a, b| a.total_cmp(b)).1;
    let idx_hi = ((valid_ratios.len() - 1) * 65 / 100).min(valid_ratios.len() - 1);
    let p65 = *valid_ratios.select_nth_unstable_by(idx_hi, |a, b| a.total_cmp(b)).1;
    let lo = p0_5.min(p65 - 0.45).max(0.0);
    let hi = p65.max(lo + 0.45);
    let span = (hi - lo).max(0.01);

    let px = (0..n)
        .map(|i| {
            if chat[i] {
                255
            } else {
                (((ratios[i] - lo) / span).clamp(0.0, 1.0) * 255.0).round() as u8
            }
        })
        .collect();
    Some(Strip { w: sw, h: sh, px })
}

/// Собирает 2-полосный лист Gray8 (`[инверт. шапка (+ рез. плашка)] + зазор + [2D-норм. слухи]`).
pub fn prepare_card(bgra: &[u8], w: usize, h: usize, card: &CardBox, max_dim: usize) -> Option<WatersSheet> {
    if max_dim < 128 || bgra.len() < w * h * 4 {
        return None;
    }
    let p = card.parchment;
    let bw = p.w();
    let bh = p.h();
    if bw < 32 || bh < 24 {
        return None;
    }

    // Полоса 1: инвертированная шапка + резервная плашка при `y0 < 0.35 * bh`.
    let mut anchors: Vec<Strip> = Vec::new();
    let hy0 = (p.y0 as f32 - 0.32 * bh as f32).max(0.0).round() as usize;
    let hy1 = (p.y0 as f32 - 0.03 * bh as f32).max(0.0).round() as usize;
    if (p.y0 as f32) >= 0.12 * bh as f32 && hy1 >= hy0 + 8 {
        if let Some(s) = invert_band(bgra, w, p.x0, p.x1.min(w), hy0, hy1.min(h)) {
            anchors.push(s);
        }
    }
    if (p.y0 as f32) < 0.35 * bh as f32 || anchors.is_empty() {
        let py0 = (p.y0 as f32 + 0.20 * bh as f32).round() as usize;
        let py1 = (p.y0 as f32 + 0.42 * bh as f32).round() as usize;
        let px0 = p.x0 + (0.18 * bw as f32).round() as usize;
        let px1 = p.x1.saturating_sub((0.18 * bw as f32).round() as usize);
        if let Some(s) = invert_band(bgra, w, px0.min(w), px1.min(w), py0.min(h), py1.min(h)) {
            anchors.push(s);
        }
    }
    if anchors.is_empty() {
        return None;
    }

    // Полоса 2: строго зона слухов `0.41..0.99`, X-отступ 3%.
    let rx0 = (p.x0 + (0.03 * bw as f32).round() as usize).min(w);
    let rx1 = p.x1.saturating_sub((0.03 * bw as f32).round() as usize).min(w);
    let ry0 = (p.y0 as f32 + 0.41 * bh as f32).round().min(h as f32) as usize;
    let ry1 = (p.y0 as f32 + 0.99 * bh as f32).round().min(h as f32) as usize;
    let rumours = normalize_rumours_band(bgra, w, rx0, rx1, ry0, ry1)?;

    // Адаптивный масштаб + безопасное ограничение под `max_dim`.
    let mut scale = (400.0 / bh as f32).clamp(1.0, 3.0);
    let max_sw = anchors.iter().map(|s| s.w).chain(std::iter::once(rumours.w)).max().unwrap_or(1) as f32;
    let sum_sh = anchors.iter().map(|s| s.h).sum::<usize>() as f32 + rumours.h as f32;
    let pad_raw = (0.12 * bh as f32).max(8.0);
    let n_gaps = (anchors.len() + 2) as f32; // верхнее поле + зазоры между полосами + нижнее поле
    let safe_max = max_dim.saturating_sub(anchors.len() * 4 + 16) as f32;
    let need_w = max_sw + 2.0 * pad_raw;
    let need_h = sum_sh + n_gaps * pad_raw;
    if need_w * scale > safe_max {
        scale = (safe_max / need_w).min(scale);
    }
    if need_h * scale > safe_max {
        scale = (safe_max / need_h).min(scale);
    }
    scale = scale.max(0.25);

    let pad = (pad_raw * scale).round().max(12.0) as usize;
    let mut pad = pad;
    let scaled_anchors: Vec<(usize, usize)> = anchors
        .iter()
        .map(|s| ((s.w as f32 * scale).round().max(1.0) as usize, (s.h as f32 * scale).round().max(1.0) as usize))
        .collect();
    let (rw, rh) = ((rumours.w as f32 * scale).round().max(1.0) as usize, (rumours.h as f32 * scale).round().max(1.0) as usize);

    let max_dw = scaled_anchors.iter().map(|&(w, _)| w).chain(std::iter::once(rw)).max().unwrap_or(1);
    let sum_dh: usize = scaled_anchors.iter().map(|&(_, h)| h).sum::<usize>() + rh;
    // Гарантируем `out_w <= max_dim` и `out_h <= max_dim`.
    let max_pad_w = max_dim.saturating_sub(max_dw) / 2;
    let max_pad_h = max_dim.saturating_sub(sum_dh) / (anchors.len() + 2);
    pad = pad.min(max_pad_w).min(max_pad_h).max(4);

    let out_w = max_dw + 2 * pad;
    let out_h = sum_dh + (anchors.len() + 2) * pad;
    if out_w > max_dim || out_h > max_dim {
        return None;
    }

    let mut px = vec![255u8; out_w * out_h];
    let mut y = pad;
    for (strip, &(dw, dh)) in anchors.iter().zip(scaled_anchors.iter()) {
        let dx0 = (out_w - dw) / 2;
        scale_bilinear(&strip.px, strip.w, strip.h, &mut px, out_w, dx0, y, dw, dh);
        y += dh + pad;
    }
    // `rumours_y0` — середина белого разделителя строго ПОСЛЕ всех якорных полос Полосы 1.
    let rumours_y0 = (y as f32 - pad as f32 * 0.5).max(0.0);
    let rx_dst = (out_w - rw) / 2;
    scale_bilinear(&rumours.px, rumours.w, rumours.h, &mut px, out_w, rx_dst, y, rw, rh);

    Some(WatersSheet { gray: Gray { w: out_w, h: out_h, px }, rumours_y0, band2_h: rh as f32 })
}

// ------------------------------------------------------------------ 3. Якоря, матчер и вердикт

const HEADER_ANCHORS: [(&str, bool); 5] = [
    ("Неизведанные воды", true),
    ("Слухи об острове", true),
    ("Uncharted Waters", false),
    ("Island Rumours", false),
    ("Rumours of the Island", false),
];

/// Полуглобальное DP: сопоставляет ПОЛНЫЙ `anchor` с любой подстрокой `obs`.
/// Свободные концы только в `obs` (нулевая строка = 0, минимум по последней строке), никогда в `anchor`.
pub(crate) fn semi_global_ocr_distance(anchor: &[char], obs: &[char]) -> usize {
    if anchor.is_empty() {
        return 0;
    }
    let mut prev = vec![0usize; obs.len() + 1];
    let mut row = vec![0usize; obs.len() + 1];
    for (i, &a) in anchor.iter().enumerate() {
        row[0] = (i + 1) * 100;
        for (j, &b) in obs.iter().enumerate() {
            let sub = prev[j] + ocr_pair_cost(a, b);
            let del = prev[j + 1] + 100;
            let ins = row[j] + 100;
            row[j + 1] = sub.min(del).min(ins);
        }
        std::mem::swap(&mut prev, &mut row);
    }
    prev.into_iter().min().unwrap_or(anchor.len() * 100)
}

fn check_header(lines: &[&[Word]]) -> (bool, Option<bool>) {
    let mut best: Option<(f32, bool)> = None;
    for line in lines {
        let text: String = line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let obs = ocr_skeleton(&text);
        if obs.len() < 4 {
            continue;
        }
        for &(anchor_str, is_ru) in &HEADER_ANCHORS {
            let anc = ocr_skeleton(anchor_str);
            let d = semi_global_ocr_distance(&anc, &obs);
            if d <= anc.len() * 22 {
                let rel = d as f32 / anc.len() as f32;
                if best.is_none_or(|(br, _)| rel < br) {
                    best = Some((rel, is_ru));
                }
            }
        }
    }
    match best {
        Some((_, ru)) => (true, Some(ru)),
        None => (false, None),
    }
}

struct RumourEntry {
    idx: usize,
    ru: Vec<char>,
    en: Vec<char>,
}

fn build_entries() -> Vec<RumourEntry> {
    ISLANDS
        .iter()
        .enumerate()
        .map(|(idx, isl)| RumourEntry { idx, ru: ocr_skeleton(isl.rumour_ru), en: ocr_skeleton(isl.rumour_en) })
        .collect()
}

/// Ступень 1: полнострочный `ocr_distance` с защитой от коллизий и обязательным отрывом `second - best`.
fn match_stage1(obs: &[char], entries: &[RumourEntry]) -> Option<(usize, bool, usize)> {
    const LIMIT: usize = 740; // max_cap (440) + max_req_gap (300)
    let mut best = (usize::MAX, 0usize, true, 0usize); // (dist, idx, is_ru, cand_len)
    let mut second_d = usize::MAX;
    for e in entries {
        let dr = ocr_distance(obs, &e.ru, LIMIT);
        let de = ocr_distance(obs, &e.en, LIMIT);
        let (d, is_ru, clen) = if dr <= de { (dr, true, e.ru.len()) } else { (de, false, e.en.len()) };
        if d < best.0 {
            second_d = best.0;
            best = (d, e.idx, is_ru, clen);
        } else if d < second_d {
            second_d = d;
        }
    }
    let (bd, bidx, bru, blen) = best;
    if bd == usize::MAX {
        return None;
    }
    let denom = obs.len().max(blen) * 100;
    let cap = if blen <= 8 {
        200
    } else if blen <= 11 {
        260
    } else {
        (denom * 35 / 100).min(440)
    };
    let req_gap = if bd > 350 { 300 } else { 200 };
    if bd <= cap && second_d.saturating_sub(bd) >= req_gap {
        Some((bidx, bru, bd))
    } else {
        None
    }
}

/// Ступень 2: строго краевой (префикс или суффикс) фоллбек при подтверждённой шапке и `obs.len() >= 5`.
fn match_stage2(obs: &[char], entries: &[RumourEntry]) -> Option<(usize, bool, usize)> {
    let l = obs.len();
    if l < 5 {
        return None;
    }
    let lim = l * 35 + 100;
    let mut best = (usize::MAX, 0usize, true);
    let mut second_d = usize::MAX;

    let edge_dist = |cand: &[char]| -> usize {
        if l > cand.len() {
            return lim + 1;
        }
        let d_pre = ocr_distance(obs, &cand[..l], lim);
        let d_suf = ocr_distance(obs, &cand[cand.len() - l..], lim);
        d_pre.min(d_suf)
    };

    for e in entries {
        let dr = edge_dist(&e.ru);
        let de = edge_dist(&e.en);
        let (d, is_ru) = if dr <= de { (dr, true) } else { (de, false) };
        if d < best.0 {
            second_d = best.0;
            best = (d, e.idx, is_ru);
        } else if d < second_d {
            second_d = d;
        }
    }
    let (bd, bidx, bru) = best;
    let max_best = if l <= 6 { l * 10 } else { l * 15 };
    let min_second = l * 35;
    if bd <= max_best && second_d >= min_second && second_d.saturating_sub(bd) >= 200 {
        Some((bidx, bru, bd))
    } else {
        None
    }
}

fn line_metrics(line: &[Word]) -> Option<(f32, f32)> {
    if line.is_empty() {
        return None;
    }
    let mut top = f32::INFINITY;
    let mut bot = f32::NEG_INFINITY;
    for w in line {
        top = top.min(w.y);
        bot = bot.max(w.y + w.h);
    }
    Some(((top + bot) * 0.5, (bot - top).max(1.0)))
}

/// Монотонное исчерпывающее дерево оценки кластера по всем сматченным островам с учётом кратности `count`.
pub fn evaluate_verdict(islands: &[MatchedIsland]) -> Verdict {
    if islands.is_empty() {
        return Verdict::Unreadable;
    }
    let (mut n_s, mut n_a_loot, mut n_a_xp, mut n_bp, mut n_b, mut n_b_gold) = (0usize, 0, 0, 0, 0, 0);
    for m in islands {
        let c = m.count as usize;
        let isl = m.island();
        match isl.tier {
            Tier::S => n_s += c,
            Tier::A => {
                if isl.tag == Tag::XpOnly {
                    n_a_xp += c;
                } else {
                    n_a_loot += c;
                }
            }
            Tier::BPlus => n_bp += c,
            Tier::B => {
                n_b += c;
                if isl.tag == Tag::GoldOnly {
                    n_b_gold += c;
                }
            }
            Tier::C => {}
        }
    }

    if n_s >= 1 {
        Verdict::TopS
    } else if n_a_loot >= 2 || (n_a_loot >= 1 && (n_a_xp >= 1 || n_bp >= 1)) {
        Verdict::StrongA
    } else if n_a_loot == 1 {
        Verdict::GoodA
    } else if n_a_xp >= 1 {
        if n_bp >= 2 { Verdict::XpAndBPlusA } else { Verdict::XpOnlyA }
    } else if n_bp >= 2 || (n_bp + n_b) >= 3 {
        if n_bp == 0 && n_b_gold == n_b { Verdict::GoldB } else { Verdict::Average }
    } else {
        Verdict::Weak { has_gold: n_b_gold >= 1 }
    }
}

/// Разбирает строки WinRT OCR с 2-полосного листа (`rumours_y0` строго отделяет Полосу 1 от Полосы 2).
pub fn parse_card(lines: &[Vec<Word>], rumours_y0: f32, band2_h: f32) -> Report {
    let mut header_lines: Vec<&[Word]> = Vec::new();
    let mut band2_raw: Vec<(f32, f32, &[Word])> = Vec::new();

    for line in lines {
        let Some((cy, lh)) = line_metrics(line) else { continue };
        if cy < rumours_y0 {
            header_lines.push(line.as_slice());
        } else {
            band2_raw.push((cy, lh, line.as_slice()));
        }
    }

    let (header_ok, header_ru) = check_header(&header_lines);

    // `median_line_h` только по строкам Полосы 2 с `ocr_skeleton.len() >= 3` (фоллбек `0.15 * band2_h`).
    let mut hs: Vec<f32> = band2_raw
        .iter()
        .filter(|(_, _, ws)| {
            let txt: String = ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            ocr_skeleton(&txt).len() >= 3
        })
        .map(|&(_, lh, _)| lh)
        .collect();
    let median_line_h = if hs.is_empty() {
        (0.15 * band2_h).max(12.0)
    } else {
        hs.sort_by(|a, b| a.total_cmp(b));
        hs[hs.len() / 2].max(8.0)
    };

    // Кластеризация всех строк Полосы 2 по центру Y (`|cy1 - cy2| < 0.55 * median_line_h`) + сортировка слов по X.
    band2_raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut clusters: Vec<(f32, usize, Vec<&Word>)> = Vec::new();
    let cy_tol = 0.55 * median_line_h;
    for (cy, _, ws) in band2_raw {
        if let Some(last) = clusters.last_mut() {
            if (cy - last.0).abs() < cy_tol {
                let n = last.1 as f32;
                last.0 = (last.0 * n + cy) / (n + 1.0);
                last.1 += 1;
                last.2.extend(ws.iter());
                continue;
            }
        }
        clusters.push((cy, 1, ws.iter().collect()));
    }

    let entries = build_entries();
    let mut rumour_lines = 0usize;
    let mut matched_lines = 0usize;
    let mut stage1_lines = 0usize;
    let mut total_cost = 0usize;
    let mut ru_votes = 0usize;
    let mut en_votes = 0usize;
    let mut islands: Vec<MatchedIsland> = Vec::new();

    for (_, _, mut words) in clusters {
        words.sort_by(|a, b| a.x.total_cmp(&b.x));
        let text: String = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let skel = ocr_skeleton(&text);
        let alpha_cnt = skel.iter().filter(|c| c.is_alphabetic()).count();
        if skel.len() < 3 || alpha_cnt < 2 {
            continue;
        }
        rumour_lines += 1;

        let matched = if let Some((idx, is_ru, d)) = match_stage1(&skel, &entries) {
            stage1_lines += 1;
            Some((idx, is_ru, d))
        } else if header_ok {
            match_stage2(&skel, &entries)
        } else {
            None
        };

        if let Some((idx, is_ru, d)) = matched {
            matched_lines += 1;
            total_cost += d;
            if is_ru {
                ru_votes += 1;
            } else {
                en_votes += 1;
            }
            if let Some(slot) = islands.iter_mut().find(|m| m.idx == idx) {
                slot.count = slot.count.saturating_add(1);
            } else {
                islands.push(MatchedIsland { idx, count: 1, matched_ru: is_ru });
            }
        }
    }

    islands.sort_by_key(|m| (m.island().tier, m.island().kind, m.idx));
    debug_assert_eq!(matched_lines, islands.iter().map(|m| m.count as usize).sum::<usize>());

    let russian = if ru_votes != en_votes {
        ru_votes > en_votes
    } else {
        header_ru.unwrap_or(true)
    };
    let verdict = evaluate_verdict(&islands);

    Report {
        header_ok,
        header_ru,
        russian,
        rumour_lines,
        matched_lines,
        stage1_lines,
        total_cost,
        islands,
        verdict,
    }
}

// ------------------------------------------------------------------ 4. Прайсинг дропа и дозапрос котировок

/// Локализованное имя дропа: проверяет все 3 пространства имён (`Item`, `Unique`, `Gem`).
pub fn localize_drop(pack: &Pack, en: &str, ru: bool) -> String {
    if !ru {
        return en.to_string();
    }
    pack.item(Ns::Item, en)
        .or_else(|| pack.item(Ns::Unique, en))
        .or_else(|| pack.item(Ns::Gem, en))
        .map(|e| e.ru.to_string())
        .unwrap_or_else(|| en.to_string())
}

/// Единый резолвер живой цены одного дропа (отсеивает непродаваемые `q.low <= 0.0`).
pub fn resolve_drop(pack: &Pack, market: &Market, quotes: &Quotes, league: &str, now: u64, en: &'static str, ru: bool) -> Option<PricedDrop> {
    if let Some(ex) = market.get(en) {
        return Some(PricedDrop { en, name: localize_drop(pack, en, ru), ex, lots: false });
    }
    if pack.item(Ns::Unique, en).is_some() {
        if let Some(q) = quotes.get(league, en, now).filter(|q| q.low > 0.0) {
            return Some(PricedDrop { en, name: localize_drop(pack, en, ru), ex: q.low, lots: true });
        }
    } else if pack.item(Ns::Gem, en).is_some() {
        let key = format!("{en} (Support)");
        if let Some(q) = quotes.get(league, &key, now).filter(|q| q.low > 0.0) {
            return Some(PricedDrop { en, name: localize_drop(pack, en, ru), ex: q.low, lots: true });
        }
    }
    None
}

/// Оценивает отчёт живыми ценами `Expedition Logbook` и топ-3 самого дорогого дропа по каждому острову.
pub fn price(pack: &Pack, market: &Market, quotes: &Quotes, league: &str, now: u64, report: Report) -> PricedReport {
    let ru = report.russian;
    let logbook_ex = market.get("Expedition Logbook");
    let logbook_old = market.len() > 0 && market.old(now);
    let islands = report
        .islands
        .iter()
        .map(|m| {
            let mut drops: Vec<PricedDrop> = m
                .island()
                .drops
                .iter()
                .filter_map(|&en| resolve_drop(pack, market, quotes, league, now, en, ru))
                .collect();
            drops.sort_by(|a, b| b.ex.total_cmp(&a.ex));
            drops.truncate(3);
            PricedIsland { matched: m.clone(), drops }
        })
        .collect();
    PricedReport { report, logbook_ex, logbook_old, islands }
}

/// Список ключей дропа, которых ещё нет ни на бирже, ни в `Quotes` (для `tell()` и `Act::Prices`).
/// Для `Ns::Gem` фоллбек в `Quotes` включается только при `market.len() > 0` (защита от флуда при старте).
/// Намеренно НЕ фильтрует `q.low == 0.0`, чтобы уже проверенные непродаваемые уники не запрашивались по кругу.
pub fn unpriced(pack: &Pack, market: &Market, quotes: &Quotes, league: &str, now: u64, report: &Report) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for m in &report.islands {
        for &en in m.island().drops {
            if market.get(en).is_some() {
                continue;
            }
            let key = if pack.item(Ns::Unique, en).is_some() {
                en.to_string()
            } else if market.len() > 0 && pack.item(Ns::Gem, en).is_some() {
                format!("{en} (Support)")
            } else {
                continue;
            };
            if quotes.get(league, &key, now).is_none() && seen.insert(key.clone()) {
                out.push(key);
            }
        }
    }
    out
}

/// Выбор экранной координаты X панели рядом с карточкой: справа, если помещается, иначе флип влево
/// (работает с отрицательными координатами вторичного монитора слева), иначе сторона с большим запасом.
pub fn pick_beside_x(card_left: i32, card_right: i32, gap: i32, panel_w: i32, scr_left: i32, scr_right: i32) -> i32 {
    let right_x = card_right + gap;
    if right_x + panel_w <= scr_right {
        return right_x;
    }
    let left_x = card_left - gap - panel_w;
    if left_x >= scr_left {
        return left_x;
    }
    let space_right = scr_right - (card_right + gap);
    let space_left = (card_left - gap) - scr_left;
    if space_left > space_right { left_x } else { right_x }
}
