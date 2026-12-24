//! Горячая клавиша, нажатие Ctrl+Alt+C в игре и работа с буфером обмена.

use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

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

fn set_clipboard(hwnd: HWND, s: &str) {
    let w: Vec<u16> = s.encode_utf16().chain([0]).collect();
    if !open(hwnd) {
        return;
    }
    unsafe {
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                let _ = GlobalUnlock(g);
                let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Просит игру скопировать предмет под курсором. Старый текст буфера возвращается на место.
pub fn copy_item(hwnd: HWND, patience: u64) -> Result<String, String> {
    let old = clipboard(hwnd);
    let seq = unsafe { GetClipboardSequenceNumber() };
    let alt = down(VK_MENU);
    let ctrl = down(VK_CONTROL);
    let mut k = vec![];
    if !alt {
        k.push(key(VK_MENU, 0x38, false))
    }
    if !ctrl {
        k.push(key(VK_CONTROL, 0x1D, false))
    }
    k.push(key(VK_C, 0x2E, false));
    k.push(key(VK_C, 0x2E, true));
    unsafe { SendInput(&k, std::mem::size_of::<INPUT>() as i32) };
    // Ctrl и Alt держим чуть дольше самой C: игра проверяет их раз в кадр и при низком FPS могла не заметить
    let mut up = vec![];
    if !ctrl {
        up.push(key(VK_CONTROL, 0x1D, true))
    }
    if !alt {
        up.push(key(VK_MENU, 0x38, true))
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(patience) {
        std::thread::sleep(Duration::from_millis(8));
        if !up.is_empty() && (t.elapsed() > Duration::from_millis(50) || unsafe { GetClipboardSequenceNumber() } != seq) {
            unsafe { SendInput(&up, std::mem::size_of::<INPUT>() as i32) };
            up.clear();
        }
        if unsafe { GetClipboardSequenceNumber() } != seq {
            if let Some(s) = clipboard(hwnd).filter(|s| crate::parse::looks_like_item(s)) {
                if let Some(o) = old.filter(|o| !o.is_empty() && !crate::parse::looks_like_item(o)) {
                    set_clipboard(hwnd, &o);
                }
                return Ok(s);
            }
        }
    }
    super::net::log(&format!("предмет не скопирован за {patience} мс, буфер {}", if unsafe { GetClipboardSequenceNumber() } == seq { "не менялся" } else { "изменился, но это не предмет" }));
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
