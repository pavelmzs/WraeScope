//! Горячая клавиша, нажатие Ctrl+Alt+C в игре и работа с буфером обмена.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0 }
}

fn key(vk: VIRTUAL_KEY, scan: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    }
}

fn open(hwnd: HWND) -> bool {
    for _ in 0..12 {
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    false
}

pub fn clipboard(hwnd: HWND) -> Option<String> {
    if !open(hwnd) {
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

pub fn set_clipboard(hwnd: HWND, s: &str) {
    let b: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    put(hwnd, CF_UNICODETEXT.0 as u32, &b);
}

fn put(hwnd: HWND, kind: u32, data: &[u8]) {
    if !open(hwnd) {
        return;
    }
    unsafe {
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, data.len()) {
            let p = GlobalLock(g) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = GlobalUnlock(g);
                let _ = SetClipboardData(kind, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

const CTRL: (VIRTUAL_KEY, u16) = (VK_CONTROL, 0x1D);
const ALT: (VIRTUAL_KEY, u16) = (VK_MENU, 0x38);
/// Что программа сейчас держит нажатым: младшие два бита — Ctrl и Alt, выше номер нажатия.
static HELD: AtomicU32 = AtomicU32::new(0);
/// Программа падает: новых нажатий больше не делать.
pub static FALLEN: AtomicBool = AtomicBool::new(false);
/// Дольше этого программа клавиши не держит, даже если её окно зависло.
const HOLD_MS: u64 = 250;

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

/// Отпустить всё, что нажала программа. Можно звать из любого потока и при сбое: памяти не просит, замков не ждёт.
pub fn release() -> bool {
    let bits = HELD.fetch_and(!3, Ordering::SeqCst) & 3;
    let_go(bits);
    bits != 0
}

/// Прошлый запуск могли оборвать посреди нажатия: отпустить Ctrl и Alt, если Windows считает их нажатыми.
pub fn release_leftover() {
    let bits = down(VK_CONTROL) as u32 | (down(VK_MENU) as u32) << 1;
    if bits != 0 {
        let_go(bits);
        super::net::log("при запуске были зажаты Ctrl или Alt, отпущены");
    }
}

/// Сторож одного нажатия, в своём потоке: окно зависло — отпустит клавиши за него; Windows потеряла
/// отпускание — повторит его.
fn guard(stamp: u32) -> bool {
    std::thread::Builder::new().name("keys".into()).stack_size(256 << 10).spawn(move || {
        let t = Instant::now();
        while HELD.load(Ordering::SeqCst) == stamp {
            if t.elapsed() > Duration::from_millis(HOLD_MS) {
                if HELD.compare_exchange(stamp, stamp & !3, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    let_go(stamp & 3);
                    super::net::log("окно не отвечает во время копирования, клавиши отпущены без него");
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(30));
        let stuck = (stamp & 1 != 0 && down(VK_CONTROL)) as u32 | ((stamp & 2 != 0 && down(VK_MENU)) as u32) << 1;
        if stuck != 0 && HELD.load(Ordering::SeqCst) == stamp & !3 {
            let_go(stuck);
            super::net::log("клавиши остались зажатыми, отпущены ещё раз");
        }
    }).is_ok()
}

/// Нажимает C вместе с `with` и ждёт, что игра положит предмет в буфер. Уже нажатое игроком не трогает.
fn press_copy(hwnd: HWND, with: &[(VIRTUAL_KEY, u16)], seq: u32, wait: u64) -> Option<String> {
    if FALLEN.load(Ordering::SeqCst) {
        return None;
    }
    let ours: Vec<_> = with.iter().filter(|k| !down(k.0)).collect();
    let bits = ours.iter().fold(0, |b, k| b | if k.0 == VK_CONTROL { 1 } else { 2 });
    let stamp = (HELD.load(Ordering::SeqCst) | 3).wrapping_add(1) | bits;
    // сначала запись и сторож, потом нажатие: чем бы оно ни кончилось, известно, что отпускать
    HELD.store(stamp, Ordering::SeqCst);
    let guarded = bits == 0 || guard(stamp);
    let mut k: Vec<INPUT> = ours.iter().map(|k| key(k.0, k.1, false)).collect();
    k.push(key(VK_C, 0x2E, false));
    k.push(key(VK_C, 0x2E, true));
    if !guarded {
        // сторожа нет: нажать и отпустить одним куском
        k.extend(ours.iter().rev().map(|k| key(k.0, k.1, true)));
    }
    if !send(&k) || !guarded {
        release();
    }
    #[cfg(feature = "demo")]
    super::demo::fault();
    // Ctrl и Alt держим чуть дольше самой C: игра проверяет их раз в кадр и при низком FPS могла не заметить
    let t = Instant::now();
    let mut found = None;
    while found.is_none() && t.elapsed() < Duration::from_millis(wait) {
        std::thread::sleep(Duration::from_millis(8));
        let changed = unsafe { GetClipboardSequenceNumber() } != seq;
        if changed || t.elapsed() > Duration::from_millis(50) {
            release();
        }
        if changed {
            found = clipboard(hwnd).filter(|s| crate::parse::looks_like_item(s));
        }
    }
    release();
    found
}

/// Картинка или файлы, которые лежали в буфере без текста. Их Windows хранит обычным куском памяти.
fn other(hwnd: HWND) -> Option<(u32, Vec<u8>)> {
    unsafe {
        let kind = [CF_HDROP, CF_DIBV5, CF_DIB].map(|k| k.0 as u32).into_iter().find(|k| IsClipboardFormatAvailable(*k).is_ok())?;
        if !open(hwnd) {
            return None;
        }
        let data = (|| {
            let g = HGLOBAL(GetClipboardData(kind).ok()?.0);
            let n = GlobalSize(g);
            // снимок 8К весит 130 МБ, больше не бывает
            if n == 0 || n > 140 << 20 {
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

/// Просит игру скопировать предмет под курсором. Старый текст буфера возвращается на место.
pub fn copy_item(hwnd: HWND) -> Result<String, String> {
    let old = clipboard(hwnd);
    let thing = if old.is_none() { other(hwnd) } else { None };
    let alt = down(VK_MENU); // для журнала: от этого зависит, что увидит игра
    let seq = unsafe { GetClipboardSequenceNumber() };
    // с Alt игра пишет тиры и границы свойств, но на стопки (осколки, валюту) не отвечает вовсе: им нужен простой Ctrl+C
    let found = press_copy(hwnd, &[CTRL, ALT], seq, 250).or_else(|| {
        if down(VK_MENU) {
            let_go(2);
        }
        std::thread::sleep(Duration::from_millis(50)); // кадр-другой, чтобы игра заметила, что Alt отпущен
        let s = press_copy(hwnd, &[CTRL], seq, 350);
        if s.is_some() {
            super::net::log("предмет отдан со второго раза, по Ctrl+C");
        }
        s
    });
    if let Some(s) = found {
        if let Some(o) = old.filter(|o| !o.is_empty() && !crate::parse::looks_like_item(o)) {
            set_clipboard(hwnd, &o);
        } else if let Some((kind, data)) = thing {
            put(hwnd, kind, &data);
        }
        return Ok(s);
    }
    let buffer = if unsafe { GetClipboardSequenceNumber() } == seq { "не менялся" } else { "изменился, но это не предмет" };
    let front = super::is_game(unsafe { GetForegroundWindow() });
    super::net::log(&format!("предмет не скопирован, буфер {buffer}, Alt игрока {}, {}", if alt { "нажат" } else { "отпущен" }, if front { "игра впереди" } else { "впереди не игра" }));
    Err("Игра не отдала предмет. Наведи курсор на вещь и нажми ещё раз. Если не помогает, а игра запущена от имени администратора, запусти так же и оверлей.".into())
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
