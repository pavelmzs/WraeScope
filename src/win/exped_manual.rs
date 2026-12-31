//! Manual collection. The only screen read is in Scan. Clicks carry coordinates only.
use super::config;
use super::net::log;
use super::ocr;
use crate::exped::collection::{Action, Interaction};
use crate::exped::{ExpedMode, ExpedState, ExpedView};
use crate::exped_db::{load_bytes, ExpedDb, ExpedLang};
use crate::exped_log::{scan_backward_for_event, LogTailer};
use crate::exped_vision::{ExcludeRect, Frame};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, PostMessageW, WM_APP};

pub const WM_EXPED_STATE: u32 = WM_APP + 6;
const FILE_SHARE_ALL: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;
const DEBUG_MAX_PAIRS: usize = 20;
const DEBUG_MAX_BYTES: u64 = 150 * 1024 * 1024;

pub enum ExpedCmd {
    Toggle,
    ManualUndo,
    ManualReset,
    CancelPending {
        id: u32,
    },
    Retarget {
        id: u32,
    },
    Row {
        id: u32,
        remove: bool,
    },
    Scan {
        action: Action,
        x: i32,
        y: i32,
        at: Instant,
    },
    Click {
        x: i32,
        y: i32,
        at: Instant,
    },
    Book {
        shot: ocr::Shot,
        from_game: bool,
        at: Instant,
    },
    AddChoice,
    Scroll,
    Cancel,
    DisplayChanged {
        game_hwnd: isize,
        game_rect: RECT,
    },
    OverlayRects([Option<ExcludeRect>; 5]),
    SetLang(ExpedLang),
    SetDebug(bool),
    Shutdown,
}

struct DebugDump {
    seq: u64,
    w: usize,
    h: usize,
    bgra: Arc<Vec<u8>>,
    meta: String,
}

pub struct ExpedWorker {
    pub db: Arc<ExpedDb>,
    view_slot: Arc<Mutex<Option<ExpedView>>>,
    latest_display: Arc<Mutex<Option<(isize, RECT)>>>,
    latest_overlays: Arc<Mutex<Option<[Option<ExcludeRect>; 5]>>>,
    stop: Arc<AtomicBool>,
    tx: mpsc::SyncSender<ExpedCmd>,
    join: Option<JoinHandle<()>>,
}

impl ExpedWorker {
    pub fn start(ui_hwnd: HWND, initial_lang: ExpedLang) -> Self {
        let ext_path = config::dir().join("expedition.bin");
        let ext_bytes = std::fs::metadata(&ext_path)
            .ok()
            .filter(|m| m.len() <= 1024 * 1024)
            .and_then(|_| std::fs::read(&ext_path).ok());
        let (db, warn) = load_bytes(ext_bytes.as_deref());
        if let Some(w) = warn {
            log(&w);
        }
        let db = Arc::new(db);
        let db_t = db.clone();

        let view_slot = Arc::new(Mutex::new(None));
        let view_t = view_slot.clone();

        let latest_display = Arc::new(Mutex::new(None));
        let disp_t = latest_display.clone();

        let latest_overlays = Arc::new(Mutex::new(None));
        let ov_t = latest_overlays.clone();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();

        let (tx, rx) = mpsc::sync_channel::<ExpedCmd>(64);
        let hwnd_raw = ui_hwnd.0 as isize;

        let join = std::thread::Builder::new()
            .name("exped_worker".into())
            .spawn(move || {
                worker_loop(
                    HWND(hwnd_raw as *mut _),
                    db_t,
                    view_t,
                    disp_t,
                    ov_t,
                    stop_t,
                    rx,
                    initial_lang,
                );
            })
            .expect("не удалось запустить поток exped_worker");

        Self {
            db,
            view_slot,
            latest_display,
            latest_overlays,
            stop,
            tx,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: ExpedCmd) {
        match cmd {
            // Coalesce high-frequency geometry updates so WM_INPUT bursts never drop them.
            ExpedCmd::DisplayChanged {
                game_hwnd,
                game_rect,
            } => {
                if let Ok(mut g) = self.latest_display.lock() {
                    *g = Some((game_hwnd, game_rect));
                }
            }
            ExpedCmd::OverlayRects(arr) => {
                if let Ok(mut g) = self.latest_overlays.lock() {
                    *g = Some(arr);
                }
            }
            other => {
                let _ = self.tx.try_send(other);
            }
        }
    }

    pub fn take_view(&self) -> Option<ExpedView> {
        self.view_slot.lock().ok()?.take()
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.tx.try_send(ExpedCmd::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for ExpedWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.tx.try_send(ExpedCmd::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn now_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

fn lang_is_ru(lang: ExpedLang) -> bool {
    match lang {
        ExpedLang::Ru => true,
        ExpedLang::En => false,
        ExpedLang::Auto => detect_game_lang_ru(),
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_buf = Vec::with_capacity(4 + data.len());
    crc_buf.extend_from_slice(kind);
    crc_buf.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
}

fn encode_bgra_png(w: usize, h: usize, bgra: &[u8]) -> Vec<u8> {
    let row_bytes = 1 + w * 3;
    let mut raw = Vec::with_capacity(row_bytes * h);
    for y in 0..h {
        raw.push(0); // filter: None
        let row = &bgra[y * w * 4..(y + 1) * w * 4];
        for px in row.chunks_exact(4) {
            raw.push(px[2]);
            raw.push(px[1]);
            raw.push(px[0]);
        }
    }
    let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1);
    let mut out = Vec::with_capacity(64 + z.len());
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&(w as u32).to_be_bytes());
    ihdr[4..8].copy_from_slice(&(h as u32).to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // RGB
    write_png_chunk(&mut out, b"IHDR", &ihdr);
    write_png_chunk(&mut out, b"IDAT", &z);
    write_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn prune_debug_dir(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(String, PathBuf, u64)> = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if let Ok(meta) = ent.metadata() {
            if meta.is_file() {
                let name = ent.file_name().to_string_lossy().into_owned();
                if name.ends_with(".png") || name.ends_with(".txt") {
                    items.push((name, p, meta.len()));
                }
            }
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0)); // oldest timestamp first
    let mut total: u64 = items.iter().map(|i| i.2).sum();
    let max_files = DEBUG_MAX_PAIRS * 2;
    let mut idx = 0usize;
    while (items.len().saturating_sub(idx) > max_files || total > DEBUG_MAX_BYTES)
        && idx < items.len()
    {
        let _ = std::fs::remove_file(&items[idx].1);
        total = total.saturating_sub(items[idx].2);
        idx += 1;
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn spawn_debug_writer() -> mpsc::SyncSender<DebugDump> {
    let (tx, rx) = mpsc::sync_channel::<DebugDump>(2);
    let _ = std::thread::Builder::new()
        .name("exped_debug".into())
        .spawn(move || {
            let dir = config::dir().join("exped_debug");
            while let Ok(job) = rx.recv() {
                if std::fs::create_dir_all(&dir).is_err() {
                    continue;
                }
                let stem = format!("{}_{}", now_ms(), job.seq);
                let png = encode_bgra_png(job.w, job.h, &job.bgra);
                write_atomic(&dir.join(format!("{stem}.png")), &png);
                write_atomic(&dir.join(format!("{stem}.txt")), job.meta.as_bytes());
                prune_debug_dir(&dir);
            }
        });
    tx
}

fn client_txt_for_hwnd(hwnd: HWND) -> Option<(u32, PathBuf)> {
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let proc_h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_h,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(proc_h);
        if !ok {
            return None;
        }
        let exe = String::from_utf16_lossy(&buf[..len as usize]);
        let path = PathBuf::from(exe).parent()?.join("logs").join("Client.txt");
        path.exists().then_some((pid, path))
    }
}

fn open_shared(path: &PathBuf) -> Option<std::fs::File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_ALL)
        .open(path)
        .ok()
}

/// Читает `poe2_production_Config.ini` для `ExpedLang::Auto`.
pub fn detect_game_lang_ru() -> bool {
    if let Some(ru) = ocr::last_ru() {
        return ru;
    }
    if let Some(user_profile) = std::env::var_os("USERPROFILE") {
        let base = PathBuf::from(user_profile)
            .join("Documents")
            .join("My Games")
            .join("Path of Exile 2");
        for name in ["poe2_production_Config.ini", "production_Config.ini"] {
            if let Ok(txt) = std::fs::read_to_string(base.join(name)) {
                for line in txt.lines() {
                    let l = line.trim();
                    if let Some(v) = l.strip_prefix("language=") {
                        let v = v.trim().to_ascii_lowercase();
                        if v.starts_with("ru") {
                            return true;
                        }
                        if v.starts_with("en") {
                            return false;
                        }
                    }
                }
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    ui_hwnd: HWND,
    db: Arc<ExpedDb>,
    view_slot: Arc<Mutex<Option<ExpedView>>>,
    latest_display: Arc<Mutex<Option<(isize, RECT)>>>,
    latest_overlays: Arc<Mutex<Option<[Option<ExcludeRect>; 5]>>>,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<ExpedCmd>,
    mut lang: ExpedLang,
) {
    let mut state = ExpedState::new();
    let mut pending = Interaction::default();
    let mut game_hwnd = HWND::default();
    let mut game_rect = RECT::default();
    let mut overlays: Vec<ExcludeRect> = Vec::new();
    let mut log_path: Option<PathBuf> = None;
    let mut log_pid: u32 = 0;
    let mut tailer: Option<LogTailer> = None;
    let mut last_log_poll = Instant::now() - Duration::from_secs(1);
    let mut scan_seq: u64 = 0;
    let mut debug_on = false;
    let mut debug_tx: Option<mpsc::SyncSender<DebugDump>> = None;

    let publish = |st: &ExpedState, extra_warn: bool| {
        let mut v = st.view();
        if extra_warn {
            v.desync_warn = true;
        }
        if let Ok(mut g) = view_slot.lock() {
            *g = Some(v);
        }
        unsafe {
            let _ = PostMessageW(Some(ui_hwnd), WM_EXPED_STATE, WPARAM(0), LPARAM(0));
        }
    };

    let poll_client_txt = |st: &mut ExpedState,
                           log_path: &mut Option<PathBuf>,
                           log_pid: &mut u32,
                           tailer: &mut Option<LogTailer>,
                           game_hwnd: HWND|
     -> bool {
        let Some((pid, path)) = client_txt_for_hwnd(game_hwnd) else {
            return false;
        };
        if log_path.as_ref() != Some(&path) || *log_pid != pid {
            *log_path = Some(path.clone());
            *log_pid = pid;
            let mut file_len = 0u64;
            let mut zone_changed = false;
            let before_mode = st.mode;
            let before_mines = st.mine_count();
            if let Some(mut f) = open_shared(&path) {
                file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
                // Обратный скан до 8 МБ для старта посреди карты
                let initial = scan_backward_for_event(file_len, pid, |s, l| {
                    let mut buf = vec![0u8; l];
                    f.seek(SeekFrom::Start(s)).ok()?;
                    let n = f.read(&mut buf).ok()?;
                    buf.truncate(n);
                    Some(buf)
                });
                if let Some(ev) = initial {
                    st.on_zone_event(ev, now_sec());
                    zone_changed = st.mode != before_mode || st.mine_count() != before_mines;
                }
            }
            *tailer = Some(LogTailer::new(pid, file_len));
            return zone_changed;
        }
        let Some(t) = tailer.as_mut() else {
            return false;
        };
        let Some(mut f) = open_shared(&path) else {
            return false;
        };
        let Ok(meta) = f.metadata() else { return false };
        let len = meta.len();
        t.sync_file_len(len);
        if len <= t.offset {
            return false;
        }
        let mut changed = false;
        if f.seek(SeekFrom::Start(t.offset)).is_ok() {
            let to_read = (len - t.offset).min(256 * 1024) as usize;
            let mut buf = vec![0u8; to_read];
            if let Ok(n) = f.read(&mut buf) {
                buf.truncate(n);
                for ev in t.feed(&buf) {
                    st.on_zone_event(ev, now_sec());
                    changed = true;
                }
            }
        }
        changed
    };

    while !stop.load(Ordering::Acquire) {
        let duration = if state.mode == ExpedMode::Idle {
            Duration::from_secs(60)
        } else {
            Duration::from_millis(600).saturating_sub(last_log_poll.elapsed())
        };
        let cmd = match rx.recv_timeout(duration) {
            Ok(ExpedCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(cmd) => Some(cmd),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };

        // Drain coalesced geometry updates FIRST before reading game_rect/overlays or capturing.
        if let Ok(mut g) = latest_display.lock() {
            if let Some((hw, r)) = g.take() {
                let hw = HWND(hw as *mut _);
                if game_hwnd != hw || game_rect != r {
                    pending.cancel();
                }
                game_hwnd = hw;
                game_rect = r;
            }
        }
        if let Ok(mut g) = latest_overlays.lock() {
            if let Some(arr) = g.take() {
                overlays = arr.into_iter().flatten().collect();
            }
        }

        let mut changed = false;
        let zone_check_due = matches!(
            cmd,
            Some(ExpedCmd::Toggle | ExpedCmd::Scan { .. } | ExpedCmd::Book { .. })
        ) || (state.mode != ExpedMode::Idle
            && last_log_poll.elapsed() >= Duration::from_millis(600));
        if zone_check_due {
            last_log_poll = Instant::now();
            if poll_client_txt(
                &mut state,
                &mut log_path,
                &mut log_pid,
                &mut tailer,
                game_hwnd,
            ) {
                pending.cancel();
                changed = true;
            }
        }
        if state.expire_pending(Instant::now()) {
            changed = true;
        }
        let width = game_rect.right - game_rect.left;
        let height = game_rect.bottom - game_rect.top;
        let mut warn = false;
        let ru = lang_is_ru(lang);
        let ready = state.mode == ExpedMode::Armed
            && !game_hwnd.is_invalid()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                == game_hwnd;
        match cmd {
            Some(ExpedCmd::Toggle) => {
                pending.cancel();
                state.toggle(now_sec());
                changed = true;
            }
            Some(ExpedCmd::ManualUndo | ExpedCmd::ManualReset) if !changed => {
                pending.cancel();
                state.revert(matches!(cmd, Some(ExpedCmd::ManualReset)));
                changed = true;
            }
            Some(ExpedCmd::CancelPending { id }) => {
                if state.cancel_pending(id) {
                    changed = true;
                }
            }
            Some(ExpedCmd::Retarget { id }) => {
                if state.set_retarget(id, Instant::now(), ru) {
                    changed = true;
                }
            }
            Some(ExpedCmd::Row { id, remove }) if !changed => {
                pending.cancel();
                state.edit_row(id, remove);
                changed = true;
            }
            Some(ExpedCmd::DisplayChanged {
                game_hwnd: hw,
                game_rect: r,
            }) => {
                let hw = HWND(hw as *mut _);
                if game_hwnd != hw || game_rect != r {
                    pending.cancel();
                }
                game_hwnd = hw;
                game_rect = r;
            }
            Some(ExpedCmd::OverlayRects(a)) => {
                overlays = a.into_iter().flatten().collect();
            }
            Some(ExpedCmd::SetLang(l)) => {
                lang = l;
                changed = true;
            }
            Some(ExpedCmd::SetDebug(on)) => {
                debug_on = on;
                if on && debug_tx.is_none() {
                    debug_tx = Some(spawn_debug_writer());
                }
            }
            Some(ExpedCmd::Cancel) => pending.cancel(),
            Some(ExpedCmd::Scroll) => pending.scroll(),
            Some(ExpedCmd::AddChoice) if !changed => {
                pending.cancel();
                state.add_choice();
                changed = true;
            }
            Some(ExpedCmd::Click { x, y, at }) if ready && !changed => {
                if overlays.iter().any(|r| r.contains(x, y)) {
                    pending.cancel();
                } else {
                    changed = state.interaction_click(
                        &mut pending,
                        at,
                        x - game_rect.left,
                        y - game_rect.top,
                        width,
                        height,
                    );
                }
            }
            Some(ExpedCmd::Book {
                shot,
                from_game,
                at,
            }) if from_game
                && state.mode == ExpedMode::Armed
                && !changed
                && !game_hwnd.is_invalid()
                && shot.w == width as usize
                && shot.h == height as usize =>
            {
                // Overlays are hidden before Alt+E capture (`mod.rs`), so pass `ex = &[]`.
                let (ui_chg, diag) = state.book_page_ex(
                    &mut pending,
                    at,
                    &Frame {
                        w: shot.w,
                        h: shot.h,
                        bgra: &shot.px,
                    },
                    &db,
                    &[],
                    ru,
                );
                log(&format!(
                    "exped3 book tab={} marks={}/{} matched={:?} rows={} reason={}",
                    diag.tab,
                    diag.blue_marks,
                    diag.gold_marks,
                    diag.matched,
                    diag.rows,
                    diag.reason
                ));
                if ui_chg {
                    changed = true;
                }
            }
            Some(ExpedCmd::Scan {
                x,
                y,
                action,
                at,
            }) => {
                pending.cancel();
                scan_seq += 1;
                let stale = !ready || at.elapsed() > Duration::from_millis(1200);
                changed = true;
                if stale {
                    state.scan_notice(
                        "Карта или фокус изменились. Повторите снимок",
                        "Map or focus changed. Scan again",
                    );
                    log(&format!(
                        "exped3 scan #{scan_seq} action={action:?} outcome=stale ready={ready} age={}ms",
                        at.elapsed().as_millis()
                    ));
                } else if !(game_rect.left..game_rect.right).contains(&x)
                    || !(game_rect.top..game_rect.bottom).contains(&y)
                    || overlays.iter().any(|r| r.contains(x, y))
                {
                    state.scan_notice(
                        "Наведите на реликт вне панели",
                        "Point at a remnant outside the overlay",
                    );
                    log(&format!(
                        "exped3 scan #{scan_seq} action={action:?} outcome=outside_game pt=({x},{y})"
                    ));
                } else if let Some(shot) = ocr::capture(game_rect) {
                    let ex: Vec<_> = overlays
                        .iter()
                        .map(|r| ExcludeRect {
                            x0: r.x0 - game_rect.left,
                            x1: r.x1 - game_rect.left,
                            y0: r.y0 - game_rect.top,
                            y1: r.y1 - game_rect.top,
                        })
                        .collect();
                    let diag = state.collect_ex(
                        &Frame {
                            w: shot.w,
                            h: shot.h,
                            bgra: &shot.px,
                        },
                        &db,
                        &ex,
                        x - game_rect.left,
                        y - game_rect.top,
                        action,
                        ru,
                    );
                    let line = format!(
                        "exped3 scan #{scan_seq} action={action:?} target={:?} plaques={} tab={} marks={}/{} tier={} shift={:?} matched={:?} pending={:?} outcome={} runes=[{}]",
                        diag.target,
                        diag.plaques,
                        diag.tab,
                        diag.blue_marks,
                        diag.gold_marks,
                        diag.tier,
                        diag.shift,
                        diag.matched,
                        diag.pending,
                        diag.outcome,
                        diag.runes.join(",")
                    );
                    log(&line);
                    if debug_on {
                        if let Some(dtx) = &debug_tx {
                            let _ = dtx.try_send(DebugDump {
                                seq: scan_seq,
                                w: shot.w,
                                h: shot.h,
                                bgra: shot.px,
                                meta: format!("{line}\ncursor=({},{})\nex={ex:?}\n", x - game_rect.left, y - game_rect.top),
                            });
                        }
                    }
                } else {
                    warn = true;
                    log(&format!("exped3 scan #{scan_seq} action={action:?} outcome=capture_failed"));
                }
            }
            _ => {}
        }
        if changed {
            publish(&state, warn);
        }
    }
}
