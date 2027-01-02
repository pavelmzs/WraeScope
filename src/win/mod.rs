//! Окно, трей и вся связка: клавиша -> копирование -> разбор -> поиск -> панель.

mod art;
mod coin;
mod config;
mod crash;
#[cfg(feature = "demo")]
mod demo;
// Original exped_worker, exped_hook and exped_cap remain archived outside the module tree.
mod exped_ui;
#[path = "exped_manual.rs"]
mod exped_worker;
mod hotkeys;
mod input;
mod marks;
mod net;
#[cfg(all(feature = "wraemap", not(test)))]
pub(crate) use net::log as log_wraemap;
mod ocr;
mod paint;
mod tray_menu;
mod ui;
mod upgrade;

use crate::eval;
use crate::field::{Edit, Key};
use crate::helper::{self, HelperState, ReportReply, StepReport, TaskSpec};
use crate::league::{self, Arrived};
use crate::pack::Pack;
use crate::parse;
use crate::price::Market;
use crate::stay::{self, Area, Place};
use crate::trade::{web_link, HelperErr, How, Trouble};
use crate::{maps, tags, uniq};
use config::Config;
use crate::meta::{Store, ALL};
use net::{log, HelperJob, PriceJob, Reply, TradeJob, WM_NET};
use std::time::{Duration, Instant};
use tray_menu::{CloseReason, MenuAct, MenuEvent, MenuSnap, MenuView, WM_MENU_EVENT};
use ui::{Act, Fresh, Hunt, More, Panel, State, LISTED, MARGIN};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 2;
const WM_FOREGROUND: u32 = WM_APP + 3;
/// Открыть меню из окна: 0 — шестерёнка, 1 — лиги, 2 и дальше — списки над таблицей.
const WM_MENU: u32 = WM_APP + 4;
const HOT_CHECK: i32 = 1;
const HOT_ESC: i32 = 2;
const HOT_EXPED: i32 = 3;
const HOT_RELIC: i32 = 4;
const HOT_EDIT: i32 = 100;
const PLAIN: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(0);
/// Клавиши ввода числа: верхний ряд, цифровой блок, точка, запятая, минус, правка, выделение и буфер.
const EDIT_KEYS: [(u16, HOT_KEY_MODIFIERS, Key); 41] = [
    (0x30, PLAIN, Key::Char('0')), (0x31, PLAIN, Key::Char('1')), (0x32, PLAIN, Key::Char('2')), (0x33, PLAIN, Key::Char('3')), (0x34, PLAIN, Key::Char('4')), (0x35, PLAIN, Key::Char('5')), (0x36, PLAIN, Key::Char('6')), (0x37, PLAIN, Key::Char('7')), (0x38, PLAIN, Key::Char('8')), (0x39, PLAIN, Key::Char('9')),
    (0x60, PLAIN, Key::Char('0')), (0x61, PLAIN, Key::Char('1')), (0x62, PLAIN, Key::Char('2')), (0x63, PLAIN, Key::Char('3')), (0x64, PLAIN, Key::Char('4')), (0x65, PLAIN, Key::Char('5')), (0x66, PLAIN, Key::Char('6')), (0x67, PLAIN, Key::Char('7')), (0x68, PLAIN, Key::Char('8')), (0x69, PLAIN, Key::Char('9')),
    (0xBE, PLAIN, Key::Char('.')), (0xBC, PLAIN, Key::Char('.')), (0x6E, PLAIN, Key::Char('.')), (0xBD, PLAIN, Key::Char('-')), (0x6D, PLAIN, Key::Char('-')),
    (0x08, PLAIN, Key::Back), (0x2E, PLAIN, Key::Delete), (0x25, PLAIN, Key::Left), (0x27, PLAIN, Key::Right), (0x24, PLAIN, Key::Home), (0x23, PLAIN, Key::End), (0x0D, PLAIN, Key::Enter),
    (0x08, MOD_SHIFT, Key::Back), (0x25, MOD_SHIFT, Key::Left), (0x27, MOD_SHIFT, Key::Right), (0x24, MOD_SHIFT, Key::Home), (0x23, MOD_SHIFT, Key::End),
    (0x41, MOD_CONTROL, Key::All), (0x43, MOD_CONTROL, Key::Copy), (0x58, MOD_CONTROL, Key::Cut), (0x56, MOD_CONTROL, Key::Paste),
];
/// Класс главного окна.
const CLASS: PCWSTR = w!("WraeScopePanel");
const T_WATCH: usize = 1;
const T_FADE: usize = 2;
const T_GAME: usize = 3;
const T_BUSY: usize = 4;
/// Панель давно закрыта: пора отдать память.
const T_REST: usize = 6;
/// Отсчёт лимита на кнопке поиска.
const T_LIMIT: usize = 7;
/// Пора узнать, не вышла ли новая версия программы.
const T_UPDATE: usize = 8;
/// Планировщик фонового помощника обновления базы уников.
const T_HELPER: usize = 9;
/// Сколько холст ждёт следующего предмета. С готовыми буквами окно появляется заметно быстрее.
const REST_MS: u32 = 60_000;
/// Дольше этого поиск не длится: показываем ошибку, а не вечное ожидание.
const PATIENCE: u64 = 30;
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

struct App {
    /// Поле, по которому сейчас тянут мышью: выделяют число.
    drag: Option<Act>,
    /// Последний щелчок по полю: второй подряд выделяет всё.
    clicked: Option<(Instant, Act)>,
    hwnd: HWND,
    pack: &'static Pack,
    cfg: Config,
    panel: Panel,
    canvas: Option<paint::Canvas>,
    market: Market,
    /// Какую лигу сайт в последний раз назвал текущей.
    site_league: String,
    asked_prices: u64,
    leagues: Vec<String>,
    net: net::Net,
    /// Канал постоянного фонового потока копирования (явно закрывается в `WM_DESTROY`).
    copy_tx: Option<std::sync::mpsc::Sender<input::CopyJob>>,
    copy_seq: u32,
    /// Активный фоновый захват предмета: защита от повторных `Alt+E` и от открытия `HOT_EDIT`.
    copying: Option<(u32, Instant)>,
    store: Store,
    /// Когда просили у сайта файл важности и ждём ли его сейчас.
    asked_affixes: u64,
    affixes_due: bool,
    /// Цены уникальных вещей, то же про их файл на сайте.
    quotes: uniq::Quotes,
    asked_quotes: u64,
    quotes_due: bool,
    quotes_v2_missing: bool,
    /// Срез рынка путевых камней (карт) с сайта `/api/maps`.
    maps: maps::Store,
    /// Крауд-поверхности: профили уников (`P2UPROF1`), сетка карт (`P2MSURF1`), плитки (`P2TSURF1`).
    profiles: uniq::Profiles,
    maps_surface: maps::SurfaceStore,
    tablets_surface: crate::tablets::SurfaceStore,
    asked_maps: u64,
    maps_due: bool,
    maps_fast_tries: u8,
    /// Что уже рассказали сайту: второй раз то же самое не шлём.
    told: std::collections::HashSet<String>,
    /// Награды ритуала на экране.
    seen_items: Vec<crate::icons::Seen>,
    /// Ожидаемое визуальное автоопределение неопознанного уника (пока фоновый поток `unid` работает).
    pending_unid: Option<PendingUnid>,
    /// Вещи, которым кнопка «Найти цены» ещё ищет цену.
    hunted: Vec<String>,
    picks: eval::Picks,
    memory: eval::ChoiceMemory,
    baseline: Option<eval::Baseline>,
    game: HWND,
    /// Следующий поиск — по кнопке «Обновить», недавний ответ не подходит.
    how: How,
    /// Впереди игра (или окно самой программы, открытое поверх неё).
    front: bool,
    /// Какое окно было впереди при последней проверке.
    seen: HWND,
    /// Игрок ушёл из игры, и окно без булавки стоит сразу над игрой, а не поверх всех окон.
    behind: bool,
    busy: u64,
    /// Старт фактического сетевого поиска (без ожидания `Desk::pace`), для порога «отвечает медленно».
    net_busy: u64,
    pos: (i32, i32),
    size: (i32, i32),
    /// Верх рабочей области и предел высоты окна в пикселях.
    limit: i32,
    dpi: f32,
    alpha: i32,
    visible: bool,
    hot: bool,
    esc: bool,
    press: bool,
    tracking: bool,
    /// Окно сейчас тащат за заголовок.
    /// За какое место окна его тащат (от левого верхнего угла) и откуда взяли.
    moving: Option<(POINT, (i32, i32))>,
    /// Где окну стоять, относительно игры `frame`; `kept` — куда его перетащил игрок, помнится и после перезапуска.
    place: Place,
    kept: Option<Place>,
    frame: Area,
    /// О занятой клавише предупреждаем один раз.
    warned: bool,
    /// Панель вызвана из игры: значит, вместе с игрой её и прятать.
    from_game: bool,
    /// Цены прямо на наградах и то, по чему их пересчитать.
    marks: marks::Marks,
    click_prices: Option<(crate::exped::click::Stamp, Instant)>,
    price_gate: std::sync::Arc<std::sync::Mutex<exped_worker::Gate>>,
    spot: Spot,
    /// Активный канал текущего запущенного файла (Stable или Beta).
    channel: crate::settings::Channel,
    /// Найденная новая версия программы.
    release: Option<crate::update::Release>,
    /// Идёт фоновая проверка обновлений на GitHub (защита от повторного клика).
    checking_update: bool,
    /// Собственное тёмное меню трея и кнопки настроек оверлея.
    tray_menu: tray_menu::TrayMenu,
    /// Запущенная новая версия: ждёт, пока закроется эта.
    next: Option<crate::update::Started>,
    /// Персистентное состояние и квота фонового помощника (`helper_state.json`).
    helper_state: HelperState,
    /// Поколение текущей операции помощника: устаревшие ответы игнорируются (с освобождением аренды).
    helper_gen: u64,
    helper_phase: HelpPhase,
    helper_next_at: Instant,
    /// Поток `trade2` уже получил реальные заголовки лимитов GGG.
    helper_learned: bool,
    /// Последнее известное заполнение `(used, max)` 6-часового окна `trade2` для адаптивной квоты и статуса в трее.
    helper_ip_usage: Option<(usize, usize)>,
    /// Момент последнего действия игрока (для окна тишины 90 с).
    last_user_activity: Instant,
    /// Был ли в этой сессии хотя бы один ручной поиск (`Alt+E` и т.п.): до него помощник работает в 2× медленнее.
    helper_user_seen: bool,
    /// Исходящая очередь анонимных пассивных наблюдений `observe` (очищается при `share = false`).
    observe: crate::crowd::ObserveQueue,
    /// Фоновый актор и оверлей режима «Большая экспедиция».
    exped_worker: Option<exped_worker::ExpedWorker>,
    exped_ui: exped_ui::ExpedOverlay,
    relic_keys: bool,
    exped_hot: bool,
    exped_warned: bool,
}

enum HelpPhase {
    Idle,
    Learning,
    Probing,
    FetchingTask,
    RunningStep {
        task: TaskSpec,
        lease_until: Instant,
        pending: Vec<helper::StepSpec>,
        current_step: Option<helper::StepSpec>,
        step_infos: Vec<helper::HelperStepInfo>,
        done: Vec<StepReport>,
        mid_phase: bool,
        in_flight: bool,
        next_step_at: Instant,
    },
    Reporting {
        task: TaskSpec,
        lease_until: Instant,
        step_infos: Vec<helper::HelperStepInfo>,
        mid_phase: bool,
    },
}

/// К чему привязаны плашки с ценами, в пикселях экрана.
enum Spot {
    None,
    /// Верхний левый угол сетки, сторона клетки, число строк и неузнанные клетки.
    Ritual((f32, f32, f32), usize, Vec<(usize, usize)>),
    /// Место книги (x, y, ширина) и строки последнего снимка.
    Book((f32, f32, f32), Vec<crate::scan::Found>),
}

/// Состояние асинхронного распознавания иконки неопознанного уника, пока панель ещё не мутирована.
struct PendingUnid {
    gen: u32,
    raw: parse::Item,
    candidates: Vec<crate::unid::Candidate>,
    at: POINT,
    cell_px: f32,
}

/// Место окна, которое выбрал игрок.
fn place_file() -> std::path::PathBuf {
    config::dir().join("window.txt")
}

fn area_of(r: RECT) -> Area {
    (r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// Экран, на котором лежит прямоугольник, а если он за краем, то ближайший.
fn screen_of((x, y, w, h): Area) -> Area {
    unsafe {
        let mon = MonitorFromRect(&RECT { left: x, top: y, right: x + w, bottom: y + h }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        area_of(mi.rcMonitor)
    }
}

/// Отдать Windows память, которая сейчас не нужна (только в простое, когда игра не активна).
fn trim_memory() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn title(h: HWND) -> String {
    let mut b = [0u16; 128];
    let n = unsafe { GetWindowTextW(h, &mut b) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

fn is_game(h: HWND) -> bool {
    title(h) == "Path of Exile 2"
}

impl App {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    fn refresh_channel_state(&mut self) {
        self.panel.channel = self.channel;
        self.panel.other_ready = std::env::current_exe().ok().is_some_and(|e| crate::update::has_channel_exe(&e, self.channel.other()));
    }

    // ------------------------------------------------------------------ цены
    fn refresh_prices(&mut self, force: bool) {
        let now = net::now();
        // биржа обновляется раз в час с задержкой; после запасного среза GGG пробуем дотянуть полные курсы с сайта через 10 мин
        let stale = now.saturating_sub(self.market.epoch) > 9000 || self.market.fallback;
        if force || (stale && now.saturating_sub(self.asked_prices) > 600) {
            self.asked_prices = now;
            let _ = self.net.price.send(PriceJob::Prices { site: self.cfg.site.clone(), league: self.cfg.league.clone(), guess: self.league() });
        }
    }

    fn league(&self) -> String {
        league::current(&self.cfg.league, &self.site_league).into()
    }

    /// Лига могла смениться: курсы прежней выбросить, предмет на экране искать заново.
    fn switched(&mut self) {
        let league = self.league();
        league::drop_foreign(&self.cfg.league, &self.site_league, &mut self.market);
        self.refresh_book_reader();
        self.reprice_list();
        if self.panel.league == league {
            return;
        }
        log(&format!("лига: {league}"));
        self.panel.league = league;
        self.maps_fast_tries = 0;
        self.asked_maps = 0;
        self.stop_hunt();
        self.helper_cancel(true);
        self.sync_tray_menu();
        if self.panel.scan.is_some() || self.panel.waters.is_some() {
            self.redraw();
        }
        if self.panel.picking() {
            self.panel.gen += 1;
            self.panel.old = None;
            self.panel.state = State::Idle;
            self.panel.item = None;
            self.panel.plan = None;
            if let Some(u) = &mut self.panel.unid {
                u.chosen = None;
                u.origin = crate::unid::Origin::Pending;
            }
            self.ask_quotes();
            self.redraw();
            return;
        }
        if !self.visible || self.panel.item.is_none() {
            return;
        }
        // лоты прежней лиги убрать с экрана, её ответы больше не ждать
        let was_approx = matches!(self.panel.state, State::Approx(_));
        self.panel.gen += 1;
        self.panel.old = None;
        self.panel.state = State::Idle;
        // фильтры, которые игрок настроил сам (вкл. смену пресета/валюты), не трогаем
        if !self.panel.plan.as_ref().is_some_and(|p| p.chosen) && self.panel.edit.is_none() && !self.panel.dirty {
            self.replan();
        } else {
            self.panel.memory = None;
        }
        self.reprice(was_approx);
    }

    /// Цена предмета на экране: с биржи, если биржевой товар; по кэшу карт, если карта без правок; иначе поиском.
    fn reprice(&mut self, was_approx: bool) {
        if self.exchange() {
            return;
        }
        let custom_filters = self.panel.plan.as_ref().is_some_and(|p| p.chosen) || self.panel.edit.is_some() || self.panel.dirty;
        if !custom_filters && self.approx_item() {
            return;
        }
        if was_approx || (custom_filters && self.panel.item.as_ref().is_some_and(|i| i.category == "Map" || i.rarity == crate::parse::Rarity::Unique)) {
            // Ручные фильтры сохранены, живой поиск не запускаем без клика игрока
            self.panel.dirty = true;
            return;
        }
        if self.market.len() == 0 && self.panel.item.as_ref().is_some_and(eval::on_exchange) {
            self.panel.state = State::Fail("Загружаю курсы этой лиги…".into());
        } else {
            self.search();
        }
    }

    // ------------------------------------------------------------------ проверка предмета
    fn check(&mut self, from_clipboard: bool) {
        if let Ok(mut g) = self.price_gate.lock() { g.invalidate(); }
        self.helper_user_activity();
        // пока правят число, Ctrl+C наш, и копия предмета до игры не дойдёт
        let had_edit = self.panel.edit.is_some();
        self.commit(false);
        if had_edit {
            self.redraw();
        }
        if from_clipboard {
            let text = input::clipboard(self.hwnd).ok_or_else(|| "Буфер обмена пуст".to_string());
            #[cfg(feature = "demo")]
            let text = std::env::var("DEMO_ITEM").ok().and_then(|f| std::fs::read_to_string(f).ok()).ok_or(String::from("нет файла")).or(text);
            return self.finish_check(text, None, true);
        }
        self.pending_unid = None;
        if self.copying.is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(1500)) {
            return;
        }
        let mut at = POINT::default();
        let _ = unsafe { GetCursorPos(&mut at) };
        let fg = unsafe { GetForegroundWindow() };
        if fg != self.seen {
            self.foreground();
        }
        let from_game = is_game(fg);
        let book = self.over_book();
        // In collection mode the book uses one screen read. Do not send Ctrl+Alt+C first.
        if book && from_game && self.relic_keys {
            self.sync_exped_game_rect();
            return self.list(true, at, "В этой области не видно книги экспедиции.".into());
        }
        let trigger = input::parse_hotkey(&self.cfg.hotkey)
            .map(|(m, vk)| input::Trigger { vk, shift: m.contains(MOD_SHIFT) })
            .unwrap_or_default();
        self.copy_seq = self.copy_seq.wrapping_add(1);
        let job = input::CopyJob { seq: self.copy_seq, trigger, book, at, from_game };
        let sent = match &self.copy_tx {
            Some(tx) => tx.send(job),
            None => Err(std::sync::mpsc::SendError(job)),
        };
        if let Err(e) = sent {
            log("поток копирования не отвечает, запускаю новый");
            let tx = input::start_copy(self.hwnd);
            if tx.send(e.0).is_err() {
                self.copying = None;
                self.copy_tx = Some(tx);
                return;
            }
            self.copy_tx = Some(tx);
        }
        self.copying = Some((self.copy_seq, Instant::now()));
    }

    fn reset_panel(&mut self) {
        self.reset_for_list();
    }

    /// Единый сброс состояния перед показом нового предмета или списка (ритуал, торговец, книга, воды).
    fn reset_for_list(&mut self) {
        self.commit(false);
        self.pending_unid = None;
        self.baseline = None;
        self.drag = None;
        self.clicked = None;
        self.moving = None;
        self.forget_ritual();
        let p = &mut self.panel;
        p.item = None;
        p.plan = None;
        p.unid = None;
        p.scan = None;
        p.old = None;
        p.open = None;
        p.dirty = false;
        p.custom = false;
        p.asked.clear();
        p.again = None;
        p.show_hidden = false;
        p.shop = eval::Shop::default(); // личный обмен включают на один предмет, на следующий он не переходит
        p.scroll = 0.0;
        p.max_scroll = 0.0;
        p.note.clear();
        p.memory = None;
        p.message = None;
        p.state = State::Idle;
        p.pace_until = None;
        p.waited = 0;
        p.net_waited = 0;
        p.more = More::Ready;
        p.show_channels = false;
        if matches!(p.switching, ui::Switch::Failed(..)) {
            p.switching = ui::Switch::Idle;
        }
        coin::retry();
        art::retry();
    }

    fn finish_check(&mut self, text: Result<String, String>, at: Option<POINT>, from_clipboard: bool) {
        self.pending_unid = None;
        let fg = unsafe { GetForegroundWindow() };
        if fg != self.seen {
            self.foreground();
        }
        let game_fg = is_game(fg);
        self.from_game = !from_clipboard && game_fg;
        self.front |= self.from_game;
        let item = text.and_then(|t| parse::parse(self.pack, &t));
        // программа ждала кнопку (или показала примерную цену), а игрок снова нажал клавишу на той же вещи: это и есть его «Искать»
        if let (true, State::Ask | State::Approx(_), Ok(new)) = (self.visible, &self.panel.state, &item) {
            let same_plain = self.panel.unid.is_none()
                && self.panel.item.as_ref().is_some_and(|old| format!("{new:?}") == format!("{old:?}"));
            let same_unid = self.panel.unid.as_ref().is_some_and(|u| {
                if u.picking || format!("{new:?}") != format!("{:?}", u.raw) {
                    return false;
                }
                if from_clipboard {
                    return true;
                }
                match (at, u.at) {
                    (Some(cur), Some((ux, uy))) => {
                        let thr = (0.45 * u.cell_px).clamp(16.0, 40.0) as i32;
                        (cur.x - ux).abs() <= thr && (cur.y - uy).abs() <= thr
                    }
                    _ => false,
                }
            });
            if same_plain || same_unid {
                log("повторное нажатие вместо кнопки");
                self.press();
                return self.redraw();
            }
        }

        // Неопознанный уникальный предмет: проверяем кандидатов по базе до сброса панели.
        if let Ok(ref it) = item {
            if it.rarity == parse::Rarity::Unique && it.unidentified && it.unique_en.is_none() {
                let cands = crate::unid::candidates(self.pack, it);
                let a = self.area().0;
                let (gw, gh) = ((a.right - a.left).max(1) as usize, (a.bottom - a.top).max(1) as usize);
                let cell_px = crate::unid::cell_size_1x(gw, gh);
                if cands.len() == 1 {
                    let applied = crate::unid::apply(self.pack, it, &cands[0]);
                    log(&format!("неопознанный уник (1-в-1): {} / {}", applied.name, applied.base_en));
                    self.panel.gen += 1;
                    self.reset_panel();
                    self.panel.unid = Some(crate::unid::Picker::new(
                        it.clone(),
                        at.map(|p| (p.x, p.y)),
                        cell_px,
                        cands,
                        Some(0),
                        None,
                        crate::unid::Origin::Single,
                        false,
                        false,
                    ));
                    self.panel.item = Some(applied);
                    self.panel.plan = None;
                    self.refresh_prices(false);
                    self.ask_quotes();
                    self.ask_maps();
                    self.panel.league = self.league();
                    self.replan();
                    if self.memory_applied() || !self.approx_item() {
                        self.search();
                    }
                    self.show();
                    return;
                } else if cands.len() >= 2 {
                    let in_game_rect = at.is_some_and(|p| p.x >= a.left && p.x < a.right && p.y >= a.top && p.y < a.bottom);
                    if self.from_game && game_fg && in_game_rect {
                        let at = at.unwrap();
                        let (mw, mh) = crate::unid::roi_cells(&it.category);
                        let rx = ((mw as f32 + 0.7) * cell_px).ceil() as i32;
                        let ry = ((mh as f32 + 0.7) * cell_px).ceil() as i32;
                        let roi = RECT {
                            left: (at.x - rx).max(a.left),
                            top: (at.y - ry).max(a.top),
                            right: (at.x + rx).min(a.right),
                            bottom: (at.y + ry).min(a.bottom),
                        };
                        let had_marks = !self.marks.is_empty();
                        let need_settle = had_marks || (self.visible && stay::overlap((self.pos.0, self.pos.1, self.size.0, self.size.1), area_of(roi)));
                        let cur_in_roi = ((at.x - roi.left) as f32, (at.y - roi.top) as f32);
                        let sw_cursor = ocr::software_cursor();
                        self.panel.gen += 1;
                        let gen = self.panel.gen;
                        self.pending_unid = Some(PendingUnid { gen, raw: it.clone(), candidates: cands.clone(), at, cell_px });
                        if need_settle {
                            if self.visible {
                                unsafe {
                                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                                    let _ = KillTimer(Some(self.hwnd), T_FADE);
                                    let _ = KillTimer(Some(self.hwnd), T_WATCH);
                                }
                                self.visible = false;
                                self.free_esc();
                            }
                            self.unmark();
                            marks::settle();
                            match ocr::capture_roi(roi) {
                                Some(shot) => {
                                    ocr::start_unid(self.hwnd, gen, ocr::Source::Ready(shot), cur_in_roi, gw, gh, cands, it.sockets, sw_cursor);
                                    return;
                                }
                                None => {
                                    self.pending_unid = None;
                                    // fallback: сразу открываем ручной выбор ниже
                                }
                            }
                        } else {
                            ocr::start_unid(self.hwnd, gen, ocr::Source::Capture(roi), cur_in_roi, gw, gh, cands, it.sockets, sw_cursor);
                            return;
                        }
                    }
                    // Буфер обмена, вне окна игры или ошибка capture_roi -> сразу сетка «Выбрать предмет» (0 запросов к trade2).
                    self.panel.gen += 1;
                    self.reset_panel();
                    self.panel.unid = Some(crate::unid::Picker::new(
                        it.clone(),
                        at.map(|p| (p.x, p.y)),
                        cell_px,
                        cands,
                        None,
                        None,
                        crate::unid::Origin::Pending,
                        true,
                        false,
                    ));
                    self.panel.item = None;
                    self.panel.plan = None;
                    self.refresh_prices(false);
                    self.ask_quotes();
                    self.panel.league = self.league();
                    self.show();
                    return;
                }
            }
        }

        self.panel.gen += 1;
        self.reset_panel();
        self.panel.unid = None;
        let p = &mut self.panel;
        match item {
            Err(e) => {
                p.item = None;
                p.plan = None;
                p.message = Some(e);
            }
            Ok(it) => {
                log(&format!(
                    "предмет: {} / {} [{}], свойств {}{}",
                    it.name,
                    it.base_en,
                    it.category,
                    it.lines.len(),
                    if it.detailed { "" } else { " (без тиров)" }
                ));
                p.item = Some(it);
                p.plan = None;
            }
        }
        self.refresh_prices(false);
        self.ask_maps();
        self.panel.league = self.league();
        self.replan();
        if self.panel.item.is_some() && !self.exchange() && (self.memory_applied() || !self.approx_item()) {
            self.search();
        }
        self.show();
    }

    /// Курсор там, где в экспедиции открывается книга «Рунотворческие комбинации» (включая скроллбар).
    fn over_book(&self) -> bool {
        let mut p = POINT::default();
        let b = ocr::book_hit(self.area().0);
        unsafe { GetCursorPos(&mut p) }.is_ok() && p.x >= b.left && p.x < b.right && p.y >= b.top && p.y < b.bottom
    }

    /// Под курсором нет предмета: посмотреть, не открыт ли ритуал или книга. Одно нажатие — один снимок.
    fn list(&mut self, book: bool, at: POINT, nothing: String) {
        self.commit(false);
        self.refresh_prices(false);
        // панель уже показывает книгу: её прокрутили, новые строки добавятся к старым
        if !self.visible {
            self.panel.scan = None;
        }
        self.panel.gen += 1;
        let fg = unsafe { GetForegroundWindow() };
        if fg != self.seen {
            self.foreground();
        }
        self.from_game = !self.game.is_invalid() && is_game(fg);
        self.front |= self.from_game;
        unsafe { GetAsyncKeyState(VK_SPACE.0 as i32) }; // старые нажатия не считаем
        let a = self.area().0;
        let in_zone = book || (a.left <= at.x && at.x < a.right && a.top <= at.y && at.y < a.bottom);
        if !in_zone || (self.cfg.only_in_game && !self.from_game) {
            return self.nothing(nothing);
        }
        let cap = ocr::book_capture(a);
        let b = ocr::book(a);
        let rel = |r: RECT| RECT { left: r.left - a.left, top: r.top - a.top, right: r.right - a.left, bottom: r.bottom - a.top };
        let b = book.then_some((rel(cap), rel(b)));
        // свои окна не должны попасть на снимок и закрыть награды
        let ours = self.visible || !self.marks.is_empty();
        self.unmark();
        let share_book = book && self.relic_keys && self.from_game;
        let book_at = Instant::now();
        let source = if ours || share_book {
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            if share_book { self.exped_ui.hide_for_capture(); }
            marks::settle();
            let shot = ocr::capture(a);
            if share_book { self.exped_ui.seat(self.game, self.front, self.hwnd); }
            if self.visible {
                let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            }
            match shot {
                Some(s) => {
                    if share_book {
                        if let Some(w) = &self.exped_worker {
                            w.send(exped_worker::ExpedCmd::Book { shot:s.clone(), from_game: self.from_game, at: book_at });
                        }
                    }
                    ocr::Source::Ready(s)
                },
                None => return self.listed(Err("Не удалось сделать снимок экрана.".into()), false, None),
            }
        } else {
            // когда окно и плашки скрыты, не трогаем DwmFlush и делаем BitBlt в фоновом потоке ocr
            ocr::Source::Capture(a)
        };
        ocr::start(self.hwnd, self.panel.gen, source, ((at.x - a.left) as f32, (at.y - a.top) as f32), b, nothing, self.pack, self.market.clone());
    }

    /// Плашки по тому, что сейчас в списке.
    fn tags(&self) -> Vec<tags::Tag> {
        match &self.spot {
            Spot::Ritual(at, _, strange) => tags::ritual(self.panel.ritual.as_deref().unwrap_or_default(), strange, &self.market, *at),
            Spot::Book(at, rows) => {
                let list = self.panel.scan.as_deref().unwrap_or_default();
                tags::book(&self.price_book(rows), &self.market, crate::scan::best(list).and_then(|i| list[i].total()), *at)
            }
            Spot::None => vec![],
        }
    }

    fn mark_font(&self) -> Option<(marks::Side, f32)> {
        let game_h = {
            let a = self.area().0;
            (a.bottom - a.top).max(1) as f32
        };
        let (side, base) = match &self.spot {
            Spot::Ritual(at, _, _) => (marks::Side::Corner, at.2 * 0.2),
            Spot::Book(_, _) => (marks::Side::Right, (game_h * 0.457 * 0.026).round()),
            Spot::None => return None,
        };
        Some((side, (base * self.cfg.marks_scale).round()))
    }

    fn refresh_book_reader(&self) {
        if self.exped_ui.cfg.book_prices && self.exped_ui.editable() {
            if let Some(w) = &self.exped_worker {
                w.send(exped_worker::ExpedCmd::PreparePrices(self.pack, self.market.clone()));
            }
        }
    }

    // The worker sends only names and positions. Resolve against the current local
    // market and quotes without invoking the list panel or its network jobs.
    fn click_book_prices(&mut self) {
        let gate = self.price_gate.clone();
        let visible = self.front && self.exped_ui.editable() && !self.tray_menu.is_open()
            && self.exped_ui.cfg.book_prices && unsafe { GetForegroundWindow() } == self.game;
        let (prices, valid, rect) = {
            let mut g = gate.lock().unwrap();
            let valid = self.click_prices.is_some_and(|(stamp,t)| g.active(stamp)
                && t.elapsed() < Duration::from_secs(45));
            (g.prices.take(), valid, g.session.as_ref().map(|s| s.rect))
        };
        if self.click_prices.is_some() && (!valid || !visible || self.marks.check(POINT::default()))
        {
            self.unmark();
        }
        if !visible {
            return;
        }
        let Some([left, top, right, bottom]) = rect else {
            return;
        };
        let game = RECT {
            left,
            top,
            right,
            bottom,
        };
        let b = ocr::book(game);
        if let Some((stamp, found, right)) = prices {
            if !gate.lock().unwrap().active(stamp) || !self.marks.is_empty() {
                log("exped prices: stale result or labels already visible");
                return;
            }
            let priced = self.price_book(&found);
            let top = crate::scan::best(&priced).and_then(|i| priced[i].total());
            let edge = right.map_or(b.right, |x| game.left + x as i32);
            let labels = tags::book(
                &priced,
                &self.market,
                top,
                (b.left as f32, b.top as f32, (edge - b.left) as f32),
            );
            log(&format!("exped prices: rows={} labels={}", found.len(), labels.len()));
            if labels.is_empty() {
                return;
            }
            let font = (game.bottom - game.top) as f32 * 0.457 * 0.026 * self.cfg.marks_scale;
            self.marks.set(labels, marks::Side::Right, font.round());
            self.marks.appear(true, self.exped_ui.hwnd);
            self.click_prices = Some((stamp, Instant::now()));
            self.sync_exped_rects();
        }
    }

    fn mark(&mut self, spot: Spot) {
        self.click_prices = None;
        self.spot = spot;
        if !self.cfg.labels {
            return;
        }
        let Some((side, font)) = self.mark_font() else { return };
        let tags = self.tags();
        log(&format!("плашек с ценой: {}", tags.len()));
        self.marks.set(tags, side, font);
        self.marks.appear(self.front || !self.from_game, self.hwnd);
        self.redraw(); // значки валют могли понадобиться впервые
    }

    fn unmark(&mut self) {
        self.click_prices = None;
        self.spot = Spot::None;
        self.marks.clear();
    }

    /// Цены строк книги: с биржи, а у умений и уникальных вещей из базы цен по лотам.
    fn price_book(&self, rows: &[crate::scan::Found]) -> Vec<crate::scan::Priced> {
        let (league, now) = (self.league(), net::now());
        crate::scan::price(&self.market, rows, |n| self.quotes.get(&league, n, now).cloned())
    }

    /// `bar` — у книги видна полоса прокрутки, `card_right` — правый край карточек в координатах окна игры.
    fn listed(&mut self, r: Result<Vec<crate::scan::Found>, String>, bar: bool, card_right: Option<i32>) {
        let old: Vec<_> = self.panel.scan.take().unwrap_or_default().into_iter().map(|x| x.found).collect();
        self.reset_for_list();
        let p = &mut self.panel;
        let found = match r {
            Ok(f) if f.is_empty() && old.is_empty() => {
                p.message = Some("Под курсором нет предмета, и наград в книге экспедиции не видно. Наведи курсор на вещь или открой книгу «Рунотворческие комбинации».".into());
                vec![]
            }
            Ok(f) => f,
            Err(e) => {
                log(&format!("книга экспедиции: {e}"));
                p.message = Some(e);
                vec![]
            }
        };
        let rows = found.clone();
        // не прочиталось — прежний список остаётся, иначе решает merge: та же это книга или уже другая
        let list = if found.is_empty() { old } else { crate::scan::merge(old, found, bar) };
        self.panel.scan = Some(self.price_book(&list));
        self.panel.league = self.league();
        let want = self.unpriced();
        self.panel.unpriced = want.len();
        if !want.is_empty() {
            self.ask_quotes();
            self.tell(uniq::letter(&self.league(), &[], &want));
        }
        let fresh = !self.visible;
        self.show();
        let a = self.area().0;
        let b = ocr::book(a);
        let right = card_right.map(|x| a.left + x).unwrap_or(b.right).min(a.right).max(b.left);
        if fresh {
            // справа от книги и от плашек с ценами её строк
            let b_actual = RECT { left: b.left, top: b.top, right, bottom: ocr::book_capture(a).bottom };
            self.beside(b_actual, right + (a.bottom - a.top) / 13);
            self.redraw();
        }
        self.mark(Spot::Book((b.left as f32, b.top as f32, (right - b.left) as f32), rows));
    }

    /// Нет ни предмета, ни списка: сказать об этом.
    fn nothing(&mut self, why: String) {
        self.listed(Err(why), false, None);
        self.panel.scan = None;
        self.panel.unpriced = 0;
        self.redraw();
    }

    /// Награды ритуала или товары торговца униками узнаны по значкам. `at` — место сетки на снимке игры.
    fn ritual(&mut self, kind: crate::icons::Kind, seen: Vec<crate::icons::Seen>, at: RECT) {
        let fresh = !self.visible;
        self.reset_for_list();
        self.panel.ritual_kind = kind;
        self.panel.message = seen.is_empty().then(|| match kind {
            crate::icons::Kind::Ritual => "В окне «Дары» пусто.",
            crate::icons::Kind::Vendor => "В окне торговца пусто.",
        }.into());
        self.panel.strange = seen.iter().filter(|s| s.names.is_empty()).map(|s| s.span()).collect();
        let strange = seen.iter().filter(|s| s.names.is_empty()).map(|s| (s.col, s.row)).collect();
        self.seen_items = seen;
        self.panel.league = self.league();
        let want = self.unpriced();
        self.panel.unpriced = want.len();
        self.ask_quotes();
        let league = self.league();
        let want = uniq::unknown(self.pack, &self.quotes, &league, &self.seen_items, net::now());
        if !want.is_empty() {
            self.tell(uniq::letter(&league, &[], &want));
        }
        self.panel.ritual = Some(self.rewards());
        self.show();
        let a = self.area().0;
        self.frame = area_of(a);
        let grid = RECT { left: a.left + at.left, top: a.top + at.top, right: a.left + at.right, bottom: a.top + at.bottom };
        if fresh || self.covers(area_of(grid)) {
            // справа от сетки, а если справа не помещается — перекидываем влево
            let gap = ((at.right - at.left) / 24).max(16);
            self.beside_card(grid, gap);
        }
        let cell = (at.right - at.left) as f32 / crate::icons::COLS as f32;
        self.mark(Spot::Ritual(((a.left + at.left) as f32, (a.top + at.top) as f32, cell), kind.rows(), strange));
        if !self.cfg.labels {
            self.redraw();
        }
    }

    /// Взять у сайта готовые цены уникальных вещей, не чаще раза в полчаса. Старые тем временем уже на экране.
    /// Ждёт цены вещь из открытого списка — раз в минуту: сайт ищет её прямо сейчас, а лимит trade2 это не тратит.
    fn quotes_every(&self) -> u64 {
        if self.panel.unpriced > 0 || self.panel.hunt == Hunt::Site {
            60
        } else if !self.quotes_v2_missing && !self.quotes.has_v2(&self.league()) {
            120
        } else {
            1800
        }
    }

    fn ask_quotes(&mut self) {
        let now = net::now();
        if !self.quotes_due && !self.cfg.site.is_empty() && now.saturating_sub(self.asked_quotes) > self.quotes_every() {
            self.asked_quotes = now;
            self.quotes_due = self.net.price.send(PriceJob::Uniques { site: self.cfg.site.clone() }).is_ok();
        }
    }

    fn rewards(&self) -> Vec<uniq::Reward> {
        uniq::rewards(self.pack, &self.market, &self.quotes, &self.league(), &self.seen_items, net::now())
    }

    fn price_waters(&self, report: crate::waters::Report) -> crate::waters::PricedReport {
        crate::waters::price(self.pack, &self.market, &self.quotes, &self.league(), net::now(), report)
    }

    /// Карточка «Неизведанные воды» прочитана: показать вердикт, цену журнала и топ-дроп рядом с карточкой.
    fn waters(&mut self, res: Result<crate::waters::Report, String>, card: RECT) {
        let report = match res {
            Ok(r) => r,
            Err(e) => {
                log(&format!("неизведанные воды: {e}"));
                return self.nothing(e);
            }
        };
        let fresh = !self.visible;
        self.reset_for_list();
        self.panel.waters = Some(self.price_waters(report));
        self.panel.league = self.league();
        let want = self.unpriced();
        self.panel.unpriced = want.len();
        if !want.is_empty() {
            self.ask_quotes();
            self.tell(uniq::letter(&self.league(), &[], &want));
        }
        self.show();
        let a = self.area().0;
        self.frame = area_of(a);
        let screen_card = RECT {
            left: a.left + card.left,
            top: a.top + card.top,
            right: a.left + card.right,
            bottom: a.top + card.bottom,
        };
        if fresh || self.covers(area_of(screen_card)) {
            let gap = ((a.bottom - a.top) / 45).max(16);
            self.beside_card(screen_card, gap);
            self.redraw();
        }
    }

    fn unpriced(&self) -> Vec<String> {
        if let Some(w) = &self.panel.waters {
            return crate::waters::unpriced(self.pack, &self.market, &self.quotes, &self.league(), net::now(), &w.report);
        }
        match &self.panel.scan {
            Some(list) => uniq::unpriced_book(self.pack, list),
            None => uniq::unpriced(self.pack, &self.quotes, &self.league(), &self.seen_items, net::now()),
        }
    }

    /// Кнопка «Найти цены»: сначала свежий файл сайта, потом trade2, по одному поиску на вещь.
    fn hunt(&mut self) {
        if self.panel.wait() > 0 || matches!(self.panel.hunt, Hunt::Site | Hunt::Trade(..)) {
            return;
        }
        self.panel.hunt = Hunt::Site;
        self.ask_quotes();
        if !self.quotes_due {
            self.hunt_trade();
        }
    }

    fn hunt_trade(&mut self) {
        let names = self.unpriced();
        self.panel.hunt = if names.is_empty() { Hunt::None } else { Hunt::Trade(0, names.len()) };
        if !names.is_empty() {
            self.helper_user_activity();
            let _ = self.net.trade.send(TradeJob::Names { league: self.league(), names: names.clone() });
        }
        self.hunted = names;
    }

    /// Ответ на поиск одной вещи из списка. Цену запоминаем, даже если список уже закрыт.
    fn named(&mut self, league: String, name: String, r: Result<crate::trade::Found, Trouble>) {
        let mut fail = None;
        match r {
            Ok(mut f) => {
                for l in &mut f.list {
                    l.ex = self.market.to_ex(self.pack, l.amount, &l.currency);
                }
                if let Some((s, tell)) = uniq::found(&name, &f.list, f.total).filter(|_| league == self.league()) {
                    self.quotes.learn(&league, &s, net::now());
                    self.save_quotes();
                    if tell {
                        self.tell(uniq::letter(&league, &[s], &[]));
                    }
                }
            }
            Err(Trouble::Limit(t)) => {
                self.panel.limit = Some(t);
                unsafe { SetTimer(Some(self.hwnd), T_LIMIT, 1000, None) };
                self.sync_tray_menu();
                fail = Some("Остальные цены можно найти, когда лимит пройдёт.".to_string());
            }
            Err(Trouble::Other(e)) => fail = Some(e),
            Err(Trouble::Ask) => {}
        }
        // ответ прежнему, уже отменённому списку новый счёт не двигает
        let mine = league == self.league() && self.hunted.iter().any(|x| *x == name);
        if let (Hunt::Trade(n, all), true) = (&self.panel.hunt, mine) {
            let (n, all) = (*n, *all);
            self.hunted.retain(|x| *x != name);
            self.panel.hunt = match fail {
                Some(e) => Hunt::Fail(e),
                None if n + 1 >= all => Hunt::None,
                None => Hunt::Trade(n + 1, all),
            };
        }
        self.reprice_list();
    }

    /// Отменить «Найти цены».
    fn stop_hunt(&mut self) {
        if matches!(self.panel.hunt, Hunt::Trade(..)) {
            let _ = self.net.trade.send(TradeJob::Names { league: String::new(), names: vec![] });
        }
        self.panel.hunt = Hunt::None;
        self.hunted.clear();
    }

    fn forget_ritual(&mut self) {
        self.unmark();
        self.stop_hunt();
        self.panel.unpriced = 0;
        self.panel.ritual = None;
        self.panel.ritual_kind = crate::icons::Kind::Ritual;
        self.panel.strange.clear();
        self.panel.waters = None;
        self.seen_items.clear();
    }

    fn save_quotes(&self) {
        let dir = config::dir();
        let pid = std::process::id();
        for (name, body) in [("uniques.cache", self.quotes.save()), ("uniques_v2.cache", self.quotes.save_v2())] {
            let dst = dir.join(name);
            let tmp = dir.join(format!("{name}.{pid}.tmp"));
            if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, &dst).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    /// Пересчитать список с экрана по свежим курсам.
    fn reprice_list(&mut self) {
        if self.panel.ritual.is_some() {
            self.panel.ritual = Some(self.rewards());
        }
        if let Some(s) = &self.panel.scan {
            let found: Vec<_> = s.iter().map(|x| x.found.clone()).collect();
            self.panel.scan = Some(self.price_book(&found));
        }
        if let Some(w) = self.panel.waters.as_ref().map(|w| w.report.clone()) {
            self.panel.waters = Some(self.price_waters(w));
        }
        if self.visible && (self.panel.ritual.is_some() || self.panel.scan.is_some() || self.panel.waters.is_some()) {
            self.panel.unpriced = self.unpriced().len();
        }
        if !self.marks.is_empty() {
            self.marks.update(self.tags());
        }
    }

    /// Окно игры, а если её нет, то монитор под курсором; второе — его системный DPI.
    fn area(&self) -> (RECT, u32) {
        let mut cur = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cur);
            let mon = MonitorFromPoint(cur, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let mut area = mi.rcMonitor;
            let mut target_mon = mon;
            if !self.game.is_invalid() && IsWindow(Some(self.game)).as_bool() {
                let (mut r, mut o) = (RECT::default(), POINT::default());
                if GetClientRect(self.game, &mut r).is_ok() && ClientToScreen(self.game, &mut o).as_bool() && r.right > 400 {
                    area = RECT { left: o.x, top: o.y, right: o.x + r.right, bottom: o.y + r.bottom };
                    target_mon = MonitorFromRect(&area, MONITOR_DEFAULTTONEAREST);
                }
            }
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(target_mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            (area, dx)
        }
    }

    /// Синхронизировать стиль панели, итоговый DPI холста и плашки цен с текущими настройками и монитором.
    fn sync_display_surface(&mut self) -> (RECT, u32) {
        self.panel.style = ui::UiStyle { font_scale: self.cfg.font_scale, panel_width: self.cfg.panel_width };
        let (area, mon_dpi) = if self.visible && self.frame.2 > 0 && self.frame.3 > 0 {
            let rect = RECT { left: self.frame.0, top: self.frame.1, right: self.frame.0 + self.frame.2, bottom: self.frame.1 + self.frame.3 };
            let (mut dx, mut dy) = (96, 96);
            unsafe {
                let mon = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
                let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            }
            (rect, dx)
        } else {
            self.area()
        };
        let ah = (area.bottom - area.top).max(1);
        self.limit = ah - ah / 9;
        let dpi = crate::settings::effective_dpi(mon_dpi, ah, self.cfg.auto_scale, self.cfg.scale);
        if self.canvas.is_none() || (dpi - self.dpi).abs() > 0.5 {
            self.dpi = dpi;
            self.canvas = paint::Canvas::new(dpi).ok();
        }
        if let Some((_, font)) = self.mark_font() {
            self.marks.rescale(font);
        }
        (area, mon_dpi)
    }

    /// Собрать фильтры заново по свежим данным рынка. Если их нет, попросить собрать.
    fn replan(&mut self) {
        let league = self.league();
        let Some(it) = &self.panel.item else { return };
        let class = eval::trade_category(&it.category).filter(|c| ALL.contains(c));
        let known = class.and_then(|c| self.store.get(&league, c));
        let now = net::now();
        let v2_usual = it
            .unique_en
            .as_deref()
            .and_then(|n| self.quotes.get(&league, n, now))
            .and_then(|q| q.v2.as_ref())
            .map(|v| v.usual_sockets)
            .filter(|&s| s >= 0);
        let mut plan = eval::plan_with_sockets(self.pack, it, self.cfg.slack / 100.0, known, v2_usual);
        let now_inst = std::time::Instant::now();
        self.picks.settle(format!("{league}\n{v2_usual:?}\n{it:?}"), &mut plan, now_inst);
        let base = eval::Baseline::of(&plan);
        let mem = self.memory.apply(&league, it, &base, &mut plan, now_inst);
        self.baseline = Some(base);
        self.panel.memory = mem;
        self.panel.plan = Some(plan);
        self.panel.note = match known {
            Some(c) => format!("важность по рынку: {} дорогих и {} дешёвых", c.hi, c.lo),
            None => String::new(),
        };
        if class.is_none() {
            return;
        }
        if !matches!(it.rarity, parse::Rarity::Rare | parse::Rarity::Magic) || known.is_some_and(|c| c.fresh(now, 0)) {
            return;
        }
        // обновляем готовый файл важности с сайта (не чаще раза в полчаса)
        self.ask_affixes();
    }

    /// Попросить у сайта готовую важность аффиксов, не чаще раза в полчаса. true — ответ ещё впереди.
    fn ask_affixes(&mut self) -> bool {
        let now = net::now();
        if !self.affixes_due && !self.cfg.site.is_empty() && now.saturating_sub(self.asked_affixes) > 1800 {
            self.asked_affixes = now;
            self.affixes_due = self.net.price.send(PriceJob::Affixes { site: self.cfg.site.clone() }).is_ok();
        }
        self.affixes_due
    }

    /// Применилось ли правило памяти выбора, изменившее фильтры или режим текущего предмета.
    fn memory_applied(&self) -> bool {
        self.panel.memory.is_some_and(|m| m.applied)
    }

    /// Обновить правило памяти выбора на лету после ручной правки строк или режима.
    fn sync_memory(&mut self) {
        let league = self.league();
        let (Some(it), Some(base), Some(plan)) = (&self.panel.item, &self.baseline, &self.panel.plan) else { return };
        let active = self.panel.memory.map(|m| m.scope);
        self.panel.memory = self.memory.sync(&league, it, base, plan, active, Instant::now());
    }

    /// Важность пересчитана: оценки показываем новые, а выбор строк и цену на экране не трогаем,
    /// иначе она меняется сама собой.
    fn reweigh(&mut self) {
        let old = self.panel.plan.take();
        let old_base = self.baseline.take();
        let old_mem = self.panel.memory.take();
        self.replan();
        if let (Some(p), Some(old)) = (&mut self.panel.plan, old) {
            p.keep(&old);
            if old_base.as_ref().is_some_and(|b| b.marks.len() == p.rows.len()) {
                self.baseline = old_base;
                self.panel.memory = old_mem;
            }
        }
    }

    /// Биржевой товар: цена уже есть, на trade2 идти не нужно.
    fn exchange(&mut self) -> bool {
        let Some(it) = &self.panel.item else { return false };
        if eval::on_exchange(it) {
            if let Some(p) = self.market.get(&it.base_en) {
                self.panel.state = State::Exchange(p);
                return true;
            }
        }
        false
    }

    /// Мгновенная оценка карты: сначала `P2MAP2` (якоря пола), затем `P2MSURF1` (сетка T15–T16).
    fn approx_map(&mut self) -> bool {
        let Some(it) = &self.panel.item else { return false };
        let league = self.league();
        let live_div = if self.market.league == league { self.market.divine } else { 0.0 };
        let now_u = net::now();
        let est = maps::estimate_map(&self.maps, &league, it, live_div, now_u)
            .or_else(|| maps::estimate_map_surface(&self.maps_surface, &league, it, live_div, now_u));
        if let Some(est) = est {
            self.panel.asked = self.panel.terms();
            self.panel.dirty = false;
            self.panel.state = State::Approx(ui::Approx::Map(est));
            return true;
        }
        false
    }

    /// Мгновенная оценка уникального предмета по `P2UNIQ2` + профилю `P2UPROF1` без запроса к trade2.
    fn approx_unique(&mut self) -> bool {
        let (Some(it), Some(plan)) = (&self.panel.item, &self.panel.plan) else { return false };
        let league = self.league();
        let live_div = if self.market.league == league { self.market.divine } else { 0.0 };
        if let Some(est) = uniq::estimate_unique_with_profiles(self.pack, &self.quotes, Some(&self.profiles), &league, plan, it, live_div, net::now()) {
            self.panel.asked = self.panel.terms();
            self.panel.dirty = false;
            self.panel.state = State::Approx(ui::Approx::Unique(est));
            return true;
        }
        false
    }

    /// Мгновенная оценка свежей плитки Предтеч по `P2TSURF1` без запроса к trade2.
    fn approx_tablet(&mut self) -> bool {
        let Some(it) = &self.panel.item else { return false };
        let league = self.league();
        let live_div = if self.market.league == league { self.market.divine } else { 0.0 };
        if let Some(est) = crate::tablets::estimate_tablet(self.pack, &self.tablets_surface, &league, it, live_div, net::now()) {
            self.panel.asked = self.panel.terms();
            self.panel.dirty = false;
            self.panel.state = State::Approx(ui::Approx::Tablet(est));
            return true;
        }
        false
    }

    fn approx_item(&mut self) -> bool {
        self.approx_map() || self.approx_unique() || self.approx_tablet()
    }

    /// Пока в лиге нет среза карт (до 5 попыток), проверяем раз в 2 минуты; затем — раз в 30 минут.
    fn maps_every(&self) -> u64 {
        if self.maps.get(&self.league()).is_none() && self.maps_fast_tries < 5 { 120 } else { 1800 }
    }

    /// Запросить свежий срез рынка карт с сайта (раз в 30 минут, или первые 5 попыток при пустой лиге — раз в 2 минуты).
    fn ask_maps(&mut self) {
        let now = net::now();
        let every = self.maps_every();
        if !self.maps_due && !self.cfg.site.is_empty() && now.saturating_sub(self.asked_maps) > every {
            self.asked_maps = now;
            if every == 120 {
                self.maps_fast_tries = self.maps_fast_tries.saturating_add(1);
            }
            self.maps_due = self.net.price.send(PriceJob::Maps { site: self.cfg.site.clone() }).is_ok();
            let _ = self.net.price.send(PriceJob::Surfaces { site: self.cfg.site.clone(), league: self.league() });
        }
    }

    fn save_cache_atomic(name: &str, body: String) {
        let dir = config::dir();
        let _ = std::fs::create_dir_all(&dir);
        let pid = std::process::id();
        let dst = dir.join(name);
        let tmp = dir.join(format!("{name}.{pid}.tmp"));
        if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, &dst).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn save_maps(&self) {
        let _ = std::fs::write(config::dir().join("maps.cache"), self.maps.save());
    }

    /// Игрок сам начал поиск: кнопкой или клавишей Enter.
    fn press(&mut self) {
        if self.panel.wait() > 0 {
            return;
        }
        if matches!(self.panel.state, State::Exchange(_)) && self.market.old(net::now()) {
            self.refresh_prices(true);
        }
        self.panel.limit = None; // клик игрока снимает паузу, дальше поиск снова идёт сам
        // новые условия или клик «Найти лоты» из примерной оценки — сначала память ответов; те же самые после Done — свежий поиск
        self.how = if self.panel.dirty || matches!(self.panel.state, State::Approx(_)) { How::Click } else { How::Fresh };
        self.search();
    }

    fn search(&mut self) {
        let (Some(it), Some(plan)) = (self.panel.item.clone(), self.panel.plan.clone()) else { return };
        self.helper_user_activity();
        if !plan.searchable() {
            self.panel.state = State::Fail(if it.russian { "Не узнал этот предмет, искать не по чему.".into() } else { "Unknown item, nothing to search by.".into() });
            return;
        }
        self.panel.gen += 1;
        self.panel.asked = self.panel.terms();
        self.panel.dirty = false;
        self.panel.again = None;
        self.panel.open = None;
        if let State::Done(f, _) = std::mem::replace(&mut self.panel.state, State::Busy) {
            self.panel.old = Some(f);
        }
        self.panel.waited = 0;
        self.panel.net_waited = 0;
        self.panel.pace_until = None;
        let now = net::now();
        self.busy = now;
        self.net_busy = now;
        unsafe { SetTimer(Some(self.hwnd), T_BUSY, 1000, None) };
        let job = TradeJob::Search { gen: self.panel.gen, league: self.league(), plan, item: it, shop: self.panel.shop.clone(), until: std::time::Instant::now() + std::time::Duration::from_secs(PATIENCE - 1), how: std::mem::replace(&mut self.how, How::Auto) };
        log(&format!("поиск {}: отправлен", self.panel.gen));
        if let Err(e) = self.net.trade.send(job) {
            log("поток trade2 не отвечает, запускаю новый");
            self.helper_learned = false;
            self.helper_ip_usage = None;
            self.helper_cancel(true);
            self.net.trade = net::start_trade(self.hwnd);
            let _ = self.net.trade.send(e.0);
        }
    }

    /// Раз в секунду, пока идёт поиск: показать ожидание и не дать ему стать вечным.
    fn tick(&mut self) {
        if !matches!(self.panel.state, State::Busy) || !self.visible {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), T_BUSY);
            }
            return;
        }
        let now_s = net::now();
        self.panel.waited = now_s.saturating_sub(self.busy);
        if self.panel.pace_until.is_some_and(|t| Instant::now() >= t) {
            self.panel.pace_until = None;
            self.net_busy = now_s;
        }
        self.panel.net_waited = if self.panel.pace_until.is_some() { 0 } else { now_s.saturating_sub(self.net_busy) };
        if self.panel.waited > PATIENCE {
            log(&format!("поиск {}: нет ответа {PATIENCE} с, больше не жду", self.panel.gen));
            // Поток не перезапускаем: в нём учёт лимитов. Он освободится сам,
            // потому что новых запросов этот поиск уже не начнёт, а у начатого есть свой предел.
            self.panel.gen += 1;
            self.panel.pace_until = None;
            self.panel.state = State::Fail("trade2 не ответил за 30 секунд. Нажми «Повторить». Подробности в %LOCALAPPDATA%\\WraeScope\\overlay.log".into());
        }
        self.redraw();
    }

    // ------------------------------------------------------------------ окно
    fn show(&mut self) {
        let mut cur = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cur);
        }
        let (area, mon_dpi) = self.area();
        let ah = (area.bottom - area.top).max(1);
        self.panel.style = ui::UiStyle { font_scale: self.cfg.font_scale, panel_width: self.cfg.panel_width };
        let dpi = crate::settings::effective_dpi(mon_dpi, ah, self.cfg.auto_scale, self.cfg.scale);
        if self.canvas.is_none() || (dpi - self.dpi).abs() > 0.5 {
            self.dpi = dpi;
            self.canvas = paint::Canvas::new(dpi).ok();
        }
        self.limit = ah - ah / 9;
        if !self.visible {
            self.frame = area_of(area);
            self.place = self.kept.unwrap_or(Place::usual(self.frame, cur.x));
        }
        let fresh = !self.visible;
        if fresh {
            self.visible = true;
            self.alpha = 85; // не с нуля: цену видно с первого же кадра
        }
        // вещь, на которую смотрит игрок, своё место не закрывает: в этот раз окно встанет как обычно
        if fresh && self.kept.is_some() && self.from_game && (self.panel.item.is_some() || self.panel.unid.is_some()) && self.covers((cur.x, cur.y, 1, 1)) {
            self.place = Place::usual(self.frame, cur.x);
        }
        self.refresh_channel_state();
        self.redraw();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_REST);
            if self.panel.limit.is_some() {
                SetTimer(Some(self.hwnd), T_LIMIT, 1000, None);
            }
            SetTimer(Some(self.hwnd), T_FADE, 15, None);
            SetTimer(Some(self.hwnd), T_WATCH, 50, None);
            self.press = input::down(VK_LBUTTON);
            GetAsyncKeyState(VK_LBUTTON.0 as i32); // старые щелчки не считаем
        }
        self.raise();
    }

    /// Закроет ли окно эту часть экрана, когда в нём появятся лоты.
    fn covers(&self, what: Area) -> bool {
        let w = ((self.panel.width() + 2.0 * MARGIN) * self.scale()).ceil() as i32;
        let (x, y) = self.place.at(self.frame, w);
        let (x, y) = stay::fit((x, y), (w, self.limit), screen_of((x, y, w, self.limit)));
        stay::overlap((x, y, w, self.limit), what)
    }

    /// Поставить окно рядом с наградами. Своё место игрока важнее, если оно их не закрывает.
    fn beside(&mut self, what: RECT, left: i32) {
        if let Some(p) = self.kept {
            self.place = p;
            if !self.covers(area_of(what)) {
                return;
            }
        }
        self.place = Place { right: false, x: left - self.frame.0, y: self.frame.3 / 18 };
    }

    /// Поставить окно справа от карточки, а если справа не помещается — перекинуть влево (вкл. отриц. X монитора).
    fn beside_card(&mut self, what: RECT, gap: i32) {
        if let Some(p) = self.kept {
            self.place = p;
            if !self.covers(area_of(what)) {
                return;
            }
        }
        let w = ((self.panel.width() + 2.0 * MARGIN) * self.scale()).ceil() as i32;
        let scr = screen_of(self.frame);
        let x = crate::waters::pick_beside_x(what.left, what.right, gap, w, scr.0, scr.0 + scr.2);
        let y = (what.top - self.frame.1).max(self.frame.3 / 18);
        self.place = Place { right: false, x: x - self.frame.0, y };
    }

    /// Окно идёт за курсором. Дрожание руки при простом щелчке по заголовку его не сдвигает.
    fn drag_to(&mut self) {
        let (Some((grip, from)), mut c) = (self.moving, POINT::default()) else { return };
        if unsafe { GetCursorPos(&mut c) }.is_err() {
            return;
        }
        let to = (c.x - grip.x, c.y - grip.y);
        if to == self.pos || self.pos == from && (to.0 - from.0).abs().max((to.1 - from.1).abs()) < 4 {
            return;
        }
        self.pos = to;
        let _ = unsafe { SetWindowPos(self.hwnd, None, to.0, to.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
    }

    fn dropped(&mut self) {
        if let Some((_, from)) = self.moving.take() {
            if self.pos != from {
                self.keep_place();
            }
            self.redraw();
        }
    }

    /// Окно перетащили: здесь оно откроется и в следующий раз, и после перезапуска.
    fn keep_place(&mut self) {
        self.place = Place::moved(self.frame, self.pos, self.size.0);
        self.kept = Some(self.place);
        if let Err(e) = std::fs::write(place_file(), self.place.save()) {
            log(&format!("место окна не записалось: {e}"));
        }
    }

    /// Поверх всех окон, Esc закрывает.
    fn raise(&mut self) {
        self.behind = false;
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        self.take_esc();
    }

    fn take_esc(&mut self) {
        if !self.esc && !self.tray_menu.editing_keys() {
            self.esc = unsafe { RegisterHotKey(Some(self.hwnd), HOT_ESC, MOD_NOREPEAT, VK_ESCAPE.0 as u32) }.is_ok();
        }
    }

    /// Игрок занялся другим: цифры, правка и Esc возвращаются игре или той программе, куда он ушёл.
    fn give_keys(&mut self) {
        self.free_esc();
        if self.panel.edit.is_some() {
            self.commit(false);
            self.redraw();
        }
    }

    fn free_esc(&mut self) {
        if self.esc {
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), HOT_ESC);
            }
            self.esc = false;
        }
    }

    /// Окно без булавки живёт вместе с игрой. Пока игрок в другом окне, оно стоит сразу над игрой:
    /// что закрыло игру, закрыло и его, а видна игра — видно и его. Свернули игру — спряталось.
    fn seat(&mut self) {
        if !self.visible {
            return;
        }
        // плашки без игры под ними ничего не значат
        self.marks.appear(self.front || !self.from_game, self.hwnd);
        if self.front || self.panel.pinned || !self.from_game {
            if self.behind {
                self.raise();
            }
            if self.panel.pinned && !self.front {
                self.give_keys();
            }
            return;
        }
        unsafe {
            if !IsWindow(Some(self.game)).as_bool() {
                return self.hide("игры нет");
            }
            if !self.behind {
                self.behind = true;
                // клавиши нужны той программе, куда ушёл игрок
                self.give_keys();
            }
            if IsIconic(self.game).as_bool() || !IsWindowVisible(self.game).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                return;
            }
            let above = GetWindow(self.game, GW_HWNDPREV).unwrap_or(HWND_TOP);
            if above != self.hwnd || !IsWindowVisible(self.hwnd).as_bool() {
                let mut how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
                if above == self.hwnd {
                    how |= SWP_NOZORDER;
                }
                let _ = SetWindowPos(self.hwnd, Some(above), 0, 0, 0, 0, how);
            }
        }
    }

    fn over_panel(&self, p: POINT) -> bool {
        let (x, y) = (p.x - self.pos.0, p.y - self.pos.1);
        x >= 0 && y >= 0 && x < self.size.0 && y < self.size.1
    }

    /// Курсор над сеткой наград, у которой стоят плашки.
    fn over_grid(&self, p: POINT) -> bool {
        let Spot::Ritual((x, y, cell), rows, _) = self.spot else { return false };
        let (dx, dy) = ((p.x as f32 - x) / cell, (p.y as f32 - y) / cell);
        dx >= 0.0 && dy >= 0.0 && dx < crate::icons::COLS as f32 && dy < rows as f32
    }

    /// Щелчок с прошлой проверки. Без булавки окно закрывает щелчок по самой игре,
    /// если игрок уже в ней: щелчок по другому окну и щелчок, которым вернулись в игру, не считаются.
    fn watch(&mut self) {
        // событие Windows о смене окна может опоздать или потеряться, а щелчок судим по тому, что впереди сейчас
        if unsafe { GetForegroundWindow() } != self.seen {
            self.foreground();
        }
        if self.tray_menu.is_open() {
            return;
        }
        // младший бит: было нажатие с прошлой проверки, иначе быстрый щелчок потеряется
        let raw = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16;
        let fresh = raw & 0x8001 != 0 && !self.press;
        self.press = raw & 0x8000 != 0;
        if self.moving.is_some() || self.drag.is_some() {
            return;
        }
        let mut p = POINT::default();
        let _ = unsafe { GetCursorPos(&mut p) };
        let past = !self.over_panel(p);
        let under = unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) };
        // Плашки живут вместе со списком. Esc и пробел закрывают окно игры, а с ним и то и другое.
        // С булавкой список остаётся, а плашки снимает и щелчок по игре мимо сетки: окно могли закрыть.
        let closed = self.marks.check(p) && (self.front || !self.from_game);
        if closed && !self.panel.pinned {
            return self.hide("Esc или пробел над наградами");
        }
        // список наград без самих наград на экране не нужен, даже если плашки отключены или уже сняты
        if self.marks.is_empty() && self.panel.item.is_none() && (self.panel.ritual.is_some() || self.panel.scan.is_some() || self.panel.waters.is_some()) && self.front && !self.panel.pinned && unsafe { GetAsyncKeyState(VK_SPACE.0 as i32) } as u16 & 0x8001 != 0 {
            return self.hide("пробел");
        }
        if closed || fresh && past && !self.over_grid(p) && (!self.from_game || under == self.game) {
            self.unmark();
        }
        if self.panel.unpriced > 0 {
            self.ask_quotes();
        }
        self.marks.appear(self.front || !self.from_game, self.hwnd);
        if !fresh {
            return;
        }
        if self.panel.pinned {
            if past {
                self.give_keys();
            }
            return;
        }
        if !past && (!self.behind || under == self.hwnd) {
            return;
        }
        // вызвано не из игры (предмет из буфера): жить не с кем, закрывает любой щелчок мимо
        let game = self.front && under == self.game;
        if !self.from_game || game && !self.over_grid(p) {
            return self.hide(if game { "щелчок по игре" } else { "щелчок мимо" });
        }
        if self.panel.edit.is_some() {
            self.commit(false);
            self.redraw();
        }
    }

    /// `why` — для журнала: жалобы на закрытие без причины видно по нему.
    fn hide(&mut self, why: &str) {
        if self.relic_keys && why != "щелчок по игре" {
            if let Some(w) = &self.exped_worker { w.send(exped_worker::ExpedCmd::Cancel); }
        }
        if !self.visible {
            return;
        }
        log(&format!("окно закрыто: {why}"));
        self.moving = None;
        self.pending_unid = None;
        self.visible = false;
        self.behind = false;
        self.commit(false);
        self.panel.gen += 1;
        self.panel.state = State::Idle;
        self.forget_ritual();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = KillTimer(Some(self.hwnd), T_FADE);
            let _ = KillTimer(Some(self.hwnd), T_WATCH);
        }
        self.free_esc();
        unsafe { SetTimer(Some(self.hwnd), T_REST, REST_MS, None) };
    }

    fn redraw(&mut self) {
        if !self.visible {
            return;
        }
        let Some(mut c) = self.canvas.take() else { return };
        self.panel.now = net::now();
        let k = self.scale();
        let w = ((self.panel.width() + 2.0 * MARGIN) * k).ceil() as i32;
        let max_h = self.limit as f32 / k;
        // высота известна только после раскладки: если не угадали, рисуем второй раз
        for _ in 0..3 {
            let view = self.panel.height.min(max_h);
            let h = (view * k).ceil() as i32;
            if c.begin(w, h).is_err() {
                return;
            }
            let need = self.panel.draw(&mut c, &self.market, &self.quotes, self.pack, view);
            let fixed = (need - self.panel.height).abs() < 0.75;
            let over = self.panel.scroll > self.panel.max_scroll;
            self.panel.scroll = self.panel.scroll.clamp(0.0, self.panel.max_scroll);
            self.size = (w, h);
            if fixed && !over {
                break;
            }
            self.panel.height = need;
        }
        if self.moving.is_none() {
            // окно меняет ширину и растёт вниз: держится за свой край и не уходит за экран
            let (x, y) = self.place.at(self.frame, w);
            self.pos = stay::fit((x, y), self.size, screen_of((x, y, w, self.size.1)));
        }
        let _ = c.present(self.hwnd, self.pos.0, self.pos.1, self.alpha.clamp(0, 255) as u8);
        self.canvas = Some(c);
        let target = self.hwnd.0 as isize;
        coin::load(move || net::post(target, Reply::Icons));
        art::load(move || net::post(target, Reply::Icons));
    }

    fn act(&mut self, a: Act) {
        if self.panel.edit.is_some() && !matches!(a, Act::Min(_) | Act::Max(_)) {
            self.commit(true);
        }
        if a != Act::Refresh {
            self.panel.again = None;
        }
        // щёлкнули по закреплённому окну: Esc снова его
        if self.panel.pinned && !self.behind {
            self.take_esc();
        }
        match a {
            Act::None | Act::Drag => {}
            Act::Close => return self.hide("крестик"),
            Act::Pin => {
                self.panel.pinned = !self.panel.pinned;
                self.seat();
            }
            Act::League => return self.ask_menu(1),
            Act::Gear => return self.ask_menu(0),
            Act::Row(i) => {
                if let Some(r) = self.panel.plan.as_mut().and_then(|p| p.rows.get_mut(i)) {
                    r.on = !r.on;
                    self.changed(true);
                    self.sync_memory();
                }
            }
            Act::SlotMin(i) => {
                self.bump_slot(i, None);
            }
            Act::Min(i) | Act::Max(i) => {
                // Пока идёт фоновый захват, нельзя регистрировать HOT_EDIT (там глобальный Ctrl+C).
                if self.copying.is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(1500)) {
                    return;
                }
                let max = matches!(a, Act::Max(_));
                if self.panel.edit.as_ref().is_some_and(|e| (e.row, e.max) != (i, max)) {
                    self.commit(true)
                }
                let fresh = self.panel.edit.is_none();
                if fresh {
                    let Some(r) = self.panel.plan.as_ref().and_then(|p| p.rows.get(i)) else { return };
                    self.panel.edit = Some(Edit::new(i, max, if max { r.max } else { r.min }));
                    self.digits(true);
                }
                self.grab(a, fresh);
            }
            Act::Preset(p) => {
                if let Some(plan) = &mut self.panel.plan {
                    plan.range(p);
                }
                self.panel.custom = false;
                self.changed(false);
                self.sync_memory();
            }
            Act::Refresh if self.panel.wait() > 0 => {}
            // лотов не было и условия те же: повтор только со второго, отдельного щелчка
            Act::Refresh if self.panel.empty() && self.panel.again.is_none() => self.panel.again = Some(Instant::now()),
            Act::Refresh if self.panel.empty() && self.panel.again.is_some_and(|t| t.elapsed() < Duration::from_millis(unsafe { GetDoubleClickTime() } as u64)) => {}
            Act::Refresh => self.press(),
            Act::Similar => {
                if let Some(p) = &mut self.panel.plan {
                    p.similar = true;
                }
                self.press();
            }
            Act::Any => {
                for r in self.panel.plan.iter_mut().flat_map(|p| &mut p.rows).filter(|r| r.target == eval::Target::Corrupted) {
                    r.on = false;
                }
                self.changed(true);
                self.sync_memory();
                self.press();
            }
            Act::AnyUnid => {
                for r in self.panel.plan.iter_mut().flat_map(|p| &mut p.rows).filter(|r| r.target == eval::Target::Unidentified) {
                    r.on = false;
                }
                self.changed(true);
                self.sync_memory();
                self.press();
            }
            Act::UnidPick => {
                if let Some(u) = &mut self.panel.unid {
                    u.picking = true;
                    self.panel.scroll = 0.0;
                    self.ask_quotes();
                }
            }
            Act::UnidBack => {
                if let Some(u) = &mut self.panel.unid {
                    u.picking = false;
                    self.panel.scroll = 0.0;
                }
            }
            Act::UnidChoose(idx) => {
                let already = self.panel.unid.as_ref().is_some_and(|u| u.chosen == Some(idx) && u.origin != crate::unid::Origin::RawBase);
                if already {
                    if let Some(u) = &mut self.panel.unid {
                        u.picking = false;
                    }
                    self.panel.scroll = 0.0;
                } else if let Some((applied, n)) = self.panel.unid.as_ref().and_then(|u| u.candidates.get(idx).map(|c| (crate::unid::apply(self.pack, &u.raw, c), u.candidates.len()))) {
                    self.panel.gen += 1;
                    self.panel.old = None;
                    self.panel.open = None;
                    self.panel.dirty = false;
                    self.panel.custom = false;
                    self.panel.again = None;
                    self.panel.show_hidden = false;
                    self.panel.scroll = 0.0;
                    self.panel.state = State::Idle;
                    if let Some(u) = &mut self.panel.unid {
                        u.chosen = Some(idx);
                        u.picking = false;
                        u.origin = if n == 1 { crate::unid::Origin::Single } else { crate::unid::Origin::Manual };
                    }
                    self.panel.item = Some(applied);
                    self.panel.plan = None;
                    self.how = How::Click;
                    self.replan();
                    if self.memory_applied() || !self.approx_item() {
                        self.search();
                    }
                }
            }
            Act::UnidRaw => {
                if let Some(raw) = self.panel.unid.as_ref().map(|u| u.raw.clone()) {
                    self.panel.gen += 1;
                    self.panel.old = None;
                    self.panel.open = None;
                    self.panel.dirty = false;
                    self.panel.custom = false;
                    self.panel.again = None;
                    self.panel.show_hidden = false;
                    self.panel.scroll = 0.0;
                    self.panel.state = State::Idle;
                    if let Some(u) = &mut self.panel.unid {
                        u.chosen = None;
                        u.picking = false;
                        u.origin = crate::unid::Origin::RawBase;
                    }
                    self.panel.item = Some(raw);
                    self.panel.plan = None;
                    self.how = How::Click;
                    self.replan();
                    self.search();
                }
            }
            Act::Update => return self.upgrade(),
            Act::ChannelBar => {
                self.panel.show_channels = !self.panel.show_channels;
                if !self.panel.show_channels && matches!(self.panel.switching, ui::Switch::Failed(..)) {
                    self.panel.switching = ui::Switch::Idle;
                }
                self.refresh_channel_state();
            }
            Act::Channel(ch) => return self.switch_channel(ch),
            Act::MemoryScope => {
                let league = self.league();
                if let (Some(it), Some(m)) = (&self.panel.item, self.panel.memory) {
                    self.panel.memory = self.memory.cycle_scope(&league, it, m.scope, m.applied, Instant::now());
                }
            }
            Act::MemoryPin => {
                let league = self.league();
                if let (Some(it), Some(m)) = (&self.panel.item, self.panel.memory) {
                    self.panel.memory = self.memory.toggle_pin(&league, it, m.scope, m.applied, Instant::now());
                }
            }
            Act::MemoryReset => {
                let league = self.league();
                if let (Some(it), Some(m)) = (&self.panel.item, self.panel.memory.take()) {
                    self.memory.reset(&league, it, m.scope);
                }
                if let (Some(plan), Some(base)) = (&mut self.panel.plan, &self.baseline) {
                    plan.mark(&base.marks);
                    plan.range(base.preset);
                    plan.chosen = false;
                    plan.similar = false;
                }
                self.panel.custom = false;
                self.panel.dirty = self.panel.stale();
            }
            Act::Prices => self.hunt(),
            Act::Pick(n) => return self.ask_menu(2 + n as usize),
            Act::Lot(i) => self.panel.open = if self.panel.open == Some(i) { None } else { Some(i) },
            Act::Hidden => self.panel.show_hidden = !self.panel.show_hidden,
            Act::Web => {
                let league = self.league();
                let url = match (&self.panel.state, &self.panel.plan, &self.panel.item) {
                    (State::Done(f, _), _, Some(it)) if !f.id.is_empty() && !self.panel.dirty => web_link(it.russian, &league, &f.id),
                    (_, Some(p), Some(it)) => {
                        let q = p.query(it, &self.panel.shop, 0);
                        format!("{}?q={}", web_link(it.russian, &league, "").trim_end_matches('/'), crate::trade::encode(&q.to_string()))
                    }
                    _ => return,
                };
                open(&url);
            }
            Act::More => {
                // второй щелчок, пока идёт первый запрос, ничего не добавит
                let found = match (&self.panel.state, self.panel.more != More::Busy) {
                    (State::Done(f, _), true) => Some(f.clone()),
                    _ => None,
                };
                if let Some(found) = found {
                    self.helper_user_activity();
                    self.panel.more = More::Busy;
                    let _ = self.net.trade.send(TradeJob::More { gen: self.panel.gen, found });
                }
            }
        }
        self.redraw();
    }

    /// На время ввода числа цифры идут сюда, а не в игру. Фокус при этом остаётся у игры.
    fn digits(&self, on: bool) {
        for (i, (vk, with, _)) in EDIT_KEYS.iter().enumerate() {
            unsafe {
                let _ = if on { RegisterHotKey(Some(self.hwnd), HOT_EDIT + i as i32, *with, *vk as u32) } else { UnregisterHotKey(Some(self.hwnd), HOT_EDIT + i as i32) };
            }
        }
    }

    /// Щелчок по полю: курсор встаёт туда, куда щёлкнули, двойной щелчок выделяет число целиком.
    fn grab(&mut self, a: Act, fresh: bool) {
        let quick = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
        let twice = self.clicked.take().is_some_and(|(t, b)| a == b && t.elapsed() < quick);
        if twice {
            if let Some(e) = &mut self.panel.edit {
                e.all();
            }
            return;
        }
        self.clicked = Some((Instant::now(), a));
        self.caret(a, !fresh && input::down(VK_SHIFT));
        self.drag = Some(a);
        unsafe {
            SetCapture(self.hwnd);
            // нажатие уже учтено: если мышь быстро уведут за край окна, это не щелчок мимо
            let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
        }
        self.press = true;
    }

    /// Поставить курсор под мышь; `extend` — выделить всё от прежнего места.
    fn caret(&mut self, a: Act, extend: bool) {
        let Some(b) = self.panel.hits.iter().rev().find(|h| h.1 == a).map(|h| h.0) else { return };
        let x = self.panel.hover.0;
        let fs = self.panel.style.font_scale;
        if let (Some(c), Some(e)) = (&mut self.canvas, &mut self.panel.edit) {
            let left = ui::field_left(c, fs, &e.text, b);
            e.point(x - left, extend, |s| ui::field_width(c, fs, s));
        }
    }

    /// Закончить ввод числа и вернуть цифры игре.
    fn commit(&mut self, keep: bool) {
        if let Some(e) = self.panel.edit.take() {
            self.digits(false);
            self.drag = None;
            if let (true, Some(r)) = (keep, self.panel.plan.as_mut().and_then(|p| p.rows.get_mut(e.row))) {
                // нетронутое число ничего не меняет, стёртое убирает границу
                if let Some(v) = e.result() {
                    *(if e.max { &mut r.max } else { &mut r.min }) = v;
                    let was_on = r.on;
                    r.on = true;
                    self.panel.custom = true;
                    self.changed(true);
                    if !was_on {
                        self.sync_memory();
                    }
                }
            }
        }
    }

    /// Условия изменились. Сами после этого не ищем никогда: новый поиск начинает только игрок кнопкой или Enter.
    /// Вернул всё как было — цена на экране снова верна.
    /// `own` — игрок сам выбрал строку или число: дальше ищем ровно по ним.
    fn changed(&mut self, own: bool) {
        if let Some(p) = &mut self.panel.plan {
            p.similar = false;
            p.chosen |= own;
        }
        self.panel.dirty = self.panel.stale();
    }

    /// Меню крутит свой цикл сообщений, поэтому открывается не отсюда, а отдельным сообщением окна.
    fn ask_menu(&self, what: usize) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_MENU, WPARAM(what), LPARAM(0));
        }
    }

    /// Выпадающие списки над таблицей: код, название и что выбрано.
    fn picks(&self, n: u8) -> (Vec<(&'static str, &'static str)>, Option<usize>) {
        let ru = self.panel.item.as_ref().map_or(true, |i| i.russian);
        let list: Vec<(&'static str, &'static str)> = match n {
            0 => [("", "Любая валюта", "Any currency"), ("divine", "Божественные сферы", "Divine orbs"), ("exalted", "Сферы возвышения", "Exalted orbs"), ("chaos", "Сферы хаоса", "Chaos orbs")].iter().map(|x| (x.0, if ru { x.1 } else { x.2 })).collect(),
            1 => {
                if self.panel.item.as_ref().is_some_and(eval::on_exchange) {
                    [("securable", "Выкуп и в сети", "Buyout & online"), ("online", "Продавец в сети (личный обмен)", "Seller online (in person)"), ("any", "Все (включая оффлайн)", "Any (incl. offline)")].iter().map(|x| (x.0, if ru { x.1 } else { x.2 })).collect()
                } else {
                    [("securable", "Сразу купить", "Instant buyout"), ("online", "Продавец в сети (личный обмен)", "Seller online (in person)")].iter().map(|x| (x.0, if ru { x.1 } else { x.2 })).collect()
                }
            }
            _ => LISTED.iter().map(|x| (x.0, if ru { x.1 } else { x.2 })).collect(),
        };
        let shop = &self.panel.shop;
        let now = [shop.currency, shop.status, shop.listed][n.min(2) as usize];
        let at = list.iter().position(|x| x.0 == now);
        (list, at)
    }

    fn picked(&mut self, n: u8, code: &'static str) {
        let shop = &mut self.panel.shop;
        *match n {
            0 => &mut shop.currency,
            1 => &mut shop.status,
            _ => &mut shop.listed,
        } = code;
        self.changed(false);
        self.redraw();
    }

    /// Изменить минимум свободных слотов (1..=open) на пилюле: `None` — цикл вниз `open→…→1→open`, `Some(d)` — сдвиг колесом.
    fn bump_slot(&mut self, i: usize, delta: Option<i32>) -> bool {
        let Some(r) = self.panel.plan.as_mut().and_then(|p| p.rows.get_mut(i)) else { return false };
        if r.sect != eval::Sect::Slots {
            return false;
        }
        let open = r.value.unwrap_or(1.0).round().max(1.0) as i32;
        if open < 2 {
            return false;
        }
        let cur = r.min.unwrap_or(open as f32).round().clamp(1.0, open as f32) as i32;
        let next = match delta {
            Some(d) => (cur + d).clamp(1, open),
            None => if cur <= 1 { open } else { cur - 1 },
        };
        r.min = Some(next as f32);
        r.max = None;
        r.on = true;
        self.changed(true);
        self.sync_memory();
        true
    }

    fn wheel(&mut self, x: f32, y: f32, up: bool) {
        let a = self.panel.at(x, y);
        if let Act::Min(i) | Act::Max(i) = a {
            // колесо крутит уже набранное число
            self.commit(true);
            if let Some(r) = self.panel.plan.as_mut().and_then(|p| p.rows.get_mut(i)) {
                let s = r.step() * if up { 1.0 } else { -1.0 };
                let v = r.value;
                let f = if matches!(a, Act::Max(_)) { &mut r.max } else { &mut r.min };
                *f = f.or(v).map(|m| ((m + s) * 100.0).round() / 100.0);
                self.panel.custom = true;
                self.changed(true);
            }
        } else if let Act::Row(i) | Act::SlotMin(i) = a {
            if !self.bump_slot(i, Some(if up { 1 } else { -1 })) {
                self.panel.scroll = (self.panel.scroll + if up { -56.0 } else { 56.0 }).clamp(0.0, self.panel.max_scroll);
            }
        } else {
            self.panel.scroll = (self.panel.scroll + if up { -56.0 } else { 56.0 }).clamp(0.0, self.panel.max_scroll);
        }
        self.redraw();
    }

    fn on_key(&mut self, k: Key, shift: bool) {
        let Some(e) = &mut self.panel.edit else { return };
        if k == Key::Enter {
            self.commit(true);
            if self.panel.dirty {
                self.press();
            }
        } else if k == Key::Paste {
            if let Some(s) = input::clipboard(self.hwnd) {
                e.paste(&s);
            }
        } else if matches!(k, Key::Copy | Key::Cut) {
            let s = &e.text[e.picked()];
            if !s.is_empty() {
                input::set_clipboard(self.hwnd, s);
                if k == Key::Cut {
                    e.press(Key::Delete, false);
                }
            }
        } else {
            e.press(k, shift);
        }
        self.redraw();
    }

    /// Курсы могли прийти, пока шёл поиск, поэтому лоты всегда пересчитываем по свежим.
    fn finish(&mut self, mut f: crate::trade::Found) {
        for l in &mut f.list {
            l.ex = self.market.to_ex(self.pack, l.amount, &l.currency);
        }
        self.panel.done(f);
        self.share();
    }

    /// Проверили уникальную вещь — её цена пригодится всем в списке ритуала.
    fn share(&mut self) {
        let p = &self.panel;
        // условия уже поменяли: цена на экране не от них
        if p.dirty {
            return;
        }
        let (Some(plan), Some(item), State::Done(f, _)) = (&p.plan, &p.item, &p.state) else { return };
        let league = self.league();
        let usual_sockets = item
            .unique_en
            .as_deref()
            .and_then(|n| self.quotes.get(&league, n, net::now()))
            .and_then(|q| q.v2.as_ref())
            .and_then(|v| (v.usual_sockets >= 0).then_some(v.usual_sockets as u8));
        let obs = if self.cfg.share && !self.cfg.site.is_empty() {
            crate::crowd::observe_from_search(
                &league,
                &self.site_league,
                &self.market.league,
                self.market.divine as f64,
                plan,
                item,
                &p.shop,
                f,
                usual_sockets.map(|v| v as i8),
                net::now(),
            )
        } else {
            None
        };
        let Some(s) = uniq::sight(plan, item, &p.shop, f, usual_sockets) else {
            if let Some(o) = obs {
                let bk = o.bucket_key.clone();
                if self.observe.push(o) {
                    log(&format!("crowd: в очередь {bk}"));
                }
                self.observe_flush(Instant::now());
            }
            return;
        };
        if let Some(o) = obs {
            let bk = o.bucket_key.clone();
            if self.observe.push(o) {
                log(&format!("crowd: в очередь {bk}"));
            }
            self.observe_flush(Instant::now());
        }
        self.quotes.learn(&league, &s, net::now());
        self.save_quotes();
        self.tell(uniq::letter(&league, &[s], &[]));
    }

    fn tell(&mut self, letter: String) {
        if self.cfg.share && !self.cfg.site.is_empty() && self.told.insert(letter.clone()) {
            let _ = self.net.price.send(PriceJob::Tell { site: self.cfg.site.clone(), letter });
        }
    }

    fn reply(&mut self, r: Reply) {
        match r {
            Reply::Market(asked, Ok(m)) => {
                let src = if m.fallback { " (биржа GGG)" } else { "" };
                log(&format!("курсы {}{src}: {} товаров, божественная {}", m.league, m.len(), m.divine));
                let was_site = self.site_league.clone();
                let got = league::arrive(&self.cfg.league, &mut self.site_league, &mut self.market, &asked, m);
                match got {
                    Arrived::Stale => {
                        if self.site_league != was_site {
                            let _ = std::fs::write(config::dir().join("prices.cache"), league::save(&self.site_league, &self.market));
                        }
                        return log("курсы не той лиги, что выбрана, не беру");
                    }
                    Arrived::Kept => return log("оставлены свежие курсы сайта (запасной срез GGG пропущен)"),
                    Arrived::Moved => {
                        let _ = std::fs::write(config::dir().join("prices.cache"), league::save(&self.site_league, &self.market));
                        self.reprice_list();
                        self.switched();
                        return self.redraw();
                    }
                    Arrived::Same => {
                        self.refresh_book_reader();
                        let _ = std::fs::write(config::dir().join("prices.cache"), league::save(&self.site_league, &self.market));
                        self.reprice_list();
                    }
                }
                // цены пришли позже предмета: пересчитать то, что уже на экране
                if self.visible && !self.panel.picking() {
                    if matches!(self.panel.state, State::Idle | State::Limit | State::Ask | State::Fail(_) | State::Exchange(_)) && self.panel.item.is_some() {
                        // товара нет в курсах этой лиги: как и при проверке, искать лотами
                        if !self.panel.dirty && !self.exchange() && self.panel.item.as_ref().is_some_and(eval::on_exchange) {
                            self.search();
                        }
                    } else if let State::Done(f, _) = self.panel.state.clone() {
                        self.finish(f);
                    }
                }
            }
            Reply::Market(asked, Err(e)) => {
                log(&format!("курсы: {e}"));
                if asked != self.cfg.league {
                    return; // просили для лиги, которая уже не выбрана
                }
                let waiting = matches!(self.panel.state, State::Idle) || matches!(self.panel.state, State::Fail(_)) && self.panel.item.as_ref().is_some_and(eval::on_exchange);
                if self.market.len() == 0 && self.visible && self.panel.item.is_some() && waiting {
                    self.panel.state = State::Fail(format!("Не удалось загрузить цены биржи: {e}"));
                }
            }
            Reply::Icons => self.marks.draw(),
            Reply::Update(n) => return self.news(n),
            Reply::Leagues(l) => {
                if !l.is_empty() {
                    self.leagues = l;
                    self.sync_tray_menu();
                }
            }
            Reply::Affixes(s) => {
                self.affixes_due = false;
                match s {
                    Some(s) => {
                        let (all, taken) = (s.list.len(), self.store.merge(s, net::now()));
                        log(&format!("важность с сайта: классов {all}, взято {taken}"));
                        if taken > 0 {
                            let _ = std::fs::write(config::dir().join("market.cache"), self.store.save());
                        }
                    }
                    None => log("важность с сайта: файла нет, работает встроенный список"),
                }
                // предмет на экране ждал этого файла: пересчитать важность по нему
                if self.visible && !self.panel.picking() && self.panel.item.is_some() && !matches!(self.panel.state, State::Exchange(_) | State::Approx(_)) {
                    self.reweigh();
                }
            }
            Reply::Copied { seq, text, book, at, from_game } => {
                if self.copying.map(|c| c.0) != Some(seq) {
                    return;
                }
                self.copying = None;
                #[cfg(feature = "demo")]
                let text = std::env::var("DEMO_ITEM").ok().and_then(|f| std::fs::read_to_string(f).ok()).ok_or(String::from("нет файла")).or(text);
                let fg = unsafe { GetForegroundWindow() };
                if fg != self.seen {
                    self.foreground();
                }
                if from_game && !self.panel.pinned && !is_game(fg) {
                    return;
                }
                match text {
                    Err(why) => self.list(book, at, why),
                    ok => self.finish_check(ok, Some(at), false),
                }
                return;
            }
            Reply::UnidMatch(gen, res) => {
                let Some(pending) = self.pending_unid.take().filter(|p| p.gen == gen) else { return };
                if self.from_game && !self.panel.pinned && !is_game(unsafe { GetForegroundWindow() }) {
                    if !self.visible {
                        unsafe { SetTimer(Some(self.hwnd), T_REST, REST_MS, None) };
                    }
                    return;
                }
                let ranked = if res.ranked.is_empty() { pending.candidates } else { res.ranked };
                self.reset_panel();
                self.refresh_prices(false);
                self.ask_quotes();
                self.ask_maps();
                self.panel.league = self.league();
                if let Some(idx) = res.auto.filter(|&i| i < ranked.len()) {
                    let applied = crate::unid::apply(self.pack, &pending.raw, &ranked[idx]);
                    log(&format!("неопознанный уник (авто): {} / {}", applied.name, applied.base_en));
                    self.panel.unid = Some(crate::unid::Picker::new(
                        pending.raw,
                        Some((pending.at.x, pending.at.y)),
                        pending.cell_px,
                        ranked,
                        Some(idx),
                        Some(idx),
                        crate::unid::Origin::Auto,
                        false,
                        res.visual_ranked,
                    ));
                    self.panel.item = Some(applied);
                    self.panel.plan = None;
                    self.replan();
                    if self.memory_applied() || !self.approx_item() {
                        self.search();
                    }
                } else {
                    self.panel.unid = Some(crate::unid::Picker::new(
                        pending.raw,
                        Some((pending.at.x, pending.at.y)),
                        pending.cell_px,
                        ranked,
                        None,
                        None,
                        crate::unid::Origin::Pending,
                        true,
                        res.visual_ranked,
                    ));
                    self.panel.item = None;
                    self.panel.plan = None;
                }
                self.show();
                return;
            }
            Reply::Scan(gen, r, bar, card_right) => {
                if gen == self.panel.gen && (!self.from_game || self.panel.pinned || is_game(unsafe { GetForegroundWindow() })) {
                    self.listed(r, bar, card_right);
                }
                return;
            }
            Reply::Nothing(gen, why) => {
                if gen == self.panel.gen && (!self.from_game || self.panel.pinned || is_game(unsafe { GetForegroundWindow() })) {
                    self.nothing(why);
                }
                return;
            }
            Reply::Ritual(gen, kind, seen, at) => {
                if gen == self.panel.gen && (!self.from_game || self.panel.pinned || is_game(unsafe { GetForegroundWindow() })) {
                    self.ritual(kind, seen, at);
                }
                return;
            }
            Reply::Waters(gen, res, card) => {
                if gen == self.panel.gen && (!self.from_game || self.panel.pinned || is_game(unsafe { GetForegroundWindow() })) {
                    self.waters(res, card);
                }
                return;
            }
            Reply::Quotes(q, v2_missing) => {
                self.quotes_due = false;
                if let Some(miss) = v2_missing {
                    self.quotes_v2_missing = miss;
                }
                match q {
                    Some(q) => {
                        log(&format!("цены уникальных вещей с сайта: {}", q.len()));
                        self.quotes.merge(q, net::now());
                        self.save_quotes();
                    }
                    None => {
                        log("цены уникальных вещей: сайт молчит, остаются прежние");
                        // через две минуты можно спросить снова, а не через полчаса
                        self.asked_quotes = (net::now() + 120).saturating_sub(self.quotes_every());
                    }
                }
                self.reprice_list();
                if self.panel.hunt == Hunt::Site {
                    self.hunt_trade();
                }
            }
            Reply::Maps(s) => {
                self.maps_due = false;
                match s {
                    Some(s) => {
                        let (all, taken) = (s.len(), self.maps.merge(s, net::now()));
                        log(&format!("рынок карт с сайта: лиг {all}, обновлено {taken}"));
                        if self.maps.get(&self.league()).is_some() {
                            self.maps_fast_tries = 0;
                        }
                        if taken > 0 {
                            self.save_maps();
                        }
                    }
                    None => {
                        log("рынок карт с сайта: сайт молчит, остаются прежние данные");
                        let wait = self.maps_every();
                        self.asked_maps = (net::now() + wait).saturating_sub(wait);
                    }
                }
            }
            Reply::Surfaces { profiles, maps, tablets } => {
                if let Some(p) = profiles {
                    Self::save_cache_atomic("uniques_profiles.cache", p.save());
                    self.profiles = p;
                }
                if let Some(m) = maps {
                    Self::save_cache_atomic("maps_surface.cache", m.save());
                    self.maps_surface = m;
                }
                if let Some(t) = tablets {
                    Self::save_cache_atomic("tablets_surface.cache", t.save());
                    self.tablets_surface = t;
                }
            }
            Reply::Named(league, name, r) => {
                self.named(league, name, r);
                self.helper_sync_learned();
            }
            Reply::Waiting(gen, wait) => {
                if gen != self.panel.gen || !self.visible || !matches!(self.panel.state, State::Busy) {
                    return;
                }
                self.panel.pace_until = Some(Instant::now() + wait);
                self.panel.net_waited = 0;
            }
            Reply::Searching(gen) => {
                if gen != self.panel.gen || !self.visible || !matches!(self.panel.state, State::Busy) {
                    return;
                }
                self.panel.pace_until = None;
                self.net_busy = net::now();
                self.panel.net_waited = 0;
            }
            Reply::Search(gen, Err(Trouble::Limit(t))) => {
                self.panel.limit = Some(t);
                unsafe { SetTimer(Some(self.hwnd), T_LIMIT, 1000, None) };
                self.sync_tray_menu();
                if gen != self.panel.gen || !self.visible {
                    return;
                }
                self.panel.pace_until = None;
                // «Показать ещё» упёрлось в лимит: найденное остаётся на экране
                self.panel.more = More::Ready;
                if !matches!(self.panel.state, State::Done(..)) {
                    self.panel.state = State::Limit;
                }
            }
            Reply::Search(gen, r) => {
                self.helper_sync_learned();
                if gen != self.panel.gen || !self.visible {
                    log(&format!("ответ {gen} уже не нужен"));
                    return;
                }
                self.panel.pace_until = None;
                match r {
                    Ok(f) => self.finish(f),
                    // «Показать ещё» не вышло: найденная цена остаётся, повторить можно той же кнопкой
                    Err(Trouble::Other(_)) if matches!(self.panel.state, State::Done(..)) => self.panel.more = More::Failed,
                    Err(Trouble::Other(e)) => self.panel.state = State::Fail(e),
                    Err(Trouble::Ask) => self.panel.state = State::Ask,
                    Err(Trouble::Limit(_)) => {}
                }
            }
            Reply::HelperReady { gen, learned, ready, ip_usage } => {
                self.on_helper_ready(gen, learned, ready, ip_usage);
                return;
            }
            Reply::HelperLearnDone { gen, res } => {
                self.on_helper_learn_done(gen, res);
                return;
            }
            Reply::HelperTask { gen, res, retry_after } => {
                self.on_helper_task(gen, res, retry_after);
                return;
            }
            Reply::HelperStepDone { gen, res } => {
                self.on_helper_step_done(gen, res);
                return;
            }
            Reply::HelperReport { gen, lease_id, res } => {
                self.on_helper_report(gen, lease_id, res);
                return;
            }
            Reply::ObserveDone { status, retry_after } => {
                self.observe.on_result(status, retry_after, Instant::now());
                return;
            }
        }
        self.redraw();
    }

    // ------------------------------------------------------------------ клавиши и окно игры
    fn foreground(&mut self) {
        let f = unsafe { GetForegroundWindow() };
        if f != self.game {
            if let Ok(mut g) = self.price_gate.lock() { g.invalidate(); }
        }
        if f.is_invalid() {
            return; // фокус как раз переходит, решим по следующему событию
        }
        self.seen = f;
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(f, Some(&mut pid)) };
        let mine = pid == unsafe { GetCurrentProcessId() };
        if is_game(f) {
            self.game = f;
            self.sync_exped_game_rect();
        }
        let editing = self.tray_menu.editing_keys();
        self.relic_keys(!editing && is_game(f) && self.exped_ui.editable());
        let want = !editing && (!self.cfg.only_in_game || is_game(f) || (mine && self.hot));
        if want != self.hot {
            unsafe {
                if want {
                    if let Some((m, k)) = input::parse_hotkey(&self.cfg.hotkey) {
                        self.hot = RegisterHotKey(Some(self.hwnd), HOT_CHECK, m, k).is_ok();
                        if !self.hot && !self.warned {
                            self.warned = true;
                            self.balloon("Клавиша занята", &format!("{} уже использует другая программа. Закрой её или смени клавишу в настройках.", self.cfg.hotkey));
                        }
                    }
                } else {
                    let _ = UnregisterHotKey(Some(self.hwnd), HOT_CHECK);
                    self.hot = false;
                }
            }
        }
        let want_exped = !editing && (!self.cfg.only_in_game || is_game(f) || (mine && self.exped_hot));
        if want_exped != self.exped_hot {
            unsafe {
                if want_exped {
                    if let Some((m, k)) = input::parse_hotkey(&self.exped_ui.cfg.hotkey) {
                        self.exped_hot = RegisterHotKey(Some(self.hwnd), HOT_EXPED, m, k).is_ok();
                        if !self.exped_hot && !self.exped_warned {
                            self.exped_warned = true;
                            self.balloon("Клавиша экспедиции занята", &format!("{} уже используется другой программой. Открой «Горячие клавиши» в трее.", self.exped_ui.cfg.hotkey));
                        }
                    }
                } else {
                    let _ = UnregisterHotKey(Some(self.hwnd), HOT_EXPED);
                    self.exped_hot = false;
                }
            }
        }
        if is_game(f) {
            self.from_game = true; // окно на экране вместе с игрой: дальше оно живёт только с ней
            if !self.front {
                self.front = true;
                // щелчок, которым вернулись в игру, окно не закрывает
                self.press = input::down(VK_LBUTTON);
                unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) };
            }
        } else if !mine {
            self.front = false;
        }
        self.seat();
        self.exped_ui.seat(self.game, self.front, self.hwnd);
        self.sync_exped_rects();
    }

    fn sync_exped_game_rect(&self) {
        if self.game.is_invalid() {
            return;
        }
        let Some(w) = &self.exped_worker else { return };
        unsafe {
            let mut r = RECT::default();
            let mut pt = POINT::default();
            if GetClientRect(self.game, &mut r).is_ok() && ClientToScreen(self.game, &mut pt).as_bool() {
                let gr = RECT { left: pt.x, top: pt.y, right: pt.x + (r.right - r.left), bottom: pt.y + (r.bottom - r.top) };
                w.send(exped_worker::ExpedCmd::DisplayChanged { game_hwnd: self.game.0 as isize, game_rect: gr });
            }
        }
    }

    fn sync_exped_rects(&self) {
        let Some(w) = &self.exped_worker else { return };
        let panel_rect = self.visible.then_some(crate::exped_vision::ExcludeRect {
            x0: self.pos.0,
            y0: self.pos.1,
            x1: self.pos.0 + self.size.0,
            y1: self.pos.1 + self.size.1,
        });
        w.send(exped_worker::ExpedCmd::OverlayRects([
            self.exped_ui.screen_rect(),
            panel_rect,
            self.marks.screen_rect(),
            self.exped_ui.tip_screen_rect(),
            None,
        ]));
    }

    fn relic_keys(&mut self, on: bool) {
        if on == self.relic_keys { return; }
        self.relic_keys = on;
        self.marks.expedition(on);
        if !on {
            if let Some(w) = &self.exped_worker { w.send(exped_worker::ExpedCmd::Cancel); }
            for id in HOT_RELIC..=HOT_RELIC + 2 {
                let _ = unsafe { UnregisterHotKey(Some(self.hwnd), id) };
            }
            return;
        }
        let key = self.exped_ui.cfg.scan.clone();
        self.exped_ui.scan_label.clear();
        for candidate in [key.as_str(), "F7", "F6"] {
            let Some((mods, code)) = input::parse_hotkey(candidate) else { continue };
            // Резервная клавиша не должна занимать назначение другого действия.
            if candidate != key && [&self.exped_ui.cfg.add, &self.exped_ui.cfg.pick, &self.cfg.hotkey, &self.exped_ui.cfg.hotkey]
                .iter().any(|v| input::parse_hotkey(v) == Some((mods, code))) { continue; }
            if let Err(err) = unsafe { RegisterHotKey(Some(self.hwnd), HOT_RELIC, mods, code) } {
                log(&format!("Экспедиция · {candidate} недоступна ({err})"));
                continue;
            }
            self.exped_ui.scan_label = candidate.to_owned();
            break;
        }
        for (id, name) in [(1, self.exped_ui.cfg.add.clone()), (2, self.exped_ui.cfg.pick.clone())] {
            let Some((mods, code)) = input::parse_hotkey(&name) else { continue };
            if unsafe { RegisterHotKey(Some(self.hwnd), HOT_RELIC + id, mods, code) }.is_err() {
                self.balloon("Экспедиция", &format!("{name} занято. Открой «Горячие клавиши» в трее."));
            }
        }
        self.exped_ui.redraw();
    }

    fn scan_relic(&mut self, action: crate::exped::collection::Action, middle: bool) {
        let mut pt = POINT::default();
        if !self.relic_keys || !self.exped_ui.editable() || self.tray_menu.is_open()
            || unsafe { GetForegroundWindow() != self.game || GetCursorPos(&mut pt).is_err() } {
            return;
        }
        self.sync_exped_game_rect();
        self.sync_exped_rects();
        if let Some(w) = &self.exped_worker {
            let action = self.exped_ui.scan_action(action);
            self.exped_ui.scan_count += 1;
            let key = if middle { "СКМ" } else { &self.exped_ui.scan_label };
            log(&format!("Экспедиция · снимок #{} · {key}", self.exped_ui.scan_count));
            w.send(exped_worker::ExpedCmd::Scan { action, x: pt.x, y: pt.y, at: Instant::now() });
        }
    }

    fn toggle_expedition(&mut self) {
        self.sync_exped_game_rect();
        if let Some(w) = &self.exped_worker {
            w.send(exped_worker::ExpedCmd::Toggle);
        }
    }

    fn release_bindings(&mut self) {
        unsafe {
            if self.hot {
                let _ = UnregisterHotKey(Some(self.hwnd), HOT_CHECK);
            }
            if self.exped_hot {
                let _ = UnregisterHotKey(Some(self.hwnd), HOT_EXPED);
            }
        }
        self.hot = false;
        self.warned = false;
        self.exped_hot = false;
        self.exped_warned = false;
        self.relic_keys(false);
    }

    fn reload(&mut self) {
        let mut wanted_channel = None;
        self.cfg = match Config::load() {
            // файл занят: остаёмся с тем, что было
            c if c.unread => {
                self.balloon("Настройки не прочитались", "Файл settings.ini занят другой программой. Закрой её и нажми «Перечитать настройки».");
                Config { unread: true, ..self.cfg.clone() }
            }
            mut c => {
                if c.channel != self.channel {
                    wanted_channel = Some(c.channel);
                    c.channel = self.channel;
                }
                c
            }
        };
        self.refresh_channel_state();
        if !self.cfg.share {
            self.observe.clear();
        }
        self.release_bindings();
        if let Some(w) = &self.exped_worker { w.send(exped_worker::ExpedCmd::Pause); }
        self.exped_ui.cfg = exped_ui::ExpedCfg::load();
        self.refresh_book_reader();

        if let Some(w) = &self.exped_worker {
            w.send(exped_worker::ExpedCmd::SetLang(self.exped_ui.cfg.lang));
            w.send(exped_worker::ExpedCmd::SetDebug(self.exped_ui.cfg.debug));
            w.send(exped_worker::ExpedCmd::SetDebugUpload {
                on: self.exped_ui.cfg.debug_upload,
                site: self.cfg.site.clone(),
            });
        }
        if input::parse_hotkey(&self.cfg.hotkey).is_none() {
            self.balloon("Не понял горячую клавишу", "Включил Alt+E. Примеры: Alt+E, Ctrl+D, F4.");
            self.cfg.hotkey = "Alt+E".into();
        }
        self.panel.hotkey = self.cfg.hotkey.clone();
        self.sync_display_surface();
        self.foreground();
        self.switched();
        if !self.cfg.share || self.cfg.site.is_empty() {
            self.helper_cancel(true);
        }
        self.refresh_prices(true);
        self.sync_tray_menu();
        self.redraw();
        if let Some(ch) = wanted_channel {
            self.switch_channel(ch);
        }
    }

    // ------------------------------------------------------------------ трей
    fn tray(&self, msg: NOTIFY_ICON_MESSAGE, text: Option<(&str, &str)>) {
        unsafe {
            let mut n = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_TRAY, ..Default::default() };
            n.hIcon = icon();
            let put = |d: &mut [u16], s: &str| {
                let max = d.len() - 1;
                for (a, b) in d[..max].iter_mut().zip(s.encode_utf16()) {
                    *a = b
                }
            };
            put(&mut n.szTip, &format!("WraeScope ({}): {} над предметом", self.channel.short(), self.cfg.hotkey));
            if let Some((t, b)) = text {
                n.uFlags |= NIF_INFO;
                n.dwInfoFlags = NIIF_INFO;
                put(&mut n.szInfoTitle, t);
                put(&mut n.szInfo, b);
            }
            if !Shell_NotifyIconW(msg, &n).as_bool() && text.is_some() {
                log("не удалось показать уведомление Windows в трее");
            }
        }
    }

    fn balloon(&self, t: &str, b: &str) {
        self.tray(NIM_MODIFY, Some((t, b)));
    }

    fn build_menu_snap(&self) -> MenuSnap {
        let cur = self.league();
        let mut leagues = Vec::with_capacity(self.leagues.len() + 1);
        if !cur.is_empty() && !self.leagues.iter().any(|l| l.trim() == cur) {
            leagues.push(cur.clone());
        }
        for l in &self.leagues {
            let trimmed = l.trim();
            if !trimmed.is_empty() && !leagues.iter().any(|x| x == trimmed) {
                leagues.push(trimmed.to_string());
            }
        }
        let other_ready = std::env::current_exe().ok().is_some_and(|e| crate::update::has_channel_exe(&e, self.channel.other()));
        let (area, mon_dpi) = if self.visible && self.frame.2 > 0 && self.frame.3 > 0 {
            let rect = RECT { left: self.frame.0, top: self.frame.1, right: self.frame.0 + self.frame.2, bottom: self.frame.1 + self.frame.3 };
            let (mut dx, mut dy) = (96, 96);
            unsafe {
                let mon = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
                let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            }
            (rect, dx)
        } else {
            self.area()
        };
        MenuSnap {
            bindings: hotkeys::Bindings::from_config(&self.cfg, &self.exped_ui.cfg),
            channel: self.channel,
            version_text: crate::update::VERSION.to_string(),
            source_enabled: crate::update::source().is_some(),
            fresh: self.panel.fresh,
            has_release: self.release.is_some(),
            checking_update: self.checking_update,
            switching: self.panel.switching.clone(),
            other_ready,
            league_cur: cur,
            league_auto: self.cfg.league.is_empty(),
            leagues,
            wait_secs: self.panel.wait(),
            autostart: autostart(None),
            display: self.cfg.display(),
            screen_info: ((area.right - area.left).max(1), (area.bottom - area.top).max(1), mon_dpi),
            overlay_visible: self.visible,
            book_prices: self.exped_ui.cfg.book_prices,
            wraemap: self.exped_ui.cfg.wraemap,
            helper_on: self.helper_state.enabled,
            helper_status: self.helper_status_text(),
            helper: self.build_helper_snap(),
        }
    }

    fn open_tray_menu(&mut self, view: MenuView, from_overlay: bool) {
        if let Some(w) = &self.exped_worker { w.send(exped_worker::ExpedCmd::Cancel); }
        if self.panel.edit.is_some() {
            self.commit(false);
            self.redraw();
        }
        let snap = self.build_menu_snap();
        if snap.wait_secs > 0 {
            unsafe { SetTimer(Some(self.hwnd), T_LIMIT, 1000, None) };
        }
        let return_game = if self.front { self.game } else { HWND::default() };
        self.tray_menu.open(snap, view, from_overlay, return_game);
    }

    fn sync_tray_menu(&mut self) {
        if !self.tray_menu.is_open() {
            return;
        }
        let snap = self.build_menu_snap();
        if snap.wait_secs > 0 {
            unsafe { SetTimer(Some(self.hwnd), T_LIMIT, 1000, None) };
        }
        self.tray_menu.sync(snap, false);
    }

    fn sync_tray_menu_tick(&mut self) {
        if !self.tray_menu.is_open() {
            return;
        }
        let snap = self.build_menu_snap();
        self.tray_menu.sync(snap, true);
    }

    fn handle_menu_event(&mut self, ev: MenuEvent) {
        match ev {
            MenuEvent::KeysChanged(keys) => {
                // Возврат фокуса игре мог успеть зарегистрировать старые сочетания.
                self.release_bindings();
                keys.apply(&mut self.cfg, &mut self.exped_ui.cfg);

                self.panel.hotkey = self.cfg.hotkey.clone();
                self.exped_ui.scan_label = self.exped_ui.cfg.scan.clone();
                self.tray(NIM_MODIFY, None);
                self.exped_ui.redraw();
                self.redraw();
            }
            MenuEvent::KeysFocus => {
                if self.tray_menu.editing_keys() {
                    self.free_esc();
                } else if self.visible && !self.behind {
                    self.take_esc();
                }
                self.foreground();
            }
            MenuEvent::Closed => {
                // Снимаем старые биты 0x0001 клавиш, чтобы закрытие меню не спрятало оверлей.
                unsafe {
                    let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
                    let _ = GetAsyncKeyState(VK_ESCAPE.0 as i32);
                    let _ = GetAsyncKeyState(VK_SPACE.0 as i32);
                }
                self.press = input::down(VK_LBUTTON);
                self.marks.reset_keys();
                if !self.visible {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), T_LIMIT);
                    }
                }
            }
            MenuEvent::Act(act) => self.exec_menu_act(act),
        }
    }

    fn exec_menu_act(&mut self, act: MenuAct) {
        let cur = self.league();
        unsafe {
            match act {
                MenuAct::CheckClipboard => self.check(true),
                MenuAct::ToggleExpedition => self.toggle_expedition(),
                MenuAct::ToggleWraemap => {
                    let on = !self.exped_ui.cfg.wraemap;
                    if let Err(e) = exped_ui::ExpedCfg::save_wraemap(on) {
                        self.balloon("WraeMap", &format!("Не удалось сохранить настройку: {e}"));
                        return;
                    }
                    // Выбор для следующего запуска. Текущая коллекция продолжает работать как прежде.
                    self.exped_ui.cfg.wraemap = on;
                    self.sync_tray_menu();
                }
                MenuAct::ToggleBookPrices => {
                    let on = !self.exped_ui.cfg.book_prices;
                    if on && MessageBoxW(Some(self.hwnd),
                        w!("В Большой экспедиции при открытой коллекции WraeScope читает зону и seed из Client.txt и координаты клика. Через 250 мс после отпускания ЛКМ на игровом поле делается один снимок окна игры, даже при клике мимо реликта. В кадр могут попасть чат и другие окна.\n\nЕсли клик пришёлся на табличку или камень под ней и слева открыта книга, программа покажет цены из кэша. Кадр не сохраняется и не отправляется. Буфер и ввод игры не используются. Допустимость задержки GGG не подтверждена. При подрыве закройте коллекцию, если распознавание не остановилось.\n\nВключить цены по клику?"),
                        w!("Большая экспедиция"), MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2) != IDYES {
                        return;
                    }
                    if let Err(e) = exped_ui::ExpedCfg::save_book_prices(on) {
                        self.balloon("Цены по клику", &format!("Не удалось сохранить настройку: {e}"));
                        return;
                    }
                    self.exped_ui.cfg.book_prices = on;
                    if let Some(w) = &self.exped_worker {
                        if !on { w.send(exped_worker::ExpedCmd::Pause); }
                        else if self.exped_ui.editable() {
                            self.refresh_book_reader();
                        }
                    }
                    if !on && self.click_prices.is_some() { self.unmark(); }
                }
                MenuAct::OpenSettings => open(&config::path().to_string_lossy()),
                MenuAct::Reload => self.reload(),
                MenuAct::ToggleAutostart => {
                    let next = !autostart(None);
                    if !autostart(Some(next)) {
                        self.balloon("Автозапуск", "Не удалось изменить запись автозапуска в реестре Windows.");
                    }
                    self.sync_tray_menu();
                }
                MenuAct::Exit => drop(PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))),
                MenuAct::Update => self.upgrade(),
                MenuAct::CheckUpdate => {
                    if upgrade::check(self.hwnd, self.channel, true) {
                        self.checking_update = true;
                        self.sync_tray_menu();
                    }
                }
                MenuAct::SwitchChannel(ch) => self.switch_channel(ch),
                MenuAct::DismissSwitchError => {
                    if matches!(self.panel.switching, ui::Switch::Failed(..)) {
                        self.panel.switching = ui::Switch::Idle;
                        self.refresh_channel_state();
                        self.sync_tray_menu();
                        self.redraw();
                    }
                }
                MenuAct::ResetLimit => self.reset_trade_limit(),
                MenuAct::ToggleHelper => self.helper_toggle(),
                MenuAct::ClearHelperHistory => {
                    self.helper_state.clear_history();
                    self.helper_state.save(&config::dir());
                    self.sync_tray_menu();
                }
                MenuAct::SetLeague(choice) => {
                    self.cfg.league = choice.unwrap_or_default();
                    self.cfg.save();
                    if self.league() != cur {
                        if let Some(p) = &mut self.panel.plan {
                            p.chosen = false;
                        }
                    }
                    self.switched();
                    self.refresh_prices(true);
                    self.redraw();
                }
                MenuAct::SetDisplay { cfg, save } => {
                    self.cfg.apply_display(cfg);
                    if save {
                        self.cfg.save();
                    }
                    self.sync_display_surface();
                    if self.visible {
                        self.redraw();
                    }
                    if save {
                        self.sync_tray_menu();
                    }
                }
            }
        }
    }
    /// Вручную сбросить таймер и счётчики блокировки trade2 (например, при смене IP или снятии лимита раньше).
    fn reset_trade_limit(&mut self) {
        let had = self.panel.wait();
        self.panel.limit = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_LIMIT);
        }
        if matches!(self.panel.hunt, Hunt::Fail(_)) {
            self.panel.hunt = Hunt::None;
        }
        if matches!(self.panel.state, State::Ask) {
            self.panel.state = State::Limit;
        }
        let _ = self.net.trade.send(TradeJob::ResetLimit);
        self.helper_learned = false;
        self.helper_ip_usage = None;
        self.helper_cancel(true);
        log(&format!("сброс таймера блокировки trade2 из меню (оставалось {had} с)"));
        self.sync_tray_menu();
        self.redraw();
        self.balloon("Таймер блокировки сброшен", "Ограничение запросов trade2 снято. Можно искать снова.");
    }

    // ------------------------------------------------------------------ помощник базы уников
    fn helper_active_lease(&self) -> Option<String> {
        match &self.helper_phase {
            HelpPhase::RunningStep { task, .. } | HelpPhase::Reporting { task, .. } => Some(task.lease_id.clone()),
            _ => None,
        }
    }

    fn helper_arm(&self, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), T_HELPER, ms.clamp(1_000, 60_000), None);
        }
    }

    fn helper_disarm(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_HELPER);
        }
    }

    fn helper_release(&self, lease_id: String) {
        if lease_id.is_empty() || self.cfg.site.is_empty() {
            return;
        }
        let _ = self.net.helper.send(HelperJob::Release {
            site: self.cfg.site.clone(),
            lease_id,
            client_id: self.helper_state.client_id.clone(),
        });
    }

    fn helper_cancel(&mut self, release_lease: bool) {
        self.helper_gen = self.helper_gen.wrapping_add(1);
        let _ = self.net.trade.send(TradeJob::CancelHelp);
        let prev = std::mem::replace(&mut self.helper_phase, HelpPhase::Idle);
        if release_lease {
            if let HelpPhase::RunningStep { task, .. } | HelpPhase::Reporting { task, .. } = prev {
                self.helper_release(task.lease_id);
            }
        }
        if self.helper_state.enabled {
            self.helper_arm(10_000);
        } else {
            self.helper_disarm();
        }
        self.sync_tray_menu();
    }

    fn helper_user_activity(&mut self) {
        self.last_user_activity = Instant::now();
        let was_slow = !self.helper_user_seen;
        self.helper_user_seen = true;
        if !matches!(self.helper_phase, HelpPhase::Idle) {
            self.helper_cancel(true);
        } else if was_slow {
            self.sync_tray_menu();
        }
    }

    fn build_helper_snap(&self) -> tray_menu::HelperSnap {
        let now_u = net::now();
        let backoff_mins = if now_u < self.helper_state.backoff_until_unix {
            ((self.helper_state.backoff_until_unix - now_u) + 59) / 60
        } else {
            0
        };
        let slow_mode = !self.helper_user_seen;
        let mode_label = if slow_mode {
            format!("до Alt+E: 2× медл. ({}с / {}м)", helper::step_gap_secs(false), helper::task_delay_secs(None, false) / 60)
        } else {
            format!("обычный ({}с / {}м)", helper::step_gap_secs(true), helper::task_delay_secs(None, true) / 60)
        };
        let entries = self
            .helper_state
            .history
            .iter()
            .map(|e| {
                let is_gem = e.kind == "gem";
                let title = if is_gem {
                    crate::uniq::gem(&e.name)
                        .and_then(|(b, lvl)| {
                            let ru = self.pack.item(crate::pack::Ns::Gem, b).map(|x| x.ru)?;
                            Some(lvl.map_or_else(|| ru.to_string(), |l| format!("{ru} ({l})")))
                        })
                        .unwrap_or_else(|| e.name.clone())
                } else {
                    self.pack
                        .item(crate::pack::Ns::Unique, &e.name)
                        .map(|x| x.ru.to_string())
                        .unwrap_or_else(|| e.name.clone())
                };
                tray_menu::HelperEntrySnap {
                    ts: e.ts,
                    title,
                    en_name: e.name.clone(),
                    is_gem,
                    league: e.league.clone(),
                    status: e.status.clone(),
                    note: e.note.clone(),
                    steps: e.steps.clone(),
                }
            })
            .collect();
        tray_menu::HelperSnap {
            enabled: self.helper_state.enabled,
            status: self.helper_status_text(),
            mode_label,
            slow_mode,
            learned: self.helper_learned,
            today: self.helper_state.today(now_u),
            hits_6h: self.helper_state.hits_in_6h(now_u),
            cap_6h: self.helper_effective_cap(),
            ip_usage: self.helper_ip_usage,
            backoff_mins,
            now_unix: now_u,
            entries,
        }
    }

    fn helper_record_entry(
        &mut self,
        task: &TaskSpec,
        status: &str,
        note: String,
        steps: Vec<helper::HelperStepInfo>,
    ) {
        let display_name = task.item_name.as_deref().unwrap_or(&task.name).to_string();
        self.helper_state.push_history(helper::HelperLogEntry {
            ts: net::now(),
            name: display_name,
            kind: task.kind.clone(),
            league: task.league.clone(),
            status: status.to_string(),
            note,
            steps,
        });
        self.helper_state.save(&config::dir());
    }

    fn helper_sync_learned(&self) {
        if !self.helper_learned || self.helper_state.enabled {
            let _ = self.net.trade.send(TradeJob::HelpProbe { gen: 0, steps_left: 2 });
        }
    }

    fn observe_flush(&mut self, now_i: Instant) {
        if !self.cfg.share {
            self.observe.clear();
            return;
        }
        if self.cfg.site.is_empty() || !matches!(self.helper_phase, HelpPhase::Idle) {
            return;
        }
        if let Some(batch) = self.observe.take_batch(now_i) {
            let _ = self.net.helper.send(HelperJob::Observe {
                site: self.cfg.site.clone(),
                path: batch.domain.endpoint(),
                body: batch.body,
            });
        }
    }

    fn helper_effective_cap(&self) -> usize {
        HelperState::effective_cap_6h(self.helper_ip_usage.map(|(_, m)| m))
    }

    fn helper_toggle(&mut self) {
        self.helper_state.enabled = !self.helper_state.enabled;
        if self.helper_state.enabled {
            self.helper_next_at = Instant::now();
            self.helper_sync_learned();
            self.helper_arm(2_000);
            log("помощник базы: включён");
        } else {
            self.helper_cancel(true);
            log("помощник базы: выключен");
        }
        self.helper_state.save(&config::dir());
        self.sync_tray_menu();
    }

    fn helper_status_text(&self) -> String {
        let now_u = net::now();
        let today = self.helper_state.today(now_u);
        if !self.helper_state.enabled {
            return "выкл".into();
        }
        if !self.cfg.share || self.cfg.site.is_empty() {
            return "откл. (share=0)".into();
        }
        if self.site_league.is_empty() || self.league() != self.site_league {
            return "другая лига".into();
        }
        if now_u < self.helper_state.backoff_until_unix {
            let mins = ((self.helper_state.backoff_until_unix - now_u) + 59) / 60;
            return format!("пауза {mins}м");
        }
        let hits = self.helper_state.hits_in_6h(now_u);
        if hits >= self.helper_effective_cap() {
            return format!("лимит 6ч · {today} сег.");
        }
        if matches!(self.helper_phase, HelpPhase::Learning) {
            return "тест лимитов".into();
        }
        if !self.helper_learned {
            return "ждёт теста лимитов".into();
        }
        if let Some((u, m)) = self.helper_ip_usage {
            if (u + 2) * 2 > m {
                return format!("лимит IP {u}/{m}");
            }
        }
        let slow = if self.helper_user_seen { "" } else { " · медл." };
        match self.helper_phase {
            HelpPhase::RunningStep { .. } | HelpPhase::Reporting { .. } | HelpPhase::FetchingTask => {
                if today > 0 { format!("работает{slow} · {today} сег.") } else { format!("работает{slow}") }
            }
            _ => {
                if today > 0 { format!("ждёт{slow} · {today} сег.") } else { format!("ждёт{slow}") }
            }
        }
    }

    fn helper_eligible(&mut self, now_u: u64, now_i: Instant, need_steps: usize) -> bool {
        self.helper_state.enabled
            && self.cfg.share
            && !self.cfg.site.is_empty()
            && !self.site_league.is_empty()
            && self.league() == self.site_league
            && !self.visible
            && !matches!(self.panel.state, State::Busy)
            && self.panel.more != More::Busy
            && matches!(self.panel.hunt, Hunt::None)
            && self.panel.wait() == 0
            && self.copying.is_none()
            && self.pending_unid.is_none()
            && now_i.saturating_duration_since(self.last_user_activity) >= Duration::from_secs(helper::USER_IDLE_SECS)
            && self.helper_state.can_spend_cap(need_steps, self.helper_effective_cap(), now_u)
    }

    fn helper_dispatch_step(&mut self) {
        let now_u = net::now();
        let now_i = Instant::now();
        let (steps_left, lease_ok) = match &self.helper_phase {
            HelpPhase::RunningStep { pending, lease_until, in_flight: false, .. } if !pending.is_empty() => (
                pending.len(),
                lease_until.saturating_duration_since(now_i) >= Duration::from_secs(helper::MIN_LEASE_REM_SECS),
            ),
            _ => return,
        };
        if !lease_ok || !self.helper_eligible(now_u, now_i, steps_left) {
            self.helper_cancel(true);
            return;
        }
        let HelpPhase::RunningStep { task, pending, current_step, in_flight, .. } = &mut self.helper_phase else {
            return;
        };
        let step = pending.remove(0);
        *current_step = Some(step.clone());
        let query = helper::build_trade_query(task, &step);
        let league = task.league.clone();
        let lease_id = task.lease_id.clone();
        *in_flight = true;
        // Фиксируем расход бюджета на диске ДО отправки запроса в trade2.
        self.helper_state.record_hit(now_u);
        if helper::is_p5_slot(&step.slot) {
            self.helper_state.record_p5_hit(now_u);
        }
        self.helper_state.save(&config::dir());
        let _ = self.net.trade.send(TradeJob::HelpStep {
            gen: self.helper_gen,
            league,
            slot: step.slot,
            lease_id,
            query,
            steps_left,
        });
        self.sync_tray_menu();
    }

    fn helper_tick(&mut self) {
        if !self.helper_state.enabled {
            self.helper_disarm();
            return;
        }
        let now_u = net::now();
        let now_i = Instant::now();
        match &self.helper_phase {
            HelpPhase::Idle => {
                self.observe_flush(now_i);
                let need = if self.helper_learned { 2 } else { 1 };
                if now_i < self.helper_next_at || !self.helper_eligible(now_u, now_i, need) {
                    self.helper_arm(15_000);
                    return;
                }
                self.helper_gen = self.helper_gen.wrapping_add(1);
                if !self.helper_learned {
                    self.helper_phase = HelpPhase::Learning;
                    self.helper_state.record_hit(now_u);
                    self.helper_state.save(&config::dir());
                    log("помощник: запуск лёгкого теста лимитов (1 поиск + 1 лот)");
                    let _ = self.net.trade.send(TradeJob::HelpLearn { gen: self.helper_gen, league: self.league() });
                } else {
                    self.helper_phase = HelpPhase::Probing;
                    let _ = self.net.trade.send(TradeJob::HelpProbe { gen: self.helper_gen, steps_left: 2 });
                }
                self.helper_arm(15_000);
                self.sync_tray_menu();
            }
            HelpPhase::RunningStep { in_flight: false, next_step_at, lease_until, .. } => {
                let rem_lease = lease_until.saturating_duration_since(now_i);
                if rem_lease < Duration::from_secs(helper::MIN_LEASE_REM_SECS) {
                    self.helper_cancel(true);
                    return;
                }
                if now_i >= *next_step_at {
                    self.helper_dispatch_step();
                } else {
                    let wait_ms = next_step_at.saturating_duration_since(now_i).as_millis().clamp(1_000, 15_000) as u32;
                    self.helper_arm(wait_ms);
                }
            }
            HelpPhase::RunningStep { in_flight: true, lease_until, .. } | HelpPhase::Reporting { lease_until, .. } => {
                if now_i > *lease_until + Duration::from_secs(30) {
                    self.helper_cancel(false);
                } else {
                    self.helper_arm(10_000);
                }
            }
            HelpPhase::Learning | HelpPhase::Probing | HelpPhase::FetchingTask => {
                self.helper_arm(10_000);
            }
        }
    }

    fn on_helper_learn_done(&mut self, gen: u64, res: Result<(bool, Option<(usize, usize)>), Option<HelperErr>>) {
        if gen != self.helper_gen || !matches!(self.helper_phase, HelpPhase::Learning) {
            return;
        }
        self.helper_phase = HelpPhase::Idle;
        match res {
            Ok((learned, ip_usage)) => {
                self.helper_learned = learned;
                self.helper_ip_usage = ip_usage;
                if learned {
                    let gap = helper::step_gap_secs(self.helper_user_seen);
                    let mode = if self.helper_user_seen { "обычный" } else { "медленный 2×" };
                    log(&format!("помощник: лимиты узнаны ({ip_usage:?}), режим={mode}, пауза {gap} с"));
                    self.helper_next_at = Instant::now() + Duration::from_secs(gap);
                } else {
                    self.helper_next_at = Instant::now() + Duration::from_secs(300);
                }
            }
            Err(None) => {
                self.helper_next_at = Instant::now() + Duration::from_secs(30);
            }
            Err(Some(HelperErr::NotReady)) => {
                self.helper_next_at = Instant::now() + Duration::from_secs(60);
            }
            Err(Some(HelperErr::Backoff { status, retry_after, msg })) => {
                let wait = self.helper_state.apply_backoff(retry_after, net::now());
                self.helper_state.save(&config::dir());
                log(&format!("помощник: тест лимитов status={status} ({msg}), пауза {wait} с"));
            }
            Err(Some(HelperErr::Rejected(msg))) => {
                log(&format!("помощник: тест лимитов отклонён: {msg}"));
                self.helper_next_at = Instant::now() + Duration::from_secs(600);
            }
        }
        self.helper_arm(15_000);
        self.sync_tray_menu();
    }

    fn on_helper_ready(&mut self, gen: u64, learned: bool, ready: bool, ip_usage: Option<(usize, usize)>) {
        self.helper_learned = learned;
        self.helper_ip_usage = ip_usage;
        self.sync_tray_menu();
        if gen == 0 || gen != self.helper_gen || !matches!(self.helper_phase, HelpPhase::Probing) {
            return;
        }
        if !ready || !self.helper_eligible(net::now(), Instant::now(), 2) {
            self.helper_phase = HelpPhase::Idle;
            self.helper_next_at = Instant::now() + Duration::from_secs(if learned { 30 } else { 60 });
            self.helper_arm(15_000);
            return;
        }
        self.helper_phase = HelpPhase::FetchingTask;
        let allow_p5 = self.helper_state.can_allow_p5(self.helper_effective_cap(), net::now());
        let _ = self.net.helper.send(HelperJob::Task {
            gen,
            site: self.cfg.site.clone(),
            league: self.league(),
            client_id: self.helper_state.client_id.clone(),
            allow_p5,
        });
        self.sync_tray_menu();
    }

    fn on_helper_task(&mut self, gen: u64, res: Result<Option<TaskSpec>, String>, retry_after: u64) {
        if gen != self.helper_gen || !matches!(self.helper_phase, HelpPhase::FetchingTask) {
            if let Ok(Some(task)) = res {
                self.helper_release(task.lease_id);
            }
            return;
        }
        match res {
            Ok(Some(mut task)) => {
                if let Err(e) = helper::validate_task(self.pack, &task, &self.league(), &self.site_league) {
                    log(&format!("помощник: отклонил задачу {}: {e}", task.lease_id));
                    self.helper_release(task.lease_id);
                    self.helper_phase = HelpPhase::Idle;
                    self.helper_next_at = Instant::now() + Duration::from_secs(300);
                    self.helper_arm(15_000);
                    self.sync_tray_menu();
                    return;
                }
                if !self.helper_eligible(net::now(), Instant::now(), task.steps.len()) {
                    self.helper_release(task.lease_id);
                    self.helper_phase = HelpPhase::Idle;
                    self.helper_arm(15_000);
                    self.sync_tray_menu();
                    return;
                }
                task.steps.sort_by_key(|s| if s.slot == "low" { 0u8 } else { 1u8 });
                let lease_until = Instant::now() + Duration::from_secs(task.expires_in);
                let pending = task.steps.clone();
                log(&format!("помощник: задача {} ({}, шагов {})", task.lease_id, task.name, pending.len()));
                self.helper_phase = HelpPhase::RunningStep {
                    task,
                    lease_until,
                    pending,
                    current_step: None,
                    step_infos: Vec::new(),
                    done: Vec::new(),
                    mid_phase: false,
                    in_flight: false,
                    next_step_at: Instant::now(),
                };
                self.helper_dispatch_step();
                self.helper_arm(5_000);
            }
            Ok(None) => {
                self.helper_phase = HelpPhase::Idle;
                self.helper_next_at = Instant::now() + Duration::from_secs(retry_after.max(60));
                self.helper_arm(15_000);
                self.sync_tray_menu();
            }
            Err(e) => {
                log(&format!("помощник: ошибка /task: {e}"));
                self.helper_phase = HelpPhase::Idle;
                self.helper_next_at = Instant::now() + Duration::from_secs(retry_after.max(120));
                self.helper_arm(15_000);
                self.sync_tray_menu();
            }
        }
    }

    fn on_helper_step_done(&mut self, gen: u64, res: Result<StepReport, Option<HelperErr>>) {
        if gen != self.helper_gen || !matches!(self.helper_phase, HelpPhase::RunningStep { .. }) {
            return;
        }
        match res {
            Ok(rep) => {
                let pack = self.pack;
                let market = &self.market;
                let more_steps = if let HelpPhase::RunningStep { pending, current_step, step_infos, done, in_flight, next_step_at, .. } = &mut self.helper_phase {
                    if let Some(st) = current_step.take() {
                        step_infos.push(helper::summarize_step(Some(market), pack, &st, &rep));
                    }
                    done.push(rep);
                    *in_flight = false;
                    if !pending.is_empty() {
                        *next_step_at = Instant::now() + Duration::from_secs(helper::step_gap_secs(self.helper_user_seen));
                        true
                    } else {
                        false
                    }
                } else {
                    return;
                };
                if more_steps {
                    self.helper_arm((helper::step_gap_secs(self.helper_user_seen) as u32) * 1000);
                    return;
                }
                let prev = std::mem::replace(&mut self.helper_phase, HelpPhase::Idle);
                if let HelpPhase::RunningStep { task, lease_until, step_infos, done, mid_phase, .. } = prev {
                    let lease_id = task.lease_id.clone();
                    let body = serde_json::json!({
                        "proto": helper::PROTO,
                        "lease_id": lease_id,
                        "client_id": self.helper_state.client_id,
                        "steps": done,
                    })
                    .to_string();
                    self.helper_phase = HelpPhase::Reporting { task, lease_until, step_infos, mid_phase };
                    let _ = self.net.helper.send(HelperJob::Report { gen, site: self.cfg.site.clone(), lease_id, body });
                    self.helper_arm(15_000);
                }
            }
            Err(None) => {
                self.helper_cancel(true);
            }
            Err(Some(err)) => {
                let now_u = net::now();
                match err {
                    HelperErr::NotReady => {
                        self.helper_cancel(true);
                        self.helper_next_at = Instant::now() + Duration::from_secs(60);
                    }
                    HelperErr::Backoff { status, retry_after, msg } => {
                        let wait = self.helper_state.apply_backoff(retry_after, now_u);
                        if let HelpPhase::RunningStep { task, step_infos, .. } = &self.helper_phase {
                            let (t, si) = (task.clone(), step_infos.clone());
                            self.helper_record_entry(&t, "backoff", format!("trade2 status={status} ({msg}), пауза {}м", (wait + 59) / 60), si);
                        } else {
                            self.helper_state.save(&config::dir());
                        }
                        log(&format!("помощник: trade2 status={status} ({msg}), пауза {wait} с"));
                        self.helper_cancel(true);
                    }
                    HelperErr::Rejected(msg) => {
                        if let HelpPhase::RunningStep { task, step_infos, .. } = &self.helper_phase {
                            let (t, si) = (task.clone(), step_infos.clone());
                            self.helper_record_entry(&t, "rejected", format!("trade2: {msg}"), si);
                        }
                        log(&format!("помощник: trade2 отклонил запрос: {msg}"));
                        self.helper_cancel(true);
                        self.helper_next_at = Instant::now() + Duration::from_secs(300);
                    }
                }
            }
        }
    }

    fn on_helper_report(&mut self, gen: u64, lease_id: String, res: Result<ReportReply, String>) {
        if gen != self.helper_gen || !matches!(self.helper_phase, HelpPhase::Reporting { .. }) {
            if let Ok(rep) = res {
                if rep.need_mid.is_some() {
                    self.helper_release(lease_id);
                }
            }
            return;
        }
        let prev = std::mem::replace(&mut self.helper_phase, HelpPhase::Idle);
        let HelpPhase::Reporting { task, lease_until, step_infos, mid_phase } = prev else {
            return;
        };
        let task_delay = helper::task_delay_secs(None, self.helper_user_seen);
        let step_gap = helper::step_gap_secs(self.helper_user_seen);
        match res {
            Ok(rep) => {
                if let Some(mid_step) = rep.need_mid {
                    let is_p5_task = task.kind != "unique" || task.steps.iter().any(|s| helper::is_p5_slot(&s.slot));
                    if mid_phase || is_p5_task {
                        if is_p5_task {
                            log(&format!("помощник: отклонил need_mid для P5 задачи {}", task.lease_id));
                        }
                        self.helper_record_entry(&task, "rejected", "сервер повторно запросил mid".into(), step_infos);
                        self.helper_release(task.lease_id);
                        self.helper_next_at = Instant::now() + Duration::from_secs(task_delay);
                    } else {
                        let new_until = rep
                            .expires_in
                            .map(|s| Instant::now() + Duration::from_secs(s.clamp(30, 600)))
                            .unwrap_or(lease_until);
                        let valid = helper::validate_step(self.pack, &mid_step, task.kind == "gem", true);
                        let rem_ok = new_until.saturating_duration_since(Instant::now()) >= Duration::from_secs(helper::MIN_LEASE_REM_SECS);
                        if valid.is_ok() && rem_ok && self.helper_eligible(net::now(), Instant::now(), 1) {
                            log(&format!("помощник: фаза mid для {} ({})", task.lease_id, task.name));
                            self.helper_phase = HelpPhase::RunningStep {
                                task,
                                lease_until: new_until,
                                pending: vec![mid_step],
                                current_step: None,
                                step_infos,
                                done: Vec::new(),
                                mid_phase: true,
                                in_flight: false,
                                next_step_at: Instant::now() + Duration::from_secs(step_gap),
                            };
                            self.helper_arm((step_gap as u32) * 1000);
                            self.sync_tray_menu();
                            return;
                        }
                        if let Err(e) = valid {
                            log(&format!("помощник: отклонил mid {}: {e}", task.lease_id));
                            self.helper_record_entry(&task, "rejected", format!("mid отклонён: {e}"), step_infos);
                        } else {
                            self.helper_record_entry(&task, "ok", "mid пропущен (истекает аренда / активность)".into(), step_infos);
                        }
                        self.helper_release(task.lease_id);
                        self.helper_next_at = Instant::now() + Duration::from_secs(task_delay);
                    }
                } else {
                    if rep.accepted {
                        self.helper_state.record_success(net::now());
                        self.helper_record_entry(&task, "ok", String::new(), step_infos);
                        log(&format!("помощник: задача {} ({}) принята", task.lease_id, task.name));
                    } else {
                        self.helper_record_entry(&task, "rejected", "сервер не принял отчёт".into(), step_infos);
                    }
                    let delay = helper::task_delay_secs(rep.next_delay_secs, self.helper_user_seen);
                    self.helper_next_at = Instant::now() + Duration::from_secs(delay);
                }
            }
            Err(e) => {
                log(&format!("помощник: ошибка /report: {e}"));
                self.helper_record_entry(&task, "error", format!("/report: {e}"), step_infos);
                self.helper_release(task.lease_id);
                self.helper_next_at = Instant::now() + Duration::from_secs(task_delay);
            }
        }
        self.helper_arm(15_000);
        self.sync_tray_menu();
    }
}

/// Показать меню у курсора и вернуть номер выбранного пункта. Пока оно открыто, окно получает другие сообщения,
/// поэтому звать только тогда, когда на `App` нет ни одной ссылки.
unsafe fn track(hwnd: HWND, m: HMENU, back: HWND) -> usize {
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let _ = SetForegroundWindow(hwnd);
    let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None).0 as usize;
    let _ = DestroyMenu(m);
    if !back.is_invalid() {
        let _ = SetForegroundWindow(back);
    }
    id
}

/// Меню окна и трея. `app` берётся заново после каждого шага: см. `track`.
unsafe fn menu(app: *mut App, what: usize) {
    if what < 2 {
        (*app).open_tray_menu(if what == 1 { MenuView::Leagues } else { MenuView::Main }, true);
        return;
    }
    let (hwnd, game) = ((*app).hwnd, (*app).game);
    let (n, gen) = (what as u8 - 2, (*app).panel.gen);
    let ((list, now), scale) = ((*app).picks(n), (*app).scale());
    let i = popup(hwnd, game, &list, now, scale);
    (*app).press = input::down(VK_LBUTTON);
    // пока список был открыт, предмет могли сменить
    if let Some(i) = i.filter(|i| now != Some(*i) && (*app).panel.gen == gen) {
        (*app).picked(n, list[i].0);
    }
}

/// Небольшое меню у курсора, вернёт номер выбранного пункта.
fn popup(hwnd: HWND, game: HWND, list: &[(&str, &str)], checked: Option<usize>, scale: f32) -> Option<usize> {
    unsafe {
        let m = CreatePopupMenu().ok()?;
        let mut icons = vec![];
        for (i, s) in list.iter().enumerate() {
            let _ = AppendMenuW(m, if checked == Some(i) { MF_STRING | MF_CHECKED } else { MF_STRING }, i + 1, &HSTRING::from(s.1));
            if coin::ready(s.0) {
                if let Ok(mut c) = paint::Canvas::new(96.0 * scale) {
                    let px = (20.0 * scale).ceil() as i32;
                    if c.begin(px + (5.0 * scale) as i32, px).is_ok() {
                        coin::draw(&c, s.0, 10.0, 10.0, 20.0, 1.0);
                        let b = c.bitmap();
                        let info = MENUITEMINFOW { cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_BITMAP, hbmpItem: b, ..Default::default() };
                        let _ = SetMenuItemInfoW(m, i as u32, true, &info);
                        icons.push(b);
                    }
                }
            }
        }
        let id = track(hwnd, m, game);
        for b in icons {
            let _ = windows::Win32::Graphics::Gdi::DeleteObject(b.into());
        }
        id.checked_sub(1)
    }
}

fn icon() -> HICON {
    unsafe {
        let h = GetModuleHandleW(None).unwrap_or_default();
        LoadIconW(Some(h.into()), PCWSTR(1 as *const u16)).or_else(|_| LoadIconW(None, IDI_APPLICATION)).unwrap_or_default()
    }
}

fn open(what: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(what), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

fn set_autostart_exe(path: &std::path::Path) -> bool {
    unsafe {
        let exe = format!("\"{}\"", path.display());
        let v: Vec<u16> = exe.encode_utf16().chain([0]).collect();
        RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("WraeScope"), REG_SZ.0, Some(v.as_ptr() as *const _), v.len() as u32 * 2).is_ok()
    }
}

/// Автозапуск: None — узнать, Some — включить или выключить.
fn autostart(set: Option<bool>) -> bool {
    unsafe {
        let name = w!("WraeScope");
        match set {
            None => RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, name, RRF_RT_REG_SZ, None, None, None).is_ok(),
            Some(true) => std::env::current_exe().ok().is_some_and(|p| set_autostart_exe(&p)),
            Some(false) => RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, name).is_ok(),
        }
    }
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if let Ok(h) = FindWindowW(CLASS, None) {
        let _ = PostMessageW(Some(h), WM_FOREGROUND, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        return DefWindowProcW(h, m, wp, lp);
    }
    let app = &mut *ptr;
    let k = app.scale();
    let at = |lp: LPARAM| ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k);
    match m {
        WM_HOTKEY if app.tray_menu.editing_keys() => return LRESULT(0),
        WM_HOTKEY if wp.0 as i32 == HOT_CHECK => {
            if app.tray_menu.is_open() {
                app.tray_menu.close(CloseReason::OutsideClick, false);
                return LRESULT(0);
            }
            app.check(false);
        }
        WM_HOTKEY if (HOT_RELIC..=HOT_RELIC + 2).contains(&(wp.0 as i32)) => {
            use crate::exped::collection::Action;
            let action = match wp.0 as i32 - HOT_RELIC {
                1 => Action::ForceNew, 2 => Action::Pick, _ => Action::Scan,
            };
            app.scan_relic(action, false);
        }
        WM_HOTKEY if wp.0 as i32 == HOT_EXPED => {
            if app.tray_menu.is_open() {
                app.tray_menu.close(CloseReason::OutsideClick, false);
            }
            app.toggle_expedition();
        }
        WM_HOTKEY if wp.0 as i32 == HOT_ESC => {
            if let Some(w) = &app.exped_worker { w.send(exped_worker::ExpedCmd::Cancel); }
            if app.tray_menu.is_open() {
                app.tray_menu.close(CloseReason::Esc, true);
                return LRESULT(0);
            }
            if app.panel.edit.is_some() {
                app.commit(false);
                app.redraw();
            } else {
                app.hide("Esc")
            }
        }
        WM_HOTKEY => {
            if let Some(k) = EDIT_KEYS.get((wp.0 as i32 - HOT_EDIT) as usize) {
                app.on_key(k.2, k.1 == MOD_SHIFT)
            }
        }
        WM_NET => app.reply(*Box::from_raw(lp.0 as *mut Reply)),
        m if m == exped_worker::WM_EXPED_STATE => {
            if let Some(view) = app.exped_worker.as_ref().and_then(|w| w.take_view()) {
                let was_editable = app.exped_ui.editable();
                app.exped_ui.set_view(view, app.game, app.front);
                if !was_editable && app.exped_ui.editable() {
                    app.refresh_book_reader();
                }
                app.relic_keys(!app.tray_menu.editing_keys() && app.exped_ui.editable() && is_game(GetForegroundWindow()));
                app.sync_exped_rects();
            }
            app.click_book_prices();
        }
        WM_FOREGROUND => {
            app.foreground();
            if app.click_prices.is_some() { app.click_book_prices(); }
        }
        WM_MENU => menu(ptr, wp.0),
        WM_MENU_EVENT => {
            while let Some(ev) = app.tray_menu.pop_event() {
                app.handle_menu_event(ev);
            }
        }
        // книгу прокрутили: строки уехали от своих плашек
        WM_INPUT => {
            let flags = marks::mouse_flags(lp);
            if app.click_prices.is_some() && flags & (RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_DOWN
                | RI_MOUSE_MIDDLE_BUTTON_DOWN | RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) != 0 {
                app.unmark();
                app.sync_exped_rects();
            }
            if flags != 0 && app.exped_ui.cfg.book_prices {
                if let Some(w) = &app.exped_worker {
                    w.mouse(app.game, flags, app.relic_keys && app.exped_ui.editable()
                        && !app.tray_menu.is_open() && !app.tray_menu.editing_keys()
                        && app.panel.edit.is_none() && IsWindowEnabled(app.hwnd).as_bool());
                }
            }
            if flags & RI_MOUSE_MIDDLE_BUTTON_DOWN != 0 && app.exped_ui.cfg.middle {
                app.scan_relic(crate::exped::collection::Action::Scan, true);
            }
            if flags & RI_MOUSE_WHEEL != 0 && app.over_book() {
                app.unmark();
            }
            return DefWindowProcW(h, m, wp, lp);
        }
        // запасной способ заметить игру, если событие Windows потерялось
        WM_TIMER if wp.0 == T_GAME => {
            app.foreground();
            if app.click_prices.is_some() { app.click_book_prices(); }
        }
        WM_TIMER if wp.0 == T_BUSY => app.tick(),
        WM_TIMER if wp.0 == T_UPDATE => {
            let _ = KillTimer(Some(h), T_UPDATE);
            if app.panel.fresh != Fresh::Busy && !matches!(app.panel.switching, ui::Switch::Busy(..)) {
                upgrade::check(h, app.channel, false);
            }
        }
        WM_TIMER if wp.0 == T_HELPER => app.helper_tick(),
        WM_TIMER if wp.0 == T_LIMIT => {
            let wait = app.panel.wait();
            if (!app.visible && !(app.tray_menu.is_open() && wait > 0)) || wait == 0 {
                let _ = KillTimer(Some(h), T_LIMIT);
            }
            if app.visible {
                app.redraw();
            }
            app.sync_tray_menu_tick();
        }
        WM_TIMER if wp.0 == T_REST => {
            let _ = KillTimer(Some(h), T_REST);
            if !app.visible {
                app.canvas = None;
                if !app.tray_menu.is_open() && !app.front && !is_game(GetForegroundWindow()) {
                    trim_memory();
                }
            }
        }
        WM_TRAY => {
            if app.tray_menu.on_tray_msg(lp.0 as u32 & 0xFFFF) {
                app.open_tray_menu(MenuView::Main, false);
            }
        }
        WM_MOUSEMOVE if app.moving.is_some() => app.drag_to(),
        WM_MOUSEMOVE => {
            if !app.tracking {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                app.tracking = TrackMouseEvent(&mut t).is_ok();
            }
            let p = at(lp);
            let (a, b) = (app.panel.at(app.panel.hover.0, app.panel.hover.1), app.panel.at(p.0, p.1));
            app.panel.hover = p;
            if let Some(field) = app.drag {
                app.caret(field, true);
                app.redraw()
            } else if a != b {
                app.redraw()
            }
        }
        WM_MOUSELEAVE_ => {
            app.tracking = false;
            app.panel.hover = (-1.0, -1.0);
            app.redraw();
        }
        WM_SETCURSOR => {
            let a = app.panel.at(app.panel.hover.0, app.panel.hover.1);
            let c = match a {
                Act::None | Act::Drag => IDC_ARROW,
                Act::Min(_) | Act::Max(_) => IDC_IBEAM,
                _ => IDC_HAND,
            };
            SetCursor(LoadCursorW(None, c).ok());
            return LRESULT(1);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            let p = at(lp);
            if app.tray_menu.is_open() {
                let a = app.panel.at(p.0, p.1);
                app.tray_menu.close(CloseReason::OutsideClick, false);
                if matches!(a, Act::Gear | Act::League) {
                    return LRESULT(0);
                }
            }
            if app.panel.at(p.0, p.1) == Act::Drag {
                // тащим сами: системное перетаскивание делает окно активным и отбирает клавиши у игры
                let mut c = POINT::default();
                if GetCursorPos(&mut c).is_ok() {
                    app.moving = Some((POINT { x: c.x - app.pos.0, y: c.y - app.pos.1 }, app.pos));
                    app.press = true;
                    let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
                    SetCapture(h);
                }
            } else {
                app.panel.hover = p;
                let a = app.panel.at(p.0, p.1);
                app.act(a);
            }
        }
        WM_LBUTTONUP if app.moving.is_some() => {
            app.drag_to();
            app.dropped();
            let _ = ReleaseCapture();
        }
        WM_LBUTTONUP if app.drag.take().is_some() => {
            let _ = ReleaseCapture();
        }
        WM_CAPTURECHANGED => {
            app.drag = None;
            app.dropped();
        }
        WM_RBUTTONDOWN => {
            if app.tray_menu.is_open() {
                app.tray_menu.close(CloseReason::OutsideClick, false);
            }
            // правый щелчок по числу убирает границу, а по пилюле свободных слотов (2+) переключает минимум
            let p = at(lp);
            let a = app.panel.at(p.0, p.1);
            if let Act::Min(i) | Act::Max(i) = a {
                app.commit(true);
                if let Some(r) = app.panel.plan.as_mut().and_then(|p| p.rows.get_mut(i)) {
                    *(if matches!(a, Act::Max(_)) { &mut r.max } else { &mut r.min }) = None;
                    app.panel.custom = true;
                    app.changed(true);
                }
                app.redraw();
            } else if let Act::Row(i) | Act::SlotMin(i) = a {
                if app.bump_slot(i, None) {
                    app.redraw();
                }
            }
        }
        WM_MOUSEWHEEL => {
            if app.tray_menu.is_open() {
                app.tray_menu.close(CloseReason::OutsideClick, false);
            }
            let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: (lp.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(h, &mut p);
            app.wheel(p.x as f32 / k, p.y as f32 / k, (wp.0 >> 16) as i16 > 0);
        }
        WM_TIMER if wp.0 == T_FADE => {
            app.alpha += 85;
            if app.alpha >= 255 {
                app.alpha = 255;
                let _ = KillTimer(Some(h), T_FADE);
            }
            if let Some(c) = &app.canvas {
                let _ = c.present(h, app.pos.0, app.pos.1, app.alpha as u8);
            }
        }
        WM_TIMER if wp.0 == T_WATCH => app.watch(),
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            app.sync_exped_game_rect();
            app.exped_ui.set_display(app.cfg.display());
            app.sync_exped_rects();
            if app.visible {
                let (area, _) = app.area();
                app.frame = area_of(area);
                app.sync_display_surface();
                app.redraw();
            }
        }
        WM_DESTROY => {
            app.helper_disarm();
            if let Some(lease_id) = app.helper_active_lease() {
                if !app.cfg.site.is_empty() {
                    net::release_detached(app.cfg.site.clone(), lease_id, app.helper_state.client_id.clone());
                }
            }
            input::COPY_STOP.store(true, std::sync::atomic::Ordering::SeqCst);
            app.copy_tx.take();
            if app.hot {
                let _ = UnregisterHotKey(Some(h), HOT_CHECK);
                app.hot = false;
            }
            if app.exped_hot {
                let _ = UnregisterHotKey(Some(h), HOT_EXPED);
                app.exped_hot = false;
            }
            app.relic_keys(false);
            app.exped_ui.destroy();
            if let Some(w) = app.exped_worker.take() {
                w.stop();
            }
            app.free_esc();
            app.digits(false);
            app.marks.clear();
            app.tray_menu.destroy();
            app.tray(NIM_DELETE, None);
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    LRESULT(0)
}

#[allow(non_upper_case_globals)]
const WM_MOUSELEAVE_: u32 = 0x02A3;

pub fn run() {
    unsafe {
        let updated = std::env::args().any(|a| a == crate::update::FLAG);
        let switched = std::env::args().any(|a| a == crate::update::SWITCH_FLAG);
        let cur_exe = std::env::current_exe().ok();
        let detected = cur_exe.as_deref().and_then(crate::update::runtime_channel);
        if !updated && !switched && detected.is_none() {
            if let Some(exe) = &cur_exe {
                let cfg = Config::load();
                if cfg.channel == crate::settings::Channel::Beta && crate::update::has_channel_exe(exe, crate::settings::Channel::Beta) {
                    let beta = crate::update::sibling_exe(exe, crate::settings::Channel::Beta);
                    if std::process::Command::new(&beta).spawn().is_ok() {
                        return;
                    }
                }
            }
        }
        let mut pack = None;
        if updated {
            // старая версия ещё работает: показать ей, что эта запускается, и дождаться её выхода
            pack = Some(Pack::load());
            if paint::Canvas::new(96.0).is_err() {
                return;
            }
            crate::update::greet();
        }
        // второй запуск просто закрывается; после обновления или смены канала прежний процесс выходит мгновенно
        let Some(single_guard) = upgrade::single(w!("WraeScopeSingle"), if updated { 10 } else { 0 }) else {
            return;
        };
        let active_channel = detected.unwrap_or(crate::settings::Channel::Stable);
        let was = upgrade::close_former();
        crash::watch();
        log(&format!("запуск {}", crate::update::named_channel(active_channel)));
        input::release_leftover();
        if !was {
            log("PoE2 Overlay не закрылся, клавиша может быть занята");
        }
        upgrade::move_autostart();
        if let Some(e) = cur_exe {
            let sync_legacy = updated && !switched;
            let _ = std::thread::Builder::new().name("clean".into()).stack_size(256 << 10).spawn(move || {
                crate::update::clean(&e);
                crate::update::sync_slot(&e, active_channel, sync_legacy);
            });
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let class = CLASS;
        RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: inst.into(), hIcon: icon(), lpszClassName: class, ..Default::default() });
        let Ok(hwnd) = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class, w!("WraeScope"), WS_POPUP, 0, 0, 10, 10, None, None, Some(inst.into()), None) else {
            return;
        };
        let pack: &'static Pack = Box::leak(Box::new(pack.unwrap_or_else(Pack::load)));
        let mut cfg = Config::load();
        if cfg.channel != active_channel {
            cfg.channel = active_channel;
            cfg.save();
        }
        let (site_league, market) = league::load(&std::fs::read(config::dir().join("prices.cache")).unwrap_or_default());
        let exped_cfg = exped_ui::ExpedCfg::load();
        let exped_worker_inst = exped_worker::ExpedWorker::start(hwnd, exped_cfg.lang, exped_cfg.wraemap);
        exped_worker_inst.send(exped_worker::ExpedCmd::SetDebug(exped_cfg.debug));
        exped_worker_inst.send(exped_worker::ExpedCmd::SetDebugUpload {
            on: exped_cfg.debug_upload,
            site: cfg.site.clone(),
        });
        let exped_db = exped_worker_inst.db.clone();
        let exped_tx_clone = {
            // Безопасная отправка команд из UI-коллбэка `ExpedOverlay` через hwnd->App
            let raw_hwnd = hwnd.0 as isize;
            Box::new(move |cmd: exped_worker::ExpedCmd| {
                let h = HWND(raw_hwnd as *mut _);
                let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut App;
                if !ptr.is_null() {
                    if let Some(w) = &(*ptr).exped_worker {
                        w.send(cmd);
                    }
                }
            })
        };
        let mut exped_overlay = exped_ui::ExpedOverlay::new(exped_db, exped_cfg, cfg.display(), exped_tx_clone);
        let price_gate = exped_worker_inst.gate.clone();
        let raw_hwnd_sync = hwnd.0 as isize;
        exped_overlay.set_on_rects_changed(Box::new(move || {
            let h = HWND(raw_hwnd_sync as *mut _);
            let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut App;
            if !ptr.is_null() {
                (*ptr).sync_exped_rects();
            }
        }));
        let app = Box::into_raw(Box::new(App {
            hwnd,
            pack,
            cfg,
            panel: Panel::new(),
            canvas: None,
            market,
            site_league,
            asked_prices: 0,
            leagues: vec![],
            net: net::start(hwnd, pack),
            copy_tx: Some(input::start_copy(hwnd)),
            copy_seq: 0,
            copying: None,
            store: Store::load(&std::fs::read_to_string(config::dir().join("market.cache")).unwrap_or_default()),
            asked_affixes: 0,
            affixes_due: false,
            quotes: {
                let mut q = uniq::Quotes::load(&std::fs::read_to_string(config::dir().join("uniques_v2.cache")).unwrap_or_default());
                let v1 = uniq::Quotes::load(&std::fs::read_to_string(config::dir().join("uniques.cache")).unwrap_or_default());
                q.merge(v1, net::now());
                q
            },
            asked_quotes: 0,
            quotes_due: false,
            quotes_v2_missing: false,
            maps: maps::Store::load(&std::fs::read_to_string(config::dir().join("maps.cache")).unwrap_or_default()),
            profiles: uniq::Profiles::load(&std::fs::read_to_string(config::dir().join("uniques_profiles.cache")).unwrap_or_default()),
            maps_surface: maps::SurfaceStore::load(&std::fs::read_to_string(config::dir().join("maps_surface.cache")).unwrap_or_default()),
            tablets_surface: crate::tablets::SurfaceStore::load(&std::fs::read_to_string(config::dir().join("tablets_surface.cache")).unwrap_or_default()),
            asked_maps: 0,
            maps_due: false,
            maps_fast_tries: 0,
            told: Default::default(),
            seen_items: vec![],
            pending_unid: None,
            picks: eval::Picks::default(),
            memory: eval::ChoiceMemory::default(),
            baseline: None,
            how: How::Auto,
            front: false,
            seen: HWND::default(),
            behind: false,
            game: HWND::default(),
            busy: 0,
            net_busy: 0,
            pos: (0, 0),
            size: (0, 0),
            limit: 900,
            dpi: 96.0,
            alpha: 0,
            visible: false,
            hot: false,
            esc: false,
            press: false,
            drag: None,
            clicked: None,
            tracking: false,
            moving: None,
            place: Place { right: false, x: 0, y: 0 },
            kept: std::fs::read_to_string(place_file()).ok().and_then(|s| Place::load(&s)),
            frame: (0, 0, 0, 0),
            hunted: vec![],
            warned: false,
            from_game: false,
            marks: marks::Marks::new(),
            click_prices: None,
            price_gate,
            spot: Spot::None,
            channel: active_channel,
            release: None,
            checking_update: false,
            tray_menu: tray_menu::TrayMenu::new(hwnd),
            next: None,
            helper_state: HelperState::load(&config::dir()),
            helper_gen: 0,
            helper_phase: HelpPhase::Idle,
            helper_next_at: Instant::now() + Duration::from_secs(helper::USER_IDLE_SECS),
            helper_learned: false,
            helper_ip_usage: None,
            last_user_activity: Instant::now(),
            helper_user_seen: false,
            observe: crate::crowd::ObserveQueue::new(),
            exped_worker: Some(exped_worker_inst),
            exped_ui: exped_overlay,
            relic_keys: false,
            exped_hot: false,
            exped_warned: false,
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
        let a = &mut *app;
        let site = a.cfg.site.clone();
        a.tray(NIM_ADD, None);
        a.reload();
        if !site.is_empty() {
            let _ = a.net.price.send(PriceJob::Leagues { site });
            a.ask_affixes();
            a.ask_quotes();
            a.ask_maps();
        }
        let hello = if switched {
            format!("Включён канал {}", crate::update::named_channel(active_channel))
        } else if updated {
            format!("WraeScope ({}) обновлён до {}", active_channel.short(), crate::update::VERSION)
        } else {
            format!("WraeScope ({}) запущен", crate::update::named_channel(active_channel))
        };
        a.balloon(&hello, &format!("Наведи курсор на предмет, книгу экспедиции или пустую клетку ритуала и нажми {}.", a.cfg.hotkey));
        let _hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
        SetTimer(Some(hwnd), T_GAME, 1000, None);
        SetTimer(Some(hwnd), T_UPDATE, 3000, None);
        if a.helper_state.enabled {
            a.helper_arm(15_000);
        }
        // DEMO_LIST=1 — снять экран и прочитать, иначе список через «;» — сразу показать
        #[cfg(feature = "demo")]
        if let Ok(l) = std::env::var("DEMO_LIST") {
            if l == "1" {
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                a.list(true, at, "Под курсором ничего нет.".into());
            } else {
                a.listed(Ok(demo::rewards(pack, &a.market, &l)), false, None);
            }
        }
        #[cfg(feature = "demo")]
        if std::env::var("DEMO_ITEM").is_ok() {
            a.check(true);
        }

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        input::release();
        log("выход"); // нет этой строки перед следующим запуском — программу оборвали
        // сначала освобождаем mutex, и только потом закрываем stdin дочернего процесса
        drop(single_guard);
        drop((*app).next.take());
    }
}
