//! Собственное лёгкое всплывающее меню трея и кнопки настроек оверлея.
//! Работает на `paint::Canvas` без Direct3D и без модальной петли `TrackPopupMenu`.

use super::hotkeys::{Bindings, LABELS};
#[path = "key_editor.rs"]
mod key_editor;
use super::paint::{Align, Canvas, Color, Font, Rect};
use super::ui::{self, Fresh, Switch};
use crate::settings::{self, Channel, DisplayCfg};
use crate::stay::{self, Area};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_MENU_EVENT: u32 = WM_APP + 5;
const MENU_CLASS: PCWSTR = w!("WraeScopeMenu");
const T_MENU_GUARD: usize = 1;
const T_MENU_ANIM: usize = 2;
const T_MENU_NOTE: usize = 3;
const ANIM_MS: u32 = 55;
const NOTE_MS: u32 = 4000;
const WM_MOUSELEAVE_: u32 = 0x02A3;

const MARGIN: f32 = 12.0;
const CARD_W: f32 = 264.0;
const DISPLAY_W: f32 = 312.0;
const HELPER_W: f32 = 412.0;
const EDGE_GAP: i32 = 6;
const BOUNCE_MS: u64 = 250;

// Палитра оверлея (`src/win/ui.rs`).
const BG: Color = Color(0x14161A, 0.985);
const CARD: Color = Color(0x1E2128, 1.0);
const CARD_HOT: Color = Color(0x292D37, 1.0);
const LINE: Color = Color(0x343A46, 1.0);
const TEXT: Color = Color(0xEDE9DF, 1.0);
const DIM: Color = Color(0x989DA9, 1.0);
const FAINT: Color = Color(0x656B78, 1.0);
const GOLD: Color = Color(0xE0AE4F, 1.0);
const RUNE: Color = Color(0x93C8C0, 1.0);
const GOOD: Color = Color(0x86C28B, 1.0);
const BAD: Color = Color(0xE08A74, 1.0);

const F_TITLE: Font = Font { size: 13.0, bold: true };
const F_ROW: Font = Font { size: 12.5, bold: false };
const F_SMALL: Font = Font { size: 11.0, bold: false };
const F_BADGE: Font = Font { size: 11.0, bold: true };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuView {
    Main,
    Leagues,
    Display,
    Helper,
    Settings,
    Keys,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliderKind {
    Scale,
    FontScale,
    PanelWidth,
    MenuScale,
    MarksScale,
}

const ALL_SLIDERS: [SliderKind; 5] = [
    SliderKind::Scale,
    SliderKind::FontScale,
    SliderKind::PanelWidth,
    SliderKind::MenuScale,
    SliderKind::MarksScale,
];

const DISPLAY_PRESETS: [(&str, f32, f32, f32); 4] = [
    ("Компакт", 0.90, 0.95, 0.95),
    ("Обычный", 1.00, 1.00, 1.00),
    ("Крупно", 1.15, 1.15, 1.10),
    ("Макс", 1.30, 1.25, 1.20),
];

impl SliderKind {
    fn label(self) -> &'static str {
        match self {
            Self::Scale => "Масштаб панели",
            Self::FontScale => "Размер шрифта",
            Self::PanelWidth => "Ширина панели",
            Self::MenuScale => "Масштаб меню",
            Self::MarksScale => "Плашки цен в игре",
        }
    }

    fn bounds(self) -> (f32, f32) {
        match self {
            Self::Scale => (settings::SCALE_MIN, settings::SCALE_MAX),
            Self::FontScale => (settings::FONT_MIN, settings::FONT_MAX),
            Self::PanelWidth => (settings::WIDTH_MIN, settings::WIDTH_MAX),
            Self::MenuScale => (settings::MENU_MIN, settings::MENU_MAX),
            Self::MarksScale => (settings::MARKS_MIN, settings::MARKS_MAX),
        }
    }

    fn get(self, d: DisplayCfg) -> f32 {
        match self {
            Self::Scale => d.scale,
            Self::FontScale => d.font_scale,
            Self::PanelWidth => d.panel_width,
            Self::MenuScale => d.menu_scale,
            Self::MarksScale => d.marks_scale,
        }
    }

    fn set(self, d: &mut DisplayCfg, v: f32) {
        let (lo, hi) = self.bounds();
        let val = ((v.clamp(lo, hi)) * 100.0).round() / 100.0;
        match self {
            Self::Scale => d.scale = val,
            Self::FontScale => d.font_scale = val,
            Self::PanelWidth => d.panel_width = val,
            Self::MenuScale => d.menu_scale = val,
            Self::MarksScale => d.marks_scale = val,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Esc,
    OutsideClick,
    Inactive,
    Action,
    Toggle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuAct {
    CheckUpdate,
    Update,
    SwitchChannel(Channel),
    DismissSwitchError,
    CheckClipboard,
    ToggleExpedition,
    ToggleBookPrices,
    ToggleWraemap,
    SetLeague(Option<String>),
    SetDisplay { cfg: DisplayCfg, save: bool },
    ResetLimit,
    ToggleHelper,
    ClearHelperHistory,
    OpenSettings,
    Reload,
    ToggleAutostart,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckTone {
    Good,
    Gold,
    Bad,
}

#[derive(Clone, Debug)]
pub enum MenuEvent {
    KeysChanged(Bindings),
    KeysFocus,
    Act(MenuAct),
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ItemId {
    UpdateBtn,
    Channel(Channel),
    DismissSwitchErr,
    CheckClipboard,
    ToggleExpedition,
    ToggleBookPrices,
    ToggleWraemap,
    OpenLeagues,
    OpenDisplay,
    OpenKeys,
    DismissKeys,
    Bind(usize),
    ResetKey(usize),
    ResetOnlyGame,
    ResetMiddle,
    ScanMouse,
    OnlyGame,
    Middle,
    DefaultKeys,
    SaveKeys,
    ResetLimit,
    OpenHelper,
    ToggleHelper,
    HelperItem(usize),
    ClearHelperHistory,
    OpenPreferences,
    OpenSettings,
    Reload,
    ToggleAutostart,
    Exit,
    Back,
    LeagueAuto,
    League(usize),
    ToggleAutoScale,
    DisplayPreset(usize),
    SliderStep(SliderKind, i8),
    SliderTrack(SliderKind),
    SliderReset(SliderKind),
    ResetDisplay,
}

#[derive(Clone, Debug, Default)]
pub struct HelperEntrySnap {
    pub ts: u64,
    pub title: String,
    pub en_name: String,
    pub is_gem: bool,
    pub league: String,
    pub status: String,
    pub note: String,
    pub steps: Vec<crate::helper::HelperStepInfo>,
}

#[derive(Clone, Debug, Default)]
pub struct HelperSnap {
    pub enabled: bool,
    pub status: String,
    pub mode_label: String,
    pub slow_mode: bool,
    pub learned: bool,
    pub today: u32,
    pub hits_6h: usize,
    pub cap_6h: usize,
    pub ip_usage: Option<(usize, usize)>,
    pub backoff_mins: u64,
    pub now_unix: u64,
    pub entries: Vec<HelperEntrySnap>,
}

#[derive(Clone, Debug)]
pub struct MenuSnap {
    pub bindings: Bindings,
    pub channel: Channel,
    pub version_text: String,
    pub source_enabled: bool,
    pub fresh: Fresh,
    pub has_release: bool,
    pub checking_update: bool,
    pub switching: Switch,
    pub other_ready: bool,
    pub league_cur: String,
    pub league_auto: bool,
    pub leagues: Vec<String>,
    pub wait_secs: u64,
    pub autostart: bool,
    pub book_prices: bool,
    pub wraemap: bool,
    pub helper_on: bool,
    pub helper_status: String,
    pub helper: HelperSnap,
    pub display: DisplayCfg,
    /// Размеры экрана/игры и системный DPI монитора для подсказки: `(w, h, monitor_dpi)`.
    pub screen_info: (i32, i32, u32),
    /// Открыта ли сейчас панель оверлея.
    pub overlay_visible: bool,
}

impl Default for MenuSnap {
    fn default() -> Self {
        Self {
            bindings: Bindings::default(),
            channel: Channel::Stable,
            version_text: String::new(),
            source_enabled: false,
            fresh: Fresh::None,
            has_release: false,
            checking_update: false,
            switching: Switch::Idle,
            other_ready: false,
            league_cur: String::new(),
            league_auto: true,
            leagues: vec![],
            wait_secs: 0,
            autostart: false,
            book_prices: false,
            wraemap: cfg!(feature = "wraemap"),
            helper_on: false,
            helper_status: String::new(),
            helper: HelperSnap::default(),
            display: DisplayCfg::default(),
            screen_info: (1920, 1080, 96),
            overlay_visible: false,
        }
    }
}

#[derive(Clone)]
struct Hit {
    rect: Rect,
    id: ItemId,
    enabled: bool,
    /// Для автоскролла в `View::Leagues`.
    scrollable: bool,
    /// Относительно начала прокручиваемого списка.
    content_y: f32,
}

struct MenuInner {
    editor: key_editor::Editor,
    owner: HWND,
    is_open: bool,
    canvas: Option<Canvas>,
    dpi: f32,
    mon_dpi: u32,
    mon_h: i32,
    snap: MenuSnap,
    view: MenuView,
    started_in_leagues: bool,
    hover: Option<ItemId>,
    focus: Option<ItemId>,
    pressed: Option<ItemId>,
    dragging: Option<SliderKind>,
    preferences_pos: Option<(i32, i32)>,
    move_offset: Option<(i32, i32)>,
    slider_tracks: Vec<(SliderKind, Rect)>,
    scroll: f32,
    max_scroll: f32,
    list_top: f32,
    list_h: f32,
    helper_pin: Option<usize>,
    hits: Vec<Hit>,
    card_h: f32,
    anchor: (i32, i32),
    work: Area,
    grow_up: bool,
    grow_left: bool,
    win_pos: (i32, i32),
    win_size: (i32, i32),
    tracking: bool,
    pending: VecDeque<MenuEvent>,
    closed_at: Option<Instant>,
    closed_on_tray: bool,
    suppress_l: bool,
    suppress_r: bool,
    fallback_timer: bool,
    anim_timer: bool,
    note_timer: bool,
    spin_angle: f32,
    check_note: Option<(String, CheckTone)>,
    limit_row_sticky: bool,
    from_overlay: bool,
    return_game: HWND,
}

impl MenuInner {
    fn new(owner: HWND) -> Self {
        Self {
            owner,
            is_open: false,
            canvas: None,
            dpi: 96.0,
            mon_dpi: 96,
            mon_h: 1080,
            editor: key_editor::Editor::default(),
            snap: MenuSnap::default(),
            view: MenuView::Main,
            started_in_leagues: false,
            hover: None,
            focus: None,
            pressed: None,
            dragging: None,
            preferences_pos: None,
            move_offset: None,
            slider_tracks: vec![],
            scroll: 0.0,
            max_scroll: 0.0,
            list_top: 0.0,
            list_h: 0.0,
            helper_pin: None,
            hits: vec![],
            card_h: 240.0,
            anchor: (0, 0),
            work: (0, 0, 1920, 1080),
            grow_up: true,
            grow_left: true,
            win_pos: (0, 0),
            win_size: (0, 0),
            tracking: false,
            pending: VecDeque::new(),
            closed_at: None,
            closed_on_tray: false,
            suppress_l: false,
            suppress_r: false,
            fallback_timer: false,
            anim_timer: false,
            note_timer: false,
            spin_angle: 0.0,
            check_note: None,
            limit_row_sticky: false,
            from_overlay: false,
            return_game: HWND::default(),
        }
    }

    fn preferences(&self) -> bool {
        matches!(self.view, MenuView::Settings | MenuView::Keys)
    }

    fn in_title(&self, x: f32, y: f32) -> bool {
        self.preferences() && Rect::new(MARGIN, MARGIN, key_editor::WIDTH - 54., key_editor::HEADER).has(x, y)
    }

    fn restore_position(&mut self) {
        if let Some(pos) = self.preferences_pos {
            let (work, dpi, height) = monitor_at(pos);
            if pos.0 >= work.0 && pos.0 < work.0 + work.2 && pos.1 >= work.1 && pos.1 < work.1 + work.3 {
                (self.work, self.mon_dpi, self.mon_h) = (work, dpi, height);
            } else {
                self.preferences_pos = None;
            }
        }
    }

    fn desired_dpi(&self) -> f32 {
        let dpi = settings::effective_dpi(self.mon_dpi, self.mon_h, self.snap.display.auto_scale, self.snap.display.menu_scale);
        if self.preferences() {
            dpi.min(96.0 * (self.work.2 - 4) as f32 / (key_editor::WIDTH + 2.0 * MARGIN))
               .min(96.0 * (self.work.3 - 4) as f32 / (key_editor::HEIGHT + 2.0 * MARGIN)).max(48.0)
        } else { dpi }
    }

    fn scale(&self) -> f32 {
        (self.dpi / 96.0).max(0.5)
    }

    fn slider_val_at(&self, kind: SliderKind, x: f32, fine: bool) -> Option<f32> {
        let track = self.slider_tracks.iter().find(|(k, _)| *k == kind)?.1;
        let pad = 6.0;
        let usable = (track.w - 2.0 * pad).max(1.0);
        let t = ((x - (track.x + pad)) / usable).clamp(0.0, 1.0);
        let (lo, hi) = kind.bounds();
        let raw = lo + t * (hi - lo);
        let step = if fine { 0.01 } else { 0.05 };
        let snapped = (raw / step).round() * step;
        Some((snapped.clamp(lo, hi) * 100.0).round() / 100.0)
    }

    fn set_slider_at(&mut self, kind: SliderKind, x: f32, fine: bool, save: bool) -> bool {
        let Some(next) = self.slider_val_at(kind, x, fine) else { return false };
        let cur = kind.get(self.snap.display);
        let changed = (next - cur).abs() > 0.004;
        if changed {
            kind.set(&mut self.snap.display, next);
        }
        if changed || save {
            self.push_event(MenuEvent::Act(MenuAct::SetDisplay { cfg: self.snap.display, save }));
        }
        changed
    }

    fn step_slider(&mut self, kind: SliderKind, dir: i8, fine: bool) -> bool {
        let cur = kind.get(self.snap.display);
        let step = if fine { 0.01 } else { 0.05 };
        let next = cur + dir as f32 * step;
        let mut d = self.snap.display;
        kind.set(&mut d, next);
        let changed = (kind.get(d) - cur).abs() > 0.004;
        if changed {
            self.snap.display = d;
            self.push_event(MenuEvent::Act(MenuAct::SetDisplay { cfg: d, save: true }));
        }
        changed
    }

    fn active_id(&self) -> Option<ItemId> {
        self.focus.or(self.hover)
    }

    fn busy(&self) -> bool {
        self.snap.fresh == Fresh::Busy || matches!(self.snap.switching, Switch::Busy(..))
    }

    fn push_event(&mut self, ev: MenuEvent) {
        self.pending.push_back(ev);
        unsafe {
            let _ = PostMessageW(Some(self.owner), WM_MENU_EVENT, WPARAM(0), LPARAM(0));
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<(ItemId, bool)> {
        self.hits.iter().rev().find(|h| h.rect.has(x, y)).map(|h| (h.id, h.enabled))
    }

    fn focus_order(&self) -> Vec<ItemId> {
        self.hits.iter().filter(|h| h.enabled).map(|h| h.id).collect()
    }

    fn ensure_valid_focus(&mut self) {
        if let Some(f) = self.focus {
            if !self.hits.iter().any(|h| h.id == f && h.enabled) {
                self.focus = None;
            }
        }
    }

    fn scroll_into_view(&mut self, id: ItemId) {
        if !matches!(self.view, MenuView::Leagues | MenuView::Helper) || self.max_scroll <= 0.0 {
            return;
        }
        let Some(h) = self.hits.iter().find(|h| h.id == id && h.scrollable) else { return };
        let top = h.content_y;
        let bot = top + h.rect.h;
        if top < self.scroll {
            self.scroll = top;
        } else if bot > self.scroll + self.list_h {
            self.scroll = bot - self.list_h;
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);
    }

    fn move_focus(&mut self, dir: i32) -> bool {
        let order = self.focus_order();
        if order.is_empty() {
            return false;
        }
        let next = match self.focus.and_then(|f| order.iter().position(|x| *x == f)) {
            None => if dir > 0 { order[0] } else { *order.last().unwrap() },
            Some(i) => {
                let len = order.len() as i32;
                let ni = (i as i32 + dir).rem_euclid(len) as usize;
                order[ni]
            }
        };
        if self.focus == Some(next) && self.hover.is_none() {
            return false;
        }
        self.hover = None;
        self.focus = Some(next);
        self.scroll_into_view(next);
        true
    }

    fn focus_edge(&mut self, last: bool) -> bool {
        let order = self.focus_order();
        let Some(&next) = (if last { order.last() } else { order.first() }) else { return false };
        if self.focus == Some(next) && self.hover.is_none() {
            return false;
        }
        self.hover = None;
        self.focus = Some(next);
        self.scroll_into_view(next);
        true
    }

    fn status_info(&self, c: &mut Canvas) -> (Vec<String>, Color, f32, bool) {
        let inner_w = CARD_W - 24.0;
        let line_h = 15.0;
        match &self.snap.switching {
            Switch::Busy(ch, true) => (vec![format!("Скачиваю {} (~2 МБ)…", ch.short())], GOLD, line_h, false),
            Switch::Busy(ch, false) => (vec![format!("Переключаю на {}…", ch.short())], GOLD, line_h, false),
            Switch::Failed(ch, err) => {
                let lines = wrap_truncate(c, &format!("{}: {err}", ch.short()), F_SMALL, inner_w - 22.0, 3);
                let h = (lines.len().max(1) as f32 * line_h).max(18.0);
                (lines, BAD, h, true)
            }
            Switch::Idle => {
                if self.snap.checking_update {
                    return (vec!["Проверяю обновления…".to_string()], if self.snap.channel == Channel::Beta { RUNE } else { GOLD }, line_h, false);
                }
                if self.snap.fresh == Fresh::Busy {
                    return (vec!["Скачиваю обновление…".to_string()], GOLD, line_h, false);
                }
                if let Some((note, tone)) = &self.check_note {
                    let col = match tone {
                        CheckTone::Good => GOOD,
                        CheckTone::Gold => GOLD,
                        CheckTone::Bad => BAD,
                    };
                    let lines = wrap_truncate(c, note, F_SMALL, inner_w, 2);
                    let h = (lines.len().max(1) as f32 * line_h).max(18.0);
                    return (lines, col, h, false);
                }
                let other = self.snap.channel.other();
                let hover_other = self.active_id() == Some(ItemId::Channel(other));
                let (txt, col) = if self.snap.other_ready {
                    (format!("{}: готова — сразу", other.short()), if hover_other { GOOD } else { DIM })
                } else if !self.snap.source_enabled {
                    (format!("{}: недоступна в сборке", other.short()), DIM)
                } else {
                    (format!("{}: ~2 МБ при переключении", other.short()), DIM)
                };
                (vec![txt], col, line_h, false)
            }
        }
    }

    fn show_limit_row(&self) -> bool {
        self.snap.wait_secs > 0 || self.limit_row_sticky
    }

    fn layout_and_draw(&mut self, mut c: Canvas) -> (Canvas, (i32, i32), (i32, i32)) {
        self.hits.clear();
        self.slider_tracks.clear();
        let x0 = MARGIN;
        let w = if self.preferences() {
            key_editor::WIDTH
        } else if self.view == MenuView::Display {
            DISPLAY_W
        } else if self.view == MenuView::Helper {
            HELPER_W
        } else {
            CARD_W
        };
        let k = self.scale();
        let card_h = match self.view {
            MenuView::Settings | MenuView::Keys => key_editor::HEIGHT,
            MenuView::Main => {
                let (_, _, status_h, _) = self.status_info(&mut c);
                let status_block = status_h.max(18.0);
                let mut h = 8.0; // верхний отступ
                h += 32.0; // шапка
                h += 30.0 + status_block + 6.0; // сегмент + статус
                h += 9.0; // разделитель
                h += 29.0; // Проверить предмет
                h += 29.0; // Режим экспедиции (Beta)
                h += 29.0; // Лига
                h += 29.0; // Размер и вид
                h += 29.0; // Помогать базе
                if self.show_limit_row() {
                    h += 29.0;
                }
                h += 9.0; // разделитель
                h += 29.0; // Настройки
                h += 9.0; // разделитель
                h += 29.0; // Выход
                h += 8.0; // нижний отступ
                h
            }
            MenuView::Leagues => {
                let count = 1 + self.snap.leagues.len();
                let header = 38.0;
                let max_card = ((self.work.3 - 2 * EDGE_GAP) as f32 / k).max(120.0);
                let list_full = count as f32 * 28.0;
                let list_h = list_full.min((max_card - header - 10.0).max(56.0));
                self.list_top = MARGIN + header;
                self.list_h = list_h;
                self.max_scroll = (list_full - list_h).max(0.0);
                self.scroll = self.scroll.clamp(0.0, self.max_scroll);
                header + list_h + 10.0
            }
            MenuView::Display => {
                let mut h = 38.0; // шапка + разделитель
                h += 40.0 + 6.0; // инфо о мониторе и итоговом масштабе
                h += 28.0 + 4.0; // тумблер Автоадаптация
                h += 24.0 + 8.0; // 4 быстрых пресета
                h += ALL_SLIDERS.len() as f32 * 40.0 + 4.0; // 5 ползунков
                h += 32.0 + 6.0; // живой мини-пример шрифта
                h += 14.0 + 4.0; // подсказка про Shift и сброс
                h += 9.0; // разделитель
                h += 28.0 + 8.0; // Сбросить все размеры + нижний отступ
                h
            }
            MenuView::Helper => {
                let header = 38.0;
                let summary = 50.0 + 6.0;
                let sec_bar = 22.0;
                let detail = 114.0 + 10.0;
                let fixed = header + summary + sec_bar + detail + 8.0;
                let max_card = ((self.work.3 - 2 * EDGE_GAP) as f32 / k).max(260.0);
                let avail_list = (max_card - fixed).clamp(68.0, 238.0);
                let count = self.snap.helper.entries.len();
                let list_full = if count == 0 { 44.0 } else { count as f32 * 34.0 };
                let list_h = if count == 0 { 44.0 } else { list_full.min(avail_list).max(68.0) };
                self.list_top = MARGIN + header + summary + sec_bar;
                self.list_h = list_h;
                self.max_scroll = (list_full - list_h).max(0.0);
                self.scroll = self.scroll.clamp(0.0, self.max_scroll);
                if self.helper_pin.is_some_and(|p| p >= count) {
                    self.helper_pin = None;
                }
                fixed + list_h
            }
        };
        self.card_h = card_h;

        let card_px = ((w * k).ceil() as i32, (card_h * k).ceil() as i32);
        let m_px = (MARGIN * k).ceil() as i32;
        let win_w = card_px.0 + 2 * m_px;
        let win_h = card_px.1 + 2 * m_px;
        let card_pos = stay::popup_fit(self.anchor, card_px, self.work, EDGE_GAP, self.grow_up, self.grow_left);
        let mut win_pos = (card_pos.0 - m_px, card_pos.1 - m_px);
        if self.preferences() {
            win_pos = stay::fit(self.preferences_pos.unwrap_or(win_pos), (win_w, win_h), self.work);
        }
        self.win_pos = win_pos;
        self.win_size = (win_w, win_h);

        let _ = c.begin(win_w, win_h);
        let full = Rect::new(x0, MARGIN, w, card_h);
        c.backdrop(full, |c| {
            c.shadow(full, 10.0, MARGIN - 1.0, 0.55);
            c.fill(full, 10.0, BG);
            c.stroke(full, 10.0, 1.0, LINE);
        });

        match self.view {
            MenuView::Settings | MenuView::Keys => self.draw_preferences(&mut c, x0, MARGIN),
            MenuView::Main => self.draw_main(&mut c, x0, MARGIN, w),
            MenuView::Leagues => self.draw_leagues(&mut c, x0, MARGIN, w),
            MenuView::Display => self.draw_display(&mut c, x0, MARGIN, w),
            MenuView::Helper => self.draw_helper(&mut c, x0, MARGIN, w),
        }
        self.ensure_valid_focus();
        (c, win_pos, (win_w, win_h))
    }

    fn draw_main(&mut self, c: &mut Canvas, x0: f32, top: f32, w: f32) {
        let mut y = top + 8.0;
        let active = self.active_id();
        let busy = self.busy();
        let ch_accent = if self.snap.channel == Channel::Beta { RUNE } else { GOLD };

        // ------------------------------------------------------------------ шапка
        let title_w = c.measure("WraeScope", F_TITLE, 120.0, false).0;
        c.text("WraeScope", F_TITLE, Rect::new(x0 + 12.0, y, title_w + 2.0, 26.0), Align::Left, false, TEXT);
        let bx = x0 + 12.0 + title_w + 6.0;
        let ver = self.snap.version_text.as_str();
        let max_vw = (w - 12.0 - 72.0 - (bx - x0)).max(40.0);
        let vw = c.measure(ver, F_BADGE, max_vw, false).0.min(max_vw) + 10.0;
        let br = Rect::new(bx, y + 4.0, vw, 18.0);
        c.fill(br, 4.0, Color(ch_accent.0, 0.16));
        c.stroke(br, 4.0, 1.0, Color(ch_accent.0, 0.40));
        c.text(ver, F_BADGE, br, Align::Center, false, ch_accent);

        // кнопка обновления справа
        if self.snap.source_enabled {
            let ok_flash = matches!(self.check_note, Some((_, CheckTone::Good))) && matches!(self.snap.fresh, Fresh::None) && !self.snap.checking_update;
            let spinning = self.snap.fresh == Fresh::Busy || self.snap.checking_update;
            let (label, fg, bg, stroke, enabled, icon_mode) = match self.snap.fresh {
                Fresh::Busy => (String::new(), ch_accent, CARD, Color(ch_accent.0, 0.55), false, 1u8),
                Fresh::Ready(v) => (format!("↑ {}", crate::update::show(v)), TEXT, Color(GOLD.0, 0.22), Color(GOLD.0, 0.7), !busy, 0u8),
                Fresh::Failed if self.snap.has_release => ("! Повтор".to_string(), TEXT, Color(BAD.0, 0.22), Color(BAD.0, 0.7), !busy, 0u8),
                _ if self.snap.checking_update || busy => (String::new(), ch_accent, CARD, Color(ch_accent.0, 0.55), false, 1u8),
                _ if ok_flash => (String::new(), GOOD, Color(GOOD.0, 0.16), Color(GOOD.0, 0.55), true, 2u8),
                _ => (String::new(), DIM, CARD, LINE, true, 3u8),
            };
            let uw = if icon_mode != 0 { 26.0 } else { (c.measure(&label, F_BADGE, 90.0, false).0 + 14.0).max(26.0) };
            let ur = Rect::new(x0 + w - 12.0 - uw, y + 2.0, uw, 22.0);
            let hot = enabled && active == Some(ItemId::UpdateBtn);
            let btn_bg = if hot && matches!(self.snap.fresh, Fresh::Ready(_) | Fresh::Failed) {
                Color(stroke.0, 0.34)
            } else if hot {
                CARD_HOT
            } else {
                bg
            };
            c.fill(ur, 5.0, btn_bg);
            c.stroke(ur, 5.0, 1.0, if hot && fg.0 == DIM.0 { FAINT } else { stroke });
            let (cx, cy) = (ur.x + ur.w / 2.0, ur.y + ur.h / 2.0);
            match icon_mode {
                1 => draw_spinner_icon(c, cx, cy, self.spin_angle, if spinning { ch_accent } else { DIM }),
                2 => draw_check_icon(c, cx, cy, GOOD),
                3 => draw_refresh_icon(c, cx, cy, if hot { TEXT } else { DIM }, btn_bg),
                _ => c.text(&label, F_BADGE, ur, Align::Center, false, if hot { TEXT } else { fg }),
            }
            self.hits.push(Hit { rect: ur, id: ItemId::UpdateBtn, enabled, scrollable: false, content_y: 0.0 });
        }
        y += 32.0;

        // ------------------------------------------------------------------ сегментный переключатель канала
        let seg_box = Rect::new(x0 + 10.0, y, w - 20.0, 28.0);
        c.fill(seg_box, 7.0, CARD);
        c.stroke(seg_box, 7.0, 1.0, LINE);
        let sw = (seg_box.w - 9.0) / 2.0;
        for (i, ch) in [Channel::Stable, Channel::Beta].into_iter().enumerate() {
            let sr = Rect::new(seg_box.x + 3.0 + i as f32 * (sw + 3.0), seg_box.y + 3.0, sw, 22.0);
            let is_cur = self.snap.channel == ch;
            let enabled = !is_cur && !busy && !self.snap.checking_update;
            let hot = enabled && active == Some(ItemId::Channel(ch));
            let acc = if ch == Channel::Beta { RUNE } else { GOLD };
            if is_cur {
                c.fill(sr, 5.0, Color(acc.0, 0.22));
                c.stroke(sr, 5.0, 1.0, Color(acc.0, 0.65));
            } else if hot {
                c.fill(sr, 5.0, CARD_HOT);
                c.stroke(sr, 5.0, 1.0, FAINT);
            }
            let dot_col = if is_cur { acc } else if hot { TEXT } else { FAINT };
            let lw = c.measure(ch.short(), F_ROW, 90.0, false).0;
            let total = 12.0 + lw;
            let sx = sr.x + (sr.w - total) / 2.0;
            c.dot(sx + 3.5, sr.y + sr.h / 2.0, 3.0, dot_col);
            let txt_col = if is_cur || hot { TEXT } else if enabled { DIM } else { FAINT };
            c.text(ch.short(), Font { size: 12.0, bold: is_cur }, Rect::new(sx + 10.0, sr.y, lw + 4.0, sr.h), Align::Left, false, txt_col);
            self.hits.push(Hit { rect: sr, id: ItemId::Channel(ch), enabled, scrollable: false, content_y: 0.0 });
        }
        y += 30.0;

        // фиксированная строка статуса под сегментом (не меняется на hover!)
        let (lines, s_col, s_h, can_dismiss) = self.status_info(c);
        let status_h = s_h.max(18.0);
        let text_w = if can_dismiss { w - 46.0 } else { w - 24.0 };
        for (i, line) in lines.iter().enumerate() {
            let ly = y + i as f32 * 15.0;
            c.text(line, F_SMALL, Rect::new(x0 + 12.0, ly, text_w, 15.0), if can_dismiss { Align::Left } else { Align::Center }, false, s_col);
        }
        if can_dismiss {
            let xr = Rect::new(x0 + w - 28.0, y, 18.0, 18.0);
            let xhot = active == Some(ItemId::DismissSwitchErr);
            if xhot {
                c.fill(xr, 4.0, CARD_HOT);
            }
            let (cx, cy) = (xr.x + 9.0, xr.y + 9.0);
            let ink = if xhot { TEXT } else { DIM };
            c.line((cx - 3.0, cy - 3.0), (cx + 3.0, cy + 3.0), 1.3, ink);
            c.line((cx + 3.0, cy - 3.0), (cx - 3.0, cy + 3.0), 1.3, ink);
            self.hits.push(Hit { rect: xr, id: ItemId::DismissSwitchErr, enabled: true, scrollable: false, content_y: 0.0 });
        }
        y += status_h + 6.0;

        sep(c, x0, y, w);
        y += 9.0;

        // ------------------------------------------------------------------ основные действия
        y = self.draw_row(c, x0, y, w, 29.0, ItemId::CheckClipboard, true, |c, r, hot| {
            let ink = if hot { TEXT } else { DIM };
            draw_search_icon(c, r.x + 15.0, r.y + r.h / 2.0, ink, if hot { CARD_HOT } else { BG });
            c.text("Проверить предмет", F_ROW, Rect::new(r.x + 28.0, r.y, 160.0, r.h), Align::Left, false, TEXT);
            c.text("буфер", F_SMALL, Rect::new(r.x + r.w - 60.0, r.y, 50.0, r.h), Align::Right, false, DIM);
        });

        let toggle_key = self.snap.bindings.keys[1].clone();
        y = self.draw_row(c, x0, y, w, 29.0, ItemId::ToggleExpedition, true, |c, r, hot| {
            let ink = if hot { TEXT } else { RUNE };
            c.text("✦", F_SMALL, Rect::new(r.x + 8.0, r.y, 16.0, r.h), Align::Center, false, ink);
            c.text("Большая экспедиция", F_ROW, Rect::new(r.x + 28.0, r.y, 175.0, r.h), Align::Left, false, TEXT);
            c.text(&toggle_key, F_SMALL, Rect::new(r.x + 160.0, r.y, r.w - 168.0, r.h), Align::Right, false, DIM);
        });

        let league_name = self.snap.league_cur.clone();
        y = self.draw_row(c, x0, y, w, 29.0, ItemId::OpenLeagues, true, |c, r, hot| {
            let ink = if hot { TEXT } else { DIM };
            draw_diamond_icon(c, r.x + 15.0, r.y + r.h / 2.0, ink);
            c.text("Лига", F_ROW, Rect::new(r.x + 28.0, r.y, 44.0, r.h), Align::Left, false, TEXT);
            c.text(&league_name, F_SMALL, Rect::new(r.x + 70.0, r.y, r.w - 92.0, r.h), Align::Right, false, DIM);
            draw_chevron(c, r.x + r.w - 14.0, r.y + r.h / 2.0, false, if hot { TEXT } else { FAINT });
        });

        let d = self.snap.display;
        let (_, sh, sdpi) = self.snap.screen_info;
        let eff_pct = (settings::effective_scale(sdpi, sh, d.auto_scale, d.scale) * 100.0).round() as i32;
        let size_summary = if d.auto_scale {
            format!("Авто · {eff_pct}%")
        } else {
            format!("{eff_pct}%")
        };
        let custom_disp = !d.is_default();
        y = self.draw_row(c, x0, y, w, 29.0, ItemId::OpenDisplay, true, |c, r, hot| {
            let ink = if hot { TEXT } else { DIM };
            draw_resize_icon(c, r.x + 15.0, r.y + r.h / 2.0, ink);
            c.text("Размер и вид", F_ROW, Rect::new(r.x + 28.0, r.y, 110.0, r.h), Align::Left, false, TEXT);
            c.text(&size_summary, F_SMALL, Rect::new(r.x + 130.0, r.y, r.w - 152.0, r.h), Align::Right, false, if custom_disp { GOLD } else { DIM });
            draw_chevron(c, r.x + r.w - 14.0, r.y + r.h / 2.0, false, if hot { TEXT } else { FAINT });
        });

        let help_on = self.snap.helper_on;
        let help_st = self.snap.helper_status.clone();
        let help_r = Rect::new(x0 + 6.0, y, w - 12.0, 29.0);
        let tog_r = Rect::new(help_r.x + help_r.w - 38.0, help_r.y + 2.0, 34.0, help_r.h - 4.0);
        let open_r = Rect::new(help_r.x, help_r.y, help_r.w - 40.0, help_r.h);
        let open_hot = active == Some(ItemId::OpenHelper);
        let tog_hot = active == Some(ItemId::ToggleHelper);
        if open_hot || tog_hot {
            c.fill(help_r, 6.0, CARD_HOT);
        }
        let dot_col = if help_on { ch_accent } else if open_hot { TEXT } else { DIM };
        c.dot(open_r.x + 15.0, open_r.y + open_r.h / 2.0, 3.2, dot_col);
        c.text("Помогать базе", F_ROW, Rect::new(open_r.x + 28.0, open_r.y, 102.0, open_r.h), Align::Left, false, TEXT);
        if !help_st.is_empty() {
            c.text(&help_st, F_SMALL, Rect::new(open_r.x + 122.0, open_r.y, open_r.w - 140.0, open_r.h), Align::Right, false, if help_on { DIM } else { FAINT });
        }
        draw_chevron(c, open_r.x + open_r.w - 9.0, open_r.y + open_r.h / 2.0, false, if open_hot { TEXT } else { FAINT });
        let tr = Rect::new(help_r.x + help_r.w - 34.0, help_r.y + (help_r.h - 15.0) / 2.0, 28.0, 15.0);
        c.fill(tr, 7.5, if help_on { Color(GOOD.0, 0.28) } else { CARD });
        c.stroke(tr, 7.5, 1.0, if help_on { Color(GOOD.0, 0.78) } else if tog_hot { FAINT } else { LINE });
        let kx = if help_on { tr.x + tr.w - 7.5 } else { tr.x + 7.5 };
        c.dot(kx, tr.y + 7.5, 4.5, if help_on { GOOD } else { FAINT });
        self.hits.push(Hit { rect: open_r, id: ItemId::OpenHelper, enabled: true, scrollable: false, content_y: 0.0 });
        self.hits.push(Hit { rect: tog_r, id: ItemId::ToggleHelper, enabled: true, scrollable: false, content_y: 0.0 });
        y += 29.0;

        if self.show_limit_row() {
            let wait = self.snap.wait_secs;
            let active_lim = wait > 0;
            y = self.draw_row(c, x0, y, w, 29.0, ItemId::ResetLimit, active_lim, |c, r, hot| {
                if active_lim {
                    if !hot {
                        c.fill(r, 6.0, Color(BAD.0, 0.08));
                    }
                    draw_clock_icon(c, r.x + 15.0, r.y + r.h / 2.0, BAD, if hot { CARD_HOT } else { Color(0x241E21, 1.0) });
                    c.text("Сбросить лимит trade2", F_ROW, Rect::new(r.x + 28.0, r.y, r.w - 82.0, r.h), Align::Left, false, BAD);
                    c.text(&ui::mmss(wait), F_BADGE, Rect::new(r.x + r.w - 54.0, r.y, 44.0, r.h), Align::Right, false, BAD);
                } else {
                    c.dot(r.x + 15.0, r.y + r.h / 2.0, 3.0, GOOD);
                    c.text("Лимит снят", F_ROW, Rect::new(r.x + 28.0, r.y, r.w - 40.0, r.h), Align::Left, false, GOOD);
                }
            });
        }

        sep(c, x0, y, w);
        y += 9.0;

        y = self.draw_row(c, x0, y, w, 29.0, ItemId::OpenPreferences, true, |c, r, hot| {
            let ink = if hot { TEXT } else { DIM };
            draw_sliders_icon(c, r.x + 15.0, r.y + r.h / 2.0, ink);
            c.text("Настройки", F_ROW, Rect::new(r.x + 28.0, r.y, 140.0, r.h), Align::Left, false, TEXT);
            draw_chevron(c, r.x + r.w - 14.0, r.y + r.h / 2.0, false, if hot { TEXT } else { FAINT });
        });

        sep(c, x0, y, w);
        y += 9.0;

        // ------------------------------------------------------------------ Выход
        self.draw_row(c, x0, y, w, 29.0, ItemId::Exit, true, |c, r, hot| {
            let ink = if hot { BAD } else { DIM };
            if hot {
                c.fill(r, 6.0, Color(BAD.0, 0.13));
            }
            draw_power_icon(c, r.x + 15.0, r.y + r.h / 2.0, ink, if hot { Color(0x2F2526, 1.0) } else { BG });
            c.text("Выход", F_ROW, Rect::new(r.x + 28.0, r.y, 120.0, r.h), Align::Left, false, ink);
        });
    }

    fn draw_leagues(&mut self, c: &mut Canvas, x0: f32, top: f32, w: f32) {
        let active = self.active_id();
        let hy = top + 6.0;
        if !self.started_in_leagues {
            let br = Rect::new(x0 + 8.0, hy + 2.0, 74.0, 24.0);
            let hot = active == Some(ItemId::Back);
            if hot {
                c.fill(br, 5.0, CARD_HOT);
            }
            draw_back_chevron(c, br.x + 11.0, br.y + 12.0, if hot { TEXT } else { DIM });
            c.text("Назад", F_ROW, Rect::new(br.x + 18.0, br.y, 52.0, br.h), Align::Left, false, if hot { TEXT } else { DIM });
            self.hits.push(Hit { rect: br, id: ItemId::Back, enabled: true, scrollable: false, content_y: 0.0 });
            c.text("Лига", F_TITLE, Rect::new(x0 + 84.0, hy + 2.0, w - 104.0, 24.0), Align::Right, false, TEXT);
        } else {
            c.text("Выбор лиги", F_TITLE, Rect::new(x0 + 14.0, hy + 2.0, w - 28.0, 24.0), Align::Left, false, TEXT);
        }
        sep(c, x0, top + 34.0, w);

        let list_y = self.list_top;
        let list_h = self.list_h;
        c.clip(Rect::new(x0, list_y, w, list_h));

        let cur_auto = self.snap.league_auto;
        let cur_name = self.snap.league_cur.clone();
        let mut cy = 0.0f32;
        let items = std::iter::once((ItemId::LeagueAuto, "Как на сайте".to_string(), cur_auto, if cur_name.is_empty() { String::new() } else { cur_name.clone() }))
            .chain(self.snap.leagues.iter().enumerate().map(|(i, l)| (ItemId::League(i), l.clone(), !cur_auto && *l == cur_name, String::new())))
            .collect::<Vec<_>>();

        for (id, label, checked, hint) in items {
            let ry = list_y + cy - self.scroll;
            let r = Rect::new(x0 + 6.0, ry, w - 12.0, 28.0);
            let visible = ry + 28.0 > list_y && ry < list_y + list_h;
            if visible {
                let hot = active == Some(id);
                if hot {
                    c.fill(r, 6.0, CARD_HOT);
                }
                if checked {
                    c.dot(r.x + 13.0, r.y + r.h / 2.0, 3.2, GOLD);
                }
                let hint_w = if hint.is_empty() { 0.0 } else { (c.measure(&hint, F_SMALL, 108.0, false).0 + 8.0).min(116.0) };
                let label_w = (r.w - 34.0 - hint_w).max(60.0);
                c.text(&label, if checked { Font { size: 12.5, bold: true } } else { F_ROW }, Rect::new(r.x + 26.0, r.y, label_w, r.h), Align::Left, false, if checked || hot { TEXT } else { DIM });
                if !hint.is_empty() {
                    c.text(&hint, F_SMALL, Rect::new(r.x + r.w - hint_w - 6.0, r.y, hint_w, r.h), Align::Right, false, DIM);
                }
            }
            let clipped = Rect::new(r.x, r.y.max(list_y), r.w, (r.y + r.h).min(list_y + list_h) - r.y.max(list_y));
            if clipped.h > 0.0 {
                self.hits.push(Hit { rect: clipped, id, enabled: true, scrollable: true, content_y: cy });
            }
            cy += 28.0;
        }
        c.unclip();

        // тонкий индикатор скролла только когда список длинный
        if self.max_scroll > 0.0 {
            let full_h = list_h + self.max_scroll;
            let th = (list_h * list_h / full_h).max(20.0);
            let ty = list_y + (self.scroll / self.max_scroll) * (list_h - th);
            c.fill(Rect::new(x0 + w - 5.0, ty, 3.0, th), 1.5, Color(FAINT.0, 0.7));
        }
    }

    fn draw_helper(&mut self, c: &mut Canvas, x0: f32, top: f32, w: f32) {
        let active = self.active_id();
        let ch_accent = if self.snap.channel == Channel::Beta { RUNE } else { GOLD };
        let hy = top + 6.0;
        let br = Rect::new(x0 + 8.0, hy + 2.0, 74.0, 24.0);
        let back_hot = active == Some(ItemId::Back);
        if back_hot {
            c.fill(br, 5.0, CARD_HOT);
        }
        draw_back_chevron(c, br.x + 11.0, br.y + 12.0, if back_hot { TEXT } else { DIM });
        c.text("Назад", F_ROW, Rect::new(br.x + 18.0, br.y, 52.0, br.h), Align::Left, false, if back_hot { TEXT } else { DIM });
        self.hits.push(Hit { rect: br, id: ItemId::Back, enabled: true, scrollable: false, content_y: 0.0 });

        let help_on = self.snap.helper_on;
        c.text("Помощник базы", F_TITLE, Rect::new(x0 + 86.0, hy + 2.0, w - 144.0, 24.0), Align::Center, false, TEXT);
        let tog_r = Rect::new(x0 + w - 48.0, hy + 4.0, 38.0, 20.0);
        let tog_hot = active == Some(ItemId::ToggleHelper);
        let tr = Rect::new(x0 + w - 40.0, hy + 6.5, 28.0, 15.0);
        c.fill(tr, 7.5, if help_on { Color(GOOD.0, 0.28) } else { CARD });
        c.stroke(tr, 7.5, 1.0, if help_on { Color(GOOD.0, 0.78) } else if tog_hot { FAINT } else { LINE });
        let kx = if help_on { tr.x + tr.w - 7.5 } else { tr.x + 7.5 };
        c.dot(kx, tr.y + 7.5, 4.5, if help_on { GOOD } else { FAINT });
        self.hits.push(Hit { rect: tog_r, id: ItemId::ToggleHelper, enabled: true, scrollable: false, content_y: 0.0 });
        sep(c, x0, top + 34.0, w);

        let mut y = top + 38.0;
        let hs = self.snap.helper.clone();

        // ---------------------------------------------------------- карточка сводки
        let sr = Rect::new(x0 + 10.0, y, w - 20.0, 50.0);
        c.fill(sr, 6.0, CARD);
        c.stroke(sr, 6.0, 1.0, LINE);
        let st_col = if !hs.enabled {
            FAINT
        } else if hs.backoff_mins > 0 {
            BAD
        } else if hs.slow_mode {
            GOLD
        } else {
            GOOD
        };
        c.dot(sr.x + 12.0, sr.y + 15.0, 3.5, st_col);
        c.text(&hs.status, F_BADGE, Rect::new(sr.x + 21.0, sr.y + 6.0, 160.0, 18.0), Align::Left, false, if hs.enabled { TEXT } else { DIM });
        c.text(&hs.mode_label, F_SMALL, Rect::new(sr.x + 150.0, sr.y + 6.0, sr.w - 160.0, 18.0), Align::Right, false, if hs.slow_mode { GOLD } else { DIM });
        let ip_txt = match hs.ip_usage {
            Some((u, m)) => format!("IP {u}/{m}"),
            None if hs.learned => "IP ок".into(),
            None => "IP не узнан".into(),
        };
        let line2 = format!("Сегодня: {}   ·   За 6 ч: {} / {}   ·   {}", hs.today, hs.hits_6h, hs.cap_6h, ip_txt);
        c.text(&line2, F_SMALL, Rect::new(sr.x + 10.0, sr.y + 27.0, sr.w - 20.0, 16.0), Align::Center, false, DIM);
        y += 56.0;

        // ---------------------------------------------------------- заголовок списка + Очистить
        let count = hs.entries.len();
        c.text(&format!("Проверенные предметы ({count})"), F_SMALL, Rect::new(x0 + 12.0, y, w - 102.0, 20.0), Align::Left, false, DIM);
        if count > 0 {
            let cr = Rect::new(x0 + w - 78.0, y + 1.0, 68.0, 18.0);
            let chot = active == Some(ItemId::ClearHelperHistory);
            if chot {
                c.fill(cr, 4.0, CARD_HOT);
            }
            c.text("Очистить", F_SMALL, cr, Align::Center, false, if chot { BAD } else { FAINT });
            self.hits.push(Hit { rect: cr, id: ItemId::ClearHelperHistory, enabled: true, scrollable: false, content_y: 0.0 });
        }

        // ---------------------------------------------------------- прокручиваемый список
        let list_y = self.list_top;
        let list_h = self.list_h;
        c.clip(Rect::new(x0, list_y, w, list_h));
        if count == 0 {
            c.text(
                "Пока нет проверенных предметов.\nКак только задача завершится, здесь появятся цены и шаги.",
                F_SMALL,
                Rect::new(x0 + 18.0, list_y + 6.0, w - 36.0, list_h - 12.0),
                Align::Center,
                true,
                FAINT,
            );
        } else {
            let row_h = 34.0;
            let mut cy = 0.0f32;
            for (idx, e) in hs.entries.iter().enumerate() {
                let ry = list_y + cy - self.scroll;
                let r = Rect::new(x0 + 8.0, ry, w - 16.0, row_h - 2.0);
                let visible = ry + row_h > list_y && ry < list_y + list_h;
                let id = ItemId::HelperItem(idx);
                let is_pin = self.helper_pin == Some(idx);
                let hot = active == Some(id);
                if visible {
                    if hot || is_pin {
                        c.fill(r, 6.0, if hot { CARD_HOT } else { Color(ch_accent.0, 0.12) });
                    }
                    if is_pin {
                        c.stroke(r, 6.0, 1.0, Color(ch_accent.0, 0.45));
                    }
                    let dc = match e.status.as_str() {
                        "ok" => GOOD,
                        "rejected" => GOLD,
                        _ => BAD,
                    };
                    c.dot(r.x + 11.0, r.y + r.h / 2.0, 3.0, dc);
                    let primary = e
                        .steps
                        .iter()
                        .find(|s| s.slot == "low" && !s.p25_price.is_empty())
                        .or_else(|| e.steps.iter().find(|s| !s.p25_price.is_empty()))
                        .map(|s| format!("≈ {}", s.p25_price))
                        .unwrap_or_else(|| match e.status.as_str() {
                            "backoff" => "пауза".into(),
                            "rejected" => "откл.".into(),
                            "error" => "ошибка".into(),
                            _ => "—".into(),
                        });
                    let age_s = crate::helper::format_rel_age(e.ts, hs.now_unix);
                    let age_w = 42.0;
                    let price_w = 88.0;
                    let title_w = (r.w - 24.0 - age_w - price_w).max(80.0);
                    let lbl = if e.is_gem { format!("{} · гем", e.title) } else { e.title.clone() };
                    c.text(&lbl, if hot || is_pin { Font { size: 12.0, bold: true } } else { F_ROW }, Rect::new(r.x + 22.0, r.y, title_w, r.h), Align::Left, false, if hot || is_pin { TEXT } else { DIM });
                    c.text(&primary, F_SMALL, Rect::new(r.x + r.w - age_w - price_w - 6.0, r.y, price_w, r.h), Align::Right, false, if e.status == "ok" { TEXT } else { dc });
                    c.text(&age_s, F_SMALL, Rect::new(r.x + r.w - age_w - 4.0, r.y, age_w, r.h), Align::Right, false, FAINT);
                }
                let clipped = Rect::new(r.x, r.y.max(list_y), r.w, (r.y + r.h).min(list_y + list_h) - r.y.max(list_y));
                if clipped.h > 0.0 {
                    self.hits.push(Hit { rect: clipped, id, enabled: true, scrollable: true, content_y: cy });
                }
                cy += row_h;
            }
        }
        c.unclip();

        if self.max_scroll > 0.0 {
            let full_h = list_h + self.max_scroll;
            let th = (list_h * list_h / full_h).max(20.0);
            let ty = list_y + (self.scroll / self.max_scroll) * (list_h - th);
            c.fill(Rect::new(x0 + w - 5.0, ty, 3.0, th), 1.5, Color(FAINT.0, 0.7));
        }

        // ---------------------------------------------------------- нижняя карточка деталей (hover / pin)
        let dr = Rect::new(x0 + 10.0, list_y + list_h + 8.0, w - 20.0, 114.0);
        c.fill(dr, 7.0, CARD);
        c.stroke(dr, 7.0, 1.0, LINE);
        let inspect_idx = match self.hover {
            Some(ItemId::HelperItem(i)) => Some(i),
            _ => match self.focus {
                Some(ItemId::HelperItem(i)) => Some(i),
                _ => self.helper_pin,
            },
        };
        if let Some(e) = inspect_idx.and_then(|i| hs.entries.get(i)) {
            let (badge, bcol) = match e.status.as_str() {
                "ok" => ("принято", GOOD),
                "rejected" => ("отклонено", GOLD),
                "backoff" => ("пауза", BAD),
                _ => ("ошибка", BAD),
            };
            let head = if !e.en_name.is_empty() && e.en_name != e.title {
                format!("{} · {}", e.title, e.en_name)
            } else {
                e.title.clone()
            };
            c.text(&head, F_BADGE, Rect::new(dr.x + 10.0, dr.y + 7.0, dr.w - 122.0, 18.0), Align::Left, false, TEXT);
            let age_s = crate::helper::format_rel_age(e.ts, hs.now_unix);
            c.text(&format!("{badge} · {age_s}"), F_SMALL, Rect::new(dr.x + dr.w - 118.0, dr.y + 7.0, 108.0, 18.0), Align::Right, false, bcol);
            c.line((dr.x + 10.0, dr.y + 28.0), (dr.x + dr.w - 10.0, dr.y + 28.0), 1.0, Color(LINE.0, 0.7));

            let mut dy = dr.y + 33.0;
            for s in e.steps.iter().take(3) {
                let tag = if s.corrupted {
                    format!("{} · оскв", s.slot)
                } else if s.filters > 0 {
                    format!("{} · ф{}", s.slot, s.filters)
                } else {
                    s.slot.clone()
                };
                let tr = Rect::new(dr.x + 10.0, dy + 1.0, 62.0, 16.0);
                c.fill(tr, 4.0, Color(ch_accent.0, 0.14));
                c.text(&tag, F_SMALL, tr, Align::Center, false, ch_accent);
                let cnt = format!("лот. {} ({} прод.)", s.total, s.sellers);
                c.text(&cnt, F_SMALL, Rect::new(dr.x + 78.0, dy, 128.0, 18.0), Align::Left, false, DIM);
                let prices = if s.min_price.is_empty() {
                    "нет лотов".into()
                } else if s.min_price == s.max_price {
                    format!("≈ {}", s.p25_price)
                } else {
                    format!("{} · {} · {}", s.min_price, s.p25_price, s.max_price)
                };
                c.text(&prices, F_SMALL, Rect::new(dr.x + 196.0, dy, dr.w - 206.0, 18.0), Align::Right, false, TEXT);
                dy += 21.0;
            }
            if !e.note.is_empty() {
                c.text(&e.note, F_SMALL, Rect::new(dr.x + 10.0, dr.y + dr.h - 22.0, dr.w - 20.0, 16.0), Align::Left, true, bcol);
            } else if e.steps.is_empty() {
                c.text("Шаги ещё не собраны.", F_SMALL, Rect::new(dr.x + 10.0, dy + 4.0, dr.w - 20.0, 18.0), Align::Left, false, FAINT);
            } else {
                let foot = if self.helper_pin == inspect_idx {
                    if e.league.is_empty() {
                        "Закреплено (кликни ещё раз, чтобы открепить)".to_string()
                    } else {
                        format!("{} · закреплено (клик — открепить)", e.league)
                    }
                } else if e.league.is_empty() {
                    "цены: мин · p25 · макс  (клик закрепляет)".to_string()
                } else {
                    format!("{} · цены: мин · p25 · макс  (клик закрепляет)", e.league)
                };
                c.text(&foot, F_SMALL, Rect::new(dr.x + 10.0, dr.y + dr.h - 20.0, dr.w - 20.0, 14.0), Align::Center, false, FAINT);
            }
        } else {
            let msg = if count == 0 {
                "Подробности по каждому шагу (low / high / mid),\nчислу лотов и ценам появятся здесь."
            } else {
                "Наведи курсор на любой предмет выше,\nчтобы увидеть шаги, лоты, продавцов и цены."
            };
            c.text(msg, F_SMALL, Rect::new(dr.x + 16.0, dr.y + 30.0, dr.w - 32.0, 56.0), Align::Center, true, FAINT);
        }
    }

    fn draw_display(&mut self, c: &mut Canvas, x0: f32, top: f32, w: f32) {
        let active = self.active_id();
        let d = self.snap.display;
        let hy = top + 6.0;
        let br = Rect::new(x0 + 8.0, hy + 2.0, 74.0, 24.0);
        let back_hot = active == Some(ItemId::Back);
        if back_hot {
            c.fill(br, 5.0, CARD_HOT);
        }
        draw_back_chevron(c, br.x + 11.0, br.y + 12.0, if back_hot { TEXT } else { DIM });
        c.text("Назад", F_ROW, Rect::new(br.x + 18.0, br.y, 52.0, br.h), Align::Left, false, if back_hot { TEXT } else { DIM });
        self.hits.push(Hit { rect: br, id: ItemId::Back, enabled: true, scrollable: false, content_y: 0.0 });
        c.text("Размер и вид", F_TITLE, Rect::new(x0 + 84.0, hy + 2.0, w - 98.0, 24.0), Align::Right, false, TEXT);
        sep(c, x0, top + 34.0, w);

        let mut y = top + 38.0;

        // ---------------------------------------------------------- инфо о мониторе и итоговом масштабе
        let (sw, sh, sdpi) = self.snap.screen_info;
        let win_pct = ((sdpi as f32 / 96.0) * 100.0).round() as i32;
        let base = settings::auto_base_scale(sdpi, sh, d.auto_scale);
        let eff = settings::effective_scale(sdpi, sh, d.auto_scale, d.scale);
        let base_pct = (base * 100.0).round() as i32;
        let eff_pct = (eff * 100.0).round() as i32;
        let user_pct = (d.scale * 100.0).round() as i32;
        let info_r = Rect::new(x0 + 10.0, y, w - 20.0, 40.0);
        c.fill(info_r, 6.0, CARD);
        c.stroke(info_r, 6.0, 1.0, LINE);
        let line1 = format!("Экран {sw}×{sh} · DPI Windows {win_pct}%");
        let line2 = if d.auto_scale {
            format!("Панель: {eff_pct}%  (авто {base_pct}% × {user_pct}%)")
        } else {
            format!("Панель: {eff_pct}%  (DPI {base_pct}% × {user_pct}%)")
        };
        c.text(&line1, F_SMALL, Rect::new(info_r.x + 8.0, info_r.y + 4.0, info_r.w - 16.0, 15.0), Align::Center, false, DIM);
        c.text(&line2, F_BADGE, Rect::new(info_r.x + 8.0, info_r.y + 20.0, info_r.w - 16.0, 16.0), Align::Center, false, if d.auto_scale { RUNE } else { GOLD });
        y += 46.0;

        // ---------------------------------------------------------- тумблер Автоадаптация
        let auto = d.auto_scale;
        y = self.draw_row(c, x0, y, w, 28.0, ItemId::ToggleAutoScale, true, |c, r, hot| {
            c.text("Автоадаптация под экран", F_ROW, Rect::new(r.x + 8.0, r.y, r.w - 52.0, r.h), Align::Left, false, if hot || auto { TEXT } else { DIM });
            let tr = Rect::new(r.x + r.w - 38.0, r.y + (r.h - 15.0) / 2.0, 28.0, 15.0);
            c.fill(tr, 7.5, if auto { Color(GOOD.0, 0.28) } else { CARD });
            c.stroke(tr, 7.5, 1.0, if auto { Color(GOOD.0, 0.72) } else { LINE });
            let kx = if auto { tr.x + tr.w - 7.5 } else { tr.x + 7.5 };
            c.dot(kx, tr.y + 7.5, 4.5, if auto { GOOD } else { FAINT });
        });
        y += 4.0;

        // ---------------------------------------------------------- быстрые пресеты
        let gap = 5.0;
        let pw = (w - 20.0 - gap * (DISPLAY_PRESETS.len() - 1) as f32) / DISPLAY_PRESETS.len() as f32;
        for (idx, &(name, sc, fs, wd)) in DISPLAY_PRESETS.iter().enumerate() {
            let pr = Rect::new(x0 + 10.0 + idx as f32 * (pw + gap), y, pw, 24.0);
            let id = ItemId::DisplayPreset(idx);
            let is_cur = (d.scale - sc).abs() < 0.005 && (d.font_scale - fs).abs() < 0.005 && (d.panel_width - wd).abs() < 0.005;
            let hot = active == Some(id);
            if is_cur {
                c.fill(pr, 5.0, Color(GOLD.0, 0.22));
                c.stroke(pr, 5.0, 1.0, Color(GOLD.0, 0.72));
            } else if hot {
                c.fill(pr, 5.0, CARD_HOT);
                c.stroke(pr, 5.0, 1.0, FAINT);
            } else {
                c.fill(pr, 5.0, CARD);
                c.stroke(pr, 5.0, 1.0, LINE);
            }
            c.text(name, F_SMALL, pr, Align::Center, false, if is_cur || hot { TEXT } else { DIM });
            self.hits.push(Hit { rect: pr, id, enabled: true, scrollable: false, content_y: 0.0 });
        }
        y += 32.0;

        // ---------------------------------------------------------- 5 ползунков
        for kind in ALL_SLIDERS {
            let (lo, hi) = kind.bounds();
            let val = kind.get(d);
            let pct = (val * 100.0).round() as i32;
            let is_def = (val - 1.0).abs() < 0.005;
            let val_s = format!("{pct}%");

            // верхняя строка: подпись + кликабельное % (сброс этого ползунка в 100%)
            c.text(kind.label(), F_SMALL, Rect::new(x0 + 12.0, y, w - 76.0, 16.0), Align::Left, false, TEXT);
            let vr = Rect::new(x0 + w - 58.0, y, 46.0, 16.0);
            let vhot = active == Some(ItemId::SliderReset(kind));
            if vhot && !is_def {
                c.fill(vr, 4.0, CARD_HOT);
            }
            c.text(&val_s, F_BADGE, vr, Align::Right, false, if vhot && !is_def { TEXT } else if is_def { DIM } else { GOLD });
            self.hits.push(Hit { rect: vr, id: ItemId::SliderReset(kind), enabled: !is_def, scrollable: false, content_y: 0.0 });

            // нижняя строка: [−] [=====●=====] [+]
            let cy = y + 17.0;
            let btn_w = 22.0;
            let btn_h = 20.0;
            let mr = Rect::new(x0 + 10.0, cy, btn_w, btn_h);
            let pr = Rect::new(x0 + w - 10.0 - btn_w, cy, btn_w, btn_h);
            let can_dec = val > lo + 0.004;
            let can_inc = val < hi - 0.004;
            let mhot = can_dec && active == Some(ItemId::SliderStep(kind, -1));
            let phot = can_inc && active == Some(ItemId::SliderStep(kind, 1));
            for (r, enabled, hot, plus) in [(mr, can_dec, mhot, false), (pr, can_inc, phot, true)] {
                c.fill(r, 4.0, if hot { CARD_HOT } else { CARD });
                c.stroke(r, 4.0, 1.0, if hot { GOLD } else { LINE });
                let (cx, my) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                let ink = if !enabled { FAINT } else if hot { TEXT } else { DIM };
                c.line((cx - 3.5, my), (cx + 3.5, my), 1.3, ink);
                if plus {
                    c.line((cx, my - 3.5), (cx, my + 3.5), 1.3, ink);
                }
            }
            self.hits.push(Hit { rect: mr, id: ItemId::SliderStep(kind, -1), enabled: can_dec, scrollable: false, content_y: 0.0 });
            self.hits.push(Hit { rect: pr, id: ItemId::SliderStep(kind, 1), enabled: can_inc, scrollable: false, content_y: 0.0 });

            let tr = Rect::new(mr.x + mr.w + 6.0, cy, pr.x - (mr.x + mr.w) - 12.0, btn_h);
            let dragging = self.dragging == Some(kind);
            let thot = dragging || active == Some(ItemId::SliderTrack(kind));
            let pad = 6.0;
            let rail_x = tr.x + pad;
            let rail_w = (tr.w - 2.0 * pad).max(1.0);
            let rail_y = tr.y + tr.h / 2.0 - 2.0;
            c.fill(Rect::new(rail_x, rail_y, rail_w, 4.0), 2.0, LINE);

            // метка 100% на дорожке
            let def_t = ((1.0 - lo) / (hi - lo)).clamp(0.0, 1.0);
            let def_x = rail_x + def_t * rail_w;
            c.line((def_x, rail_y - 3.0), (def_x, rail_y + 7.0), 1.0, FAINT);

            let t = ((val - lo) / (hi - lo)).clamp(0.0, 1.0);
            let fill_w = (t * rail_w).max(0.0);
            let acc = if dragging { RUNE } else { GOLD };
            if fill_w > 0.5 {
                c.fill(Rect::new(rail_x, rail_y, fill_w, 4.0), 2.0, Color(acc.0, if thot { 0.95 } else { 0.72 }));
            }
            let kx = rail_x + fill_w;
            let ky = tr.y + tr.h / 2.0;
            c.dot(kx, ky, if thot { 5.8 } else { 4.8 }, if thot { TEXT } else { acc });
            c.dot(kx, ky, if thot { 3.2 } else { 2.5 }, acc);

            self.slider_tracks.push((kind, tr));
            self.hits.push(Hit { rect: tr, id: ItemId::SliderTrack(kind), enabled: true, scrollable: false, content_y: 0.0 });
            y += 40.0;
        }
        y += 4.0;

        // ---------------------------------------------------------- живой мини-пример шрифта
        let prev_r = Rect::new(x0 + 10.0, y, w - 20.0, 32.0);
        c.fill(prev_r, 6.0, CARD);
        c.stroke(prev_r, 6.0, 1.0, Color(LINE.0, 0.85));
        let sample_f = Font { size: (13.0 * d.font_scale * 2.0).round() / 2.0, bold: false };
        c.clip(prev_r.inset(3.0));
        c.text("+95 к макс. здоровью · ≈ 12 ex", sample_f, prev_r.inset(4.0), Align::Center, false, Color(0xAFB9EC, 1.0));
        c.unclip();
        y += 38.0;

        // подсказка по точному шагу
        let hint = if self.snap.overlay_visible {
            "Оверлей обновляется сразу · Shift — шаг 1%"
        } else {
            "Shift + клик / тянуть — шаг 1%, клик по % — сброс"
        };
        c.text(hint, Font { size: 10.0, bold: false }, Rect::new(x0 + 10.0, y, w - 20.0, 14.0), Align::Center, false, FAINT);
        y += 18.0;

        sep(c, x0, y, w);
        y += 9.0;

        // ---------------------------------------------------------- Сбросить все размеры
        let can_reset = !d.is_default();
        self.draw_row(c, x0, y, w, 28.0, ItemId::ResetDisplay, can_reset, |c, r, hot| {
            let col = if !can_reset { FAINT } else if hot { GOLD } else { DIM };
            c.text("Сбросить все размеры", F_ROW, r, Align::Center, false, col);
        });
    }

    fn draw_row(&mut self, c: &mut Canvas, x0: f32, y: f32, w: f32, h: f32, id: ItemId, enabled: bool, paint_fn: impl FnOnce(&mut Canvas, Rect, bool)) -> f32 {
        let r = Rect::new(x0 + 6.0, y, w - 12.0, h);
        let hot = enabled && self.active_id() == Some(id);
        if hot && id != ItemId::Exit {
            c.fill(r, 6.0, CARD_HOT);
        }
        paint_fn(c, r, hot);
        self.hits.push(Hit { rect: r, id, enabled, scrollable: false, content_y: 0.0 });
        y + h
    }

    fn activate(&mut self, id: ItemId, shift: bool) -> MenuCmd {
        let Some(hit) = self.hits.iter().find(|h| h.id == id && h.enabled) else { return MenuCmd::None };
        let _ = hit;
        match id {
            ItemId::DismissKeys => MenuCmd::Close { reason: CloseReason::Esc },
            ItemId::OpenPreferences | ItemId::OpenKeys => {
                let next = if id == ItemId::OpenKeys { MenuView::Keys } else { MenuView::Settings };
                if self.view == next { return MenuCmd::None; }
                if self.view == MenuView::Main {
                    self.restore_position();
                    self.editor = key_editor::Editor::new(self.snap.bindings.clone());
                }
                self.editor.recording = None;
                let keys_focus_changed = self.view == MenuView::Keys || next == MenuView::Keys;
                self.view = next;
                self.focus = None;
                self.hover = None;
                if keys_focus_changed { self.push_event(MenuEvent::KeysFocus); }
                MenuCmd::Redraw
            }
            ItemId::ResetKey(_) | ItemId::ResetOnlyGame | ItemId::ResetMiddle | ItemId::ScanMouse |
            ItemId::Bind(_) | ItemId::OnlyGame | ItemId::Middle | ItemId::SaveKeys | ItemId::DefaultKeys => self.key_action(id),
            ItemId::OpenLeagues => {
                self.view = MenuView::Leagues;
                self.scroll = 0.0;
                self.hover = None;
                self.focus = None;
                MenuCmd::Redraw
            }
            ItemId::OpenDisplay => {
                self.view = MenuView::Display;
                self.scroll = 0.0;
                self.hover = None;
                self.focus = None;
                MenuCmd::Redraw
            }
            ItemId::OpenHelper => {
                self.view = MenuView::Helper;
                self.scroll = 0.0;
                self.hover = None;
                self.focus = None;
                MenuCmd::Redraw
            }
            ItemId::HelperItem(idx) => {
                self.helper_pin = if self.helper_pin == Some(idx) { None } else { Some(idx) };
                MenuCmd::Redraw
            }
            ItemId::ClearHelperHistory => {
                self.helper_pin = None;
                self.snap.helper.entries.clear();
                self.push_event(MenuEvent::Act(MenuAct::ClearHelperHistory));
                MenuCmd::Redraw
            }
            ItemId::Back => {
                if self.view == MenuView::Keys { self.push_event(MenuEvent::KeysFocus); }
                let back_to = if self.preferences() {
                    (self.work, self.mon_dpi, self.mon_h) = monitor_at(self.anchor);
                    ItemId::OpenPreferences
                } else if self.view == MenuView::Display {
                    ItemId::OpenDisplay
                } else if self.view == MenuView::Helper {
                    ItemId::OpenHelper
                } else {
                    ItemId::OpenLeagues
                };
                self.view = MenuView::Main;
                self.scroll = 0.0;
                self.hover = None;
                self.focus = Some(back_to);
                MenuCmd::Redraw
            }
            ItemId::ToggleAutoScale => {
                self.snap.display.auto_scale = !self.snap.display.auto_scale;
                self.push_event(MenuEvent::Act(MenuAct::SetDisplay { cfg: self.snap.display, save: true }));
                MenuCmd::Redraw
            }
            ItemId::DisplayPreset(idx) => {
                if let Some(&(_, sc, fs, wd)) = DISPLAY_PRESETS.get(idx) {
                    self.snap.display.scale = sc;
                    self.snap.display.font_scale = fs;
                    self.snap.display.panel_width = wd;
                    self.snap.display = self.snap.display.clamped();
                    self.push_event(MenuEvent::Act(MenuAct::SetDisplay { cfg: self.snap.display, save: true }));
                    MenuCmd::Redraw
                } else {
                    MenuCmd::None
                }
            }
            ItemId::SliderStep(kind, dir) => {
                if self.step_slider(kind, dir, shift) {
                    MenuCmd::Redraw
                } else {
                    MenuCmd::None
                }
            }
            ItemId::SliderReset(kind) => {
                let mut d = self.snap.display;
                kind.set(&mut d, 1.0);
                if d != self.snap.display {
                    self.snap.display = d;
                    self.push_event(MenuEvent::Act(MenuAct::SetDisplay { cfg: d, save: true }));
                    MenuCmd::Redraw
                } else {
                    MenuCmd::None
                }
            }
            ItemId::SliderTrack(_) => MenuCmd::None,
            ItemId::ResetDisplay => {
                let d = DisplayCfg::default();
                if self.snap.display != d {
                    self.snap.display = d;
                    self.push_event(MenuEvent::Act(MenuAct::SetDisplay { cfg: d, save: true }));
                    MenuCmd::Redraw
                } else {
                    MenuCmd::None
                }
            }
            ItemId::UpdateBtn => {
                let act = match self.snap.fresh {
                    Fresh::Ready(_) => MenuAct::Update,
                    Fresh::Failed if self.snap.has_release => MenuAct::Update,
                    _ => MenuAct::CheckUpdate,
                };
                if matches!(act, MenuAct::CheckUpdate) {
                    self.check_note = None;
                }
                self.push_event(MenuEvent::Act(act));
                MenuCmd::None
            }
            ItemId::Channel(ch) => {
                self.push_event(MenuEvent::Act(MenuAct::SwitchChannel(ch)));
                MenuCmd::None
            }
            ItemId::DismissSwitchErr => {
                self.push_event(MenuEvent::Act(MenuAct::DismissSwitchError));
                MenuCmd::None
            }
            ItemId::ToggleHelper => {
                self.snap.helper_on = !self.snap.helper_on;
                self.push_event(MenuEvent::Act(MenuAct::ToggleHelper));
                MenuCmd::Redraw
            }
            ItemId::ToggleAutostart => {
                self.push_event(MenuEvent::Act(MenuAct::ToggleAutostart));
                MenuCmd::None
            }
            ItemId::CheckClipboard => MenuCmd::CloseAndAct { act: MenuAct::CheckClipboard, return_focus: self.from_overlay },
            ItemId::ToggleExpedition => MenuCmd::CloseAndAct { act: MenuAct::ToggleExpedition, return_focus: self.from_overlay },
            ItemId::ToggleWraemap => {
                self.push_event(MenuEvent::Act(MenuAct::ToggleWraemap));
                MenuCmd::None
            }
            ItemId::ToggleBookPrices => MenuCmd::CloseAndAct { act: MenuAct::ToggleBookPrices, return_focus: self.from_overlay },
            ItemId::ResetLimit => MenuCmd::CloseAndAct { act: MenuAct::ResetLimit, return_focus: self.from_overlay },
            ItemId::Reload => MenuCmd::CloseAndAct { act: MenuAct::Reload, return_focus: self.from_overlay },
            ItemId::OpenSettings => MenuCmd::CloseAndAct { act: MenuAct::OpenSettings, return_focus: false },
            ItemId::Exit => MenuCmd::CloseAndAct { act: MenuAct::Exit, return_focus: false },
            ItemId::LeagueAuto => MenuCmd::CloseAndAct { act: MenuAct::SetLeague(None), return_focus: self.from_overlay },
            ItemId::League(i) => {
                let name = self.snap.leagues.get(i).cloned();
                MenuCmd::CloseAndAct { act: MenuAct::SetLeague(name), return_focus: self.from_overlay }
            }
        }
    }

    fn on_key(&mut self, vk: u32, shift: bool) -> MenuCmd {
        match vk {
            x if x == VK_ESCAPE.0 as u32 => MenuCmd::Close { reason: CloseReason::Esc },
            x if x == VK_DOWN.0 as u32 => if self.move_focus(1) { MenuCmd::Redraw } else { MenuCmd::None },
            x if x == VK_UP.0 as u32 => if self.move_focus(-1) { MenuCmd::Redraw } else { MenuCmd::None },
            x if x == VK_TAB.0 as u32 => if self.move_focus(if shift { -1 } else { 1 }) { MenuCmd::Redraw } else { MenuCmd::None },
            x if x == VK_HOME.0 as u32 => if self.focus_edge(false) { MenuCmd::Redraw } else { MenuCmd::None },
            x if x == VK_END.0 as u32 => if self.focus_edge(true) { MenuCmd::Redraw } else { MenuCmd::None },
            x if x == VK_RIGHT.0 as u32 => match self.focus {
                Some(ItemId::OpenLeagues) => self.activate(ItemId::OpenLeagues, shift),
                Some(ItemId::OpenKeys) => self.activate(ItemId::OpenKeys, shift),
                Some(ItemId::OpenDisplay) => self.activate(ItemId::OpenDisplay, shift),
                Some(ItemId::OpenHelper) => self.activate(ItemId::OpenHelper, shift),
                Some(ItemId::OpenPreferences) => self.activate(ItemId::OpenPreferences, shift),
                Some(ItemId::SliderTrack(k)) => if self.step_slider(k, 1, shift) { MenuCmd::Redraw } else { MenuCmd::None },
                Some(ItemId::Channel(Channel::Stable)) => if self.move_focus(1) { MenuCmd::Redraw } else { MenuCmd::None },
                _ => MenuCmd::None,
            },
            x if x == VK_LEFT.0 as u32 || x == VK_BACK.0 as u32 => match (self.view, self.focus) {
                (MenuView::Display, Some(ItemId::SliderTrack(k))) if vk == VK_LEFT.0 as u32 => {
                    if self.step_slider(k, -1, shift) { MenuCmd::Redraw } else { MenuCmd::None }
                }
                (MenuView::Settings | MenuView::Keys, _) if vk == VK_BACK.0 as u32 => self.activate(ItemId::Back, shift),
                (MenuView::Display | MenuView::Helper, _) if vk == VK_BACK.0 as u32 => self.activate(ItemId::Back, shift),
                (MenuView::Leagues, _) if !self.started_in_leagues => self.activate(ItemId::Back, shift),
                (_, Some(ItemId::Channel(Channel::Beta))) if vk == VK_LEFT.0 as u32 => if self.move_focus(-1) { MenuCmd::Redraw } else { MenuCmd::None },
                _ => MenuCmd::None,
            },
            x if x == VK_RETURN.0 as u32 || x == VK_SPACE.0 as u32 => {
                if let Some(id) = self.focus {
                    self.activate(id, shift)
                } else {
                    MenuCmd::None
                }
            }
            _ => MenuCmd::None,
        }
    }
}

enum MenuCmd {
    None,
    Redraw,
    Close { reason: CloseReason },
    CloseAndAct { act: MenuAct, return_focus: bool },
}

pub struct TrayMenu {
    hwnd: HWND,
    inner: Rc<RefCell<MenuInner>>,
}

impl TrayMenu {
    pub fn new(owner: HWND) -> Self {
        let mut menu = MenuInner::new(owner);
        menu.preferences_pos = std::fs::read_to_string(super::config::dir().join("settings_window.txt"))
            .ok().and_then(|s| {
                let (x, y) = s.trim().split_once(' ')?;
                Some((x.parse().ok()?, y.parse().ok()?))
            });
        Self { hwnd: HWND::default(), inner: Rc::new(RefCell::new(menu)) }
    }

    pub fn editing_keys(&self) -> bool {
        self.inner.try_borrow().is_ok_and(|i| i.is_open && i.view == MenuView::Keys)
    }

    pub fn is_open(&self) -> bool {
        self.inner.try_borrow().is_ok_and(|i| i.is_open)
    }

    pub fn pop_event(&self) -> Option<MenuEvent> {
        self.inner.borrow_mut().pending.pop_front()
    }

    /// Обработка сообщений значка трея с защитой от bounce на Win10 и Win11 (`^`).
    /// Возвращает `true`, если нужно открыть меню.
    pub fn on_tray_msg(&mut self, msg: u32) -> bool {
        let should_close = {
            let mut i = self.inner.borrow_mut();
            let recent_tray = i.closed_on_tray && i.closed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(BOUNCE_MS));
            match msg {
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                    if i.is_open || recent_tray {
                        i.suppress_l = true;
                        i.is_open
                    } else {
                        i.suppress_l = false;
                        false
                    }
                }
                WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => {
                    if i.is_open || recent_tray {
                        i.suppress_r = true;
                        i.is_open
                    } else {
                        i.suppress_r = false;
                        false
                    }
                }
                WM_LBUTTONUP => {
                    if i.is_open {
                        return false;
                    }
                    if i.suppress_l {
                        i.suppress_l = false;
                        return false;
                    }
                    return true;
                }
                WM_RBUTTONUP => {
                    if i.is_open {
                        return false;
                    }
                    if i.suppress_r {
                        i.suppress_r = false;
                        return false;
                    }
                    return true;
                }
                _ => return false,
            }
        };
        if should_close {
            self.close(CloseReason::Toggle, false);
        }
        false
    }

    fn ensure_window(&mut self) -> bool {
        if !self.hwnd.is_invalid() {
            return true;
        }
        unsafe {
            let inst = GetModuleHandleW(None).unwrap_or_default();
            let cls = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(menu_proc),
                hInstance: inst.into(),
                lpszClassName: MENU_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassExW(&cls);
            let ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            let Ok(h) = CreateWindowExW(ex, MENU_CLASS, w!("WraeScopeMenu"), WS_POPUP, 0, 0, 10, 10, None, None, Some(inst.into()), None) else {
                return false;
            };
            let raw = Rc::into_raw(Rc::clone(&self.inner));
            SetWindowLongPtrW(h, GWLP_USERDATA, raw as isize);
            self.hwnd = h;
            true
        }
    }

    pub fn open(&mut self, snap: MenuSnap, view: MenuView, from_overlay: bool, return_game: HWND) {
        if !self.ensure_window() {
            return;
        }
        let mut cur = POINT::default();
        let _ = unsafe { GetCursorPos(&mut cur) };
        let (work, mon_dpi, mon_h) = monitor_at((cur.x, cur.y));
        let dpi = settings::effective_dpi(mon_dpi, mon_h, snap.display.auto_scale, snap.display.menu_scale);
        let canvas = {
            let mut i = self.inner.borrow_mut();
            let need_new = i.canvas.is_none() || (i.dpi - dpi).abs() > 0.5;
            i.mon_dpi = mon_dpi;
            i.mon_h = mon_h;
            i.dpi = dpi;
            if need_new {
                i.canvas = None;
                Canvas::new(dpi).ok()
            } else {
                i.canvas.take()
            }
        };
        let Some(canvas) = canvas else { return };

        let (canvas, pos, _size) = {
            let mut i = self.inner.borrow_mut();
            i.is_open = true;
            i.limit_row_sticky = snap.wait_secs > 0;
            i.snap = snap;
            i.view = view;
            i.started_in_leagues = view == MenuView::Leagues;
            i.hover = None;
            i.focus = None;
            i.pressed = None;
            i.dragging = None;
            i.slider_tracks.clear();
            i.scroll = 0.0;
            i.tracking = false;
            i.closed_on_tray = false;
            i.check_note = None;
            i.spin_angle = 0.0;
            i.from_overlay = from_overlay;
            i.return_game = return_game;
            i.anchor = (cur.x, cur.y);
            i.work = work;
            i.grow_up = cur.y > work.1 + work.3 / 2;
            i.grow_left = cur.x > work.0 + work.2 / 2;
            i.layout_and_draw(canvas)
        };

        // Жёсткий инвариант: все займы RefCell сброшены до Win32-вызовов!
        let h = self.hwnd;
        let _ = canvas.present(h, pos.0, pos.1, 255);
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(h);
        }
        let got_fg = unsafe { GetForegroundWindow() == h };
        if !got_fg {
            unsafe {
                let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_RBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_ESCAPE.0 as i32);
                SetTimer(Some(h), T_MENU_GUARD, 60, None);
            }
        }
        let mut i = self.inner.borrow_mut();
        if i.is_open {
            i.canvas = Some(canvas);
            i.fallback_timer = !got_fg;
        }
        drop(i);
        self.update_anim_timer();
    }

    pub fn sync(&mut self, snap: MenuSnap, tick_only: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        let redraw_canvas = {
            let mut i = self.inner.borrow_mut();
            if !i.is_open {
                return;
            }
            if snap.wait_secs > 0 {
                i.limit_row_sticky = true;
            }
            if snap.checking_update || snap.fresh == Fresh::Busy {
                i.check_note = None;
            }
            i.snap = snap;
            if tick_only && (i.view != MenuView::Main || !i.show_limit_row()) {
                return;
            }
            if i.dragging.is_none() {
                let want_dpi = i.desired_dpi();
                if (want_dpi - i.dpi).abs() > 0.5 {
                    i.dpi = want_dpi;
                    i.canvas = None;
                    Canvas::new(want_dpi).ok()
                } else {
                    i.canvas.take()
                }
            } else {
                i.canvas.take()
            }
        };
        if let Some(c) = redraw_canvas {
            let (c, pos) = {
                let mut i = self.inner.borrow_mut();
                let (c, pos, _) = i.layout_and_draw(c);
                (c, pos)
            };
            let _ = c.present(self.hwnd, pos.0, pos.1, 255);
            let mut i = self.inner.borrow_mut();
            if i.is_open {
                i.canvas = Some(c);
            }
        }
        if !tick_only {
            self.update_anim_timer();
        }
    }

    pub fn show_check_note(&mut self, text: String, tone: CheckTone) {
        if self.hwnd.is_invalid() {
            return;
        }
        let h = self.hwnd;
        let redraw_canvas = {
            let mut i = self.inner.borrow_mut();
            if !i.is_open {
                return;
            }
            i.check_note = Some((text, tone));
            i.note_timer = true;
            i.canvas.take()
        };
        unsafe {
            SetTimer(Some(h), T_MENU_NOTE, NOTE_MS, None);
        }
        if let Some(c) = redraw_canvas {
            let (c, pos) = {
                let mut i = self.inner.borrow_mut();
                let (c, pos, _) = i.layout_and_draw(c);
                (c, pos)
            };
            let _ = c.present(h, pos.0, pos.1, 255);
            let mut i = self.inner.borrow_mut();
            if i.is_open {
                i.canvas = Some(c);
            }
        }
        self.update_anim_timer();
    }

    fn update_anim_timer(&mut self) {
        let h = self.hwnd;
        if h.is_invalid() {
            return;
        }
        let action = {
            let mut i = self.inner.borrow_mut();
            let want = i.is_open && (i.snap.checking_update || i.snap.fresh == Fresh::Busy || matches!(i.snap.switching, Switch::Busy(..)));
            if want && !i.anim_timer {
                i.anim_timer = true;
                1
            } else if !want && i.anim_timer {
                i.anim_timer = false;
                2
            } else {
                0
            }
        };
        unsafe {
            match action {
                1 => {
                    SetTimer(Some(h), T_MENU_ANIM, ANIM_MS, None);
                }
                2 => {
                    let _ = KillTimer(Some(h), T_MENU_ANIM);
                }
                _ => {}
            }
        }
    }

    pub fn close(&mut self, reason: CloseReason, return_focus_override: bool) {
        let h = self.hwnd;
        let (was_open, timers, return_game, closed_on_tray) = close_inner(&self.inner, reason, return_focus_override);
        if !was_open || h.is_invalid() {
            return;
        }
        run_close_win32(h, timers, return_game, closed_on_tray);
    }

    pub fn destroy(&mut self) {
        let h = std::mem::take(&mut self.hwnd);
        let timers = {
            let mut i = self.inner.borrow_mut();
            i.is_open = false;
            i.canvas = None;
            (
                std::mem::take(&mut i.fallback_timer),
                std::mem::take(&mut i.anim_timer),
                std::mem::take(&mut i.note_timer),
            )
        };
        if !h.is_invalid() {
            unsafe {
                if timers.0 {
                    let _ = KillTimer(Some(h), T_MENU_GUARD);
                }
                if timers.1 {
                    let _ = KillTimer(Some(h), T_MENU_ANIM);
                }
                if timers.2 {
                    let _ = KillTimer(Some(h), T_MENU_NOTE);
                }
                // GWLP_USERDATA НЕ обнуляем — единственный владелец освобождения `WM_NCDESTROY`.
                let _ = DestroyWindow(h);
            }
        }
    }
}

fn close_inner(cell: &RefCell<MenuInner>, reason: CloseReason, return_focus_override: bool) -> (bool, (bool, bool, bool), HWND, bool) {
    let mut i = cell.borrow_mut();
    if !i.is_open {
        return (false, (false, false, false), HWND::default(), false);
    }
    i.is_open = false;
    i.canvas = None;
    i.hover = None;
    i.focus = None;
    i.pressed = None;
    i.dragging = None;
    i.move_offset = None;
    i.tracking = false;
    i.check_note = None;
    i.limit_row_sticky = false;
    let timers = (
        std::mem::take(&mut i.fallback_timer),
        std::mem::take(&mut i.anim_timer),
        std::mem::take(&mut i.note_timer),
    );
    let closed_on_tray = reason == CloseReason::Inactive && cursor_on_tray();
    if reason == CloseReason::Inactive {
        i.closed_at = Some(Instant::now());
        i.closed_on_tray = closed_on_tray;
    } else {
        i.closed_on_tray = false;
    }
    let want_return = match reason {
        CloseReason::Esc => i.from_overlay,
        CloseReason::Action => return_focus_override,
        _ => false,
    };
    let game = if want_return { i.return_game } else { HWND::default() };
    if i.view == MenuView::Keys { i.push_event(MenuEvent::KeysFocus); }
    i.push_event(MenuEvent::Closed);
    (true, timers, game, closed_on_tray)
}

fn run_close_win32(h: HWND, timers: (bool, bool, bool), game: HWND, _closed_on_tray: bool) {
    unsafe {
        if GetCapture() == h { let _ = ReleaseCapture(); }
        if timers.0 {
            let _ = KillTimer(Some(h), T_MENU_GUARD);
        }
        if timers.1 {
            let _ = KillTimer(Some(h), T_MENU_ANIM);
        }
        if timers.2 {
            let _ = KillTimer(Some(h), T_MENU_NOTE);
        }
        if !game.is_invalid() && IsWindow(Some(game)).as_bool() && !IsIconic(game).as_bool() {
            let _ = SetForegroundWindow(game);
        }
        let _ = ShowWindow(h, SW_HIDE);
    }
}

fn redraw_from_proc(h: HWND, cell: &RefCell<MenuInner>) {
    let canvas = {
        let Ok(mut i) = cell.try_borrow_mut() else { return };
        if !i.is_open {
            return;
        }
        if i.dragging.is_none() {
            let want_dpi = i.desired_dpi();
            if (want_dpi - i.dpi).abs() > 0.5 {
                i.dpi = want_dpi;
                i.canvas = None;
                Canvas::new(want_dpi).ok()
            } else {
                i.canvas.take()
            }
        } else {
            i.canvas.take()
        }
    };
    let Some(c) = canvas else { return };
    let (c, pos) = {
        let Ok(mut i) = cell.try_borrow_mut() else { return };
        let (c, pos, _) = i.layout_and_draw(c);
        (c, pos)
    };
    let _ = c.present(h, pos.0, pos.1, 255);
    if let Ok(mut i) = cell.try_borrow_mut() {
        if i.is_open {
            i.canvas = Some(c);
        }
    }
}

fn apply_cmd(h: HWND, cell: &RefCell<MenuInner>, cmd: MenuCmd) {
    match cmd {
        MenuCmd::None => {}
        MenuCmd::Redraw => redraw_from_proc(h, cell),
        MenuCmd::Close { reason } => {
            let (was, kill_guard, game, ct) = close_inner(cell, reason, false);
            if was {
                run_close_win32(h, kill_guard, game, ct);
            }
        }
        MenuCmd::CloseAndAct { act, return_focus } => {
            let (was, kill_guard, game, ct) = close_inner(cell, CloseReason::Action, return_focus);
            if was {
                run_close_win32(h, kill_guard, game, ct);
            }
            if let Ok(mut i) = cell.try_borrow_mut() {
                i.push_event(MenuEvent::Act(act));
            }
        }
    }
}

unsafe extern "system" fn menu_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<MenuInner>;
    if ptr.is_null() {
        return DefWindowProcW(h, m, wp, lp);
    }
    if m == WM_NCDESTROY {
        SetWindowLongPtrW(h, GWLP_USERDATA, 0);
        drop(Rc::from_raw(ptr));
        return DefWindowProcW(h, m, wp, lp);
    }
    let cell = &*ptr;
    match m {
        WM_DPICHANGED if cell.try_borrow().is_ok_and(|i| i.preferences()) => LRESULT(0),
        WM_CLOSE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            let (was, kill_guard, game, ct) = close_inner(cell, CloseReason::OutsideClick, false);
            if was {
                run_close_win32(h, kill_guard, game, ct);
            }
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            let state = (wp.0 & 0xFFFF) as u32;
            if state == WA_INACTIVE {
                let is_open = cell.try_borrow().is_ok_and(|i| i.is_open);
                if !is_open {
                    return LRESULT(0);
                }
                let (was, kill_guard, game, ct) = close_inner(cell, CloseReason::Inactive, false);
                if was {
                    run_close_win32(h, kill_guard, game, ct);
                }
            } else {
                let kill_guard = cell.try_borrow_mut().ok().map(|mut i| std::mem::take(&mut i.fallback_timer)).unwrap_or(false);
                if kill_guard {
                    let _ = KillTimer(Some(h), T_MENU_GUARD);
                }
            }
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == T_MENU_ANIM => {
            let keep = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                let want = i.is_open && (i.snap.checking_update || i.snap.fresh == Fresh::Busy || matches!(i.snap.switching, Switch::Busy(..)));
                if !want {
                    i.anim_timer = false;
                    false
                } else {
                    i.spin_angle = (i.spin_angle + 0.42) % std::f32::consts::TAU;
                    i.view == MenuView::Main
                }
            };
            if !keep {
                let still_open = cell.try_borrow().is_ok_and(|i| i.is_open && i.anim_timer);
                if !still_open {
                    let _ = KillTimer(Some(h), T_MENU_ANIM);
                }
                return LRESULT(0);
            }
            redraw_from_proc(h, cell);
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == T_MENU_NOTE => {
            let _ = KillTimer(Some(h), T_MENU_NOTE);
            let redraw = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                i.note_timer = false;
                let had = i.check_note.take().is_some();
                had && i.is_open && i.view == MenuView::Main
            };
            if redraw {
                redraw_from_proc(h, cell);
            }
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == T_MENU_GUARD => {
            let (is_open, pos, size) = match cell.try_borrow() {
                Ok(i) => (i.is_open, i.win_pos, i.win_size),
                Err(_) => return LRESULT(0),
            };
            if !is_open {
                let _ = KillTimer(Some(h), T_MENU_GUARD);
                return LRESULT(0);
            }
            if GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8001 != 0 {
                let (was, kill_guard, game, ct) = close_inner(cell, CloseReason::Esc, false);
                if was {
                    run_close_win32(h, kill_guard, game, ct);
                }
                return LRESULT(0);
            }
            let click = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 | GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16) & 0x8001 != 0;
            if click {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let inside = p.x >= pos.0 && p.x < pos.0 + size.0 && p.y >= pos.1 && p.y < pos.1 + size.1;
                if !inside {
                    let (was, kill_guard, game, ct) = close_inner(cell, CloseReason::OutsideClick, false);
                    if was {
                        run_close_win32(h, kill_guard, game, ct);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let moving = cell.try_borrow().ok().and_then(|i| i.move_offset);
            if let Some((dx, dy)) = moving {
                let mut p = POINT::default();
                if GetCursorPos(&mut p).is_err() { return LRESULT(0); }
                let (work, dpi, height) = monitor_at((p.x, p.y));
                let (pos, changed) = {
                    let mut i = cell.borrow_mut();
                    let changed = work != i.work || dpi != i.mon_dpi;
                    (i.work, i.mon_dpi, i.mon_h) = (work, dpi, height);
                    let pos = stay::fit((p.x - dx, p.y - dy), i.win_size, work);
                    i.win_pos = pos;
                    i.preferences_pos = Some(pos);
                    (pos, changed)
                };
                if changed {
                    redraw_from_proc(h, cell);
                } else {
                    let _ = SetWindowPos(h, None, pos.0, pos.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
                }
                return LRESULT(0);
            }
            let fine = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (need_track, redraw) = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                if !i.is_open {
                    return LRESULT(0);
                }
                let k = i.scale();
                let x = (lp.0 & 0xFFFF) as i16 as f32 / k;
                let y = (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k;
                if let Some(kind) = i.dragging {
                    let changed = i.set_slider_at(kind, x, fine, false);
                    (false, changed)
                } else {
                    let need_track = !i.tracking;
                    let hit = i.hit_at(x, y).filter(|(_, en)| *en).map(|(id, _)| id);
                    let changed = i.hover != hit || i.focus.is_some();
                    i.hover = hit;
                    if changed {
                        i.focus = None;
                    }
                    if need_track {
                        i.tracking = true;
                    }
                    (need_track, changed)
                }
            };
            if need_track {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            if redraw {
                redraw_from_proc(h, cell);
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE_ => {
            let changed = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                i.tracking = false;
                if i.dragging.is_some() {
                    false
                } else {
                    let old = i.hover.take();
                    old.is_some()
                }
            };
            if changed {
                redraw_from_proc(h, cell);
            }
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            if cell.try_borrow().is_ok_and(|i| i.preferences()) {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(h, &mut p);
                if cell.try_borrow().is_ok_and(|i| i.move_offset.is_some() || i.in_title(p.x as f32 / i.scale(), p.y as f32 / i.scale())) {
                    SetCursor(LoadCursorW(None, IDC_SIZEALL).ok());
                    return LRESULT(1);
                }
            }
            let hand = cell.try_borrow().is_ok_and(|i| i.hover.is_some() || i.dragging.is_some());
            SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
            return LRESULT(1);
        }
        WM_LBUTTONDOWN => {
            let fine = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (start_drag, redraw) = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                if !i.is_open {
                    return LRESULT(0);
                }
                let k = i.scale();
                let x = (lp.0 & 0xFFFF) as i16 as f32 / k;
                let y = (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k;
                let hit = i.hit_at(x, y).filter(|(_, en)| *en).map(|(id, _)| id);
                if i.in_title(x, y) {
                    i.move_offset = Some(((x*k).round() as i32, (y*k).round() as i32));
                    i.pressed = None;
                    (true, false)
                } else if let Some(ItemId::SliderTrack(kind)) = hit {
                    i.dragging = Some(kind);
                    i.pressed = None;
                    i.hover = hit;
                    let _ = i.set_slider_at(kind, x, fine, false);
                    (true, true)
                } else {
                    i.pressed = hit;
                    (false, false)
                }
            };
            if start_drag {
                SetCapture(h);
            }
            if redraw {
                redraw_from_proc(h, cell);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (was_drag, cmd) = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                if !i.is_open {
                    return LRESULT(0);
                }
                let k = i.scale();
                let x = (lp.0 & 0xFFFF) as i16 as f32 / k;
                let y = (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k;
                if i.move_offset.take().is_some() {
                    if i.preferences_pos.is_some() {
                        let (x, y) = i.win_pos;
                        i.preferences_pos = Some((x, y));
                        let file = super::config::dir().join("settings_window.txt");
                        if let Err(e) = std::fs::write(file, format!("{x} {y}\n")) {
                            super::net::log(&format!("settings_window.txt: {e}"));
                        }
                    }
                    (true, MenuCmd::None)
                } else if let Some(kind) = i.dragging.take() {
                    let _ = i.set_slider_at(kind, x, shift, true);
                    (true, MenuCmd::Redraw)
                } else {
                    let hit = i.hit_at(x, y).filter(|(_, en)| *en).map(|(id, _)| id);
                    let pressed = i.pressed.take();
                    if let Some(id) = hit.filter(|id| pressed == Some(*id)) {
                        (false, i.activate(id, shift))
                    } else {
                        (false, MenuCmd::None)
                    }
                }
            };
            if was_drag {
                let _ = ReleaseCapture();
            }
            apply_cmd(h, cell, cmd);
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            let redraw = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                i.move_offset = None;
                if i.dragging.take().is_some() {
                    let cfg = i.snap.display;
                    i.push_event(MenuEvent::Act(MenuAct::SetDisplay { cfg, save: true }));
                    i.is_open
                } else {
                    false
                }
            };
            if redraw {
                redraw_from_proc(h, cell);
            }
            return LRESULT(0);
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP => return LRESULT(0),
        WM_MOUSEWHEEL => {
            let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: (lp.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(h, &mut p);
            let up = (wp.0 >> 16) as i16 > 0;
            let redraw = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                if !i.is_open || !matches!(i.view, MenuView::Leagues | MenuView::Helper) || i.max_scroll <= 0.0 {
                    return LRESULT(0);
                }
                let old = i.scroll;
                i.scroll = (i.scroll + if up { -56.0 } else { 56.0 }).clamp(0.0, i.max_scroll);
                (i.scroll - old).abs() > 0.5
            };
            if redraw {
                redraw_from_proc(h, cell);
            }
            return LRESULT(0);
        }
        WM_SYSCHAR if cell.try_borrow().is_ok_and(|i| i.view == MenuView::Keys) => LRESULT(0),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let cmd = {
                let Ok(mut i) = cell.try_borrow_mut() else { return LRESULT(0) };
                if !i.is_open {
                    return LRESULT(0);
                }
                if i.view == MenuView::Keys && (lp.0 & (1 << 30)) != 0 {
                    return LRESULT(0);
                }
                if i.view == MenuView::Keys && i.editor.recording.is_some() {
                    i.record_key(wp.0 as u32, GetKeyState(VK_CONTROL.0 as i32) < 0,
                        GetKeyState(VK_MENU.0 as i32) < 0, shift)
                } else if m == WM_SYSKEYDOWN {
                    drop(i);
                    return DefWindowProcW(h, m, wp, lp);
                } else {
                    i.on_key(wp.0 as u32, shift)
                }
            };
            apply_cmd(h, cell, cmd);
            return LRESULT(0);
        }
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

fn monitor_at((x, y): (i32, i32)) -> (Area, u32, i32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (area_of(mi.rcWork), dx, (mi.rcMonitor.bottom - mi.rcMonitor.top).max(1))
    }
}

fn area_of(r: RECT) -> Area {
    (r.left, r.top, r.right - r.left, r.bottom - r.top)
}

fn cursor_on_tray() -> bool {
    unsafe {
        let mut p = POINT::default();
        if GetCursorPos(&mut p).is_err() {
            return false;
        }
        let under = WindowFromPoint(p);
        if under.is_invalid() {
            return false;
        }
        let root = GetAncestor(under, GA_ROOT);
        let target = if root.is_invalid() { under } else { root };
        let mut buf = [0u16; 64];
        let n = GetClassNameW(target, &mut buf) as usize;
        if n == 0 {
            return false;
        }
        let cls = String::from_utf16_lossy(&buf[..n]);
        matches!(
            cls.as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland"
        )
    }
}

fn wrap_truncate(c: &mut Canvas, text: &str, f: Font, max_w: f32, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let try_line = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if c.measure(&try_line, f, max_w + 40.0, false).0 <= max_w || cur.is_empty() {
            cur = try_line;
        } else {
            lines.push(cur);
            cur = word.to_string();
            if lines.len() == max_lines {
                break;
            }
        }
    }
    if !cur.is_empty() && lines.len() < max_lines {
        lines.push(cur);
    } else if !cur.is_empty() && lines.len() == max_lines {
        let last = lines.last_mut().unwrap();
        let mut s = last.clone();
        while !s.is_empty() && c.measure(&format!("{s}…"), f, max_w + 40.0, false).0 > max_w {
            s.pop();
        }
        *last = format!("{s}…");
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

// ------------------------------------------------------------------ примитивы и иконки

fn sep(c: &Canvas, x0: f32, y: f32, w: f32) {
    c.line((x0 + 10.0, y + 4.0), (x0 + w - 10.0, y + 4.0), 1.0, Color(LINE.0, 0.75));
}

fn draw_chevron(c: &Canvas, cx: f32, cy: f32, down: bool, col: Color) {
    if down {
        c.line((cx - 3.5, cy - 1.5), (cx, cy + 2.0), 1.2, col);
        c.line((cx, cy + 2.0), (cx + 3.5, cy - 1.5), 1.2, col);
    } else {
        c.line((cx - 1.5, cy - 3.5), (cx + 2.0, cy), 1.2, col);
        c.line((cx + 2.0, cy), (cx - 1.5, cy + 3.5), 1.2, col);
    }
}

fn draw_back_chevron(c: &Canvas, cx: f32, cy: f32, col: Color) {
    c.line((cx + 1.5, cy - 3.5), (cx - 2.0, cy), 1.2, col);
    c.line((cx - 2.0, cy), (cx + 1.5, cy + 3.5), 1.2, col);
}

fn draw_search_icon(c: &Canvas, cx: f32, cy: f32, col: Color, bg: Color) {
    c.dot(cx - 1.0, cy - 1.0, 4.0, col);
    c.dot(cx - 1.0, cy - 1.0, 2.7, bg);
    c.line((cx + 1.8, cy + 1.8), (cx + 4.5, cy + 4.5), 1.3, col);
}

fn draw_diamond_icon(c: &Canvas, cx: f32, cy: f32, col: Color) {
    c.line((cx, cy - 4.2), (cx + 4.2, cy), 1.2, col);
    c.line((cx + 4.2, cy), (cx, cy + 4.2), 1.2, col);
    c.line((cx, cy + 4.2), (cx - 4.2, cy), 1.2, col);
    c.line((cx - 4.2, cy), (cx, cy - 4.2), 1.2, col);
}

fn draw_resize_icon(c: &Canvas, cx: f32, cy: f32, col: Color) {
    // диагональ со стрелками в правый верхний и левый нижний углы
    c.line((cx - 3.8, cy + 3.8), (cx + 3.8, cy - 3.8), 1.2, col);
    c.line((cx + 0.6, cy - 3.8), (cx + 3.8, cy - 3.8), 1.2, col);
    c.line((cx + 3.8, cy - 3.8), (cx + 3.8, cy - 0.6), 1.2, col);
    c.line((cx - 3.8, cy + 0.6), (cx - 3.8, cy + 3.8), 1.2, col);
    c.line((cx - 3.8, cy + 3.8), (cx - 0.6, cy + 3.8), 1.2, col);
}

fn draw_clock_icon(c: &Canvas, cx: f32, cy: f32, col: Color, bg: Color) {
    c.dot(cx, cy, 4.5, col);
    c.dot(cx, cy, 3.2, bg);
    c.line((cx, cy - 2.2), (cx, cy), 1.2, col);
    c.line((cx, cy), (cx + 2.0, cy + 0.8), 1.2, col);
}

fn draw_sliders_icon(c: &Canvas, cx: f32, cy: f32, col: Color) {
    for (dy, k) in [(-3.0, 2.0), (0.0, -2.0), (3.0, 1.0)] {
        c.line((cx - 4.5, cy + dy), (cx + 4.5, cy + dy), 1.1, col);
        c.dot(cx + k, cy + dy, 1.6, col);
    }
}

fn draw_refresh_icon(c: &Canvas, cx: f32, cy: f32, col: Color, bg: Color) {
    c.dot(cx, cy, 4.7, col);
    c.dot(cx, cy, 3.3, bg);
    // вырез в правом верхнем секторе
    c.line((cx + 1.5, cy - 4.8), (cx + 5.2, cy - 1.2), 2.5, bg);
    // головка стрелки
    c.line((cx + 1.2, cy - 4.2), (cx + 3.6, cy - 4.0), 1.2, col);
    c.line((cx + 3.6, cy - 4.0), (cx + 3.4, cy - 1.6), 1.2, col);
}

fn draw_spinner_icon(c: &Canvas, cx: f32, cy: f32, angle: f32, col: Color) {
    for k in 0..6 {
        let a = angle - k as f32 * 0.58;
        let fade = 1.0 - k as f32 / 6.2;
        let r = 1.0 + fade * 0.45;
        c.dot(cx + a.cos() * 4.6, cy + a.sin() * 4.6, r, Color(col.0, fade * fade));
    }
}

fn draw_check_icon(c: &Canvas, cx: f32, cy: f32, col: Color) {
    c.line((cx - 3.6, cy + 0.2), (cx - 0.8, cy + 3.0), 1.5, col);
    c.line((cx - 0.8, cy + 3.0), (cx + 4.0, cy - 2.6), 1.5, col);
}

fn draw_power_icon(c: &Canvas, cx: f32, cy: f32, col: Color, bg: Color) {
    c.dot(cx, cy + 0.5, 4.1, col);
    c.dot(cx, cy + 0.5, 2.8, bg);
    c.line((cx, cy - 4.5), (cx, cy + 0.2), 2.4, bg);
    c.line((cx, cy - 4.5), (cx, cy - 0.5), 1.3, col);
}
