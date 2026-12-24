//! Падение программы: сначала отпустить клавиши, потом записать в журнал, где упало.
//! В этот момент память может быть испорчена, а журнал занят другим потоком, поэтому здесь ничего
//! не выделяется и ничего не ждётся: строка собирается на стеке и пишется прямо в файл.

use super::{config, input, net::log};
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HMODULE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::Debug::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentThreadId;

static PATH: OnceLock<HSTRING> = OnceLock::new();
static MAIN: OnceLock<u32> = OnceLock::new();

/// Строка на стеке; что не поместилось, отбрасывается.
struct Line {
    b: [u8; 1600],
    n: usize,
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let s = s.as_bytes();
        let n = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + n].copy_from_slice(&s[..n]);
        self.n += n;
        Ok(())
    }
}

/// «файл.dll+смещение». Вне всех файлов — код уже выгружен или испорчен.
fn place(l: &mut Line, at: usize) {
    unsafe {
        let mut m = HMODULE::default();
        let how = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(how, PCWSTR(at as *const u16), &mut m).is_err() {
            let _ = write!(l, " вне модулей {at:x}");
            return;
        }
        let mut b = [0u16; 260];
        let n = (GetModuleFileNameW(Some(m), &mut b) as usize).min(b.len());
        let from = b[..n].iter().rposition(|c| *c == b'\\' as u16).map_or(0, |i| i + 1);
        let _ = l.write_char(' ');
        for c in char::decode_utf16(b[from..n].iter().copied()) {
            let _ = l.write_char(c.unwrap_or('?'));
        }
        let _ = write!(l, "+{:x}", at - m.0 as usize);
    }
}

unsafe extern "system" fn fell(e: *const EXCEPTION_POINTERS) -> i32 {
    input::FALLEN.store(true, Ordering::SeqCst);
    input::release();
    static ONCE: AtomicBool = AtomicBool::new(false);
    if ONCE.swap(true, Ordering::SeqCst) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let (Some(path), Some(e)) = (PATH.get(), e.as_ref()) else { return EXCEPTION_CONTINUE_SEARCH };
    let Some(r) = e.ExceptionRecord.as_ref() else { return EXCEPTION_CONTINUE_SEARCH };
    let t = GetLocalTime();
    let mut l = Line { b: [0; 1600], n: 0 };
    let main = MAIN.get() == Some(&GetCurrentThreadId());
    let _ = write!(l, "{:02}.{:02} {:02}:{:02}:{:02}.{:03} СБОЙ {}: код {:08X}, поток {}, место", t.wDay, t.wMonth, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, env!("CARGO_PKG_VERSION"), r.ExceptionCode.0, if main { "окна" } else { "фоновый" });
    place(&mut l, r.ExceptionAddress as usize);
    let _ = l.write_str("; путь");
    let mut back = [std::ptr::null_mut(); 24];
    let n = RtlCaptureStackBackTrace(1, &mut back, None) as usize;
    for a in back[..n.min(24)].iter().filter(|a| !a.is_null()) {
        place(&mut l, *a as usize);
    }
    l.n = l.n.min(l.b.len() - 2);
    let _ = l.write_str("\r\n");
    if let Ok(f) = CreateFileW(path, FILE_APPEND_DATA.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, None) {
        let _ = WriteFile(f, Some(&l.b[..l.n]), None, None);
        let _ = CloseHandle(f);
    }
    EXCEPTION_CONTINUE_SEARCH // дальше Windows закрывает программу как обычно и пишет свой отчёт
}

/// Звать один раз из потока окна, до начала работы.
pub fn watch() {
    let _ = PATH.set(HSTRING::from(config::dir().join("overlay.log").as_os_str()));
    let _ = MAIN.set(unsafe { GetCurrentThreadId() });
    std::panic::set_hook(Box::new(|e| {
        input::FALLEN.store(true, Ordering::SeqCst);
        input::release();
        log(&format!("СБОЙ: {e}"));
    }));
    unsafe { SetUnhandledExceptionFilter(Some(fell)) };
}
