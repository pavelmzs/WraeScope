//! Настройки: обычный текстовый файл в папке данных программы.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub hotkey: String,
    /// Пусто = текущая лига сайта.
    pub league: String,
    pub site: String,
    pub slack: f32,
    pub instant: bool,
    pub scale: f32,
    pub only_in_game: bool,
    /// Рассказывать сайту цены проверенных уникальных вещей.
    pub share: bool,
    /// Цены прямо на наградах ритуала и рядом со строками книги.
    pub labels: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { hotkey: "Alt+E".into(), league: String::new(), site: "https://wraeclast-market.onrender.com".into(), slack: 10.0, instant: true, scale: 1.0, only_in_game: true, share: true, labels: true }
    }
}

/// Папка данных: %LOCALAPPDATA%\WraeScope. Рядом с самой программой ничего не создаётся.
pub fn dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        crate::update::home(&std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from))
    })
    .clone()
}
pub fn path() -> PathBuf {
    dir().join("settings.ini")
}

impl Config {
    pub fn load() -> Config {
        let mut c = Config::default();
        let Ok(s) = std::fs::read_to_string(path()) else {
            c.save();
            return c;
        };
        for l in s.trim_start_matches('\u{feff}').lines().filter(|l| !l.trim_start().starts_with(['#', ';'])) {
            let Some((k, v)) = l.split_once('=') else { continue };
            let v = v.trim();
            let yes = matches!(v.to_lowercase().as_str(), "1" | "да" | "yes" | "true");
            match k.trim() {
                "hotkey" => c.hotkey = v.into(),
                "league" => c.league = if v.eq_ignore_ascii_case("auto") { String::new() } else { v.into() },
                "site" => c.site = v.into(),
                "slack" => c.slack = v.parse::<f32>().unwrap_or(10.0).clamp(0.0, 60.0),
                "instant" => c.instant = yes,
                "scale" => c.scale = v.replace(',', ".").parse::<f32>().unwrap_or(1.0).clamp(0.7, 2.0),
                "only_in_game" => c.only_in_game = yes,
                "share" => c.share = yes,
                "labels" => c.labels = yes,
                _ => {}
            }
        }
        c
    }

    pub fn save(&self) {
        let b = |x: bool| if x { "да" } else { "нет" };
        let s = format!(
            "\u{feff}# Настройки WraeScope. После правки: значок в трее -> «Перечитать настройки».\r\n\r\n\
             # Горячая клавиша: Alt+E, Ctrl+D, F4 ...\r\nhotkey = {}\r\n\r\n\
             # Лига: auto (как на сайте) или точное имя\r\nleague = {}\r\n\r\n\
             # Откуда брать цены валюты\r\nsite = {}\r\n\r\n\
             # Запас в процентах: 10 = «Расширенный» ищет от 90% значений, «Быстрая цена» от 95%\r\nslack = {}\r\n\r\n\
             # Только лоты с мгновенным выкупом (да) или все (нет)\r\ninstant = {}\r\n\r\n\
             # Размер окна: 1 = обычный, 1.2 = крупнее\r\nscale = {}\r\n\r\n\
             # Клавиша работает только в окне игры\r\nonly_in_game = {}\r\n\r\n\
             # Добавлять цены проверенных уникальных вещей в общую базу сайта: только лига, название и цена\r\nshare = {}\r\n\r\n\
             # Писать цены прямо на наградах ритуала и рядом со строками книги экспедиции\r\nlabels = {}\r\n",
            self.hotkey,
            if self.league.is_empty() { "auto" } else { &self.league },
            self.site,
            self.slack,
            b(self.instant),
            self.scale,
            b(self.only_in_game),
            b(self.share),
            b(self.labels)
        );
        let _ = std::fs::write(path(), s);
    }
}
