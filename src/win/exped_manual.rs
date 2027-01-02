//! Manual collection plus a single delayed read for a confirmed click.
#[path = "exped_input.rs"]
mod input;
pub use input::Gate;
use crate::exped::click::Pair;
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
    Pause,
    Pair(Pair),
    PreparePrices(&'static crate::pack::Pack, crate::price::Market),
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
    Book {
        shot: ocr::Shot,
        from_game: bool,
        at: Instant,
    },
    AddChoice,
    Cancel,
    DisplayChanged {
        game_hwnd: isize,
        game_rect: RECT,
    },
    OverlayRects([Option<ExcludeRect>; 5]),
    SetLang(ExpedLang),
    SetDebug(bool),
    SetDebugUpload { on: bool, site: String },
    Shutdown,
}

struct DebugDump {
    seq: u64,
    w: usize,
    h: usize,
    bgra: Arc<Vec<u8>>,
    meta: String,
    save_local: bool,
    upload_reason: Option<String>,
    upload_site: Option<String>,
    upload_json_meta: Option<serde_json::Value>,
}

/// Optional ground-truth UI action event recorded inside `exped_debug` when local debug is on.
fn dispute_reason_scan(d: &crate::exped::collection::ScanDiag) -> Option<&'static str> {
    if d.outcome == "choosing" {
        Some("choosing")
    } else if d.dropped_by_cap {
        Some("marks_cap")
    } else if d.tab && d.blue_marks == 0 && d.gold_marks == 0 {
        Some("tab_zero_marks")
    } else if d.outcome == "incomplete" {
        Some("incomplete")
    } else {
        None
    }
}

fn dispute_reason_book(d: &crate::exped::collection::BookDiag) -> Option<&'static str> {
    if d.dropped_by_cap {
        Some("book_marks_cap")
    } else if d.tab && d.blue_marks == 0 && d.gold_marks == 0 {
        Some("book_tab_zero_marks")
    } else if matches!(d.reason, "proj_fail" | "pan_risk" | "ambiguous") {
        match d.reason {
            "proj_fail" => Some("book_proj_fail"),
            "pan_risk" => Some("book_pan_risk"),
            _ => Some("book_ambiguous"),
        }
    } else {
        None
    }
}

pub struct ExpedWorker {
    pub db: Arc<ExpedDb>,
    pub gate: Arc<Mutex<Gate>>,
    view_slot: Arc<Mutex<Option<ExpedView>>>,
    latest_display: Arc<Mutex<Option<(isize, RECT)>>>,
    latest_overlays: Arc<Mutex<Option<[Option<ExcludeRect>; 5]>>>,
    stop: Arc<AtomicBool>,
    tx: mpsc::SyncSender<ExpedCmd>,
    join: Option<JoinHandle<()>>,
}

impl ExpedWorker {
    pub fn start(ui_hwnd: HWND, initial_lang: ExpedLang, wraemap: bool) -> Self {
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
        let gate = Arc::new(Mutex::new(Gate::default()));
        let worker_gate = gate.clone();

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
                    worker_gate,
                    view_t,
                    disp_t,
                    ov_t,
                    stop_t,
                    rx,
                    initial_lang,
                    wraemap,
                );
            })
            .expect("не удалось запустить поток exped_worker");

        Self {
            db,
            gate,
            view_slot,
            latest_display,
            latest_overlays,
            stop,
            tx,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: ExpedCmd) {
        if let Ok(mut g) = self.gate.lock() {
            match &cmd {
                ExpedCmd::Pause | ExpedCmd::Toggle | ExpedCmd::Shutdown => g.disable(),
                ExpedCmd::PreparePrices(..) => g.enabled = true,
                ExpedCmd::ManualUndo
                | ExpedCmd::ManualReset
                | ExpedCmd::Retarget { .. }
                | ExpedCmd::Row { .. }
                | ExpedCmd::Cancel
                | ExpedCmd::Scan { .. }
                | ExpedCmd::CancelPending { .. }
                | ExpedCmd::AddChoice => g.invalidate(),
                _ => {}
            }
        }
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
                if self.tx.try_send(other).is_err() {
                    if let Ok(mut g) = self.gate.lock() {
                        g.revoke();
                    }
                }
            }
        }
    }

    pub fn take_view(&self) -> Option<ExpedView> {
        self.view_slot.lock().ok()?.take()
    }

    pub fn stop(mut self) {
        self.send(ExpedCmd::Pause);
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

fn downscale_bgra(w: usize, h: usize, bgra: &[u8], max_w: usize, max_h: usize) -> (usize, usize, Vec<u8>) {
    if w <= max_w && h <= max_h {
        return (w, h, bgra.to_vec());
    }
    let scale = (max_w as f32 / w as f32).min(max_h as f32 / h as f32);
    let nw = ((w as f32 * scale).round() as usize).max(1);
    let nh = ((h as f32 * scale).round() as usize).max(1);
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        let sy = (y * h / nh).min(h - 1);
        for x in 0..nw {
            let sx = (x * w / nw).min(w - 1);
            let si = (sy * w + sx) * 4;
            let di = (y * nw + x) * 4;
            out[di..di + 4].copy_from_slice(&bgra[si..si + 4]);
        }
    }
    (nw, nh, out)
}

fn encode_base64(input: &[u8]) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TBL[((n >> 18) & 63) as usize] as char);
        out.push(TBL[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TBL[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TBL[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn encode_jpeg_winrt(w: usize, h: usize, bgra: &[u8], quality: f64) -> Option<Vec<u8>> {
    use windows::Foundation::{PropertyType, PropertyValue};
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapEncoder, BitmapPixelFormat, BitmapPropertySet, BitmapTypedValue,
    };
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
    use windows::Win32::System::Com::CoIncrementMTAUsage;
    let _ = unsafe { CoIncrementMTAUsage() };
    let stream = InMemoryRandomAccessStream::new().ok()?;
    let props = BitmapPropertySet::new().ok()?;
    let pv = PropertyValue::CreateSingle(quality as f32).ok()?;
    let qv = BitmapTypedValue::Create(&pv, PropertyType::Single).ok()?;
    let _ = props.Insert(&windows::core::HSTRING::from("ImageQuality"), &qv);
    let enc = BitmapEncoder::CreateWithEncodingOptionsAsync(
        BitmapEncoder::JpegEncoderId().ok()?,
        &stream,
        &props,
    )
    .ok()?
    .get()
    .ok()?;
    enc.SetPixelData(
        BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Ignore,
        w as u32,
        h as u32,
        96.0,
        96.0,
        bgra,
    )
    .ok()?;
    enc.FlushAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()? as usize;
    if size == 0 || size > 1_400_000 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size as u32).ok()?.get().ok()?;
    let mut out = vec![0u8; size];
    reader.ReadBytes(&mut out).ok()?;
    Some(out)
}

fn upload_disputed_case(site: &str, reason: &str, meta: serde_json::Value, w: usize, h: usize, bgra: &[u8]) {
    let trimmed = site.trim().trim_end_matches('/');
    let (tls, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return;
    };
    let host = rest.split('/').next().unwrap_or("").trim();
    if host.is_empty() {
        return;
    }
    let (dw, dh, small) = downscale_bgra(w, h, bgra, 1280, 720);
    let img_bytes = encode_jpeg_winrt(dw, dh, &small, 0.75).unwrap_or_else(|| {
        let (pw, ph, psmall) = downscale_bgra(w, h, bgra, 800, 450);
        encode_bgra_png(pw, ph, &psmall)
    });
    if img_bytes.len() > 1_450_000 {
        log(&format!("exped3 debug skip upload reason={reason} bytes={}", img_bytes.len()));
        return;
    }
    let payload = serde_json::json!({
        "client_ver": env!("CARGO_PKG_VERSION"),
        "reason": reason,
        "meta": meta,
        "image_b64": encode_base64(&img_bytes),
    });
    let body = payload.to_string();
    let http = super::net::WinHttp::new();
    match http.request("POST", host, "/api/exped-debug", Some(&body), tls, Duration::from_secs(12)) {
        Ok(resp) => log(&format!("exped3 debug upload reason={reason} bytes={} status={}", img_bytes.len(), resp.status)),
        Err(e) => log(&format!("exped3 debug upload err reason={reason}: {e}")),
    }
}

fn spawn_debug_writer() -> mpsc::SyncSender<DebugDump> {
    let (tx, rx) = mpsc::sync_channel::<DebugDump>(2);
    let _ = std::thread::Builder::new()
        .name("exped_debug".into())
        .spawn(move || {
            let dir = config::dir().join("exped_debug");
            let mut last_upload = Instant::now() - Duration::from_secs(10);
            while let Ok(job) = rx.recv() {
                if job.save_local && std::fs::create_dir_all(&dir).is_ok() {
                    let stem = format!("{}_{}", now_ms(), job.seq);
                    let png = encode_bgra_png(job.w, job.h, &job.bgra);
                    write_atomic(&dir.join(format!("{stem}.png")), &png);
                    write_atomic(&dir.join(format!("{stem}.txt")), job.meta.as_bytes());
                    prune_debug_dir(&dir);
                }
                if let (Some(reason), Some(site), Some(meta)) =
                    (job.upload_reason, job.upload_site, job.upload_json_meta)
                {
                    if last_upload.elapsed() >= Duration::from_secs(2) {
                        last_upload = Instant::now();
                        upload_disputed_case(&site, &reason, meta, job.w, job.h, &job.bgra);
                    }
                }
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
    gate: Arc<Mutex<Gate>>,
    view_slot: Arc<Mutex<Option<ExpedView>>>,
    latest_display: Arc<Mutex<Option<(isize, RECT)>>>,
    latest_overlays: Arc<Mutex<Option<[Option<ExcludeRect>; 5]>>>,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<ExpedCmd>,
    mut lang: ExpedLang,
    wraemap: bool,
) {
    let mut state = ExpedState::with_wraemap(wraemap);
    log(if wraemap && cfg!(feature = "wraemap") {
        "exped3 backend=WraeMap"
    } else {
        "exped3 backend=Atlas"
    });
    let mut pending = Interaction::default();
    let mut journal: Option<input::Journal> = None;
    let mut reader: Option<ocr::BookReader> = None;
    let mut waiting: Option<Pair> = None;
    let mut had_counter = false;
    let mut paused_zone = None;
    let mut reported_wait = false;
    let mut last_skip = None;
    let mut game_hwnd = HWND::default();
    let mut game_rect = RECT::default();
    let mut overlays: Vec<ExcludeRect> = Vec::new();
    let mut log_path: Option<PathBuf> = None;
    let mut log_pid: u32 = 0;
    let mut tailer: Option<LogTailer> = None;
    let mut last_log_poll = Instant::now() - Duration::from_secs(1);
    let mut scan_seq: u64 = 0;
    let mut debug_on = false;
    let mut debug_upload = false;
    let mut debug_site = String::new();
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
            let before_zone = st.current_zone().cloned();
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
                    zone_changed = st.mode != before_mode || st.current_zone() != before_zone.as_ref();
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
        let duration = waiting.map_or(duration, |pair| duration.min(pair.deadline().saturating_duration_since(Instant::now())));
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
            Some(ExpedCmd::Toggle | ExpedCmd::PreparePrices(..) | ExpedCmd::Scan { .. } | ExpedCmd::Book { .. })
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
        let zone_changed = changed;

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
        let state_changed = changed;
        let session = gate.lock().unwrap().session.clone();
        if let Some(s) = &session {
            if zone_changed
                || state.mode != ExpedMode::Armed
                || s.hwnd != game_hwnd.0 as isize
                || s.rect
                    != [
                        game_rect.left,
                        game_rect.top,
                        game_rect.right,
                        game_rect.bottom,
                    ]

                || (ready && journal.as_mut().and_then(|j| j.valid(s, &state)).is_none())
            {
                gate.lock().unwrap().revoke();
                changed = true;
            }
        }
        if gate.lock().unwrap().session.is_none() {
            journal = None;
            had_counter = false;
        }
        if waiting.is_some_and(|p| !gate.lock().unwrap().active(p.stamp)) {
            waiting = None;
        }
        match cmd {
            Some(ExpedCmd::PreparePrices(pack, market)) if state.mode == ExpedMode::Armed => {
                if let Some(r) = reader.as_mut() {
                    r.update_market(pack, market);
                } else {
                    reader = ocr::BookReader::prepare(pack, market);
                    log(if reader.is_some() { "exped prices: reader ready" } else { "exped prices: OCR unavailable" });
                }
            }
            Some(ExpedCmd::Pause) => {
                reader = None;
                waiting = None;
            }
            Some(ExpedCmd::Pair(pair)) if ready && gate.lock().unwrap().active(pair.stamp) => {
                waiting = Some(pair);
            }
            Some(ExpedCmd::Toggle) => {
                reader = None;
                paused_zone = None;
                pending.cancel();
                state.toggle(now_sec());
                changed = true;
            }
            Some(ExpedCmd::ManualUndo | ExpedCmd::ManualReset) if !state_changed => {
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
                pending.cancel();
                if state.set_retarget(id, Instant::now(), ru) {
                    changed = true;
                }
            }
            Some(ExpedCmd::Row { id, remove }) if !state_changed => {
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
            Some(ExpedCmd::SetDebugUpload { on, site }) => {
                debug_upload = on && !site.trim().is_empty();
                debug_site = site;
                if debug_upload && debug_tx.is_none() {
                    debug_tx = Some(spawn_debug_writer());
                }
            }
            Some(ExpedCmd::Cancel) => pending.cancel(),
            Some(ExpedCmd::AddChoice) if !state_changed => {
                pending.cancel();
                state.add_choice();
                changed = true;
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
                    "exped3 book tab={} ink={} marks={}/{} raw={}/{} cap={} master={} matched={:?} rows={} reason={}",
                    diag.tab,
                    diag.tab_ink,
                    diag.blue_marks,
                    diag.gold_marks,
                    diag.raw_blue,
                    diag.raw_gold,
                    diag.dropped_by_cap,
                    diag.master_marks,
                    diag.matched,
                    diag.rows,
                    diag.reason
                ));
                let up_reason = if debug_upload { dispute_reason_book(&diag) } else { None };
                if debug_on || up_reason.is_some() {
                    if let Some(dtx) = &debug_tx {
                        let _ = dtx.try_send(DebugDump {
                            seq: scan_seq,
                            w: shot.w,
                            h: shot.h,
                            bgra: shot.px.clone(),
                            meta: format!(
                                "book tab={} ink={} marks={}/{} raw={}/{} cap={} master={} matched={:?} rows={} reason={}\n",
                                diag.tab, diag.tab_ink, diag.blue_marks, diag.gold_marks,
                                diag.raw_blue, diag.raw_gold, diag.dropped_by_cap, diag.master_marks,
                                diag.matched, diag.rows, diag.reason
                            ),
                            save_local: debug_on,
                            upload_reason: up_reason.map(str::to_string),
                            upload_site: up_reason.map(|_| debug_site.clone()),
                            upload_json_meta: up_reason.map(|_| serde_json::json!({
                                "kind": "book",
                                "tab": diag.tab,
                                "tab_ink": diag.tab_ink,
                                "blue_marks": diag.blue_marks,
                                "gold_marks": diag.gold_marks,
                                "raw_blue": diag.raw_blue,
                                "raw_gold": diag.raw_gold,
                                "dropped_by_cap": diag.dropped_by_cap,
                                "master_marks": diag.master_marks,
                                "matched": diag.matched,
                                "rows": diag.rows,
                                "reason": diag.reason,
                                "w": shot.w,
                                "h": shot.h,
                            })),
                        });
                    }
                }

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
                    let fmt_list = |v: &[usize]| -> String {
                        let inner: Vec<String> = v.iter().map(usize::to_string).collect();
                        format!("[{}]", inner.join(","))
                    };
                    let unk_part = if diag.unknown.is_empty() {
                        String::new()
                    } else {
                        format!(" unk={}", fmt_list(&diag.unknown))
                    };
                    let lock_part = diag
                        .locked
                        .map(|l| format!(" lock={l}"))
                        .unwrap_or_default();
                    let line = format!(
                        "exped3 scan #{scan_seq} action={action:?} target={:?} plaques={} tab={} ink={} marks={}/{} raw={}/{} cap={} master={} tier={} shift={:?} matched={:?} pending={:?} outcome={} slots={} crowns={} empty={}{}{} runes=[{}]",
                        diag.target,
                        diag.plaques,
                        diag.tab,
                        diag.tab_ink,
                        diag.blue_marks,
                        diag.gold_marks,
                        diag.raw_blue,
                        diag.raw_gold,
                        diag.dropped_by_cap,
                        diag.master_marks,
                        diag.tier,
                        diag.shift,
                        diag.matched,
                        diag.pending,
                        diag.outcome,
                        diag.slots,
                        fmt_list(&diag.crowns),
                        fmt_list(&diag.empty),
                        unk_part,
                        lock_part,
                        diag.runes.join(",")
                    );
                    log(&line);
                    let up_reason = if debug_upload { dispute_reason_scan(&diag) } else { None };
                    if debug_on || up_reason.is_some() {
                        if let Some(dtx) = &debug_tx {
                            let _ = dtx.try_send(DebugDump {
                                seq: scan_seq,
                                w: shot.w,
                                h: shot.h,
                                bgra: shot.px,
                                meta: format!("{line}\ncursor=({},{})\nex={ex:?}\n", x - game_rect.left, y - game_rect.top),
                                save_local: debug_on,
                                upload_reason: up_reason.map(str::to_string),
                                upload_site: up_reason.map(|_| debug_site.clone()),
                                upload_json_meta: up_reason.map(|_| serde_json::json!({
                                    "kind": "scan",
                                    "seq": scan_seq,
                                    "action": format!("{action:?}"),
                                    "target": diag.target,
                                    "plaques": diag.plaques,
                                    "tab": diag.tab,
                                    "tab_ink": diag.tab_ink,
                                    "blue_marks": diag.blue_marks,
                                    "gold_marks": diag.gold_marks,
                                    "raw_blue": diag.raw_blue,
                                    "raw_gold": diag.raw_gold,
                                    "dropped_by_cap": diag.dropped_by_cap,
                                    "master_marks": diag.master_marks,
                                    "tier": diag.tier,
                                    "shift": diag.shift,
                                    "matched": diag.matched,
                                    "pending": diag.pending,
                                    "outcome": diag.outcome,
                                    "slots": diag.slots,
                                    "crowns": diag.crowns,
                                    "empty": diag.empty,
                                    "unknown": diag.unknown,
                                    "locked": diag.locked,
                                    "runes": diag.runes,
                                    "cursor": [x - game_rect.left, y - game_rect.top],
                                    "w": shot.w,
                                    "h": shot.h,
                                })),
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
        // Focus and the logbook may become available after Alt+X or the settings dialog.
        // Only restore permission here. A fresh down/up pair is still required to capture.
        if ready && reader.is_some() && state.current_zone().is_some_and(|z| z.is_logbook()
            && paused_zone.as_ref() != Some(z)) {
            let generation = gate.lock().unwrap().arm_generation();
            if let Some(id) = generation {
                if let Some((s, j)) = input::Journal::start(game_hwnd, &state, id) {
                    let mut g = gate.lock().unwrap();
                    if g.arm_generation() == Some(id) && s.rect == [
                        game_rect.left, game_rect.top, game_rect.right, game_rect.bottom
                    ] {
                        g.session = Some(s);
                        journal = Some(j);
                        drop(g);
                        reported_wait = false;
                        last_skip = None;
                        log("exped prices: listening");
                    }
                } else if !reported_wait {
                    reported_wait = true;
                    log("exped prices: waiting for confirmed zone and game window");
                }
            }
        }
        if waiting.is_some_and(|pair| pair.deadline() <= Instant::now()) {
            let pair = waiting.take().unwrap();
            let session = gate.lock().unwrap().session.clone();
            if let (Some(s), Some(j)) = (session, journal.as_mut()) {
                let Some(reader) = reader.as_mut() else { continue };
                if !ready || j.valid(&s, &state).is_none() || input::escape_pressed() {
                    gate.lock().unwrap().invalidate();
                    continue;
                }
                let [x,y] = pair.up.1;
                if !input::unobscured(game_hwnd, [game_rect.left+x,game_rect.top+y]) {
                    continue;
                }
                // Claim once, before capture. No retry, debug dump, or collection command.
                if !gate.lock().unwrap().active(pair.stamp) || !pair.fresh(Instant::now()) {
                    continue;
                }
                let Some(shot) = ocr::capture(game_rect) else {
                    log("exped prices: capture failed");
                    continue;
                };
                let frame = Frame { w:shot.w, h:shot.h, bgra:&shot.px };
                let counter = matches!(crate::exped_vision::find_counter_roi(&frame,None),
                    crate::exped_vision::CounterRead::Ok{..});
                let book = input::price_book(&shot, pair, game_rect, &overlays);
                drop(shot);
                had_counter |= counter;
                if let Ok((part, layout)) = book {
                    last_skip = None;
                    if !gate.lock().unwrap().active(pair.stamp) { continue; }
                    let dx = (ocr::book(game_rect).left - ocr::book_capture(game_rect).left) as f32;
                    let rows = reader.rewards(part, &layout, dx);
                    if rows.is_none() { log("exped prices: no clear OCR rows"); }
                    if j.valid(&s, &state).is_none() || input::escape_pressed() { continue; }
                    let mut g = gate.lock().unwrap();
                    if !g.active(pair.stamp) { continue; }
                    g.prices = rows.map(|found| (pair.stamp, found, layout.card_right_game_x));
                    drop(g);
                    unsafe { let _ = PostMessageW(Some(ui_hwnd), WM_EXPED_STATE, WPARAM(0), LPARAM(0)); }
                } else if let Err(reason) = book {
                    if last_skip.as_ref() != Some(&reason) {
                        log(&format!("exped prices: {reason:?}"));
                    }
                    let lost_counter = reason == input::Skip::NoBook && had_counter && !counter;
                    last_skip = Some(reason);
                    if !lost_counter { continue; }
                    // Losing the charges HUD is a reason to pause, not proof of detonation.
                    let mut g = gate.lock().unwrap();
                    if g.active(pair.stamp) {
                        paused_zone = Some(s.zone);
                        g.revoke();
                        drop(g);
                        log("exped prices: paused after counter disappeared");
                    }
                }
            }
        }
    }
}
