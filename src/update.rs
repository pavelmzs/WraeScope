//! Обновление программы из раздела Releases на GitHub.
//!
//! Адрес репозитория задаётся в одном месте: строка `repository` в Cargo.toml. Пусто — обновления выключены.
//! Ключей доступа здесь нет и быть не должно: выпуски публичные.
//!
//! Порядок такой, чтобы на любом шаге оставалась рабочая программа:
//! скачать в память -> сверить размер и SHA-256 -> записать рядом как .new -> прочитать с диска и сверить ещё раз ->
//! текущий exe переименовать в .old, новый поставить на его место -> запустить новый и дождаться «ready версия».
//! Не ответил, упал или назвал не ту версию: новый убрать, .old вернуть на место, старая программа всё это время работает.

use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Метка пробной сборки: у таких сборок номер версии общий. В выпусках её нет.
const BUILD: Option<&str> = option_env!("WRAESCOPE_BUILD");

/// Номер версии, а у пробной сборки ещё и её метка.
pub fn named() -> String {
    BUILD.map_or(VERSION.to_string(), |b| format!("{VERSION}, сборка {b}"))
}

/// Так файл должен называться в выпуске.
pub const ASSET: &str = "WraeScope.exe";
/// С этим ключом старая версия запускает новую.
pub const FLAG: &str = "--after-update";
/// Сколько ждать ответа от запущенной новой версии.
const START: Duration = Duration::from_secs(20);
const MAX: u64 = 32 << 20;

pub type Version = [u32; 3];

/// Где спрашивать о выпуске и откуда разрешено качать.
pub struct Source {
    pub api: String,
    pub files: String,
}

impl Source {
    pub fn github(repo: &str) -> Option<Source> {
        let name = repo.trim_end_matches('/').trim_end_matches(".git").strip_prefix("https://github.com/")?;
        let (owner, repo) = name.split_once('/')?;
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        (ok(owner) && ok(repo)).then(|| Source { api: format!("https://api.github.com/repos/{name}/releases/latest"), files: format!("https://github.com/{name}/releases/download/") })
    }
}

pub fn source() -> Option<Source> {
    #[cfg(feature = "demo")]
    if let Ok(h) = std::env::var("DEMO_UPDATE") {
        return Some(Source { api: format!("http://{h}/latest"), files: format!("http://{h}/") });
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
    let mut p = s.trim().trim_start_matches(['v', 'V']).split('.').map(|x| x.parse().ok());
    let v = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(v)
}

pub fn show(v: Version) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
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

/// Разобрать ответ GitHub. None — новее ничего нет.
pub fn newer(src: &Source, body: &[u8], mine: Version) -> Result<Option<Release>, String> {
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|_| "GitHub прислал непонятный ответ".to_string())?;
    let tag = v["tag_name"].as_str().ok_or("в ответе GitHub нет номера версии")?;
    let version = version(tag).ok_or_else(|| format!("непонятный номер версии: {tag}"))?;
    if version <= mine || v["draft"] == true || v["prerelease"] == true {
        return Ok(None);
    }
    let a = v["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == ASSET)).ok_or(SOON)?;
    let url = a["browser_download_url"].as_str().filter(|u| u.starts_with(&src.files)).ok_or("адрес файла ведёт не в наш репозиторий")?;
    let size = a["size"].as_u64().filter(|s| (1..=MAX).contains(s)).ok_or("неверный размер файла в выпуске")?;
    let sha = a["digest"].as_str().and_then(sha).ok_or("в выпуске нет контрольной суммы SHA-256")?;
    Ok(Some(Release { version, url: url.into(), size, sha }))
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
    let started = retry(|| std::fs::rename(&new, exe)).map_err(|e| format!("не удалось заменить файл программы: {e}")).and_then(|()| start(exe, r.version, limit));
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

fn write(p: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::File::create(p)?;
    f.write_all(data)?;
    f.sync_all()?;
    #[cfg(unix)]
    std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(())
}

fn start(exe: &Path, want: Version, limit: Duration) -> Result<Started, String> {
    let mut c = Command::new(exe).arg(FLAG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("новая версия не запускается: {e}"))?;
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
            Some(v) if v == want => return Ok(Started(c)),
            Some(v) => format!("в выпуске {} лежит версия {}", show(want), show(v)),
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

/// Убрать следы прошлого обновления. Файл старой версии освобождается не сразу после её выхода.
pub fn clean(exe: &Path) {
    for p in [beside(exe, ".old"), beside(exe, ".new")] {
        if p.is_file() {
            let _ = retry(|| std::fs::remove_file(&p));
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
