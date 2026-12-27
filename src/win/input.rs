//! Горячая клавиша, нажатие Ctrl+Alt+C в игре и работа с буфером обмена.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, GetForegroundWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};

/// Клавиша запуска проверки (для короткого ожидания отпускания перед SendInput).
#[derive(Clone, Copy, Debug, Default)]
pub struct Trigger {
    pub vk: u32,
    pub shift: bool,
}

/// Задача фонового потока копирования предмета из игры.
pub struct CopyJob {
    pub seq: u32,
    pub trigger: Trigger,
    pub book: bool,
    pub at: POINT,
    pub from_game: bool,
}

pub fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0 }
}

fn ctrl_down() -> bool {
    down(VK_LCONTROL) || down(VK_RCONTROL)
}

fn alt_down() -> bool {
    down(VK_LMENU) || down(VK_RMENU)
}

fn shift_down() -> bool {
    down(VK_LSHIFT) || down(VK_RSHIFT)
}

fn key(vk: VIRTUAL_KEY, scan: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    }
}

fn open_tries(hwnd: HWND, tries: usize, step_ms: u64) -> bool {
    for i in 0..tries {
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            return true;
        }
        if i + 1 < tries {
            std::thread::sleep(Duration::from_millis(step_ms));
        }
    }
    false
}

fn read_clipboard(hwnd: HWND, tries: usize, step_ms: u64) -> Option<String> {
    if !open_tries(hwnd, tries, step_ms) {
        return None;
    }
    unsafe {
        let s = (|| {
            let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(g) / 2;
            let n = (0..max).take_while(|i| *p.add(*i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(g);
            Some(s)
        })();
        let _ = CloseClipboard();
        s
    }
}

pub fn clipboard(hwnd: HWND) -> Option<String> {
    read_clipboard(hwnd, 12, 8)
}

pub fn set_clipboard(hwnd: HWND, s: &str) {
    let b: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    put(hwnd, CF_UNICODETEXT.0 as u32, &b);
}

fn put(hwnd: HWND, kind: u32, data: &[u8]) {
    if !open_tries(hwnd, 12, 8) {
        return;
    }
    unsafe {
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, data.len()) {
            let p = GlobalLock(g) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = GlobalUnlock(g);
                if SetClipboardData(kind, Some(HANDLE(g.0))).is_err() {
                    let _ = GlobalFree(Some(g));
                }
            } else {
                let _ = GlobalFree(Some(g));
            }
        }
        let _ = CloseClipboard();
    }
}

const CTRL: (VIRTUAL_KEY, u16) = (VK_LCONTROL, 0x1D);
const ALT: (VIRTUAL_KEY, u16) = (VK_LMENU, 0x38);
/// Что программа сейчас держит нажатым: младшие два бита — LControl и LMenu, выше номер нажатия.
static HELD: AtomicU32 = AtomicU32::new(0);
/// Программа падает: новых нажатий больше не делать.
pub static FALLEN: AtomicBool = AtomicBool::new(false);
/// Штатное завершение программы: фоновый поток копирования выходит сразу, не досиживая таймауты.
pub static COPY_STOP: AtomicBool = AtomicBool::new(false);
/// Дольше этого программа клавиши не держит, даже если поток копирования завис.
const HOLD_MS: u64 = 250;
/// Максимальный размер нетекстового буфера (картинка/файлы), который сохраняем и восстанавливаем.
const MAX_RESTORE: usize = 2 << 20;

fn send(k: &[INPUT]) -> bool {
    unsafe { SendInput(k, std::mem::size_of::<INPUT>() as i32) == k.len() as u32 }
}

fn let_go(bits: u32) {
    for (bit, k) in [(2, ALT), (1, CTRL)] {
        if bits & bit != 0 {
            send(&[key(k.0, k.1, true)]);
        }
    }
}

/// Отпустить всё, что нажала программа. Можно звать из любого потока и при сбое (SEH): памяти не просит, замков не ждёт.
pub fn release() -> bool {
    let bits = HELD.fetch_and(!3, Ordering::SeqCst) & 3;
    let_go(bits);
    bits != 0
}

/// Прошлый запуск могли оборвать посреди нажатия: отпустить LControl и LMenu, если Windows считает их нажатыми.
pub fn release_leftover() {
    let bits = down(VK_LCONTROL) as u32 | (down(VK_LMENU) as u32) << 1;
    if bits != 0 {
        let_go(bits);
        super::net::log("при запуске были зажаты Ctrl или Alt, отпущены");
    }
}

/// Один долгоживущий сторож на процесс: отпускает модификаторы только если `HELD` не сбросили за `HOLD_MS`
/// (сверяя точный `stamp`). `release()` сторожа не трогает и остаётся lock-free для `crash.rs`.
fn arm_watchdog(stamp: u32) -> bool {
    static TX: OnceLock<Option<mpsc::SyncSender<u32>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<u32>(4);
        let ok = std::thread::Builder::new()
            .name("keys".into())
            .stack_size(256 << 10)
            .spawn(move || {
                while let Ok(mut stamp) = rx.recv() {
                    'watch: loop {
                        let t = Instant::now();
                        while HELD.load(Ordering::SeqCst) == stamp {
                            if t.elapsed() >= Duration::from_millis(HOLD_MS) {
                                if HELD.compare_exchange(stamp, stamp & !3, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                                    let_go(stamp & 3);
                                    super::net::log("окно не отвечает во время копирования, клавиши отпущены без него");
                                }
                                break 'watch;
                            }
                            match rx.recv_timeout(Duration::from_millis(10)) {
                                Ok(newer) => {
                                    stamp = newer;
                                    continue 'watch;
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                            }
                        }
                        break;
                    }
                }
            })
            .is_ok();
        ok.then_some(tx)
    });
    tx.as_ref().is_some_and(|tx| tx.try_send(stamp).is_ok())
}

struct KeyGuard;
impl Drop for KeyGuard {
    fn drop(&mut self) {
        release();
    }
}

fn stopped() -> bool {
    FALLEN.load(Ordering::SeqCst) || COPY_STOP.load(Ordering::SeqCst)
}

/// Кратко ждём отпускания самой клавиши хоткея (и Shift, если он в хоткее), чтобы она не мешала Ctrl+Alt+C.
fn settle_trigger(trigger: Trigger) {
    if trigger.vk == 0 && !trigger.shift {
        return;
    }
    let t = Instant::now();
    while !stopped() && t.elapsed() < Duration::from_millis(35) {
        let key_held = trigger.vk != 0 && down(VIRTUAL_KEY(trigger.vk as u16));
        let shift_held = trigger.shift && shift_down();
        if !key_held && !shift_held {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Покадровая подача C с модификаторами (на 60 FPS кадр = 16.7 мс). Уже нажатое игроком не трогает.
/// Возвращает `(текст предмета, отпустил ли игрок свой Alt на лету)`.
fn press_copy(hwnd: HWND, want_alt: bool, last_seq: &mut u32, wait_ms: u64) -> (Option<String>, bool) {
    if stopped() {
        return (None, false);
    }
    let need_ctrl = !ctrl_down();
    let need_alt = want_alt && !alt_down();
    let user_alt = want_alt && !need_alt;
    let bits = (need_ctrl as u32) | ((need_alt as u32) << 1);
    let stamp = (HELD.load(Ordering::SeqCst) | 3).wrapping_add(1) | bits;
    // сначала запись и сторож, потом нажатие: чем бы оно ни кончилось, известно, что отпускать
    HELD.store(stamp, Ordering::SeqCst);
    let _guard = KeyGuard;
    let guarded = bits == 0 || arm_watchdog(stamp);

    let mut mods = Vec::with_capacity(2);
    if need_ctrl {
        mods.push(key(CTRL.0, CTRL.1, false));
    }
    if need_alt {
        mods.push(key(ALT.0, ALT.1, false));
    }
    if !guarded {
        // сторож не поднялся: не держим модификаторы между вызовами
        let mut all = mods;
        all.push(key(VK_C, 0x2E, false));
        all.push(key(VK_C, 0x2E, true));
        let _ = send(&all);
        release();
    } else {
        if !mods.is_empty() {
            if !send(&mods) {
                return (None, false);
            }
            // один кадр на 60 FPS, чтобы игра увидела модификаторы до C
            std::thread::sleep(Duration::from_millis(18));
        }
        if !send(&[key(VK_C, 0x2E, false)]) {
            return (None, false);
        }
        let hold_c = Instant::now();
        while hold_c.elapsed() < Duration::from_millis(18) {
            std::thread::sleep(Duration::from_millis(6));
            if unsafe { GetClipboardSequenceNumber() } != *last_seq {
                break;
            }
        }
        let _ = send(&[key(VK_C, 0x2E, true)]);
    }

    #[cfg(feature = "demo")]
    super::demo::fault();

    let t = Instant::now();
    let mut found = None;
    let mut alt_dropped = false;
    while !stopped() && found.is_none() && t.elapsed() < Duration::from_millis(wait_ms) {
        if user_alt && !alt_dropped && t.elapsed() < Duration::from_millis(50) && !alt_down() {
            alt_dropped = true;
        }
        let seq_now = unsafe { GetClipboardSequenceNumber() };
        let changed = seq_now != *last_seq;
        if changed || t.elapsed() >= Duration::from_millis(45) {
            release();
        }
        if changed {
            *last_seq = seq_now;
            found = read_clipboard(hwnd, 6, 5).filter(|s| crate::parse::looks_like_item(s));
            if found.is_some() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    release();
    (found, alt_dropped)
}

/// Небольшая картинка или список файлов, которые лежали в буфере без текста.
/// Тяжёлые скриншоты (> 2 МБ) намеренно не копируются туда-обратно, чтобы не фризить Alt+E.
fn other(hwnd: HWND) -> Option<(u32, Vec<u8>)> {
    unsafe {
        let kind = [CF_HDROP, CF_DIBV5, CF_DIB].map(|k| k.0 as u32).into_iter().find(|k| IsClipboardFormatAvailable(*k).is_ok())?;
        if !open_tries(hwnd, 3, 5) {
            return None;
        }
        let data = (|| {
            let g = HGLOBAL(GetClipboardData(kind).ok()?.0);
            let n = GlobalSize(g);
            if n == 0 || n > MAX_RESTORE {
                return None;
            }
            let p = GlobalLock(g) as *const u8;
            if p.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(p, n).to_vec();
            let _ = GlobalUnlock(g);
            Some((kind, v))
        })();
        let _ = CloseClipboard();
        data
    }
}

/// Просит игру скопировать предмет под курсором. Старый текст и малые объекты буфера возвращаются на место.
pub fn copy_item(hwnd: HWND, trigger: Trigger) -> Result<String, String> {
    let old = read_clipboard(hwnd, 3, 5);
    let thing = if old.is_none() { other(hwnd) } else { None };
    settle_trigger(trigger);
    let alt_at_start = alt_down();
    let orig_seq = unsafe { GetClipboardSequenceNumber() };
    let mut last_seq = orig_seq;

    // 1. Основная попытка Ctrl+Alt+C (даёт тиры и разбросы свойств).
    let (mut found, alt_dropped) = press_copy(hwnd, true, &mut last_seq, 140);

    // 2. Если игрок отпустил свой Alt на лету во время попытки 1 — чистый повтор Ctrl+Alt+C (держа оба модификатора).
    if !stopped() && found.is_none() && (alt_dropped || (alt_at_start && !alt_down())) {
        found = press_copy(hwnd, true, &mut last_seq, 130).0;
        if found.is_some() {
            super::net::log("предмет отдан после повтора Ctrl+Alt+C (Alt отпущен на лету)");
        }
    }

    // 3. Резерв для стопок валюты и осколков: на них PoE2 отвечает только по простому Ctrl+C.
    if !stopped() && found.is_none() {
        // Не трогаем VK_RMENU (AltGr): отпускаем только LMenu, если он сейчас зажат.
        if down(VK_LMENU) {
            let_go(2);
            std::thread::sleep(Duration::from_millis(25));
        }
        found = press_copy(hwnd, false, &mut last_seq, 140).0;
        if found.is_some() {
            super::net::log("предмет отдан со второго раза, по Ctrl+C");
        }
    }

    if let Some(s) = found {
        if let Some(o) = old.filter(|o| !o.is_empty() && !crate::parse::looks_like_item(o)) {
            set_clipboard(hwnd, &o);
        } else if let Some((kind, data)) = thing {
            put(hwnd, kind, &data);
        }
        return Ok(s);
    }
    let buffer = if unsafe { GetClipboardSequenceNumber() } == orig_seq { "не менялся" } else { "изменился, но это не предмет" };
    let front = super::is_game(unsafe { GetForegroundWindow() });
    super::net::log(&format!(
        "предмет не скопирован, буфер {buffer}, Alt игрока {}, {}",
        if alt_at_start { "нажат" } else { "отпущен" },
        if front { "игра впереди" } else { "впереди не игра" }
    ));
    Err("Игра не отдала предмет. Наведи курсор на вещь и нажми ещё раз. Если не помогает, а игра запущена от имени администратора, запусти так же и оверлей.".into())
}

/// Постоянный рабочий поток копирования со своим невидимым `HWND_MESSAGE` окном (класс `"STATIC"`),
/// чтобы `OpenClipboard` + `EmptyClipboard` + `SetClipboardData` корректно работали вне UI-потока.
pub fn start_copy(hwnd: HWND) -> mpsc::Sender<CopyJob> {
    let target = hwnd.0 as isize;
    let (tx, rx) = mpsc::channel::<CopyJob>();
    let _ = std::thread::Builder::new().name("copy".into()).stack_size(512 << 10).spawn(move || {
        struct MsgWin(HWND);
        impl Drop for MsgWin {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    unsafe {
                        let _ = DestroyWindow(self.0);
                    }
                }
            }
        }
        let own = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .unwrap_or_default()
        };
        let _keep = MsgWin(own);
        let clip_hwnd = if !own.is_invalid() { own } else { HWND(target as *mut _) };
        while let Ok(first) = rx.recv() {
            if stopped() {
                break;
            }
            // если вдруг накопились дубликаты, берём только последний
            let job = rx.try_iter().last().unwrap_or(first);
            let text = copy_item(clip_hwnd, job.trigger);
            if stopped() {
                break;
            }
            super::net::post(
                target,
                super::net::Reply::Copied { seq: job.seq, text, book: job.book, at: job.at, from_game: job.from_game },
            );
        }
    });
    tx
}

/// "Alt+E" -> модификаторы и клавиша. Клавиша физическая, раскладка не важна.
pub fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut m = HOT_KEY_MODIFIERS(0);
    let mut k = None;
    for p in s.split('+').map(|p| p.trim().to_uppercase()) {
        match p.as_str() {
            "ALT" => m |= MOD_ALT,
            "CTRL" | "CONTROL" => m |= MOD_CONTROL,
            "SHIFT" => m |= MOD_SHIFT,
            _ if p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() => k = Some(p.as_bytes()[0] as u32),
            _ if p.starts_with('F') => k = p[1..].parse::<u32>().ok().filter(|n| (1..=24).contains(n)).map(|n| VK_F1.0 as u32 + n - 1),
            _ => return None,
        }
    }
    k.map(|k| (m | MOD_NOREPEAT, k))
}
