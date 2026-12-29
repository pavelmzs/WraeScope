//! Обновление программы и переключение каналов Stable / Beta из раздела Releases на GitHub.
//!
//! Адрес репозитория задаётся в одном месте: строка `repository` в Cargo.toml. Пусто — обновления выключены.
//! Ключей доступа здесь нет и быть не должно: выпуски публичные.
//!
//! Два канала лежат рядом в одной папке (`WraeScope_stable.exe` и `WraeScope_beta.exe`) и пользуются
//! общей папкой данных `%LOCALAPPDATA%\WraeScope` (настройки, иконки, кэш и журнал).
//! Обновление внутри канала: скачать -> сверить размер и SHA-256 -> записать `.new` -> сверить с диска ->
//! переименовать текущий в `.old`, новый поставить на его место -> дождаться `ready версия` (иначе откат).
//! Переключение канала: если соседний `.exe` уже на диске — запустить его сразу; иначе скачать в `.tmp`,
//! дважды сверить, атомарно переименовать в целевой `.exe` и запустить с рукопожатием до выхода старого.

pub use crate::settings::Channel;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Метка пробной сборки: у таких сборок номер версии общий. В выпусках её нет.
const BUILD: Option<&str> = option_env!("WRAESCOPE_BUILD");
/// Явная метка канала при сборке (`stable` или `beta`).
const ENV_CHANNEL: Option<&str> = option_env!("WRAESCOPE_CHANNEL");

/// Номер версии, а у пробной сборки ещё и её метка.
pub fn named() -> String {
    BUILD.map_or(VERSION.to_string(), |b| format!("{VERSION}, сборка {b}"))
}

/// Канал и номер версии для меню и подсказок.
pub fn named_channel(ch: Channel) -> String {
    format!("{} {}", ch.short(), named())
}

/// Обычное имя файла в выпуске (для совместимости со старыми версиями и сайтом).
pub const ASSET: &str = "WraeScope.exe";
/// С этим ключом старая версия запускает новую (понимают все версии начиная с эталонной).
pub const FLAG: &str = "--after-update";
/// Дополнительный ключ при переключении канала: новая версия покажет уведомление о смене канала.
pub const SWITCH_FLAG: &str = "--after-switch";
/// Сколько ждать ответа от запущенной новой версии.
const START: Duration = Duration::from_secs(20);
const MAX: u64 = 32 << 20;

/// `[major, minor, patch, pre]`: у обычного выпуска `pre == u32::MAX`, у `-beta` — `0`, у `-beta.N` — `N`.
pub type Version = [u32; 4];

#[cfg(test)]
pub const fn ver(a: u32, b: u32, c: u32) -> Version {
    [a, b, c, u32::MAX]
}

#[cfg(test)]
pub const fn beta_ver(a: u32, b: u32, c: u32, pre: u32) -> Version {
    [a, b, c, pre]
}

/// Где спрашивать о выпуске и откуда разрешено качать.
pub struct Source {
    pub api: String,
    pub releases: String,
    pub files: String,
}

impl Source {
    pub fn github(repo: &str) -> Option<Source> {
        let name = repo.trim_end_matches('/').trim_end_matches(".git").strip_prefix("https://github.com/")?;
        let (owner, repo) = name.split_once('/')?;
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        (ok(owner) && ok(repo)).then(|| Source {
            api: format!("https://api.github.com/repos/{name}/releases/latest"),
            releases: format!("https://api.github.com/repos/{name}/releases?per_page=25"),
            files: format!("https://github.com/{name}/releases/download/"),
        })
    }

    pub fn api_for(&self, ch: Channel) -> &str {
        match ch {
            Channel::Stable => &self.api,
            Channel::Beta => &self.releases,
        }
    }
}

pub fn source() -> Option<Source> {
    #[cfg(feature = "demo")]
    if let Ok(h) = std::env::var("DEMO_UPDATE") {
        return Some(Source { api: format!("http://{h}/latest"), releases: format!("http://{h}/releases"), files: format!("http://{h}/") });
    }
    Source::github(REPO)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub url: String,
    pub size: u64,
    pub sha: [u8; 32],
}

pub fn version(s: &str) -> Option<Version> {
    let s = s.trim();
    let s = s.strip_prefix("beta-").unwrap_or(s).trim_start_matches(['v', 'V']);
    let (core, pre) = match s.split_once('-') {
        None => (s, u32::MAX),
        Some((c, rest)) => {
            if rest.is_empty() || !rest.chars().all(|x| x.is_ascii_alphanumeric() || x == '.') {
                return None;
            }
            let pre = match rest.split_once('.') {
                Some((tag, n)) if !tag.is_empty() && tag.chars().all(|x| x.is_ascii_alphabetic()) => n.parse::<u32>().ok().filter(|&n| n < u32::MAX)?,
                None if rest.chars().all(|x| x.is_ascii_alphabetic()) => 0,
                None => {
                    let cut = rest.find(|x: char| x.is_ascii_digit())?;
                    let (tag, n) = rest.split_at(cut);
                    if tag.is_empty() || !tag.chars().all(|x| x.is_ascii_alphabetic()) {
                        return None;
                    }
                    n.parse::<u32>().ok().filter(|&n| n < u32::MAX)?
                }
                _ => return None,
            };
            (c, pre)
        }
    };
    let mut p = core.split('.').map(|x| x.parse().ok());
    let v = [p.next()??, p.next()??, p.next()??, pre];
    p.next().is_none().then_some(v)
}

pub fn show(v: Version) -> String {
    match v[3] {
        u32::MAX => format!("{}.{}.{}", v[0], v[1], v[2]),
        0 => format!("{}.{}.{}-beta", v[0], v[1], v[2]),
        n => format!("{}.{}.{}-beta.{n}", v[0], v[1], v[2]),
    }
}

fn sha(s: &str) -> Option<[u8; 32]> {
    let h = s.strip_prefix("sha256:").filter(|h| h.len() == 64 && h.is_ascii())?;
    let mut o = [0; 32];
    for (i, b) in o.iter_mut().enumerate() {
        *b = u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(o)
}

/// Выпуск уже виден, а файл к нему ещё собирается: это не ошибка, надо зайти позже.
pub const SOON: &str = "Новая версия ещё собирается, загляни через несколько минут.";

/// Выбирает файл выпуска для канала: сначала профильный `WraeScope_stable.exe` / `WraeScope_beta.exe`, затем `WraeScope.exe`.
fn pick_asset<'a>(assets: &'a [serde_json::Value], ch: Channel) -> Option<&'a serde_json::Value> {
    for want in [ch.exe_name(), ASSET] {
        if let Some(a) = assets.iter().find(|a| a["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(want))) {
            return Some(a);
        }
    }
    None
}

fn parse_release(src: &Source, v: &serde_json::Value, ch: Channel, ver: Version) -> Result<Release, String> {
    let a = v["assets"].as_array().and_then(|a| pick_asset(a, ch)).ok_or(SOON)?;
    let url = a["browser_download_url"].as_str().filter(|u| u.starts_with(&src.files)).ok_or("адрес файла ведёт не в наш репозиторий")?;
    let size = a["size"].as_u64().filter(|s| (1..=MAX).contains(s)).ok_or("неверный размер файла в выпуске")?;
    let sha = a["digest"].as_str().and_then(sha).ok_or("в выпуске нет контрольной суммы SHA-256")?;
    Ok(Release { version: ver, url: url.into(), size, sha })
}

fn find_in_channel(body: &[u8], ch: Channel) -> Result<Option<(serde_json::Value, Version)>, String> {
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|_| "GitHub прислал непонятный ответ".to_string())?;
    // Stable никогда не берёт prerelease. Beta берёт самую свежую не-draft версию вообще:
    // если вышел более новый Stable, Beta плавно обновится на него (сохраняя канал Beta),
    // а при выходе следующей беты (например, 0.6.1-beta.1 > 0.6.0) сразу подхватит её.
    let only_stable = ch == Channel::Stable;
    match v {
        serde_json::Value::Object(_) => {
            let tag = v["tag_name"].as_str().ok_or("в ответе GitHub нет номера версии")?;
            let ver = version(tag).ok_or_else(|| format!("непонятный номер версии: {tag}"))?;
            if v["draft"] == true || (only_stable && v["prerelease"] == true) {
                return Ok(None);
            }
            Ok(Some((v, ver)))
        }
        serde_json::Value::Array(list) => {
            let mut best: Option<(serde_json::Value, Version)> = None;
            let mut bad_tag: Option<String> = None;
            for item in list {
                if item["draft"] == true || (only_stable && item["prerelease"] == true) {
                    continue;
                }
                let Some(tag) = item["tag_name"].as_str() else {
                    bad_tag.get_or_insert_with(|| "в ответе GitHub нет номера версии".into());
                    continue;
                };
                match version(tag) {
                    Some(ver) => {
                        if best.as_ref().is_none_or(|(_, b)| ver > *b) {
                            best = Some((item, ver));
                        }
                    }
                    None => {
                        bad_tag.get_or_insert_with(|| format!("непонятный номер версии: {tag}"));
                    }
                }
            }
            match (best, bad_tag) {
                (Some(b), _) => Ok(Some(b)),
                (None, Some(e)) => Err(e),
                (None, None) => Ok(None),
            }
        }
        _ => Err("GitHub прислал непонятный ответ".into()),
    }
}

/// Свежий выпуск выбранного канала независимо от текущей версии (для скачивания второго канала).
pub fn latest_for(src: &Source, body: &[u8], ch: Channel) -> Result<Option<Release>, String> {
    let Some((v, ver)) = find_in_channel(body, ch)? else { return Ok(None) };
    parse_release(src, &v, ch, ver).map(Some)
}

/// Проверка обновлений строго внутри выбранного канала. None — новее ничего нет.
pub fn newer_for(src: &Source, body: &[u8], ch: Channel, mine: Version) -> Result<Option<Release>, String> {
    let Some((v, ver)) = find_in_channel(body, ch)? else { return Ok(None) };
    if ver <= mine {
        return Ok(None);
    }
    parse_release(src, &v, ch, ver).map(Some)
}

/// Разобрать ответ GitHub для канала Stable. None — новее ничего нет.
#[cfg(test)]
pub fn newer(src: &Source, body: &[u8], mine: Version) -> Result<Option<Release>, String> {
    newer_for(src, body, Channel::Stable, mine)
}

/// Определяет канал запущенного файла по его имени (`*_stable.exe` / `*_beta.exe`) или метке беты.
/// `None` — нейтральное имя `WraeScope.exe` обычной сборки: работает как Stable, но уважает `channel = beta` при запуске со старого ярлыка.
pub fn detect_channel(exe: &Path, version_str: &str, env_channel: Option<&str>) -> Option<Channel> {
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    if stem.ends_with("_beta") {
        return Some(Channel::Beta);
    }
    if stem.ends_with("_stable") {
        return Some(Channel::Stable);
    }
    match env_channel.map(str::trim) {
        Some(s) if s.eq_ignore_ascii_case("beta") || s.eq_ignore_ascii_case("modded") => Some(Channel::Beta),
        _ if version_str.contains('-') => Some(Channel::Beta),
        _ => None,
    }
}

pub fn runtime_channel(exe: &Path) -> Option<Channel> {
    detect_channel(exe, VERSION, ENV_CHANNEL)
}

/// Путь к соседнему `.exe` выбранного канала в той же папке.
pub fn sibling_exe(exe: &Path, ch: Channel) -> PathBuf {
    exe.with_file_name(ch.exe_name())
}

pub fn is_valid_exe(p: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(p) else { return false };
    let Ok(m) = f.metadata() else { return false };
    if !m.is_file() || !(64..=MAX).contains(&m.len()) {
        return false;
    }
    if cfg!(windows) {
        let mut mz = [0u8; 2];
        return f.read_exact(&mut mz).is_ok() && &mz == b"MZ";
    }
    true
}

/// Есть ли рядом готовый к запуску `.exe` выбранного канала.
pub fn has_channel_exe(exe: &Path, ch: Channel) -> bool {
    is_valid_exe(&sibling_exe(exe, ch))
}

/// Тот ли это файл, что лежит в выпуске.
pub fn verify(r: &Release, data: &[u8]) -> Result<(), String> {
    if data.len() as u64 != r.size {
        return Err(format!("файл скачался не полностью: {} из {} байт", data.len(), r.size));
    }
    if Sha256::digest(data)[..] != r.sha {
        return Err("контрольная сумма файла не совпала".into());
    }
    if !data.starts_with(b"MZ") && cfg!(windows) {
        return Err("это не программа Windows".into());
    }
    Ok(())
}

fn beside(exe: &Path, ext: &str) -> PathBuf {
    let mut n = exe.file_name().unwrap_or_default().to_os_string();
    n.push(ext);
    exe.with_file_name(n)
}

/// Антивирус может ненадолго занять файл, поэтому пробуем несколько раз.
fn retry(mut f: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let mut r = f();
    for _ in 0..10 {
        if r.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
        r = f();
    }
    r
}

/// Новая версия запущена и ждёт, пока старая закроется. Когда процесс старой завершится, закроется и этот канал.
pub struct Started(#[allow(dead_code)] Child);

pub fn install(exe: &Path, data: &[u8], r: &Release) -> Result<Started, String> {
    install_in(exe, data, r, START)
}

pub fn install_in(exe: &Path, data: &[u8], r: &Release, limit: Duration) -> Result<Started, String> {
    verify(r, data)?;
    let (new, old) = (beside(exe, ".new"), beside(exe, ".old"));
    let ready = write(&new, data).map_err(|e| format!("не удалось записать файл рядом с программой: {e}")).and_then(|()| {
        // с диска читаем заново: антивирус или сбой диска могли испортить файл
        verify(r, &std::fs::read(&new).map_err(|e| format!("не удалось прочитать скачанный файл: {e}"))?)
    });
    if let Err(e) = ready {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    if let Err(e) = retry(|| std::fs::rename(exe, &old)) {
        let _ = std::fs::remove_file(&new);
        return Err(format!("не удалось заменить файл программы: {e}"));
    }
    let started = retry(|| std::fs::rename(&new, exe)).map_err(|e| format!("не удалось заменить файл программы: {e}")).and_then(|()| start(exe, Some(r.version), &[FLAG], limit));
    if let Err(e) = started {
        // rename заменяет существующий файл; если не вышло, хотя бы копия
        if retry(|| std::fs::rename(&old, exe)).is_err() && std::fs::copy(&old, exe).is_err() {
            return Err(format!("{e}. Прежняя версия лежит в файле {}", old.display()));
        }
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    started
}

/// Скачанный соседний канал: атомарная запись через `.tmp`, повторная проверка с диска и запуск.
/// Если новый файл не запустился, он удаляется, чтобы не оставлять сломанный `.exe`.
pub fn install_beside(target_exe: &Path, data: &[u8], r: &Release) -> Result<Started, String> {
    install_beside_in(target_exe, data, r, START)
}

pub fn install_beside_in(target_exe: &Path, data: &[u8], r: &Release, limit: Duration) -> Result<Started, String> {
    verify(r, data)?;
    let tmp = beside(target_exe, ".tmp");
    let ready = write(&tmp, data)
        .map_err(|e| format!("не удалось записать файл канала: {e}"))
        .and_then(|()| verify(r, &std::fs::read(&tmp).map_err(|e| format!("не удалось прочитать скачанный файл: {e}"))?));
    if let Err(e) = ready {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = retry(|| std::fs::rename(&tmp, target_exe)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("не удалось сохранить {}: {e}", target_exe.file_name().unwrap_or_default().to_string_lossy()));
    }
    let started = start(target_exe, None, &[FLAG, SWITCH_FLAG], limit);
    if started.is_err() {
        let _ = retry(|| std::fs::remove_file(target_exe));
    }
    started
}

/// Моментальное переключение на уже лежащий рядом `.exe` выбранного канала.
pub fn switch_local(target_exe: &Path) -> Result<Started, String> {
    switch_local_in(target_exe, START)
}

pub fn switch_local_in(target_exe: &Path, limit: Duration) -> Result<Started, String> {
    if !is_valid_exe(target_exe) {
        return Err("файл выбранного канала повреждён или отсутствует".into());
    }
    start(target_exe, None, &[FLAG, SWITCH_FLAG], limit)
}

fn write(p: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::File::create(p)?;
    f.write_all(data)?;
    f.sync_all()?;
    #[cfg(unix)]
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

fn start(exe: &Path, want: Option<Version>, args: &[&str], limit: Duration) -> Result<Started, String> {
    let mut c = Command::new(exe).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("новая версия не запускается: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let out = c.stdout.take();
    std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = out {
            let _ = BufReader::new(o.take(200)).read_line(&mut s);
        }
        let _ = tx.send(s);
    });
    let said = rx.recv_timeout(limit);
    let e = match &said {
        Ok(s) => match s.trim().strip_prefix("ready ").and_then(version) {
            Some(v) if want.is_none_or(|w| v[..3] == w[..3]) => return Ok(Started(c)),
            Some(v) => format!("в выпуске {} лежит версия {}", show(want.unwrap()), show(v)),
            None => "новая версия закрылась при запуске".into(),
        },
        Err(_) => format!("новая версия не ответила за {} с", limit.as_secs()),
    };
    let _ = c.kill();
    let _ = c.wait();
    Err(e)
}

/// Со стороны новой версии: сказать, что всё в порядке, и дождаться, пока закроется старая.
pub fn greet() {
    let mut o = std::io::stdout();
    let _ = writeln!(o, "ready {VERSION}").and_then(|()| o.flush());
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}

fn copy_atomic(from: &Path, to: &Path) {
    if from.file_name().is_some_and(|a| to.file_name().is_some_and(|b| a.eq_ignore_ascii_case(b))) {
        return;
    }
    let Ok(src) = std::fs::read(from) else { return };
    if std::fs::read(to).is_ok_and(|cur| cur == src) {
        return;
    }
    let tmp = beside(to, ".tmp");
    if write(&tmp, &src).is_ok() {
        if retry(|| std::fs::rename(&tmp, to)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Плавный переход с прежнего `WraeScope.exe`: держит рядом копию под именем своего канала (`WraeScope_stable.exe` / `WraeScope_beta.exe`).
pub fn sync_slot(exe: &Path, active: Channel, sync_legacy: bool) {
    let slot = sibling_exe(exe, active);
    let is_legacy = exe.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(ASSET));
    if is_legacy {
        copy_atomic(exe, &slot);
    } else if sync_legacy && active == Channel::Stable {
        let legacy = exe.with_file_name(ASSET);
        if legacy.is_file() {
            copy_atomic(exe, &legacy);
        }
    }
}

/// Убрать следы прошлого обновления и недокачанные `.tmp`. Файл старой версии освобождается не сразу после её выхода.
pub fn clean(exe: &Path) {
    for base in [exe.to_path_buf(), sibling_exe(exe, Channel::Stable), sibling_exe(exe, Channel::Beta)] {
        for ext in [".old", ".new", ".tmp"] {
            let p = beside(&base, ext);
            if p.is_file() {
                let _ = retry(|| std::fs::remove_file(&p));
            }
        }
    }
}

/// Папка данных. До 0.4.0 программа называлась PoE2 Overlay: её данные копируем, саму старую папку не трогаем.
/// Копия сначала собирается под временным именем, поэтому прерванный перенос начнётся заново.
/// Если перенести не удалось, работаем в старой папке, чтобы ничего не потерять.
pub fn home(base: &Path) -> PathBuf {
    let (new, old, part) = (base.join("WraeScope"), base.join("PoE2Overlay"), base.join("WraeScope.part"));
    if new.is_dir() {
        return new;
    }
    if old.is_dir() {
        if new.exists() {
            return old;
        }
        let _ = std::fs::remove_dir_all(&part);
        return match copy(&old, &part).and_then(|()| std::fs::rename(&part, &new)) {
            Ok(()) => new,
            Err(_) => old,
        };
    }
    let _ = std::fs::create_dir_all(&new);
    new
}

fn copy(a: &Path, b: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(b)?;
    for e in std::fs::read_dir(a)? {
        let e = e?;
        let to = b.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

/// Ждать условия, но не дольше срока.
pub fn wait(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    loop {
        if f() {
            return true;
        }
        if t.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
