//! Обновление со стороны окна: проверить, скачать, показать; и переезд с прежнего имени PoE2 Overlay.

use super::net::{log, post, Reply, WinHttp};
use super::*;
use crate::update::{self, Release, Started};
use std::time::Duration;

pub enum News {
    /// Ответ на проверку; второе — спросил сам игрок.
    Checked(Result<Option<Release>, String>, bool),
    Installed(Started),
    Failed(String),
}

fn background(hwnd: HWND, f: impl FnOnce() -> News + Send + 'static) {
    let target = hwnd.0 as isize;
    let _ = std::thread::Builder::new().name("update".into()).stack_size(1 << 20).spawn(move || post(target, Reply::Update(f())));
}

pub fn check(hwnd: HWND, asked: bool) {
    let Some(src) = update::source() else { return };
    background(hwnd, move || {
        let r = WinHttp::new().get(&src.api, 20).and_then(|r| match r.status {
            200 => update::newer(&src, &r.body, update::version(update::VERSION).unwrap_or_default()),
            404 => Ok(None), // выпусков ещё нет
            403 | 429 => Err("GitHub просит подождать, попробуй через час".into()),
            s => Err(format!("GitHub ответил {s}")),
        });
        News::Checked(r, asked)
    });
}

fn install(r: &Release) -> Result<Started, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let f = WinHttp::new().get(&r.url, 180)?;
    if f.status != 200 {
        return Err(format!("файл не скачался, ответ {}", f.status));
    }
    update::install(&exe, &f.body, r)
}

impl App {
    /// Кнопка «Обновить» в панели или в меню значка.
    pub fn upgrade(&mut self) {
        let Some(r) = self.release.clone().filter(|_| self.panel.fresh != Fresh::Busy) else { return };
        log(&format!("обновление до {}: качаю", update::show(r.version)));
        self.panel.fresh = Fresh::Busy;
        self.redraw();
        background(self.hwnd, move || match install(&r) {
            Ok(s) => News::Installed(s),
            Err(e) => News::Failed(e),
        });
    }

    pub fn news(&mut self, n: News) {
        let again = |min: u32| unsafe { SetTimer(Some(self.hwnd), T_UPDATE, min * 60_000, None) };
        match n {
            News::Checked(..) if self.panel.fresh == Fresh::Busy => return,
            News::Checked(Ok(None), asked) => {
                again(360);
                if asked {
                    self.balloon("Обновлений нет", concat!("Стоит последняя версия, ", env!("CARGO_PKG_VERSION"), "."));
                }
            }
            News::Checked(Ok(Some(r)), asked) => {
                again(360);
                let v = update::show(r.version);
                if asked || self.release.as_ref() != Some(&r) {
                    log(&format!("вышла версия {v}"));
                    self.panel.fresh = Fresh::Ready(r.version);
                    self.balloon(&format!("Вышла версия {v}"), "Нажми значок WraeScope у часов и выбери «Обновить».");
                }
                self.release = Some(r);
            }
            News::Checked(Err(e), asked) => {
                let soon = e == update::SOON;
                again(if soon { 5 } else { 30 });
                log(&format!("проверка обновлений: {e}"));
                if asked {
                    self.balloon(if soon { "Обновление скоро выйдет" } else { "Не удалось проверить обновления" }, &e);
                }
            }
            News::Installed(s) => {
                log("новая версия запущена, закрываюсь");
                self.next = Some(s);
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                return;
            }
            News::Failed(e) => {
                log(&format!("обновление не удалось: {e}"));
                self.panel.fresh = Fresh::Failed;
                self.balloon("Обновить не удалось", &format!("Работает прежняя версия. Причина: {e}"));
            }
        }
        self.redraw();
    }
}

/// Занять имя, чтобы программа была запущена один раз. Имя держится до конца работы.
pub fn single(name: PCWSTR, secs: u64) -> bool {
    update::wait(Duration::from_secs(secs), || unsafe {
        let h = CreateMutexW(None, true, name);
        let busy = GetLastError() == ERROR_ALREADY_EXISTS;
        match h {
            Ok(h) if busy => {
                let _ = CloseHandle(h);
                false
            }
            _ => !busy,
        }
    })
}

/// Прежняя программа PoE2 Overlay заняла бы ту же клавишу: попросить её закрыться, как пунктом «Выход».
pub fn close_former() -> bool {
    unsafe {
        if let Ok(h) = FindWindowW(w!("PoE2OverlayPanel"), None) {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    single(w!("PoE2OverlaySingle"), 5)
}

/// Автозапуск был включён под прежним именем: теперь запускать эту программу.
pub fn move_autostart() {
    unsafe {
        let old = w!("PoE2Overlay");
        if RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, old, RRF_RT_REG_SZ, None, None, None).is_ok() && autostart(Some(true)) {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, old);
        }
    }
}
