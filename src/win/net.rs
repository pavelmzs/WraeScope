//! Сеть через WinHTTP, он уже есть в Windows.
//!
//! Два независимых потока: курсы валют и trade2. У каждого запроса жёсткий предел времени,
//! поэтому медленный сайт не может задержать поиск, а зависший запрос будет оборван.

use crate::eval::{Plan, Shop};
use crate::helper::{ReportReply, StepReport, TaskSpec};
use crate::meta::Store;
use crate::pack::Pack;
use crate::parse::Item;
use crate::price::Market;
use crate::trade::{encode, Desk, Found, HelperErr, How, Http, Resp, Trouble};
use std::cell::RefCell;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_NET: u32 = WM_APP + 1;

pub enum PriceJob {
    /// `league` пусто — текущая лига сайта; `guess` — её имя, если сайт не ответит.
    Prices { site: String, league: String, guess: String },
    Leagues { site: String },
    /// Важность аффиксов, собранная сайтом для всех.
    Affixes { site: String },
    /// Цены уникальных вещей, собранные сайтом для всех.
    Uniques { site: String },
    /// Рассказать сайту, что игрок увидел (uniq::letter).
    Tell { site: String, letter: String },
    /// Срез рынка путевых камней (карт), собранный сайтом (`/api/maps`).
    Maps { site: String },
    /// Профили уникальных вещей (`P2UPROF1`), сетка карт (`P2MSURF1`) и плиток (`P2TSURF1`).
    Surfaces { site: String, league: String },
}

/// Отдельный контур для HTTP-запросов помощника к сайту (`helper_sync`), полностью развязанный от потока `prices`.
pub enum HelperJob {
    Task { gen: u64, site: String, league: String, client_id: String, allow_p5: bool },
    Report { gen: u64, site: String, lease_id: String, body: String },
    Release { site: String, lease_id: String, client_id: String },
    /// Пассивный анонимный батч `observe` (жёсткий таймаут 4 с, без `client_id`).
    Observe { site: String, path: &'static str, body: String },
}

pub enum TradeJob {
    /// После `until` новых запросов для этого поиска не будет.
    Search { gen: u32, league: String, plan: Plan, item: Item, shop: Shop, until: Instant, how: How },
    More { gen: u32, found: Found },
    /// Найти цены вещей из списка, по одной. Новый список заменяет прежний, пустой — отменяет.
    Names { league: String, names: Vec<String> },
    /// Вручную сбросить таймер и счётчики блокировки trade2 (например, после смены IP).
    ResetLimit,
    /// Проверка готовности лимитов `trade2` для старта фонового задания (0 HTTP-запросов).
    HelpProbe { gen: u64, steps_left: usize },
    /// Лёгкий тест лимитов `trade2` (1 поиск + 1 лот) для определения заголовков без ожидания ручного `Alt+E`.
    HelpLearn { gen: u64, league: String },
    /// Один прерываемый шаг помощника (`HelpFind -> HelpFetch1 -> HelpFetch2`), хранится в отдельном слоте.
    HelpStep { gen: u64, league: String, slot: String, lease_id: String, query: String, steps_left: usize },
    /// Мгновенно отменить ожидающий шаг помощника.
    CancelHelp,
}

pub enum Reply {
    /// Для какой лиги просили курсы (пусто — текущая лига сайта) и что пришло.
    Market(String, Result<Market, String>),
    Leagues(Vec<String>),
    /// Файл важности с сайта. None: сайт молчит или файла у него нет.
    Affixes(Option<Store>),
    /// Поиск пережидает короткое окно лимита (`Desk::pace`), прежде чем отправить HTTP-запрос.
    Waiting(u32, Duration),
    /// Пауза `Desk::pace` закончилась, пошёл сам сетевой запрос.
    Searching(u32),
    Search(u32, Result<Found, Trouble>),
    /// Лига, вещь из списка и её самые дешёвые лоты.
    Named(String, String, Result<Found, Trouble>),
    /// Появились новые иконки, окно пора перерисовать.
    Icons,
    /// Предметы, прочитанные с экрана.
    /// Строки книги, видна ли у неё полоса прокрутки и фактический правый край карточек в координатах окна игры.
    Scan(u32, Result<Vec<crate::scan::Found>, String>, bool, Option<i32>),
    /// Под курсором нет предмета, и на экране нет ни ритуала, ни книги.
    Nothing(u32, String),
    /// Вещи, узнанные по значкам в окне ритуала или торговца униками.
    Ritual(u32, crate::icons::Kind, Vec<crate::icons::Seen>, RECT),
    /// Карточка «Неизведанные воды» («Слухи об острове») и её прямоугольник в координатах окна игры.
    Waters(u32, Result<crate::waters::Report, String>, RECT),
    /// Результат визуального распознавания иконки неопознанного уника под курсором.
    UnidMatch(u32, crate::unid::MatchResult),
    /// Цены уникальных вещей с сайта. None: сайт молчит или файла у него нет.
    Quotes(Option<crate::uniq::Quotes>, Option<bool>),
    /// Срез рынка карт с сайта. None: сайт молчит или файла у него нет.
    Maps(Option<crate::maps::Store>),
    /// Новые крауд-поверхности с сайта (`P2UPROF1`, `P2MSURF1`, `P2TSURF1`).
    Surfaces {
        profiles: Option<crate::uniq::Profiles>,
        maps: Option<crate::maps::SurfaceStore>,
        tablets: Option<crate::tablets::SurfaceStore>,
    },
    /// Ответ фонового потока копирования предмета по горячей клавише.
    Copied { seq: u32, text: Result<String, String>, book: bool, at: POINT, from_game: bool },
    Update(super::upgrade::News),
    /// Результат локальной проверки лимитов `trade2` для помощника.
    HelperReady { gen: u64, learned: bool, ready: bool, ip_usage: Option<(usize, usize)> },
    /// Результат лёгкого теста лимитов `trade2` (1 поиск + 1 лот).
    HelperLearnDone { gen: u64, res: Result<(bool, Option<(usize, usize)>), Option<HelperErr>> },
    /// Ответ сайта на `POST /api/uniques/task`: `Ok(Some(task))`, `Ok(None)` + `retry_after` (204), либо `Err`.
    HelperTask { gen: u64, res: Result<Option<TaskSpec>, String>, retry_after: u64 },
    /// Завершение одного шага `trade2` помощника (`Ok(StepReport)`, `Err(None)` = прерван игроком, `Err(Some(HelperErr))`).
    HelperStepDone { gen: u64, res: Result<StepReport, Option<HelperErr>> },
    /// Ответ сайта на `POST /api/uniques/report`.
    HelperReport { gen: u64, lease_id: String, res: Result<ReportReply, String> },
    /// Ответ сайта на пассивный `POST /api/*/observe`.
    ObserveDone { status: Option<u16>, retry_after: Option<u64> },
}

pub struct Net {
    pub price: mpsc::Sender<PriceJob>,
    pub trade: mpsc::Sender<TradeJob>,
    pub helper: mpsc::Sender<HelperJob>,
}

/// Журнал overlay.log в папке данных: по нему видно, на чём встала работа.
pub fn log(s: &str) {
    use std::io::Write;
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock();
    let path = super::config::dir().join("overlay.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 300 << 10) {
        let _ = std::fs::rename(&path, super::config::dir().join("overlay.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let _ = writeln!(f, "{:02}.{:02} {:02}:{:02}:{:02}.{:03} {s}", t.wDay, t.wMonth, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
    }
}

struct Handle(*mut core::ffi::c_void);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn session() -> Arc<Handle> {
    unsafe {
        let ua = HSTRING::from(concat!("WraeScope/", env!("CARGO_PKG_VERSION"), " (desktop price checker)"));
        let s = WinHttpOpen(&ua, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        let _ = WinHttpSetTimeouts(s, 5000, 5000, 8000, 20000);
        let gz = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
        let _ = WinHttpSetOption(Some(s), WINHTTP_OPTION_DECOMPRESSION, Some(&gz.to_le_bytes()));
        Arc::new(Handle(s))
    }
}

pub struct WinHttp(RefCell<Arc<Handle>>);

impl WinHttp {
    pub fn new() -> Self {
        WinHttp(RefCell::new(session()))
    }

    /// Пересоздать сессию WinHTTP, чтобы не переиспользовать старые соединения после смены IP/VPN.
    pub fn reset(&self) {
        *self.0.borrow_mut() = session();
    }

    pub fn get(&self, url: &str, limit: u64) -> Result<Resp, String> {
        let rest = url.trim_start_matches("https://").trim_start_matches("http://");
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        self.request("GET", host, &format!("/{path}"), None, !url.starts_with("http://"), Duration::from_secs(limit))
    }

    fn tell(&self, url: &str, body: &str) -> Result<Resp, String> {
        self.post_json(url, body, 20)
    }

    fn post_json(&self, url: &str, body: &str, limit_secs: u64) -> Result<Resp, String> {
        let rest = url.trim_start_matches("https://").trim_start_matches("http://");
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        self.request("POST", host, &format!("/{path}"), Some(body), !url.starts_with("http://"), Duration::from_secs(limit_secs))
    }

    /// Короткий HTTP-запрос с жёстким таймаутом 5 с для помощника (не сбрасывает пользовательскую сессию `WinHttp`).
    fn send_helper(&self, method: &str, host: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        self.request(method, host, path, body, true, Duration::from_secs(5))
    }

    /// Иконка с сервера игры, путь вида /gen/image/…
    pub fn icon(&self, path: &str) -> Result<Resp, String> {
        #[cfg(feature = "demo")]
        return self.request("GET", "127.0.0.1:8899", path, None, false, Duration::from_secs(9));
        #[cfg(not(feature = "demo"))]
        self.request("GET", "web.poecdn.com", path, None, true, Duration::from_secs(15))
    }

    /// Запрос идёт в отдельном потоке. Не уложился в срок — бросаем его и работаем дальше:
    /// так зависнуть нельзя, что бы ни делали сервер, антивирус или VPN.
    pub fn request(&self, method: &str, host: &str, path: &str, body: Option<&str>, tls: bool, limit: Duration) -> Result<Resp, String> {
        let t = Instant::now();
        let (tx, rx) = mpsc::channel();
        let (s, m, h, p, b) = (self.0.borrow().clone(), method.to_string(), host.to_string(), path.to_string(), body.map(str::to_string));
        let started = std::thread::Builder::new().name("request".into()).stack_size(512 << 10).spawn(move || {
            let _ = tx.send(raw(&s, &m, &h, &p, b.as_deref(), tls, limit));
        });
        let r = match started {
            Err(e) => Err(format!("Не удалось начать запрос: {e}")),
            Ok(_) => rx.recv_timeout(limit).unwrap_or_else(|_| {
                *self.0.borrow_mut() = session(); // старые соединения могли умереть, берём новые
                Err(format!("Сервер {host} молчит дольше {} с.", limit.as_secs()))
            }),
        };
        log_http(method, host, path, &r, t.elapsed());
        r
    }
}

fn log_http(method: &str, host: &str, path: &str, r: &Result<Resp, String>, elapsed: Duration) {
    let short: String = path.chars().take(60).collect();
    log(&match r {
        Ok(r) => format!("{method} {host}{short} -> {}, {} КБ, {:.1} с", r.status, r.body.len() >> 10, elapsed.as_secs_f32()),
        Err(e) => format!("{method} {host}{short} -> {e} ({:.1} с)", elapsed.as_secs_f32()),
    });
}

fn raw(session: &Handle, method: &str, host: &str, path: &str, body: Option<&str>, tls: bool, limit: Duration) -> Result<Resp, String> {
    let fail = |w: &str| {
        let code = unsafe { windows::Win32::Foundation::GetLastError() }.0;
        match code {
            12002 => "Сервер не ответил вовремя.".into(),
            12007 | 12029 | 12030 => format!("{w}. Проверь интернет или VPN (код {code})."),
            12157 | 12175 => format!("Не удалось защищённое соединение (код {code}). Проверь антивирус, VPN и время на компьютере."),
            _ => format!("{w} (код {code})."),
        }
    };
    unsafe {
        let (name, port) = match host.split_once(':') {
            Some((h, p)) => (h, p.parse().unwrap_or(80)),
            None => (host, if tls { 443 } else { 80 }),
        };
        let con = Handle(WinHttpConnect(session.0, &HSTRING::from(name), port, 0));
        if con.0.is_null() {
            return Err(fail("Нет связи"));
        }
        let req = Handle(WinHttpOpenRequest(con.0, &HSTRING::from(method), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), if tls { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) }));
        if req.0.is_null() {
            return Err(fail("Нет связи"));
        }
        // Для длинных фоновых запросов (сайт на Render, часовой срез GGG) даём больше времени на подключение/TLS,
        // чтобы холодный старт не срывался на 5-секундном connect-таймауте сессии.
        let ms = limit.as_millis().clamp(5000, 60_000) as i32;
        if ms >= 15_000 {
            let _ = WinHttpSetTimeouts(req.0, 5000, 12_000, 8000, ms);
        }
        let accept = if path.starts_with("/gen/image/") { "Accept: image/png" } else if path.ends_with(".exe") { "Accept: */*" } else { "Accept: application/json\r\nContent-Type: application/json" };
        let headers: Vec<u16> = accept.encode_utf16().collect();
        let data = body.unwrap_or("").as_bytes();
        let ptr = (!data.is_empty()).then_some(data.as_ptr() as *const _);
        WinHttpSendRequest(req.0, Some(&headers), ptr, data.len() as u32, data.len() as u32, 0).map_err(|_| fail("Нет связи"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|_| fail("Нет ответа"))?;

        let mut status = 0u32;
        let mut len = 4u32;
        let _ = WinHttpQueryHeaders(req.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut status as *mut _ as *mut _), &mut len, std::ptr::null_mut());
        let mut size = 0u32;
        let _ = WinHttpQueryHeaders(req.0, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), None, &mut size, std::ptr::null_mut());
        let mut buf = vec![0u16; size as usize / 2 + 1];
        let _ = WinHttpQueryHeaders(req.0, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), Some(buf.as_mut_ptr() as *mut _), &mut size, std::ptr::null_mut());
        let text = String::from_utf16_lossy(&buf[..(size as usize / 2).min(buf.len())]);
        let headers = text.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();

        let mut out = Vec::new();
        loop {
            let mut chunk = [0u8; 16384];
            let mut n = 0u32;
            WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut n).map_err(|_| fail("Связь прервалась"))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n as usize]);
            if out.len() > 32 << 20 {
                return Err("Слишком большой ответ".into());
            }
        }
        Ok(Resp { status, headers, body: out })
    }
}

impl Http for WinHttp {
    fn send(&self, method: &str, host: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        self.request(method, host, path, body, true, Duration::from_secs(9))
    }

    fn send_many(&self, reqs: &[(&str, &str, &str, Option<&str>)]) -> Vec<Result<Resp, String>> {
        if reqs.is_empty() {
            return vec![];
        }
        if reqs.len() == 1 {
            let (m, h, p, b) = reqs[0];
            return vec![self.send(m, h, p, b)];
        }
        let limit = Duration::from_secs(9);
        let started_at = Instant::now();
        let deadline = started_at + limit;
        let session_handle = self.0.borrow().clone();
        let (tx, rx) = mpsc::channel::<(usize, Result<Resp, String>, Duration)>();
        let mut results: Vec<Option<Result<Resp, String>>> = (0..reqs.len()).map(|_| None).collect();
        let mut pending = 0usize;
        for (i, &(method, host, path, body)) in reqs.iter().enumerate() {
            let (s, m, h, p, b, tx_i) = (session_handle.clone(), method.to_string(), host.to_string(), path.to_string(), body.map(str::to_string), tx.clone());
            match std::thread::Builder::new().name("request".into()).stack_size(512 << 10).spawn(move || {
                let t = Instant::now();
                let res = raw(&s, &m, &h, &p, b.as_deref(), true, limit);
                let _ = tx_i.send((i, res, t.elapsed()));
            }) {
                Ok(_) => pending += 1,
                Err(e) => {
                    let err = Err(format!("Не удалось начать запрос: {e}"));
                    log_http(method, host, path, &err, Duration::ZERO);
                    results[i] = Some(err);
                }
            }
        }
        drop(tx);
        let mut timed_out = false;
        while pending > 0 {
            let rem = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(rem) {
                Ok((i, res, elapsed)) => {
                    let (m, h, p, _) = reqs[i];
                    log_http(m, h, p, &res, elapsed);
                    results[i] = Some(res);
                    pending -= 1;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    timed_out = true;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if timed_out {
            *self.0.borrow_mut() = session();
        }
        let elapsed_all = started_at.elapsed();
        results
            .into_iter()
            .enumerate()
            .map(|(i, slot)| {
                slot.unwrap_or_else(|| {
                    let (m, h, p, _) = reqs[i];
                    let err = if timed_out {
                        Err(format!("Сервер {h} молчит дольше {} с.", limit.as_secs()))
                    } else {
                        Err("Внутренний сбой сетевого потока.".into())
                    };
                    log_http(m, h, p, &err, elapsed_all);
                    err
                })
            })
            .collect()
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Сначала сайт, если он молчит, то напрямую почасовая биржа GGG.
fn prices(http: &WinHttp, pack: &Pack, site: &str, league: &str, guess: &str) -> Result<Market, String> {
    let mut why = String::from("сайт не задан");
    if !site.is_empty() {
        let q = if league.is_empty() { String::new() } else { format!("?league={}", encode(league)) };
        match http.get(&format!("{}/api/market-prices{q}", site.trim_end_matches('/')), 20) {
            Ok(r) if r.status == 200 => match Market::from_site(&r.body).and_then(|m| crate::league::check(m, league, guess)) {
                Ok(m) => return Ok(m),
                Err(e) => why = e,
            },
            Ok(r) => why = format!("сайт ответил {}", r.status),
            Err(e) => why = e,
        }
    }
    let hour = now() / 3600 * 3600;
    for back in 1..=4 {
        let Some(e) = hour.checked_sub(back * 3600) else { break };
        if let Ok(r) = http.get(&format!("https://web.poecdn.com/api/currency-exchange/poe2/{e}"), 20) {
            if r.status == 200 {
                if let Ok(m) = Market::from_ggg(pack, &r.body, guess, e) {
                    return Ok(m);
                }
            }
        }
    }
    Err(why)
}

fn leagues(body: &[u8]) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    v["leagues"].as_array().map(|a| a.iter().filter_map(|l| l["name"].as_str().map(str::to_string)).collect()).unwrap_or_default()
}

pub fn post(target: isize, r: Reply) {
    unsafe {
        let p = Box::into_raw(Box::new(r));
        if PostMessageW(Some(HWND(target as *mut _)), WM_NET, WPARAM(0), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    }
}

pub fn start(hwnd: HWND, pack: &'static Pack) -> Net {
    let target = hwnd.0 as isize;
    let (price, rx) = mpsc::channel::<PriceJob>();
    let _ = std::thread::Builder::new().name("prices".into()).stack_size(512 << 10).spawn(move || {
        let http = WinHttp::new();
        while let Ok(job) = rx.recv() {
            match job {
                PriceJob::Prices { site, league, guess } => {
                    #[cfg(feature = "demo")]
                    let r = if site.contains("wraeclast") { super::demo::market() } else { prices(&http, pack, &site, &league, &guess) };
                    #[cfg(not(feature = "demo"))]
                    let r = prices(&http, pack, &site, &league, &guess);
                    post(target, Reply::Market(league, r));
                }
                PriceJob::Leagues { site } => {
                    if let Ok(r) = http.get(&format!("{}/api/leagues", site.trim_end_matches('/')), 20) {
                        post(target, Reply::Leagues(leagues(&r.body)))
                    }
                }
                PriceJob::Affixes { site } => {
                    let r = http.get(&format!("{}/api/affixes", site.trim_end_matches('/')), 20);
                    let s = r.ok().filter(|r| r.status == 200).map(|r| Store::load(&String::from_utf8_lossy(&r.body)));
                    post(target, Reply::Affixes(s));
                }
                // не дошло — не беда: сайт узнает эту цену от другого игрока или сам
                PriceJob::Tell { site, letter } => {
                    #[cfg(not(feature = "demo"))]
                    drop(http.tell(&format!("{}/api/uniques", site.trim_end_matches('/')), &letter));
                    #[cfg(feature = "demo")]
                    let _ = (&site, &letter);
                }
                PriceJob::Uniques { site } => {
                    #[cfg(feature = "demo")]
                    let (q, v2_missing) = {
                        let _ = &site;
                        (None, None)
                    };
                    #[cfg(not(feature = "demo"))]
                    let (q, v2_missing) = {
                        let base = site.trim_end_matches('/');
                        let mut fetch_v1 = false;
                        let mut missing: Option<bool> = None;
                        let mut got: Option<crate::uniq::Quotes> = None;
                        match http.get(&format!("{base}/api/uniques/v2"), 20) {
                            Ok(r) if r.status == 200 => {
                                let text = String::from_utf8_lossy(&r.body);
                                if text.starts_with("P2UNIQ2\n") || text == "P2UNIQ2" {
                                    got = Some(crate::uniq::Quotes::load(&text));
                                    missing = Some(false);
                                } else {
                                    fetch_v1 = true;
                                }
                            }
                            Ok(r) if matches!(r.status, 404 | 405 | 501) => {
                                fetch_v1 = true;
                                missing = Some(true);
                            }
                            _ => {}
                        }
                        if fetch_v1 {
                            got = http
                                .get(&format!("{base}/api/uniques"), 20)
                                .ok()
                                .filter(|r| r.status == 200)
                                .map(|r| crate::uniq::Quotes::load(&String::from_utf8_lossy(&r.body)));
                        }
                        (got, missing)
                    };
                    post(target, Reply::Quotes(q, v2_missing));
                }
                PriceJob::Maps { site } => {
                    #[cfg(feature = "demo")]
                    let s = {
                        let _ = &site;
                        None
                    };
                    #[cfg(not(feature = "demo"))]
                    let s = http
                        .get(&format!("{}/api/maps", site.trim_end_matches('/')), 20)
                        .ok()
                        .filter(|r| r.status == 200)
                        .map(|r| crate::maps::Store::load(&String::from_utf8_lossy(&r.body)));
                    post(target, Reply::Maps(s));
                }
                PriceJob::Surfaces { site, league } => {
                    #[cfg(feature = "demo")]
                    {
                        let _ = (&site, &league);
                        post(target, Reply::Surfaces { profiles: None, maps: None, tablets: None });
                    }
                    #[cfg(not(feature = "demo"))]
                    {
                        let base = site.trim_end_matches('/');
                        let q = if league.is_empty() { String::new() } else { format!("?league={}", crate::trade::encode(&league)) };
                        let profiles = http
                            .get(&format!("{base}/api/uniques/profiles{q}"), 15)
                            .ok()
                            .filter(|r| r.status == 200)
                            .map(|r| crate::uniq::Profiles::load(&String::from_utf8_lossy(&r.body)))
                            .filter(|p| !p.league.is_empty());
                        let maps = http
                            .get(&format!("{base}/api/maps/surface{q}"), 15)
                            .ok()
                            .filter(|r| r.status == 200)
                            .map(|r| crate::maps::SurfaceStore::load(&String::from_utf8_lossy(&r.body)))
                            .filter(|m| !m.league.is_empty());
                        let tablets = http
                            .get(&format!("{base}/api/tablets/surface{q}"), 15)
                            .ok()
                            .filter(|r| r.status == 200)
                            .map(|r| crate::tablets::SurfaceStore::load(&String::from_utf8_lossy(&r.body)))
                            .filter(|t| !t.league.is_empty());
                        post(target, Reply::Surfaces { profiles, maps, tablets });
                    }
                }
            }
        }
    });
    let helper = start_helper_sync(hwnd);
    Net { price, trade: start_trade(hwnd), helper }
}

/// Отдельный поток синхронизации помощника с сайтом (`POST /api/uniques/task`, `/report`, `/release`).
/// Никогда не блокирует `prices` (курсы, кэш уников, карты) и `trade2`.
fn start_helper_sync(hwnd: HWND) -> mpsc::Sender<HelperJob> {
    let target = hwnd.0 as isize;
    let (tx, rx) = mpsc::channel::<HelperJob>();
    let _ = std::thread::Builder::new().name("helper_sync".into()).stack_size(512 << 10).spawn(move || {
        let http = WinHttp::new();
        while let Ok(job) = rx.recv() {
            match job {
                HelperJob::Task { gen, site, league, client_id, allow_p5 } => {
                    #[cfg(feature = "demo")]
                    {
                        let _ = (&site, &league, &client_id, allow_p5);
                        post(target, Reply::HelperTask { gen, res: Ok(None), retry_after: 1800 });
                    }
                    #[cfg(not(feature = "demo"))]
                    {
                        let base = site.trim_end_matches('/');
                        let body = serde_json::json!({
                            "league": league,
                            "client_ver": crate::update::VERSION,
                            "client_id": client_id,
                            "proto": crate::helper::PROTO,
                            "allow_p5": allow_p5,
                        })
                        .to_string();
                        let (res, retry_after) = match http.post_json(&format!("{base}/api/uniques/task"), &body, 15) {
                            Ok(r) if r.status == 204 => {
                                let ra = r.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(300).clamp(60, 3600);
                                (Ok(None), ra)
                            }
                            Ok(r) if r.status == 200 => match serde_json::from_slice::<TaskSpec>(&r.body) {
                                Ok(t) => (Ok(Some(t)), 0),
                                Err(e) => (Err(format!("task json: {e}")), 300),
                            },
                            Ok(r) if matches!(r.status, 404 | 405 | 501) => (Ok(None), 1800),
                            Ok(r) => (Err(format!("task status {}", r.status)), 300),
                            Err(e) => (Err(e), 300),
                        };
                        post(target, Reply::HelperTask { gen, res, retry_after });
                    }
                }
                HelperJob::Report { gen, site, lease_id, body } => {
                    #[cfg(feature = "demo")]
                    {
                        let _ = (&site, &body);
                        post(target, Reply::HelperReport { gen, lease_id, res: Err("demo".into()) });
                    }
                    #[cfg(not(feature = "demo"))]
                    {
                        let base = site.trim_end_matches('/');
                        let res = match http.post_json(&format!("{base}/api/uniques/report"), &body, 15) {
                            Ok(r) if r.status == 200 => serde_json::from_slice::<ReportReply>(&r.body).map_err(|e| format!("report json: {e}")),
                            Ok(r) => Err(format!("report status {}", r.status)),
                            Err(e) => Err(e),
                        };
                        post(target, Reply::HelperReport { gen, lease_id, res });
                    }
                }
                HelperJob::Release { site, lease_id, client_id } => {
                    #[cfg(not(feature = "demo"))]
                    {
                        let base = site.trim_end_matches('/');
                        let body = serde_json::json!({"lease_id": lease_id, "client_id": client_id}).to_string();
                        let _ = http.post_json(&format!("{base}/api/uniques/release"), &body, 3);
                    }
                    #[cfg(feature = "demo")]
                    let _ = (&site, &lease_id, &client_id);
                }
                HelperJob::Observe { site, path, body } => {
                    #[cfg(feature = "demo")]
                    {
                        let _ = (&site, path, &body);
                        post(target, Reply::ObserveDone { status: Some(200), retry_after: None });
                    }
                    #[cfg(not(feature = "demo"))]
                    {
                        let base = site.trim_end_matches('/');
                        let (status, retry_after) = match http.post_json(&format!("{base}{path}"), &body, crate::crowd::HTTP_TIMEOUT_SECS) {
                            Ok(r) => {
                                let ra = r.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok());
                                (Some(r.status as u16), ra)
                            }
                            Err(_) => (None, None),
                        };
                        post(target, Reply::ObserveDone { status, retry_after });
                    }
                }
            }
        }
    });
    tx
}

/// Быстрый отказ от активной аренды при закрытии приложения (`WM_DESTROY`), не застревая за очередью `helper_sync`.
pub fn release_detached(site: String, lease_id: String, client_id: String) {
    #[cfg(not(feature = "demo"))]
    {
        let _ = std::thread::Builder::new().name("helper_rel".into()).stack_size(256 << 10).spawn(move || {
            let http = WinHttp::new();
            let base = site.trim_end_matches('/');
            let body = serde_json::json!({"lease_id": lease_id, "client_id": client_id}).to_string();
            let _ = http.post_json(&format!("{base}/api/uniques/release"), &body, 2);
        });
    }
    #[cfg(feature = "demo")]
    let _ = (&site, &lease_id, &client_id);
}

struct HelperHttp(WinHttp);

impl Http for HelperHttp {
    fn send(&self, method: &str, host: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        self.0.send_helper(method, host, path, body)
    }
}

enum PendingHelp {
    Step {
        gen: u64,
        league: String,
        slot: String,
        lease_id: String,
        query: String,
        steps_left: usize,
    },
    Learn {
        gen: u64,
        league: String,
    },
}

/// Поток trade2. Поиск игрока всегда впереди, цены из списка ищутся в промежутках, помощник — в отдельном низкоприоритетном слоте.
pub fn start_trade(hwnd: HWND) -> mpsc::Sender<TradeJob> {
    let target = hwnd.0 as isize;
    let (tx, rx) = mpsc::channel::<TradeJob>();
    let _ = std::thread::Builder::new().name("trade2".into()).stack_size(1 << 20).spawn(move || {
        #[cfg(not(feature = "demo"))]
        let http = WinHttp::new();
        #[cfg(feature = "demo")]
        let http = super::demo::Demo(WinHttp::new());
        // Отдельная сессия WinHTTP с таймаутом 5 с для помощника: таймаут помощника никогда не рвёт TLS-пул игрока.
        let helper_http = HelperHttp(WinHttp::new());
        let mut desk = Desk::default();
        let (mut land, mut names) = (String::new(), std::collections::VecDeque::<String>::new());
        let mut help: Option<PendingHelp> = None;
        let mut probes: Vec<(u64, usize)> = Vec::new();
        let mut queued_work: Option<TradeJob> = None;
        loop {
            let first = if queued_work.is_some() {
                None
            } else if !names.is_empty() {
                // короткое ожидание: игрок может навести курсор на вещь, его поиск важнее
                match rx.recv_timeout(desk.next(Instant::now()).clamp(Duration::from_millis(10), Duration::from_millis(400))) {
                    Ok(j) => Some(j),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(_) => return,
                }
            } else if help.is_some() {
                match rx.try_recv() {
                    Ok(j) => Some(j),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            } else {
                match rx.recv() {
                    Ok(j) => Some(j),
                    Err(_) => return,
                }
            };
            // из накопившихся поисков нужен только последний; любой пользовательский запрос немедленно отменяет `help`
            let mut work = queued_work.take();
            let take = |j: TradeJob,
                        desk: &mut Desk,
                        land: &mut String,
                        names: &mut std::collections::VecDeque<String>,
                        work: &mut Option<TradeJob>,
                        help: &mut Option<PendingHelp>,
                        probes: &mut Vec<(u64, usize)>| match j {
                TradeJob::Names { league, names: n } => {
                    if !n.is_empty() {
                        *help = None;
                    }
                    *land = league;
                    *names = n.into();
                }
                TradeJob::ResetLimit => {
                    *help = None;
                    desk.reset_limit();
                    #[cfg(not(feature = "demo"))]
                    http.reset();
                    #[cfg(feature = "demo")]
                    http.0.reset();
                    log("таймер блокировки trade2 сброшен вручную");
                }
                TradeJob::HelpProbe { gen, steps_left } => {
                    probes.push((gen, steps_left));
                }
                TradeJob::HelpLearn { gen, league } => {
                    if work.is_none() && names.is_empty() {
                        *help = Some(PendingHelp::Learn { gen, league });
                    } else {
                        post(target, Reply::HelperLearnDone { gen, res: Err(None) });
                    }
                }
                TradeJob::HelpStep { gen, league, slot, lease_id, query, steps_left } => {
                    if work.is_none() && names.is_empty() {
                        *help = Some(PendingHelp::Step { gen, league, slot, lease_id, query, steps_left });
                    } else {
                        post(target, Reply::HelperStepDone { gen, res: Err(None) });
                    }
                }
                TradeJob::CancelHelp => {
                    *help = None;
                }
                j => {
                    *help = None;
                    *work = Some(j);
                }
            };
            for j in first.into_iter().chain(rx.try_iter()) {
                take(j, &mut desk, &mut land, &mut names, &mut work, &mut help, &mut probes);
            }
            for (gen, steps_left) in probes.drain(..) {
                let now = Instant::now();
                let learned = desk.client.helper_learned();
                let ip_usage = desk.client.helper_long_usage(now);
                let ready = !desk.held() && names.is_empty() && work.is_none() && desk.client.helper_ready_find(steps_left, now);
                post(target, Reply::HelperReady { gen, learned, ready, ip_usage });
            }
            // Короткую паузу быстрого окна (5 за 10 с) пережидаем без блокировки очереди:
            // если игрок перешёл к следующей карте/предмету, прошлую сразу отменяем и не тратим запрос.
            let mut sent_wait_gen = None;
            while let Some(TradeJob::Search { gen, ref league, ref plan, ref item, ref shop, until, how }) = work {
                let now = Instant::now();
                if desk.has_cached(league, plan, item, shop, how) || (how == How::Auto && !desk.can_auto(plan, item, now)) {
                    break;
                }
                let Some(wait) = desk.pace(now) else { break };
                if now + wait >= until {
                    break;
                }
                if sent_wait_gen != Some(gen) {
                    sent_wait_gen = Some(gen);
                    post(target, Reply::Waiting(gen, wait));
                }
                match rx.recv_timeout(wait) {
                    Ok(j) => {
                        for j in std::iter::once(j).chain(rx.try_iter()) {
                            take(j, &mut desk, &mut land, &mut names, &mut work, &mut help, &mut probes);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            match work {
                Some(TradeJob::Search { gen, league, plan, item, shop, until, how }) => {
                    if sent_wait_gen == Some(gen) {
                        post(target, Reply::Searching(gen));
                    }
                    desk.client.until = Some(until);
                    let r = desk.search(&http, &league, &plan, &item, &shop, how);
                    desk.client.until = None;
                    log(&match &r {
                        Ok(f) if desk.cached => format!("поиск {gen}: взят из памяти, лотов {}", f.list.len()),
                        Ok(f) => format!("поиск {gen}: найдено {}, загружено {}, мягкость {}", f.total, f.list.len(), f.relaxed),
                        Err(Trouble::Limit(t)) => format!("поиск {gen}: лимит trade2, ещё {} с, дальше жду кнопку", t.saturating_duration_since(Instant::now()).as_secs()),
                        Err(Trouble::Ask) => format!("поиск {gen}: поисков подряд много, жду кнопку"),
                        Err(Trouble::Other(e)) => format!("поиск {gen}: {e}"),
                    });
                    if !desk.cached && desk.client.status != 0 {
                        log(&format!("лимит поиска: {}", desk.client.state));
                    }
                    if let Some(w) = desk.client.fetch_warn.take() {
                        log(&format!("лимит лотов: {w}"));
                    }
                    post(target, Reply::Search(gen, r));
                }
                Some(TradeJob::More { gen, found }) => {
                    let r = desk.more(&http, found);
                    if let Some(w) = desk.client.fetch_warn.take() {
                        log(&format!("лимит лотов: {w}"));
                    }
                    post(target, Reply::Search(gen, r));
                }
                _ if !names.is_empty() => {
                    let wait = desk.next(Instant::now());
                    // короткую паузу пережидаем молча, о долгой говорим игроку
                    let r = if wait > Duration::from_secs(20) {
                        Err(Trouble::Limit(Instant::now() + wait))
                    } else if !wait.is_zero() {
                        continue;
                    } else {
                        desk.named(&http, &land, &names[0])
                    };
                    if let Some(w) = desk.client.fetch_warn.take() {
                        log(&format!("лимит лотов: {w}"));
                    }
                    log(&match &r {
                        Ok(f) => format!("цена по кнопке, {}: найдено {}, загружено {}", names[0], f.total, f.list.len()),
                        Err(Trouble::Limit(t)) => format!("цены по кнопке: лимит trade2, ещё {} с", t.saturating_duration_since(Instant::now()).as_secs()),
                        Err(e) => format!("цена по кнопке, {}: {e:?}", names[0]),
                    });
                    let name = names.pop_front().unwrap_or_default();
                    if r.is_err() {
                        names.clear(); // дальше только по новому нажатию
                    }
                    post(target, Reply::Named(land.clone(), name, r));
                }
                _ if help.is_some() => {
                    let item = help.take().unwrap();
                    match item {
                        PendingHelp::Learn { gen, league } => {
                            if desk.held() {
                                post(target, Reply::HelperLearnDone { gen, res: Err(Some(HelperErr::NotReady)) });
                                continue;
                            }
                            if desk.client.helper_learned() {
                                let ip_usage = desk.client.helper_long_usage(Instant::now());
                                post(target, Reply::HelperLearnDone { gen, res: Ok((true, ip_usage)) });
                                continue;
                            }
                            let q = crate::helper::build_limit_probe_query();
                            let found = match desk.client.helper_learn_search(&helper_http, &league, &q) {
                                Ok(b) => b,
                                Err(e) => {
                                    post(target, Reply::HelperLearnDone { gen, res: Err(Some(e)) });
                                    continue;
                                }
                            };
                            let mut canceled = false;
                            for j in rx.try_iter() {
                                if matches!(j, TradeJob::CancelHelp | TradeJob::ResetLimit) {
                                    canceled = true;
                                }
                                take(j, &mut desk, &mut land, &mut names, &mut queued_work, &mut help, &mut probes);
                                if queued_work.is_some() || !names.is_empty() {
                                    canceled = true;
                                }
                            }
                            if canceled {
                                post(target, Reply::HelperLearnDone { gen, res: Err(None) });
                                continue;
                            }
                            if desk.client.helper_fetch_learned() {
                                // Заголовки fetch уже известны, лишний запрос не нужен.
                            } else if let Some(first_id) = found.result.first() {
                                if let Err(e) = desk.client.helper_learn_fetch(&helper_http, first_id, &found.id) {
                                    post(target, Reply::HelperLearnDone { gen, res: Err(Some(e)) });
                                    continue;
                                }
                            }
                            let learned = desk.client.helper_learned();
                            let ip_usage = desk.client.helper_long_usage(Instant::now());
                            log(&format!("помощник: тест лимитов -> learned={learned}, ip={ip_usage:?}"));
                            post(target, Reply::HelperLearnDone { gen, res: Ok((learned, ip_usage)) });
                        }
                        PendingHelp::Step { gen, league, slot, lease_id, query, steps_left } => {
                            if desk.held() {
                                post(target, Reply::HelperStepDone { gen, res: Err(Some(HelperErr::NotReady)) });
                                continue;
                            }
                            // Фаза 1: HelpFind (<= 5 с, без ретраев)
                            let found = match desk.client.helper_find(&helper_http, &league, &query, steps_left) {
                                Ok(b) => b,
                                Err(e) => {
                                    post(target, Reply::HelperStepDone { gen, res: Err(Some(e)) });
                                    continue;
                                }
                            };
                            // Проверяем входящие после HelpFind: при любом действии игрока или CancelHelp мгновенно прерываем до /fetch
                            let mut canceled = false;
                            for j in rx.try_iter() {
                                if matches!(j, TradeJob::CancelHelp | TradeJob::ResetLimit) {
                                    canceled = true;
                                }
                                take(j, &mut desk, &mut land, &mut names, &mut queued_work, &mut help, &mut probes);
                                if queued_work.is_some() || !names.is_empty() {
                                    canceled = true;
                                }
                            }
                            if canceled {
                                post(target, Reply::HelperStepDone { gen, res: Err(None) });
                                continue;
                            }
                            let total = found.total.max(found.result.len() as u64);
                            let ids: Vec<String> = found.result.into_iter().take(20).collect();
                            let mut raw_items = Vec::new();
                            if !ids.is_empty() {
                                let need_fetches = if ids.len() > 10 { 2 } else { 1 };
                                let chunk1 = &ids[..ids.len().min(10)];
                                match desk.client.helper_fetch(&helper_http, chunk1, &found.id, false, need_fetches) {
                                    Ok(v) => raw_items.extend(v),
                                    Err(e) => {
                                        post(target, Reply::HelperStepDone { gen, res: Err(Some(e)) });
                                        continue;
                                    }
                                }
                                if ids.len() > 10 {
                                    let mut stop2 = false;
                                    for j in rx.try_iter() {
                                        if matches!(j, TradeJob::CancelHelp | TradeJob::ResetLimit) {
                                            stop2 = true;
                                        }
                                        take(j, &mut desk, &mut land, &mut names, &mut queued_work, &mut help, &mut probes);
                                        if queued_work.is_some() || !names.is_empty() {
                                            stop2 = true;
                                        }
                                    }
                                    if stop2 {
                                        post(target, Reply::HelperStepDone { gen, res: Err(None) });
                                        continue;
                                    }
                                    match desk.client.helper_fetch(&helper_http, &ids[10..], &found.id, true, 1) {
                                        Ok(v) => raw_items.extend(v),
                                        Err(e) => {
                                            post(target, Reply::HelperStepDone { gen, res: Err(Some(e)) });
                                            continue;
                                        }
                                    }
                                }
                            }
                            let fetched = raw_items.len().min(20);
                            let lots = crate::helper::extract_lots(&raw_items, &lease_id);
                            post(target, Reply::HelperStepDone { gen, res: Ok(StepReport { slot, total, fetched, lots }) });
                        }
                    }
                }
                _ => {}
            }
        }
    });
    tx
}
