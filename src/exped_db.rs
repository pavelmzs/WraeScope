//! База рун большой экспедиции (`data/expedition.bin`, формат `EXPD` v1).
//! Собирает `tools/build_expedition.py` из `poe2db.tw` (RU + EN).
//!
//! Чистый модуль без зависимостей от Windows: на вход можно передать внешний файл
//! из `%LOCALAPPDATA%\WraeScope\expedition.bin`; при любой ошибке проверки он безопасно
//! откатывается к встроенной копии.

use crate::pack::fnv;
use crate::png::Img;
use std::collections::HashMap;

static EMBEDDED: &[u8] = include_bytes!("../data/expedition.bin");

const MAGIC: &[u8; 4] = b"EXPD";
const SCHEMA_VERSION: u16 = 1;
const MAX_RAW_LEN: usize = 2 * 1024 * 1024;
pub const TEMPLATE_SIZE: usize = 24;
pub const TEMPLATE_LEN: usize = TEMPLATE_SIZE * TEMPLATE_SIZE;
pub const TEMPLATE_RADIUS: f32 = 10.5;
pub const TEMPLATE_CENTER: f32 = 11.5;
pub const SPRITE_SIZE: usize = 32;
pub const SPRITE_RGBA_LEN: usize = SPRITE_SIZE * SPRITE_SIZE * 4;

/// Единая круговая маска шаблона `24×24` (`1.0` внутри круга `TEMPLATE_RADIUS`, `0.0` снаружи).
pub fn template_weight(idx: usize) -> f32 {
    let x = (idx % TEMPLATE_SIZE) as f32;
    let y = (idx / TEMPLATE_SIZE) as f32;
    let dx = x - TEMPLATE_CENTER;
    let dy = y - TEMPLATE_CENTER;
    if dx * dx + dy * dy <= TEMPLATE_RADIUS * TEMPLATE_RADIUS {
        1.0
    } else {
        0.0
    }
}

/// Язык отображения названий и описаний рун.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExpedLang {
    #[default]
    Auto,
    Ru,
    En,
}

impl ExpedLang {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "ru" | "rus" | "russian" => Self::Ru,
            "en" | "eng" | "english" => Self::En,
            _ => Self::Auto,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Ru => "ru",
            Self::En => "en",
        }
    }
}

/// Одна руна экспедиции с текстами, шаблоном распознавания и спрайтами для UI.
#[derive(Debug)]
pub struct RuneDef {
    pub code: String,
    pub code_hash: u64,
    pub is_rare: bool,
    pub name_ru: String,
    pub name_en: String,
    pub title_ru: String,
    pub title_en: String,
    pub monster_normal_ru: String,
    pub monster_normal_en: String,
    pub monster_power_ru: String,
    pub monster_power_en: String,
    pub player_ru: String,
    pub player_en: String,
    /// Нормализованный знаковый шаблон `24×24` (светлый глиф на тёмном, круг `TEMPLATE_RADIUS`).
    pub template: [i8; TEMPLATE_LEN],
    /// Тот же шаблон в `f32` для прямого вызова `icons::alike`.
    pub template_f32: [f32; TEMPLATE_LEN],
    /// Оригинальный `32×32` straight-RGBA спрайт для `Canvas::picture`.
    pub sprite: Img,
    /// Предвыпеченная обесцвеченная и приглушённая копия для серых карточек `DuplicateGrey`.
    pub sprite_grey: Img,
}

impl RuneDef {
    pub fn name(&self, ru: bool) -> &str {
        if ru { &self.name_ru } else { &self.name_en }
    }

    pub fn title(&self, ru: bool) -> &str {
        if ru { &self.title_ru } else { &self.title_en }
    }

    pub fn monster_normal(&self, ru: bool) -> &str {
        if ru { &self.monster_normal_ru } else { &self.monster_normal_en }
    }

    pub fn monster_power(&self, ru: bool) -> &str {
        if ru { &self.monster_power_ru } else { &self.monster_power_en }
    }

    pub fn player(&self, ru: bool) -> &str {
        if ru { &self.player_ru } else { &self.player_en }
    }
}

/// Загруженная база рун экспедиции.
#[derive(Debug)]
pub struct ExpedDb {
    pub flags: u16,
    pub runes: Vec<RuneDef>,
    by_hash: HashMap<u64, usize>,
    by_code: HashMap<String, usize>,
}

impl ExpedDb {
    pub fn get_by_hash(&self, code_hash: u64) -> Option<&RuneDef> {
        self.by_hash.get(&code_hash).map(|&i| &self.runes[i])
    }

    pub fn get_by_code(&self, code: &str) -> Option<&RuneDef> {
        self.by_code.get(code).map(|&i| &self.runes[i])
    }

    pub fn len(&self) -> usize {
        self.runes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.runes.is_empty()
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or_else(|| "смещение переполнено".to_string())?;
        let s = self.buf.get(self.pos..end).ok_or_else(|| "неожиданный конец файла".to_string())?;
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u64(&mut self) -> Result<u64, String> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn string(&mut self) -> Result<String, String> {
        let len = self.u16()? as usize;
        let b = self.take(len)?;
        std::str::from_utf8(b)
            .map(str::to_owned)
            .map_err(|_| "невалидный UTF-8 в строке".to_string())
    }
}

/// В базе обе иконки синие. На табличках в игре у них свои цвета,
/// независимо от короны и усиления. Меняем только RGBA для отрисовки.
fn display_sprite(code: &str, src: &[u8]) -> Img {
    let mut px = src.to_vec();
    if matches!(code, "RemnantRuneOpulent" | "RemnantRuneWisdom") {
        for c in px.chunks_exact_mut(4) {
            let (r, g, b) = (c[0], c[1], c[2]);
            if c[3] == 0 || b <= r || b <= g {
                continue;
            }
            // Сохраняем градации яркости, блики и прозрачность контура.
            let mix = |a: u8, b: u8| ((3 * a as u16 + b as u16) / 4) as u8;
            let rgb = if code == "RemnantRuneOpulent" {
                [b, mix(g, b), mix(r, g)]
            } else {
                let light = mix(b, r);
                [light, light, mix(b, g)]
            };
            c[..3].copy_from_slice(&rgb);
        }
    }
    Img { w: SPRITE_SIZE, h: SPRITE_SIZE, px }
}

fn make_greyscale(src: &[u8]) -> Img {
    let mut px = Vec::with_capacity(src.len());
    for c in src.chunks_exact(4) {
        let lum = (0.30 * c[0] as f32 + 0.59 * c[1] as f32 + 0.11 * c[2] as f32) * 0.72;
        let g = lum.round().clamp(0.0, 255.0) as u8;
        let a = ((c[3] as f32) * 0.78).round().clamp(0.0, 255.0) as u8;
        px.extend_from_slice(&[g, g, g, a]);
    }
    Img { w: SPRITE_SIZE, h: SPRITE_SIZE, px }
}

/// Разбирает байты формата `EXPD` v1 с полной валидацией границ и полей.
pub fn parse_bytes(data: &[u8]) -> Result<ExpedDb, String> {
    if data.len() < 12 {
        return Err("файл короче заголовка (12 байт)".into());
    }
    if &data[0..4] != MAGIC {
        return Err("неверная сигнатура (ожидалось EXPD)".into());
    }
    let version = u16::from_le_bytes([data[4], data[5]]);
    if version != SCHEMA_VERSION {
        return Err(format!("неподдерживаемая версия схемы {version} (ожидалась {SCHEMA_VERSION})"));
    }
    let flags = u16::from_le_bytes([data[6], data[7]]);
    let raw_len = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
    if raw_len > MAX_RAW_LEN {
        return Err(format!("размер после распаковки {raw_len} превышает лимит {MAX_RAW_LEN}"));
    }

    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(&data[12..], MAX_RAW_LEN)
        .map_err(|e| format!("ошибка распаковки deflate: {e:?}"))?;
    if raw.len() != raw_len {
        return Err(format!("несовпадение raw_len: в заголовке {raw_len}, по факту {}", raw.len()));
    }

    let mut r = Reader { buf: &raw, pos: 0 };
    let count = r.u16()? as usize;
    let mut runes = Vec::with_capacity(count);
    let mut by_hash = HashMap::with_capacity(count);
    let mut by_code = HashMap::with_capacity(count);

    for i in 0..count {
        let code = r.string()?;
        if code.is_empty() {
            return Err(format!("руна #{i}: пустой code"));
        }
        let code_hash = r.u64()?;
        let expected_hash = fnv(&code);
        if code_hash != expected_hash {
            return Err(format!("руна {code}: неверный code_hash"));
        }
        if by_hash.contains_key(&code_hash) {
            return Err(format!("дубликат code_hash для {code}"));
        }
        let is_rare_raw = r.u8()?;
        let is_rare = match is_rare_raw {
            0 => false,
            1 => true,
            v => return Err(format!("руна {code}: недопустимый is_rare={v}")),
        };

        let name_ru = r.string()?;
        let name_en = r.string()?;
        let title_ru = r.string()?;
        let title_en = r.string()?;
        let monster_normal_ru = r.string()?;
        let monster_normal_en = r.string()?;
        let monster_power_ru = r.string()?;
        let monster_power_en = r.string()?;
        let player_ru = r.string()?;
        let player_en = r.string()?;

        let tpl_bytes = r.take(TEMPLATE_LEN)?;
        let mut template = [0i8; TEMPLATE_LEN];
        let mut template_f32 = [0.0f32; TEMPLATE_LEN];
        for (j, &b) in tpl_bytes.iter().enumerate() {
            let v = b as i8;
            template[j] = v;
            template_f32[j] = v as f32;
        }

        let sprite_bytes = r.take(SPRITE_RGBA_LEN)?;
        let sprite = display_sprite(&code, sprite_bytes);
        let sprite_grey = make_greyscale(sprite_bytes);

        by_hash.insert(code_hash, i);
        by_code.insert(code.clone(), i);
        runes.push(RuneDef {
            code,
            code_hash,
            is_rare,
            name_ru,
            name_en,
            title_ru,
            title_en,
            monster_normal_ru,
            monster_normal_en,
            monster_power_ru,
            monster_power_en,
            player_ru,
            player_en,
            template,
            template_f32,
            sprite,
            sprite_grey,
        });
    }

    if r.pos != raw.len() {
        return Err(format!("лишние хвостовые байты: прочитано {}, всего {}", r.pos, raw.len()));
    }

    Ok(ExpedDb { flags, runes, by_hash, by_code })
}

/// Загружает базу рун: сначала проверяет внешний override (если передан), при ошибке
/// безопасно откатывается к встроенному `data/expedition.bin` и возвращает текст предупреждения.
pub fn load_bytes(override_bytes: Option<&[u8]>) -> (ExpedDb, Option<String>) {
    let mut warn = None;
    if let Some(ext) = override_bytes {
        match parse_bytes(ext) {
            Ok(db) => return (db, None),
            Err(e) => warn = Some(format!("внешний expedition.bin отклонён, беру встроенный: {e}")),
        }
    }
    let db = parse_bytes(EMBEDDED).expect("встроенный data/expedition.bin повреждён");
    (db, warn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_colors_match_expedition_plaques() {
        let (db, _) = load_bytes(None);
        let color = |code: &str| {
            let mut rgb = [0u32; 3];
            let mut count = 0;
            for p in db.get_by_code(code).unwrap().sprite.px.chunks_exact(4) {
                if p[3] > 160 {
                    for i in 0..3 { rgb[i] += p[i] as u32; }
                    count += 1;
                }
            }
            rgb.map(|v| v / count)
        };
        let [r, g, b] = color("RemnantRuneOpulent");
        assert!(r > g + 25 && g > b + 30);
        let [r, g, b] = color("RemnantRuneWisdom");
        assert!(r > 160 && r.abs_diff(g) < 8 && r.abs_diff(b) < 25);
        let [r, g, b] = color("RemnantRuneFire");
        assert!(b > g && g > r);
        let [r, g, b] = color("RemnantRareRuneTime");
        assert!(b > r && r > g);
    }

    #[test]
    fn embedded_loads_and_has_valid_runes() {
        let (db, warn) = load_bytes(None);
        assert!(warn.is_none());
        assert!(EMBEDDED.len() < 200 * 1024, "expedition.bin слишком большой: {} B", EMBEDDED.len());
        assert!(db.len() >= 30, "ожидалось >= 30 рун, получено {}", db.len());
        let rare = db.runes.iter().filter(|r| r.is_rare).count();
        let std_cnt = db.len() - rare;
        assert_eq!(rare, 10, "ожидалось 10 редких рун");
        assert!(std_cnt >= 23, "ожидалось >= 23 стандартных рун");

        for r in &db.runes {
            assert!(!r.code.is_empty());
            assert_eq!(r.code_hash, fnv(&r.code));
            assert!(!r.name_ru.is_empty(), "{} missing name_ru", r.code);
            assert!(!r.name_en.is_empty(), "{} missing name_en", r.code);
            assert!(!r.monster_normal_ru.is_empty(), "{} missing monster_normal_ru", r.code);
            assert!(!r.monster_normal_en.is_empty(), "{} missing monster_normal_en", r.code);
            assert!(!r.monster_power_ru.is_empty(), "{} missing monster_power_ru", r.code);
            assert!(!r.monster_power_en.is_empty(), "{} missing monster_power_en", r.code);
            assert_eq!(r.sprite.w, SPRITE_SIZE);
            assert_eq!(r.sprite.h, SPRITE_SIZE);
            assert_eq!(r.sprite.px.len(), SPRITE_RGBA_LEN);
            assert_eq!(r.sprite_grey.px.len(), SPRITE_RGBA_LEN);

            // Проверяем, что шаблон непустой и совпадает сам с собой с NCC == 1.0
            let self_score = crate::icons::alike(
                &r.template_f32,
                |i| r.template_f32[i],
                template_weight,
            );
            assert!((self_score - 1.0).abs() < 1e-3, "{} self NCC={self_score}", r.code);

            // Вне круга значения строго 0
            for idx in 0..TEMPLATE_LEN {
                if template_weight(idx) == 0.0 {
                    assert_eq!(r.template[idx], 0, "{} nonzero outside circle at {idx}", r.code);
                }
            }
        }

        // Проверяем поиск по code и code_hash
        let fire = db.get_by_code("RemnantRuneFire").expect("RemnantRuneFire missing");
        assert!(!fire.is_rare);
        assert!(db.get_by_hash(fire.code_hash).is_some());
        assert!(!fire.player_ru.is_empty());
        assert!(!fire.player_en.is_empty());

        let sky = db.get_by_code("RemnantRareRuneSky").expect("RemnantRareRuneSky missing");
        assert!(sky.is_rare);
        let power = db.get_by_code("RemnantRareRunePower").expect("RemnantRareRunePower missing");
        assert!(power.is_rare);
    }

    #[test]
    fn templates_are_distinct_across_runes() {
        let (db, _) = load_bytes(None);
        for (i, a) in db.runes.iter().enumerate() {
            let mut best = f32::NEG_INFINITY;
            let mut best_code = "";
            for (j, b) in db.runes.iter().enumerate() {
                if i == j {
                    continue;
                }
                let s = crate::icons::alike(&a.template_f32, |k| b.template_f32[k], template_weight);
                if s > best {
                    best = s;
                    best_code = &b.code;
                }
            }
            assert!(
                best < 0.90,
                "слишком похожие шаблоны: {} vs {} (NCC={best:.3})",
                a.code,
                best_code
            );
        }
    }

    #[test]
    fn corrupt_override_falls_back_safely() {
        let cases: &[&[u8]] = &[
            b"",
            b"BAD!",
            b"EXPD\x02\x00\x00\x00\x00\x00\x00\x00",
            b"EXPD\x01\x00\x00\x00\xFF\xFF\xFF\x7F",
            b"EXPD\x01\x00\x00\x00\x10\x00\x00\x00\xFF\xFF",
        ];
        for bad in cases {
            let (db, warn) = load_bytes(Some(bad));
            assert!(warn.is_some(), "ожидалось предупреждение для битых данных");
            assert!(db.len() >= 30);
        }
    }

    #[test]
    fn rejects_trailing_bytes_and_bad_is_rare() {
        let mut raw = vec![];
        raw.extend_from_slice(&1u16.to_le_bytes()); // count
        let code = b"TestRune";
        raw.extend_from_slice(&(code.len() as u16).to_le_bytes());
        raw.extend_from_slice(code);
        raw.extend_from_slice(&fnv("TestRune").to_le_bytes());
        raw.push(2); // невалидный is_rare
        for _ in 0..10 {
            raw.extend_from_slice(&0u16.to_le_bytes());
        }
        raw.extend(std::iter::repeat_n(0u8, TEMPLATE_LEN + SPRITE_RGBA_LEN));

        let mut comp = miniz_oxide::deflate::compress_to_vec(&raw, 6);
        let mut pkt = Vec::with_capacity(12 + comp.len());
        pkt.extend_from_slice(MAGIC);
        pkt.extend_from_slice(&SCHEMA_VERSION.to_le_bytes());
        pkt.extend_from_slice(&0u16.to_le_bytes());
        pkt.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        pkt.append(&mut comp);
        assert!(parse_bytes(&pkt).is_err());

        // Теперь чиним is_rare, но добавляем лишний хвостовой байт
        raw[2 + 2 + code.len() + 8] = 0;
        raw.push(0xAA);
        let mut comp2 = miniz_oxide::deflate::compress_to_vec(&raw, 6);
        let mut pkt2 = Vec::with_capacity(12 + comp2.len());
        pkt2.extend_from_slice(MAGIC);
        pkt2.extend_from_slice(&SCHEMA_VERSION.to_le_bytes());
        pkt2.extend_from_slice(&0u16.to_le_bytes());
        pkt2.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        pkt2.append(&mut comp2);
        assert!(parse_bytes(&pkt2).is_err());
    }
}
