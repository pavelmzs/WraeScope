//! Общая модель назначений для меню и регистрации Win32.
use super::{config, exped_ui::ExpedCfg, input};
use std::{fs, io, path::Path};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub const LABELS: [&str; 5] = [
    "Проверить цену",
    "Открыть или скрыть коллекцию",
    "Сканировать реликт",
    "Добавить отдельный реликт",
    "Выбрать реликт для замены",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Bindings {
    pub keys: [String; 5],
    pub only_game: bool,
    pub middle: bool,
}

impl Default for Bindings {
    fn default() -> Self {
        Self::from_config(&config::Config::default(), &ExpedCfg::default())
    }
}

impl Bindings {
    pub fn from_config(cfg: &config::Config, e: &ExpedCfg) -> Self {
        Self {
            keys: [
                cfg.hotkey.clone(),
                e.hotkey.clone(),
                e.scan.clone(),
                e.add.clone(),
                e.pick.clone(),
            ],
            only_game: cfg.only_in_game,
            middle: e.middle,
        }
    }

    pub fn apply(&self, cfg: &mut config::Config, e: &mut ExpedCfg) {
        let [check, toggle, scan, add, pick] = self.keys.clone();
        cfg.hotkey = check;
        cfg.only_in_game = self.only_game;
        e.hotkey = toggle;
        e.scan = scan;
        e.add = add;
        e.pick = pick;
        e.middle = self.middle;
    }

    pub fn conflict(&self) -> Option<(usize, String)> {
        for (i, name) in self.keys.iter().enumerate() {
            let Some((mods, key)) = input::parse_hotkey(name) else {
                return Some((i, format!("Выберите клавишу для «{}»", LABELS[i])));
            };
            if key == VK_F12.0 as u32
                || (key == VK_F4.0 as u32 && mods.contains(MOD_ALT))
                || (key == b'C' as u32 && mods.contains(MOD_ALT | MOD_CONTROL))
            {
                return Some((i, format!("{name} зарезервировано. Выберите другое сочетание")));
            }
            if let Some(j) = self.keys[..i]
                .iter()
                .position(|v| input::parse_hotkey(v) == Some((mods, key)))
            {
                return Some((i, format!("{name} уже назначено для «{}»", LABELS[j])));
            }
        }
        None
    }

    // Собственные горячие клавиши сняты на время работы редактора.
    pub fn check_available(&self) -> Result<(), String> {
        if let Some((_, msg)) = self.conflict() {
            return Err(msg);
        }
        for name in &self.keys {
            let (mods, vk) = input::parse_hotkey(name).ok_or("Неверное сочетание")?;
            unsafe {
                RegisterHotKey(None, 0x5a1, mods, vk)
                    .map_err(|_| format!("{name} занято другой программой или Windows"))?;
                let _ = UnregisterHotKey(None, 0x5a1);
            }
        }
        Ok(())
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_at(&config::path(), &config::dir().join("expedition.ini"))
    }

    fn save_at(&self, main: &Path, exped: &Path) -> io::Result<()> {
        let original = |p: &Path| match fs::read(p) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        };
        let a = original(main)?;
        let b = original(exped)?;
        let main_text = a
            .as_deref()
            .map(crate::settings::decode)
            .unwrap_or_else(|| config::Config::default().text());
        let exped_text = b.as_deref().map(crate::settings::decode).unwrap_or_default();
        let main_new = patch(
            &main_text,
            &[
                ("hotkey", &self.keys[0]),
                ("only_in_game", if self.only_game { "да" } else { "нет" }),
            ],
        );
        let exped_new = patch(
            &exped_text,
            &[
                ("expedition_hotkey", &self.keys[1]),
                ("expedition_scan", &self.keys[2]),
                ("expedition_add", &self.keys[3]),
                ("expedition_pick", &self.keys[4]),
                ("expedition_middle", if self.middle { "true" } else { "false" }),
            ],
        );
        // Откат первой записи при ошибке второй.
        let replace = |p: &Path, bytes: &[u8]| {
            let tmp = p.with_extension("keys.tmp");
            fs::write(&tmp, bytes)?;
            let result = fs::rename(&tmp, p);
            if result.is_err() {
                let _ = fs::remove_file(tmp);
            }
            result
        };
        if a.as_deref() != Some(main_new.as_bytes()) {
            replace(main, main_new.as_bytes())?;
        }
        if b.as_deref() != Some(exped_new.as_bytes()) {
            if let Err(e) = replace(exped, exped_new.as_bytes()) {
                if a.as_deref() != Some(main_new.as_bytes()) {
                    if let Some(old) = a {
                        replace(main, &old)?;
                    } else {
                        fs::remove_file(main)?;
                    }
                }
                return Err(e);
            }
        }
        Ok(())
    }
}

// Сохраняем канал, пользовательские комментарии и неизвестные параметры.
pub(super) fn patch(text: &str, fields: &[(&str, &str)]) -> String {
    let mut lines = Vec::new();
    let mut seen = vec![false; fields.len()];
    for line in text.lines() {
        let key = line.split_once('=').map(|(k, _)| k.trim()).unwrap_or("");
        if let Some(i) = fields.iter().position(|(name, _)| {
            key.eq_ignore_ascii_case(name) || (*name == "expedition_hotkey" && key.eq_ignore_ascii_case("hotkey"))
        }) {
            if !seen[i] {
                lines.push(format!("{} = {}", fields[i].0, fields[i].1));
            }
            seen[i] = true;
        } else {
            lines.push(line.to_owned());
        }
    }
    for (i, (k, v)) in fields.iter().enumerate() {
        if !seen[i] {
            lines.push(format!("{k} = {v}"));
        }
    }
    lines.join("\r\n") + "\r\n"
}

pub fn key_name(vk: u32, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    let key = match vk {
        48..=57 | 65..=90 => (vk as u8 as char).to_string(),
        112..=135 => format!("F{}", vk - 111),
        _ => return None,
    };
    let mut name = String::new();
    if ctrl {
        name.push_str("Ctrl+");
    }
    if alt {
        name.push_str("Alt+");
    }
    if shift {
        name.push_str("Shift+");
    }
    name.push_str(&key);
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_and_save_bindings() {
        let old = ExpedCfg::parse("hotkey = Alt+Q\nexpedition_scan = Alt+R\n");
        assert_eq!(old.add, "Shift+Alt+R");
        assert_eq!(old.pick, "Ctrl+Alt+R");
        let dir = std::env::temp_dir().join(format!("wraescope-keys-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let a = dir.join("settings.ini");
        let b = dir.join("expedition.ini");
        fs::write(&a, "# comment\nchannel = beta\nkeep = 123\n").unwrap();
        fs::write(&b, "hotkey = F6\nexpedition_debug = true\nexpedition_lang = en\n").unwrap();
        let mut keys = Bindings::default();
        keys.keys = ["Alt+Q", "Ctrl+Alt+T", "Alt+R", "F8", "Shift+F9"].map(String::from);
        keys.only_game = false;
        keys.middle = false;
        keys.save_at(&a, &b).unwrap();
        let raw = fs::read_to_string(&a).unwrap();
        assert!(raw.contains("# comment") && raw.contains("keep = 123") && raw.contains("channel = beta"));
        let cfg = config::Config::parse(&raw);
        let e = ExpedCfg::parse(&fs::read_to_string(&b).unwrap());
        assert!(e.debug);
        assert_eq!(keys, Bindings::from_config(&cfg, &e));
        fs::remove_file(a).unwrap();
        fs::remove_file(b).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    #[ignore = "Кратковременная регистрация тестовых сочетаний в Windows"]
    fn windows_detects_occupied_shortcuts() {
        let mut keys = Bindings::default();
        keys.keys = std::array::from_fn(|i| format!("Ctrl+Alt+Shift+F{}", 19 + i));
        keys.check_available().unwrap();
        let (mods, key) = input::parse_hotkey(&keys.keys[2]).unwrap();
        unsafe {
            RegisterHotKey(None, 0x5a2, mods, key).unwrap();
        }
        let result = keys.check_available();
        unsafe {
            UnregisterHotKey(None, 0x5a2).unwrap();
        }
        assert!(result.unwrap_err().contains("F21"));
        keys.check_available().unwrap();
    }

    #[test]
    fn conflicts_and_physical_keys() {
        let mut b = Bindings::default();
        assert!(b.conflict().is_none());
        b.keys[1] = "alt+e".into();
        assert_eq!(b.conflict().unwrap().0, 1);
        b.keys[1] = "Control+Alt+C".into();
        assert!(b.conflict().is_some());
        b.keys[1] = "Alt+Shift+Y".into();
        b.keys[0] = "SHIFT+ALT+Y".into();
        assert!(b.conflict().is_some());
        assert_eq!(key_name(118, true, false, false).as_deref(), Some("Ctrl+F7"));
        assert_eq!(key_name(82, false, true, true).as_deref(), Some("Alt+Shift+R"));
    }
}
