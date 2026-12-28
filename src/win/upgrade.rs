//! Обновление и переключение каналов со стороны окна; переезд с прежнего имени PoE2 Overlay.

use super::net::{log, post, Reply, WinHttp};
use super::*;
use crate::settings::Channel;
use crate::update::{self, Release, Started};
use std::path::PathBuf;
use std::time::Duration;

pub enum News {
    /// Ответ на проверку канала; третье — спросил сам игрок.
    Checked(Channel, Result<Option<Release>, String>, bool),
    Installed(Started),
    Failed(String),
    Switched(Channel, PathBuf, Started),
    SwitchFailed(Channel, String),
}

fn background(hwnd: HWND, f: impl FnOnce() -> News + Send + 'static) -> bool {
    let target = hwnd.0 as isize;
    std::thread::Builder::new().name("update".into()).stack_size(1 << 20).spawn(move || post(target, Reply::Update(f()))).is_ok()
}

pub fn check(hwnd: HWND, channel: Channel, asked: bool) -> bool {
    let Some(src) = update::source() else { return false };
    background(hwnd, move || {
        let r = WinHttp::new().get(src.api_for(channel), 20).and_then(|r| match r.status {
            200 => update::newer_for(&src, &r.body, channel, update::version(update::VERSION).unwrap_or_default()),
            404 => Ok(None), // выпусков ещё нет
            403 | 429 => Err("GitHub просит подождать, попробуй через час".into()),
            s => Err(format!("GitHub ответил {s}")),
        });
        News::Checked(channel, r, asked)
    })
}

fn install(r: &Release) -> Result<Started, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let f = WinHttp::new().get(&r.url, 180)?;
    if f.status != 200 {
        return Err(format!("файл не скачался, ответ {}", f.status));
    }
    update::install(&exe, &f.body, r)
}

fn switch_to(current: Channel, target: Channel) -> Result<(PathBuf, Started), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    update::sync_slot(&exe, current, false);
    let dest = update::sibling_exe(&exe, target);
    if update::is_valid_exe(&dest) {
        let s = update::switch_local(&dest)?;
        return Ok((dest, s));
    }
    let src = update::source().ok_or("обновления с GitHub выключены в сборке")?;
    let http = WinHttp::new();
    let resp = http.get(src.api_for(target), 20)?;
    let rel = match resp.status {
        200 => update::latest_for(&src, &resp.body, target)?,
        404 => None,
        403 | 429 => return Err("GitHub просит подождать, попробуй через час".into()),
        s => return Err(format!("GitHub ответил {s}")),
    };
    let Some(rel) = rel else {
        return Err(format!("выпусков канала {} на GitHub пока нет", target.short()));
    };
    let f = http.get(&rel.url, 180)?;
    if f.status != 200 {
        return Err(format!("файл не скачался, ответ {}", f.status));
    }
    let s = update::install_beside(&dest, &f.body, &rel)?;
    Ok((dest, s))
}

impl App {
    /// Кнопка «Обновить» в панели или в меню значка: строго внутри текущего канала.
    pub fn upgrade(&mut self) {
        if matches!(self.panel.switching, ui::Switch::Busy(..)) {
            return;
        }
        let Some(r) = self.release.clone().filter(|_| self.panel.fresh != Fresh::Busy) else { return };
        log(&format!("обновление {} до {}: качаю", self.channel.code(), update::show(r.version)));
        self.panel.fresh = Fresh::Busy;
        self.sync_tray_menu();
        self.redraw();
        let _ = background(self.hwnd, move || match install(&r) {
            Ok(s) => News::Installed(s),
            Err(e) => News::Failed(e),
        });
    }

    /// Переключить канал версии: мгновенно при готовом соседнем `.exe`, иначе скачать и переключить.
    pub fn switch_channel(&mut self, target: Channel) {
        if target == self.channel || self.panel.fresh == Fresh::Busy || matches!(self.panel.switching, ui::Switch::Busy(..)) {
            return;
        }
        let local = std::env::current_exe().ok().is_some_and(|e| update::has_channel_exe(&e, target));
        log(&format!("переключение канала {} -> {} ({})", self.channel.code(), target.code(), if local { "уже скачан" } else { "качаю с GitHub" }));
        self.panel.switching = ui::Switch::Busy(target, !local);
        self.refresh_channel_state();
        self.sync_tray_menu();
        if !local && !self.visible {
            self.balloon(&format!("Скачиваю {} (~2 МБ)…", target.short()), "Проверю контрольную сумму и переключу WraeScope.");
        }
        self.redraw();
        let cur = self.channel;
        let _ = background(self.hwnd, move || match switch_to(cur, target) {
            Ok((path, s)) => News::Switched(target, path, s),
            Err(e) => News::SwitchFailed(target, e),
        });
    }

    pub fn news(&mut self, n: News) {
        let again = |min: u32| unsafe { SetTimer(Some(self.hwnd), T_UPDATE, min * 60_000, None) };
        let cleared_check = if matches!(&n, News::Checked(ch, ..) if *ch == self.channel) {
            std::mem::take(&mut self.checking_update)
        } else {
            false
        };
        match n {
            News::Checked(ch, ..) if ch != self.channel || self.panel.fresh == Fresh::Busy || matches!(self.panel.switching, ui::Switch::Busy(..)) => {
                if cleared_check {
                    self.sync_tray_menu();
                }
                return;
            }
            News::Checked(_, Ok(None), asked) => {
                again(360);
                if asked {
                    let msg = format!("Канал {}: стоит последняя версия ({}).", self.channel.short(), update::named());
                    self.tray_menu.show_check_note(format!("Обновлений нет · {}", update::VERSION), tray_menu::CheckTone::Good);
                    self.balloon("Обновлений нет", &msg);
                }
            }
            News::Checked(_, Ok(Some(r)), asked) => {
                again(360);
                let v = update::show(r.version);
                if asked || self.release.as_ref() != Some(&r) {
                    log(&format!("вышла версия {v} ({})", self.channel.code()));
                    self.panel.fresh = Fresh::Ready(r.version);
                    if asked {
                        self.tray_menu.show_check_note(format!("Доступна версия {v}"), tray_menu::CheckTone::Gold);
                    }
                    self.balloon(&format!("Вышла версия {v} ({})", self.channel.short()), "Нажми значок WraeScope у часов и выбери «Обновить».");
                }
                self.release = Some(r);
            }
            News::Checked(_, Err(e), asked) => {
                let soon = e == update::SOON;
                again(if soon { 5 } else { 30 });
                log(&format!("проверка обновлений ({}): {e}", self.channel.code()));
                if asked {
                    self.tray_menu.show_check_note(e.clone(), tray_menu::CheckTone::Bad);
                    self.balloon(if soon { "Обновление скоро выйдет" } else { "Не удалось проверить обновления" }, &e);
                }
            }
            News::Installed(s) => {
                log("новая версия запущена, закрываюсь");
                self.next = Some(s);
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return;
            }
            News::Failed(e) => {
                log(&format!("обновление не удалось: {e}"));
                self.panel.fresh = Fresh::Failed;
                self.balloon("Обновить не удалось", &format!("Работает прежняя версия. Причина: {e}"));
            }
            News::Switched(target, path, s) => {
                log(&format!("канал {} запущен ({}), закрываюсь", target.code(), path.display()));
                self.cfg.channel = target;
                self.cfg.save();
                if autostart(None) {
                    let _ = set_autostart_exe(&path);
                }
                self.next = Some(s);
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return;
            }
            News::SwitchFailed(target, e) => {
                log(&format!("переключение на {} не удалось: {e}", target.code()));
                self.panel.switching = ui::Switch::Failed(target, e.clone());
                self.refresh_channel_state();
                self.balloon(&format!("Не удалось включить {}", target.short()), &format!("Остался канал {}. Причина: {e}", self.channel.short()));
            }
        }
        self.sync_tray_menu();
        self.redraw();
    }
}

/// Держит системное имя программы; при сбросе сразу освобождает mutex для нового процесса.
pub struct Single(HANDLE);

impl Drop for Single {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Занять имя, чтобы программа была запущена один раз. Имя держится, пока жив `Single`.
pub fn single(name: PCWSTR, secs: u64) -> Option<Single> {
    let mut got = None;
    update::wait(Duration::from_secs(secs), || unsafe {
        let Ok(h) = CreateMutexW(None, true, name) else { return false };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            false
        } else {
            got = Some(Single(h));
            true
        }
    });
    got
}

/// Прежняя программа PoE2 Overlay заняла бы ту же клавишу: попросить её закрыться, как пунктом «Выход».
pub fn close_former() -> bool {
    unsafe {
        if let Ok(h) = FindWindowW(w!("PoE2OverlayPanel"), None) {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    single(w!("PoE2OverlaySingle"), 5).is_some()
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
