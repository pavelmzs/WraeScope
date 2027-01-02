//! Содержимое settings.ini: разбор и запись. Сам файл читает `win/config.rs`.

/// Канал обновлений и сборок: основная эталонная версия или экспериментальная.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub fn parse(s: &str) -> Channel {
        match s.trim().to_lowercase().as_str() {
            "beta" | "modded" | "experimental" | "бета" => Channel::Beta,
            _ => Channel::Stable,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Channel::Stable => "Stable",
            Channel::Beta => "Beta",
        }
    }

    pub fn title(self, ru: bool) -> &'static str {
        match (self, ru) {
            (Channel::Stable, true) => "Stable (основная)",
            (Channel::Stable, false) => "Stable (main)",
            (Channel::Beta, true) => "Beta (экспериментальная)",
            (Channel::Beta, false) => "Beta (experimental)",
        }
    }

    pub fn other(self) -> Channel {
        match self {
            Channel::Stable => Channel::Beta,
            Channel::Beta => Channel::Stable,
        }
    }

    pub fn exe_name(self) -> &'static str {
        match self {
            Channel::Stable => "WraeScope_stable.exe",
            Channel::Beta => "WraeScope_beta.exe",
        }
    }
}

pub const SCALE_MIN: f32 = 0.70;
pub const SCALE_MAX: f32 = 2.00;
pub const FONT_MIN: f32 = 0.80;
pub const FONT_MAX: f32 = 1.60;
pub const WIDTH_MIN: f32 = 0.85;
pub const WIDTH_MAX: f32 = 1.50;
pub const MENU_MIN: f32 = 0.70;
pub const MENU_MAX: f32 = 2.00;
pub const MARKS_MIN: f32 = 0.70;
pub const MARKS_MAX: f32 = 2.00;

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

fn fmt_num(v: f32) -> String {
    let r = round2(v);
    let s = format!("{r:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// Все параметры адаптации и кастомизации размеров интерфейса.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayCfg {
    /// Автоадаптация от разрешения экрана/игры (база 1080p, без двойного масштаба с DPI Windows).
    pub auto_scale: bool,
    /// Общий масштаб панели (0.70..=2.00).
    pub scale: f32,
    /// Отдельный масштаб шрифта в панели (0.80..=1.60).
    pub font_scale: f32,
    /// Ширина панели (0.85..=1.50).
    pub panel_width: f32,
    /// Масштаб меню трея / шестерёнки (0.70..=2.00).
    pub menu_scale: f32,
    /// Масштаб плашек цен поверх игры (ритуал, книга экспедиции) (0.70..=2.00).
    pub marks_scale: f32,
}

impl Default for DisplayCfg {
    fn default() -> Self {
        Self {
            auto_scale: true,
            scale: 1.0,
            font_scale: 1.0,
            panel_width: 1.0,
            menu_scale: 1.0,
            marks_scale: 1.0,
        }
    }
}

impl DisplayCfg {
    pub fn clamped(self) -> Self {
        Self {
            auto_scale: self.auto_scale,
            scale: round2(self.scale.clamp(SCALE_MIN, SCALE_MAX)),
            font_scale: round2(self.font_scale.clamp(FONT_MIN, FONT_MAX)),
            panel_width: round2(self.panel_width.clamp(WIDTH_MIN, WIDTH_MAX)),
            menu_scale: round2(self.menu_scale.clamp(MENU_MIN, MENU_MAX)),
            marks_scale: round2(self.marks_scale.clamp(MARKS_MIN, MARKS_MAX)),
        }
    }

    pub fn is_default(self) -> bool {
        let d = Self::default();
        self.auto_scale == d.auto_scale
            && (self.scale - d.scale).abs() < 0.005
            && (self.font_scale - d.font_scale).abs() < 0.005
            && (self.panel_width - d.panel_width).abs() < 0.005
            && (self.menu_scale - d.menu_scale).abs() < 0.005
            && (self.marks_scale - d.marks_scale).abs() < 0.005
    }
}

/// Базовый масштаб под монитор/окно игры без двойного умножения с системным DPI Windows.
/// На 1080p при 100% DPI = 1.0; на 1440p (2K) при 100% или 125% DPI = 1.333; на 4K = 2.0.
pub fn auto_base_scale(monitor_dpi: u32, ref_h: i32, auto_scale: bool) -> f32 {
    let win_scale = (monitor_dpi.max(48) as f32 / 96.0).clamp(0.5, 4.0);
    if !auto_scale || ref_h <= 0 {
        return win_scale;
    }
    let res_scale = (ref_h as f32 / 1080.0).clamp(0.80, 2.25);
    if ref_h >= 1080 {
        win_scale.max(res_scale)
    } else if win_scale > 1.05 {
        win_scale
    } else {
        res_scale
    }
}

/// Итоговый масштаб рендера (базовый × ручной множитель пользователя).
pub fn effective_scale(monitor_dpi: u32, ref_h: i32, auto_scale: bool, user_scale: f32) -> f32 {
    (auto_base_scale(monitor_dpi, ref_h, auto_scale) * user_scale).clamp(0.60, 3.00)
}

/// Итоговый DPI для `Canvas::new`.
pub fn effective_dpi(monitor_dpi: u32, ref_h: i32, auto_scale: bool, user_scale: f32) -> f32 {
    96.0 * effective_scale(monitor_dpi, ref_h, auto_scale, user_scale)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub hotkey: String,
    /// Пусто = текущая лига сайта.
    pub league: String,
    pub site: String,
    pub slack: f32,
    pub scale: f32,
    /// Автоадаптация размера под разрешение (база 1080p, без двойного масштаба с DPI Windows).
    pub auto_scale: bool,
    /// Отдельный масштаб шрифта в панели (0.80..=1.60).
    pub font_scale: f32,
    /// Ширина панели (0.85..=1.50).
    pub panel_width: f32,
    /// Масштаб всплывающего меню (0.70..=2.00).
    pub menu_scale: f32,
    /// Масштаб плашек цен поверх игры (0.70..=2.00).
    pub marks_scale: f32,
    pub only_in_game: bool,
    /// Рассказывать сайту цены проверенных уникальных вещей.
    pub share: bool,
    /// Цены прямо на наградах ритуала и рядом со строками книги.
    pub labels: bool,
    /// Выбранный канал версии: Stable или Beta.
    pub channel: Channel,
    /// Файл есть, но прочитать его не вышло: здесь значения по умолчанию, и писать их поверх настроек игрока нельзя.
    pub unread: bool,
}

impl Default for Config {
    fn default() -> Self {
        let d = DisplayCfg::default();
        Config {
            hotkey: "Alt+E".into(),
            league: String::new(),
            site: "https://wraeclast-market.onrender.com".into(),
            slack: 10.0,
            scale: d.scale,
            auto_scale: d.auto_scale,
            font_scale: d.font_scale,
            panel_width: d.panel_width,
            menu_scale: d.menu_scale,
            marks_scale: d.marks_scale,
            only_in_game: true,
            share: true,
            labels: true,
            channel: Channel::Stable,
            unread: false,
        }
    }
}

/// Текст файла в любой кодировке Блокнота: UTF-8, UTF-16 или старая русская (Windows-1251).
pub fn decode(b: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|p| f([p[0], p[1]])).collect::<Vec<_>>());
    match b {
        [0xFF, 0xFE, ..] => wide(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => wide(u16::from_be_bytes),
        _ => match std::str::from_utf8(b) {
            Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
            // нужны только буквы «да», «нет», «бета», остальное в значениях латиницей
            Err(_) => b.iter().map(|&c| if c >= 0xC0 { char::from_u32(0x410 + c as u32 - 0xC0).unwrap_or('?') } else if c < 0x80 { c as char } else { '?' }).collect(),
        },
    }
}

impl Config {
    pub fn display(&self) -> DisplayCfg {
        DisplayCfg {
            auto_scale: self.auto_scale,
            scale: self.scale,
            font_scale: self.font_scale,
            panel_width: self.panel_width,
            menu_scale: self.menu_scale,
            marks_scale: self.marks_scale,
        }
        .clamped()
    }

    pub fn apply_display(&mut self, d: DisplayCfg) {
        let d = d.clamped();
        self.auto_scale = d.auto_scale;
        self.scale = d.scale;
        self.font_scale = d.font_scale;
        self.panel_width = d.panel_width;
        self.menu_scale = d.menu_scale;
        self.marks_scale = d.marks_scale;
    }

    pub fn parse(s: &str) -> Config {
        let mut c = Config::default();
        let number = |v: &str, or: f32| v.trim_end_matches('%').trim().replace(',', ".").parse::<f32>().ok().filter(|x| x.is_finite()).unwrap_or(or);
        let factor = |v: &str, or: f32, lo: f32, hi: f32| {
            let trimmed = v.trim();
            let pct = trimmed.ends_with('%');
            let raw = trimmed.trim_end_matches('%').trim().replace(',', ".").parse::<f32>().ok().filter(|x| x.is_finite());
            let val = match raw {
                Some(x) if pct => x / 100.0,
                Some(x) => x,
                None => or,
            };
            round2(val.clamp(lo, hi))
        };
        for l in s.lines().filter(|l| !l.trim_start().starts_with(['#', ';'])) {
            let Some((k, v)) = l.split_once('=') else { continue };
            let v = v.trim();
            let yes = matches!(v.to_lowercase().as_str(), "1" | "да" | "yes" | "true");
            match k.trim() {
                "hotkey" => c.hotkey = v.into(),
                "league" => c.league = if v.eq_ignore_ascii_case("auto") { String::new() } else { v.into() },
                "site" => c.site = v.into(),
                "slack" => c.slack = number(v, 10.0).clamp(0.0, 60.0),
                "scale" => c.scale = factor(v, 1.0, SCALE_MIN, SCALE_MAX),
                "auto_scale" => c.auto_scale = yes,
                "font_scale" => c.font_scale = factor(v, 1.0, FONT_MIN, FONT_MAX),
                "panel_width" => c.panel_width = factor(v, 1.0, WIDTH_MIN, WIDTH_MAX),
                "menu_scale" => c.menu_scale = factor(v, 1.0, MENU_MIN, MENU_MAX),
                "marks_scale" => c.marks_scale = factor(v, 1.0, MARKS_MIN, MARKS_MAX),
                "only_in_game" => c.only_in_game = yes,
                "share" => c.share = yes,
                "labels" => c.labels = yes,
                "channel" => c.channel = Channel::parse(v),
                _ => {} // и прежнее «instant»: личный обмен теперь выбирают в окне, на один предмет
            }
        }
        c
    }

    pub fn text(&self) -> String {
        let b = |x: bool| if x { "да" } else { "нет" };
        format!(
            "\u{feff}# Настройки WraeScope. После правки: значок в трее -> «Перечитать настройки».\r\n\r\n\
             # Горячая клавиша: Alt+E, Ctrl+D, F4 ...\r\nhotkey = {}\r\n\r\n\
             # Лига: auto (как на сайте) или точное имя\r\nleague = {}\r\n\r\n\
             # Откуда брать цены валюты\r\nsite = {}\r\n\r\n\
             # Запас в процентах: 10 = «Расширенный» ищет от 90% значений, «Быстрая цена» от 95%\r\nslack = {}\r\n\r\n\
             # Автоадаптация размера под разрешение экрана (база 1080p, без двойного масштаба с DPI Windows)\r\nauto_scale = {}\r\n\r\n\
             # Общий масштаб окна: 1 = обычный (100%), 1.2 = крупнее (120%)\r\nscale = {}\r\n\r\n\
             # Отдельный масштаб шрифта в панели: 1 = обычный, 1.2 = крупнее текст (0.8..1.6)\r\nfont_scale = {}\r\n\r\n\
             # Ширина панели: 1 = обычная, 1.15 = шире на 15% (0.85..1.5)\r\npanel_width = {}\r\n\r\n\
             # Масштаб меню трея и настроек: 1 = обычный (0.7..2.0)\r\nmenu_scale = {}\r\n\r\n\
             # Масштаб плашек цен поверх игры (ритуал и экспедиция): 1 = обычный (0.7..2.0)\r\nmarks_scale = {}\r\n\r\n\
             # Клавиша работает только в окне игры\r\nonly_in_game = {}\r\n\r\n\
             # Отправлять на сайт анонимные агрегаты цен и роллов/статов проверенных уников, карт T15–T16 и плиток (без аккаунта, client_id и текста предмета)\r\nshare = {}\r\n\r\n\
             # Писать цены прямо на наградах ритуала и рядом со строками книги экспедиции\r\nlabels = {}\r\n\r\n\
             # Канал версии: stable (основная) или beta (экспериментальная)\r\nchannel = {}\r\n",
            self.hotkey,
            if self.league.is_empty() { "auto" } else { &self.league },
            self.site,
            self.slack,
            b(self.auto_scale),
            fmt_num(self.scale),
            fmt_num(self.font_scale),
            fmt_num(self.panel_width),
            fmt_num(self.menu_scale),
            fmt_num(self.marks_scale),
            b(self.only_in_game),
            b(self.share),
            b(self.labels),
            self.channel.code()
        )
    }
}
