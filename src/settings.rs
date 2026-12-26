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

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub hotkey: String,
    /// Пусто = текущая лига сайта.
    pub league: String,
    pub site: String,
    pub slack: f32,
    pub scale: f32,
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
        Config { hotkey: "Alt+E".into(), league: String::new(), site: "https://wraeclast-market.onrender.com".into(), slack: 10.0, scale: 1.0, only_in_game: true, share: true, labels: true, channel: Channel::Stable, unread: false }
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
    pub fn parse(s: &str) -> Config {
        let mut c = Config::default();
        let number = |v: &str, or: f32| v.trim_end_matches('%').trim().replace(',', ".").parse::<f32>().ok().filter(|x| x.is_finite()).unwrap_or(or);
        for l in s.lines().filter(|l| !l.trim_start().starts_with(['#', ';'])) {
            let Some((k, v)) = l.split_once('=') else { continue };
            let v = v.trim();
            let yes = matches!(v.to_lowercase().as_str(), "1" | "да" | "yes" | "true");
            match k.trim() {
                "hotkey" => c.hotkey = v.into(),
                "league" => c.league = if v.eq_ignore_ascii_case("auto") { String::new() } else { v.into() },
                "site" => c.site = v.into(),
                "slack" => c.slack = number(v, 10.0).clamp(0.0, 60.0),
                "scale" => c.scale = number(v, 1.0).clamp(0.7, 2.0),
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
             # Размер окна: 1 = обычный, 1.2 = крупнее\r\nscale = {}\r\n\r\n\
             # Клавиша работает только в окне игры\r\nonly_in_game = {}\r\n\r\n\
             # Добавлять цены проверенных уникальных вещей в общую базу сайта: только лига, название и цена\r\nshare = {}\r\n\r\n\
             # Писать цены прямо на наградах ритуала и рядом со строками книги экспедиции\r\nlabels = {}\r\n\r\n\
             # Канал версии: stable (основная) или beta (экспериментальная)\r\nchannel = {}\r\n",
            self.hotkey,
            if self.league.is_empty() { "auto" } else { &self.league },
            self.site,
            self.slack,
            self.scale,
            b(self.only_in_game),
            b(self.share),
            b(self.labels),
            self.channel.code()
        )
    }
}
