//! Настройки: обычный текстовый файл в папке данных программы.

pub use crate::settings::Config;
use std::io::ErrorKind;
use std::path::PathBuf;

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
        // файл может на миг занять редактор или антивирус
        for left in (0..5).rev() {
            match std::fs::read(path()) {
                Ok(b) => return Config::parse(&crate::settings::decode(&b)),
                Err(e) if e.kind() == ErrorKind::NotFound => break,
                Err(e) if left == 0 => {
                    super::net::log(&format!("settings.ini не прочитан, взял обычные значения, файл не трогаю: {e}"));
                    return Config { unread: true, ..Config::default() };
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(40)),
            }
        }
        let c = Config::default();
        c.save();
        c
    }

    /// Пишем рядом и подменяем целиком: оборванная запись не оставит полфайла.
    pub fn save(&self) {
        if self.unread {
            return;
        }
        let new = path().with_extension("tmp");
        if std::fs::write(&new, self.text()).is_ok() && std::fs::rename(&new, path()).is_err() {
            let _ = std::fs::write(path(), self.text());
            let _ = std::fs::remove_file(&new);
        }
    }
}
