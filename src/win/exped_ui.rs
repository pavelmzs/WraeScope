//! Закреплённое оверлей-окно режима «Большая экспедиция» (`WraeScopeExped`)
//! и отдельное прозрачное окно тултипа (`WraeScopeExpedTip`).
//!
//! Особенности:
//! - `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` — не крадёт фокус.
//! - Не закрывается от `VK_ESCAPE` и кликов мимо окна (только `✕`, `Alt+X` или смена зоны).
//! - Перетаскивание шапки — вручную через `SetCapture` + `GetCursorPos` (не `HTCAPTION`).
//! - Позиция хранится в `%LOCALAPPDATA%\WraeScope\exped_window.txt` (`stay::Place`).
//! - Настройки (`expedition_hotkey`, `expedition_lang`) хранятся в `expedition.ini`
//!   (не трогают `settings.ini`, полная совместимость со `Stable`).

use super::config;
use super::exped_worker::{detect_game_lang_ru, ExpedCmd};
use super::paint::{Align, Canvas, Color, Font, Rect};
use crate::exped::{score, ExpedMode, ExpedView, MineKind, SlotKind};
use crate::exped_db::{ExpedDb, ExpedLang};
use crate::exped_vision::ExcludeRect;
use crate::settings::{self, DisplayCfg};
use crate::stay::{self, Area, Place};
#[path = "exped_layout.rs"]
mod layout;
use std::sync::Arc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

const EXPED_CLASS: PCWSTR = w!("WraeScopeExped");
const TIP_CLASS: PCWSTR = w!("WraeScopeExpedTip");
const WM_MOUSELEAVE_: u32 = 0x02A3;

// Палитра в едином стиле WraeScope
const BG: Color = Color(0x14161A, 0.96);
const CARD: Color = Color(0x1C1F26, 0.98);
const CARD_HOT: Color = Color(0x272B35, 1.0);
const LINE: Color = Color(0x343A46, 1.0);
const TEXT: Color = Color(0xEDE9DF, 1.0);
const DIM: Color = Color(0x989DA9, 1.0);
const FAINT: Color = Color(0x656B78, 1.0);
const GOLD: Color = Color(0xE0AE4F, 1.0);
const DUP_RED: Color = Color(0xE05A47, 1.0);
const PURPLE: Color = Color(0x9D6CE0, 1.0);
const RUNE_TEAL: Color = Color(0x93C8C0, 1.0);
const WARN_AMBER: Color = Color(0xE8B954, 1.0);

const F_TITLE: Font = Font { size: 12.5, bold: true };
const F_BODY: Font = Font { size: 11.5, bold: false };
const F_SMALL: Font = Font { size: 10.5, bold: false };
const F_BADGE: Font = Font { size: 10.0, bold: true };

const PANEL_W: f32 = 464.0;
const HEADER_H: f32 = 40.0;
const ROW_STEP: f32 = ICON_SZ + 16.0;
const MAX_STONES_H: f32 = 7.0 * ROW_STEP;
const PAD: f32 = 10.0;
const ICON_SZ: f32 = 28.0;
const GAP: f32 = 5.0;

/// Настройки beta-модуля экспедиции (`%LOCALAPPDATA%\WraeScope\expedition.ini`).
#[derive(Clone, Debug)]
pub struct ExpedCfg {
    pub hotkey: String,
    pub scan: String,
    pub add: String,
    pub pick: String,
    pub middle: bool,
    pub book_prices: bool,
    pub wraemap: bool,
    pub lang: ExpedLang,
    pub debug: bool,
    /// Opt-in upload of disputed Expedition screenshots (may include game chat/nickname).
    pub debug_upload: bool,
}

impl Default for ExpedCfg {
    fn default() -> Self {
        Self { hotkey: "Alt+X".into(), scan: "F7".into(), add: "Shift+F7".into(), pick: "Ctrl+F7".into(), middle: true, book_prices: false, wraemap: true, lang: ExpedLang::Auto, debug: false, debug_upload: false }
    }
}

impl ExpedCfg {
    fn path() -> std::path::PathBuf {
        config::dir().join("expedition.ini")
    }

    pub fn load() -> Self {
        Self::parse(&std::fs::read(Self::path()).map(|b| settings::decode(&b)).unwrap_or_default())
    }

    pub fn save_book_prices(on: bool) -> std::io::Result<()> {
        Self::save_flag("expedition_book_prices", on)
    }

    pub fn save_wraemap(on: bool) -> std::io::Result<()> {
        Self::save_flag("exped_wraemap", on)
    }

    fn save_flag(key: &str, on: bool) -> std::io::Result<()> {
        let path = Self::path();
        let text = match std::fs::read(&path) {
            Ok(bytes) => settings::decode(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let text = super::hotkeys::patch(&text, &[(key, if on { "true" } else { "false" })]);
        std::fs::create_dir_all(config::dir())?;
        let tmp = path.with_extension("flag.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }

    pub(super) fn parse(text: &str) -> Self {
        let mut seen_prices = false;
        let mut cfg = Self::default();
        let (mut add, mut pick) = (None, None);
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with(';') {
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "expedition_book_prices" => {
                        cfg.book_prices = !seen_prices && v.trim().eq_ignore_ascii_case("true");
                        seen_prices = true;
                    }
                    "expedition_hotkey" | "hotkey" => {
                        let val = v.trim();
                        if !val.is_empty() {
                            cfg.hotkey = val.to_string();
                        }
                    }
                    "exped_wraemap" => cfg.wraemap = !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "off" | "0"),
                    "expedition_middle" => cfg.middle = !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "off" | "0"),
                    "expedition_debug" => cfg.debug = matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "on" | "1"),
                    "expedition_debug_upload" => cfg.debug_upload = matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "on" | "1"),
                    "expedition_scan" if !v.trim().is_empty() => cfg.scan = v.trim().to_string(),
                    "expedition_add" if !v.trim().is_empty() => add = Some(v.trim().to_owned()),
                    "expedition_pick" if !v.trim().is_empty() => pick = Some(v.trim().to_owned()),
                    "expedition_lang" | "lang" => cfg.lang = ExpedLang::parse(v),
                    _ => {}
                }
            }
        }
        // Старые настройки задавали только основную клавишу сканирования.
        cfg.add = add.unwrap_or_else(|| format!("Shift+{}", cfg.scan));
        cfg.pick = pick.unwrap_or_else(|| format!("Ctrl+{}", cfg.scan));
        cfg
    }
    pub fn set_debug_upload(on: bool) {
        let path = Self::path();
        let existing = std::fs::read(&path).map(|b| settings::decode(&b)).unwrap_or_default();
        let mut out = String::new();
        let mut found = false;
        for line in existing.lines() {
            if let Some((k, _)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case("expedition_debug_upload") {
                    out.push_str(&format!("expedition_debug_upload = {}\r\n", if on { "true" } else { "false" }));
                    found = true;
                    continue;
                }
            }
            out.push_str(line);
            out.push_str("\r\n");
        }
        if !found {
            out.push_str(&format!("expedition_debug_upload = {}\r\n", if on { "true" } else { "false" }));
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, out.as_bytes());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BtnId {
    Undo,
    Reset,
    Upload,
    Monitor,
    Rows,
    Collapse,
    Close,
    Add,
    CancelPending(u32),
    Retarget(u32),
    Stone(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoverRune {
    Tool(BtnId),
    Known { hash: u64, powered: bool, slot: Option<u8>, locked: bool },
    Unknown { has_crown: bool, slot: Option<u8> },
    Empty { has_crown: bool, slot: Option<u8> },
}

fn draw_crown_cap(c: &Canvas, x: f32, y: f32, size: f32, scale: f32, color: Color) {
    c.fill(Rect::new(x + size * 0.5 - 5.5 * scale, y - 2.0 * scale, 11.0 * scale, 2.8 * scale), 1.4 * scale, color);
    c.fill(Rect::new(x + size * 0.5 - 1.5 * scale, y - 3.6 * scale, 3.0 * scale, 2.0 * scale), 1.0 * scale, color);
}

struct Strip {
    width: f32,
    scale: f32,
}

impl Strip {
    const START: f32 = 140.0;
    const ACTIONS: f32 = 6.0 + 8.0 * (28.0 + GAP);
    const BADGE: f32 = 6.0;

    fn new(tiles: usize, duplicates: usize, limit: f32) -> Self {
        let fixed = Self::START + Self::ACTIONS;
        let content = tiles as f32 * (26.0 + GAP) + duplicates as f32 * Self::BADGE;
        let width = (fixed + content.max(90.0)).min(limit);
        let scale = ((width - fixed) / content.max(1.0)).clamp(0.0, 1.0);
        Self { width, scale }
    }
}

fn loot_color(tier: &str) -> Color {
    match tier { "S" | "S+" => GOLD, "A" | "B" => RUNE_TEAL, _ => TEXT }
}

// Верхняя половина прежнего блока счётчиков, до начала ленты корон.
fn draw_mini_loot(c: &mut Canvas, score: Option<&score::Evaluation>) {
    let chest = Rect::new(14.0, 5.0, 17.0, 13.0);
    let trim = if score.is_some() { GOLD } else { DIM };
    c.fill(chest, 3.0, Color(trim.0, 0.16));
    c.stroke(chest, 3.0, 1.3, trim);
    for x in [18.0, 27.0] {
        c.line((x, 6.0), (x, 17.0), 1.0, trim);
    }
    c.line((15.0, 10.5), (30.0, 10.5), 1.2, trim);
    c.fill(Rect::new(20.5, 9.0, 4.0, 5.0), 1.0, trim);
    c.dot(22.5, 11.5, 0.9, BG);

    let Some(v) = score else {
        c.text("—", F_TITLE, Rect::new(37.0, 2.0, 30.0, 19.0), Align::Left, false, DIM);
        return;
    };
    let value = format!("{}{}", if v.incomplete { "~" } else { "" }, v.loot_score);
    let width = c.measure(&value, F_TITLE, 44.0, false).0.ceil() + 2.0;
    c.text(&value, F_TITLE, Rect::new(37.0, 2.0, width, 19.0), Align::Left, false, TEXT);
    c.text("/1000", F_SMALL, Rect::new(37.0 + width, 3.0, 32.0, 18.0), Align::Left, false, DIM);
    let badge = Rect::new(105.0, 4.0, 24.0, 15.0);
    let accent = loot_color(v.tier);
    c.fill(badge, 4.0, Color(accent.0, 0.13));
    c.text(v.tier, F_BADGE, badge, Align::Center, false, accent);
}

fn draw_icon(c: &Canvas, id: BtnId, r: Rect, color: Color, mini: bool) {
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let line = |a: f32, b: f32, d: f32, e: f32| c.line((x+a, y+b), (x+d, y+e), 1.6, color);
    match id {
        BtnId::Add => {
            line(-6., 0., 6., 0.);
            line(0., -6., 0., 6.);
        }
        BtnId::Rows => for dy in [-5., 0., 5.] {
            line(-7., dy, -6., dy);
            line(-3., dy, 7., dy);
        },
        BtnId::Undo => {
            line(-7., -2., -2., -7.);
            line(-7., -2., -2., 3.);
            line(-7., -2., 4., -2.);
            line(4., -2., 7., 1.);
            line(7., 1., 7., 4.);
            line(7., 4., 4., 7.);
            line(4., 7., 0., 7.);
        }
        BtnId::Reset => {
            line(-7., -5., 7., -5.);
            line(-2., -7., 2., -7.);
            line(-5., -3., -4., 7.);
            line(5., -3., 4., 7.);
            line(-4., 7., 4., 7.);
            line(0., -2., 0., 4.);
        }
        BtnId::Monitor => {
            c.stroke(Rect::new(x-8., y-6., 16., 11.), 2., 1.5, color);
            line(0., 5., 0., 7.);
            line(-4., 8., 4., 8.);
        }
        BtnId::Collapse => for sign in [-1., 1.] {
            let (a, b, tip) = if mini { (7., 1., 2.) } else { (1., 7., 7.) };
            let (a, b, tip) = (a * sign, b * sign, tip * sign);
            line(a, a, a, b);
            line(a, a, b, a);
            line(a, a, tip, tip);
        },
        BtnId::Upload => {
            line(0., 6., 0., -5.);
            line(0., -5., -4., -1.);
            line(0., -5., 4., -1.);
            line(-5., 7., 5., 7.);
        }
        BtnId::Close => {
            line(-5., -5., 5., 5.);
            line(-5., 5., 5., -5.);
        }
        _ => {}
    }
}

fn header_button(edge: &mut f32, width: f32) -> Rect {
    let rect = Rect::new(*edge - width, 6.0, width, HEADER_H - 12.0);
    *edge = rect.x - 5.0;
    rect
}

struct HitBtn {
    rect: Rect,
    id: BtnId,
    enabled: bool,
}

struct HitRune {
    rect: Rect,
    rune: HoverRune,
    has_crown: bool,
    from_summary: bool,
}

pub struct ExpedOverlay {
    pub hwnd: HWND,
    pub tip_hwnd: HWND,
    db: Arc<ExpedDb>,
    owner_send: Box<dyn Fn(ExpedCmd)>,
    on_rects_changed: Option<Box<dyn Fn()>>,
    canvas: Option<Canvas>,
    tip_canvas: Option<Canvas>,
    view: Option<ExpedView>,
    score: Option<score::Evaluation>,
    pub cfg: ExpedCfg,
    pub scan_label: String,
    pub scan_count: u64,
    display: DisplayCfg,
    dpi: f32,
    collapsed: bool,
    quick_rows: bool,
    force_new: bool,
    scroll: f32,
    max_scroll: f32,
    scroll_to_bottom: bool,
    last_list_sig: (usize, usize),
    list_rect: Rect,
    pos: (i32, i32),
    size: (i32, i32),
    layout: layout::Layout,
    dragging: Option<(POINT, (i32, i32))>,
    tracking: bool,
    hover_btn: Option<BtnId>,
    hover_rune: Option<(HoverRune, bool, bool /*from_summary*/, POINT)>,
    hits_btn: Vec<HitBtn>,
    hits_rune: Vec<HitRune>,
    visible: bool,
    last_game_hwnd: HWND,
}

impl ExpedOverlay {
    pub fn new(db: Arc<ExpedDb>, cfg: ExpedCfg, display: DisplayCfg, owner_send: Box<dyn Fn(ExpedCmd)>) -> Self {
        let (layout, collapsed) = layout::Layout::load();
        Self {
            hwnd: HWND::default(),
            tip_hwnd: HWND::default(),
            db,
            owner_send,
            on_rects_changed: None,
            canvas: None,
            tip_canvas: None,
            view: None,
            score: None,
            scan_label: cfg.scan.clone(),
            scan_count: 0,
            cfg,
            display,
            dpi: 96.0,
            collapsed,
            quick_rows: false,
            force_new: false,
            scroll: 0.0,
            max_scroll: 0.0,
            scroll_to_bottom: false,
            last_list_sig: (0, 0),
            list_rect: Rect::default(),
            pos: (40, 120),
            size: (396, 120),
            layout,
            dragging: None,
            tracking: false,
            hover_btn: None,
            hover_rune: None,
            hits_btn: Vec::new(),
            hits_rune: Vec::new(),
            visible: false,
            last_game_hwnd: HWND::default(),
        }
    }

    pub fn set_on_rects_changed(&mut self, cb: Box<dyn Fn()>) {
        self.on_rects_changed = Some(cb);
    }

    pub fn editable(&self) -> bool {
        self.visible && self.view.as_ref().is_some_and(|v| v.mode == ExpedMode::Armed)
    }

    pub fn scan_action(&mut self, action: crate::exped::collection::Action) -> crate::exped::collection::Action {
        use crate::exped::collection::Action;
        if std::mem::take(&mut self.force_new) && action == Action::Scan {
            Action::ForceNew
        } else {
            action
        }
    }

    pub fn hide_for_capture(&self) {
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.tip_hwnd, SW_HIDE);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn screen_rect(&self) -> Option<ExcludeRect> {
        if !self.visible || self.hwnd.is_invalid() {
            return None;
        }
        Some(ExcludeRect {
            x0: self.pos.0,
            y0: self.pos.1,
            x1: self.pos.0 + self.size.0,
            y1: self.pos.1 + self.size.1,
        })
    }

    pub fn tip_screen_rect(&self) -> Option<ExcludeRect> {
        if self.tip_hwnd.is_invalid() || self.hover_rune.is_none() {
            return None;
        }
        let mut r = RECT::default();
        unsafe {
            if !IsWindowVisible(self.tip_hwnd).as_bool() || GetWindowRect(self.tip_hwnd, &mut r).is_err() {
                return None;
            }
        }
        Some(ExcludeRect { x0: r.left, y0: r.top, x1: r.right, y1: r.bottom })
    }

    fn is_ru(&self) -> bool {
        match self.cfg.lang {
            ExpedLang::Ru => true,
            ExpedLang::En => false,
            ExpedLang::Auto => detect_game_lang_ru(),
        }
    }

    fn ensure_windows(&mut self) -> bool {
        if !self.hwnd.is_invalid() && !self.tip_hwnd.is_invalid() {
            return true;
        }
        unsafe {
            let inst = GetModuleHandleW(None).unwrap_or_default();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(exped_wnd_proc),
                hInstance: inst.into(),
                lpszClassName: EXPED_CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            });
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(tip_wnd_proc),
                hInstance: inst.into(),
                lpszClassName: TIP_CLASS,
                ..Default::default()
            });
            let style_main = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let style_tip = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            if self.hwnd.is_invalid() {
                self.hwnd = CreateWindowExW(
                    style_main,
                    EXPED_CLASS,
                    w!("WraeScopeExped"),
                    WS_POPUP,
                    0, 0, 10, 10,
                    None, None, Some(inst.into()), None,
                )
                .unwrap_or_default();
                if !self.hwnd.is_invalid() {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, self as *mut Self as isize);
                }
            }
            if self.tip_hwnd.is_invalid() {
                self.tip_hwnd = CreateWindowExW(
                    style_tip,
                    TIP_CLASS,
                    w!("WraeScopeExpedTip"),
                    WS_POPUP,
                    0, 0, 10, 10,
                    None, None, Some(inst.into()), None,
                )
                .unwrap_or_default();
            }
        }
        !self.hwnd.is_invalid() && !self.tip_hwnd.is_invalid()
    }

    pub fn set_display(&mut self, d: DisplayCfg) {
        self.display = d;
        self.hover_rune = None;
        self.update_dpi_and_pos(self.last_game_hwnd);
        self.canvas = None;
        self.tip_canvas = None;
        if self.visible {
            self.redraw();
        }
    }

    pub fn set_view(&mut self, view: ExpedView, game_hwnd: HWND, front: bool) {
        if !game_hwnd.is_invalid() {
            self.last_game_hwnd = game_hwnd;
        }
        let stone_cnt: usize = view
            .mines
            .iter()
            .map(|m| match &m.kind {
                MineKind::Normal(s) => s.len(),
                MineKind::Placeholder => 1,
            })
            .sum();
        let new_sig = (view.mines.len(), stone_cnt);
        let grew = new_sig.0 > self.last_list_sig.0 || new_sig.1 > self.last_list_sig.1;
        let at_bottom = self.max_scroll <= 1.0 || self.scroll >= self.max_scroll - 6.0;
        if grew || at_bottom {
            self.scroll_to_bottom = true;
        }
        self.last_list_sig = new_sig;

        let should_show = view.mode.is_visible();
        if view.mode != ExpedMode::Armed || view.manual.choosing || view.area_id.as_deref() != self.view.as_ref().and_then(|v| v.area_id.as_deref()) {
            self.force_new = false;
        }
        if !should_show || view.mines.is_empty() { self.quick_rows = false; }
        // Не пересчитывать цепочку при наведении и прокрутке.
        self.score = should_show.then(|| score::evaluate_mines(&self.db, &view.mines));
        self.view = Some(view);
        if should_show {
            if !self.ensure_windows() {
                return;
            }
            self.hover_rune = None;
            self.update_dpi_and_pos(self.last_game_hwnd);
            self.visible = true;
            self.redraw();
            self.seat(game_hwnd, front, HWND::default());
        } else {
            self.hide();
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.hover_rune = None;
        self.dragging = None;
        unsafe {
            if !self.tip_hwnd.is_invalid() {
                let _ = ShowWindow(self.tip_hwnd, SW_HIDE);
            }
            if !self.hwnd.is_invalid() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn destroy(&mut self) {
        self.hide();
        unsafe {
            if !self.tip_hwnd.is_invalid() {
                let _ = DestroyWindow(self.tip_hwnd);
                self.tip_hwnd = HWND::default();
            }
            if !self.hwnd.is_invalid() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
                self.hwnd = HWND::default();
            }
        }
        self.canvas = None;
        self.tip_canvas = None;
    }

    fn update_dpi_and_pos(&mut self, game: HWND) {
        if self.dragging.is_some() { return; }
        self.layout.refresh(game, self.display);
        if self.layout.dpi != self.dpi {
            self.dpi = self.layout.dpi;
            self.canvas = None;
            self.tip_canvas = None;
        }
    }

    fn layout_changed(&mut self) {
        self.hover_btn = None;
        self.hover_rune = None;
        self.update_dpi_and_pos(self.last_game_hwnd);
        self.layout.save(self.collapsed);
        self.redraw();
        if let Some(cb) = &self.on_rects_changed { cb(); }
    }

    /// Скоординированный Z-order: при фокусе игры — `TOPMOST`, при Alt+Tab — явно `HWND_NOTOPMOST`
    /// и вставка над `game_hwnd` (минуя `skip_hwnd` главной панели).
    pub fn seat(&mut self, game_hwnd: HWND, front: bool, skip_hwnd: HWND) {
        if !game_hwnd.is_invalid() {
            self.last_game_hwnd = game_hwnd;
        }
        if !self.visible || self.hwnd.is_invalid() {
            return;
        }
        unsafe {
            if !front {
                let _ = ShowWindow(self.tip_hwnd, SW_HIDE);
                if self.layout.external {
                    // Keep the separate collection available while the game is minimized.
                    let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    return;
                }
                if game_hwnd.is_invalid() || !IsWindow(Some(game_hwnd)).as_bool() {
                    return;
                }
                if IsIconic(game_hwnd).as_bool() || !IsWindowVisible(game_hwnd).as_bool() {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                    return;
                }
                // Явно снимаем TOPMOST перед вставкой над игрой
                let mut above = GetWindow(game_hwnd, GW_HWNDPREV).unwrap_or(HWND_TOP);
                while !above.is_invalid() && above != HWND_TOP && (above == self.hwnd || above == self.tip_hwnd || above == skip_hwnd) {
                    above = GetWindow(above, GW_HWNDPREV).unwrap_or(HWND_TOP);
                }
                let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                if above != self.hwnd {
                    let _ = SetWindowPos(self.hwnd, Some(above), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
            } else {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                if self.hover_rune.is_some() && !self.tip_hwnd.is_invalid() {
                    let _ = SetWindowPos(self.tip_hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
            }
        }
    }

    pub fn redraw(&mut self) {
        if !self.visible || self.hwnd.is_invalid() {
            return;
        }
        self.draw_panel();
        if let Some(c) = &self.canvas {
            let _ = c.present(self.hwnd, self.pos.0, self.pos.1, 255);
        }
        self.redraw_tip();
    }

    fn draw_panel(&mut self) {
        let Some(view) = self.view.as_ref() else { return };
        let ru = self.is_ru();
        let dpi = self.dpi;
        let k = dpi / 96.0;
        let mut c = match self.canvas.take() {
            Some(c) => c,
            None => match Canvas::new(dpi) {
                Ok(c) => c,
                Err(_) => return,
            },
        };

        self.hits_btn.clear();
        self.hits_rune.clear();

        let mini = self.collapsed;
        let crown_cols = 11usize;
        let crown_tiles = view.crowns.known.len()
            + usize::from(view.crowns.unknown_crowns > 0)
            + usize::from(view.crowns.empty_crowns > 0);
        // Кратность вынесена к нижнему углу, между соседними значками.
        let extras = view.crowns.known.iter().filter(|(_, n)| *n > 1).count();
        let strip = Strip::new(crown_tiles, extras, (self.layout.area.2 as f32 / k).floor());
        let w = if mini { strip.width } else { PANEL_W };
        let crown_rows = crown_tiles.max(1).div_ceil(crown_cols);
        let crown_h = if crown_tiles == 0 { 32.0 } else { 34.0 + crown_rows as f32 * 40.0 };

        // Подсчитываем высоту списка камней (Блок 2), группируя подряд идущие пустые мины в одну строку
        let mut stone_rows_h = 0.0f32;
        if view.mines.is_empty() {
            stone_rows_h = 28.0;
        } else {
            let mut mi = 0usize;
            while mi < view.mines.len() {
                match &view.mines[mi].kind {
                    MineKind::Placeholder => {
                        stone_rows_h += 28.0;
                        mi += 1;
                    }
                    MineKind::Normal(stones) if stones.is_empty() => {
                        while mi < view.mines.len()
                            && matches!(&view.mines[mi].kind, MineKind::Normal(s) if s.is_empty())
                        {
                            mi += 1;
                        }
                        stone_rows_h += 24.0;
                    }
                    MineKind::Normal(stones) => {
                        stone_rows_h += stones.len() as f32 * ROW_STEP;
                        mi += 1;
                    }
                }
            }
        }
        let crown_h = if mini { 0.0 } else { crown_h };
        let available = self.layout.area.3 as f32 / k - HEADER_H - crown_h - 40.0;
        let limit = if mini { 4.0 * ROW_STEP } else if self.layout.external { available } else { MAX_STONES_H };
        let list_h = stone_rows_h.min(limit).min(available).max(28.0);
        self.max_scroll = (stone_rows_h - list_h).max(0.0);
        if self.scroll_to_bottom {
            self.scroll = self.max_scroll;
            self.scroll_to_bottom = false;
        } else {
            self.scroll = self.scroll.clamp(0.0, self.max_scroll);
        }

        let total_h = if mini && !self.quick_rows {
            HEADER_H
        } else {
            HEADER_H + crown_h + 38.0 + list_h
        };

        let w_px = (w * k).ceil() as i32;
        let h_px = (total_h * k).ceil() as i32;
        self.size = (w_px, h_px);
        if self.dragging.is_none() {
            self.pos = self.layout.position(self.size);
        }
        if c.begin(w_px, h_px).is_err() { return; }

        let full = Rect::new(0.0, 0.0, w, total_h);
        c.fill(full, 8.0, BG);
        c.stroke(full, 8.0, 1.0, LINE);

        c.fill(Rect::new(1.0, 1.0, w - 2.0, HEADER_H - 2.0), 7.0, Color(0x1B2029, 1.0));
        for dy in [15.0, 20.0, 25.0] {
            c.fill(Rect::new(7.0, dy - 1.0, 3.0, 2.0), 1.0, DIM);
        }
        let armed = view.mode == ExpedMode::Armed;
        let choosing = view.manual.choosing;
        let mut edge = w - 6.0;
        let mut button = |id: BtnId, enabled: bool, accent: Color| {
            let r = header_button(&mut edge, 28.0);
            let hot = enabled && self.hover_btn == Some(id);
            c.fill(r, 5.0, if hot { Color(0x383F4E, 1.0) } else { Color(0x232934, 1.0) });
            c.stroke(r, 5.0, 1.0, if hot { accent } else { LINE });
            draw_icon(&c, id, r, if enabled { accent } else { FAINT }, mini);
            self.hits_btn.push(HitBtn { rect: r, id, enabled });
        };
        button(BtnId::Close, true, if self.hover_btn == Some(BtnId::Close) { DUP_RED } else { TEXT });
        button(BtnId::Collapse, true, RUNE_TEAL);
        button(BtnId::Upload, true, if self.cfg.debug_upload { GOLD } else { DIM });
        button(BtnId::Monitor, self.layout.multiple, TEXT);
        button(BtnId::Reset, armed && view.mine_count > 0 && !choosing, DUP_RED);
        button(BtnId::Undo, armed && (view.manual.undo || choosing), TEXT);
        if mini {
            button(BtnId::Rows, !view.mines.is_empty(), if choosing || self.quick_rows { GOLD } else { RUNE_TEAL });
        }
        button(BtnId::Add, armed, if choosing || self.force_new { GOLD } else { RUNE_TEAL });
        if !mini {
            c.text(if ru { "Экспедиция" } else { "Expedition" }, F_TITLE,
                Rect::new(18.0, 0.0, edge - 19.0, HEADER_H), Align::Left, false, GOLD);
        }

        let notice = if self.force_new {
            Some(if ru { "+ Новый · снимок" } else { "+ New · scan" })
        } else if choosing {
            Some(if ru { "Выбор · + или ≡" } else { "Choose · + or ≡" })
        } else if view.desync_warn {
            Some(if ru { "Ошибка снимка" } else { "Capture failed" })
        } else if !armed {
            Some(if ru { "Только просмотр" } else { "Preview only" })
        } else { None };
        let labels = if mini {
            if ru { ["Р", "К", "Д"] } else { ["R", "C", "D"] }
        } else if ru { ["Реликты", "Короны", "Дубли"] } else { ["Remnants", "Crowns", "Duplicates"] };
        let counts = [view.mine_count, view.crowns.unique_crowns(), view.crowns.dup_types as usize];
        let colors = [TEXT, GOLD, if counts[2] > 0 { DUP_RED } else { DIM }];
        let score = self.score.as_ref().filter(|v| v.has_waves);
        let (start, step, top, height) = if mini {
            draw_mini_loot(&mut c, score);
            (14.0, 42.0, 20.0, 18.0)
        } else { (PAD, (w - PAD * 2.0) / 3.0, HEADER_H, 16.0) };
        if let Some(msg) = notice.filter(|_| mini && !self.quick_rows) {
            c.text(msg, F_BODY, Rect::new(start, top, 122.0, height), Align::Center, false, WARN_AMBER);
        } else {
            for i in 0..3 {
                let x = start + step * i as f32;
                let label_w = if mini { 13.0 } else { c.measure(labels[i], F_BODY, step, false).0.ceil() + 8.0 };
                c.text(labels[i], if mini { F_SMALL } else { F_BODY },
                    Rect::new(x, top, label_w, height), Align::Left, false, DIM);
                c.text(&counts[i].to_string(), F_TITLE,
                    Rect::new(x + label_w, top, step - label_w, height), Align::Left, false, colors[i]);
                if !mini && i < 2 {
                    c.fill(Rect::new(x + step - 18.0, top + 10.0, 1.0, 12.0), 0.0, LINE);
                }
            }
        }

        if !mini {
            let cell = |i: f32| Rect::new(start + step * i, top + height, step - 6.0, height);
            if let Some(v) = score {
                let labels = if ru { ["Лут", "Риск", "Повторы корон"] } else { ["Loot", "Risk", "Repeated crowns"] };
                let mark = if v.incomplete { "~" } else { "" };
                let loot = format!("{}: {mark}{}/1000 ({})", labels[0], v.loot_score, v.tier);
                let risk = format!("{}: {}", labels[1], v.danger_score);
                let repeats = v.wasted_dupes.iter().filter(|d| d.reason == score::DupeReason::RepeatCrown).count();
                c.text(&loot, F_SMALL, cell(0.0), Align::Left, false, loot_color(v.tier));
                c.text(&risk, F_SMALL, cell(1.0), Align::Left, false, if v.danger_score >= 70 { WARN_AMBER } else { DIM });
                c.text(&format!("{}: {repeats}", labels[2]), F_SMALL, cell(2.0), Align::Left, false, DIM);
            } else {
                c.text("—", F_SMALL, cell(0.0), Align::Left, false, DIM);
            }
        }

        if crown_tiles == 0 {
            if mini {
                c.text(if ru { "Нет корон" } else { "No crowns" }, F_BODY,
                    Rect::new(Strip::START, 0.0, 90.0, HEADER_H), Align::Center, false, DIM);
            }
        } else {
            let scale = if mini { strip.scale } else { 1.0 };
            let size = if mini { 26.0 * scale } else { ICON_SZ };
            let mut next = Strip::START;
            for i in 0..crown_tiles {
                let (x, y) = if mini {
                    let x = next;
                    next += size + GAP * scale;
                    (x, (HEADER_H - size) / 2.0)
                } else {
                    (PAD + (i % crown_cols) as f32 * (size + 8.0),
                        HEADER_H + 34.0 + (i / crown_cols) as f32 * 40.0)
                };
                let tile = Rect::new(x, y, size, size);
                let rune = if let Some(&(hash, n)) = view.crowns.known.get(i) {
                    let border = if n > 1 && !mini { DUP_RED } else { GOLD };
                    c.fill(tile, 4.0, if n > 1 { Color(0x362127, 1.0) } else { BG });
                    c.stroke(tile, 4.0 * scale, if n > 1 && !mini { 1.8 } else { scale }, border);
                    if let Some(def) = self.db.get_by_hash(hash) {
                        c.image(&def.sprite, x + 2.0 * scale, y + 2.0 * scale, size - 4.0 * scale, 1.0);
                    }
                    draw_crown_cap(&c, x, y, size, scale, border);
                    if n > 1 {
                        if mini { next += Strip::BADGE * scale; }
                        let bw = if n < 10 { 12.0 } else { 17.0 } * scale;
                        let badge = Rect::new(x + size - bw + (if mini { 8.0 } else { 3.0 }) * scale,
                            y + size - 8.0 * scale, bw, 12.0 * scale);
                        c.fill(badge, 4.0 * scale, DUP_RED);
                        c.text(&n.to_string(), Font { size: 9.5 * scale, ..F_BADGE }, badge, Align::Center, false, Color(0xffffff, 1.0));
                    }
                    HoverRune::Known { hash, powered: false, slot: None, locked: false }
                } else {
                    let is_unk = i == view.crowns.known.len() && view.crowns.unknown_crowns > 0;
                    let (rune, label, fill_col, txt_col) = if is_unk {
                        (
                            HoverRune::Unknown { has_crown: true, slot: None },
                            format!("?{}", view.crowns.unknown_crowns),
                            Color(0x251E14, 0.96),
                            WARN_AMBER,
                        )
                    } else {
                        (
                            HoverRune::Empty { has_crown: true, slot: None },
                            format!("○{}", view.crowns.empty_crowns),
                            Color(0x2B2313, 0.96),
                            GOLD,
                        )
                    };
                    c.fill(tile, 4.0 * scale, fill_col);
                    c.stroke(tile, 4.0 * scale, (1.4 * scale).max(1.0), GOLD);
                    draw_crown_cap(&c, x, y, size, scale, GOLD);
                    c.text(&label, Font { size: (9.5 * scale).max(8.0), ..F_BADGE }, tile, Align::Center, false, txt_col);
                    rune
                };
                self.hits_rune.push(HitRune { rect: tile, rune, has_crown: true, from_summary: true });
            }
        }

        if !mini || self.quick_rows {
            // ------------------- Блок 2: выбранные камни -------------------
            let b2_top = HEADER_H + crown_h;
            c.fill(Rect::new(10.0, b2_top, w - 20.0, 1.0), 0.0, LINE);
            let tool = self.hover_btn.and_then(|id| self.tool_label(id, ru));
            let label = if let Some(hint) = tool {
                hint
            } else if choosing {
                if ru { "Выберите реликт для замены или нажмите «+» для добавления" } else { "Choose a remnant to replace or press + to add" }
            } else if matches!(self.hover_btn, Some(BtnId::Retarget(_))) {
                if ru { "Цель для следующего снимка · повторный клик снимает выбор" } else { "Target next scan · click again to clear" }
            } else if self.force_new {
                if ru { "Следующий снимок добавит новый реликт" } else { "Next scan adds a new remnant" }
            } else if view.desync_warn {
                if ru { "Не удалось сделать снимок" } else { "Capture failed" }
            } else if view.mode == ExpedMode::ReadOnlyPreview {
                if ru { "Только просмотр · нужна активная карта в Client.txt" } else { "Preview only · no active map in Client.txt" }
            } else if let Some(msg) = view.manual.dynamic_msg.as_deref() {
                msg
            } else if let Some((r,e)) = view.manual.message { if ru { r } else { e } }
            else if view.mines.is_empty() { if ru { "Добавить реликт" } else { "Add remnant" } }
            else if ru { "ЛКМ · вкл/выкл   ПКМ · удалить" } else { "Click · include/exclude   Right click · remove" };
            let status;
            let mut color = if choosing || self.force_new || view.desync_warn { WARN_AMBER } else { RUNE_TEAL };
            let text = if tool.is_some() {
                color = TEXT;
                label
            } else if !armed || choosing || matches!(self.hover_btn, Some(BtnId::Retarget(_))) {
                label
            } else if self.scan_label.is_empty() && !self.cfg.middle {
                color = WARN_AMBER;
                if ru { "Клавиши заняты · измените expedition_scan в expedition.ini" }
                else { "Hotkeys unavailable · change expedition_scan in expedition.ini" }
            } else {
                let mouse = if !self.cfg.middle { "" } else if ru { "СКМ" } else { "MMB" };
                let sep = if !mouse.is_empty() && !self.scan_label.is_empty() { " / " } else { "" };
                let key = &self.scan_label;
                status = if self.scan_count == 0 {
                    format!("{mouse}{sep}{key}   ·   {label}")
                } else {
                    format!("{mouse}{sep}{key}   #{}   ·   {label}", self.scan_count)
                };
                &status
            };
            c.text(text, F_SMALL, Rect::new(PAD, b2_top + 4.0, w - PAD * 2.0, 20.0), Align::Left, false, color);

            let list_r = Rect::new(8.0, b2_top + 28.0, w - 16.0, list_h);
            self.list_rect = list_r;
            c.push_clip(list_r);

            let hovered_sum_hash = match self.hover_rune {
                Some((HoverRune::Known { hash, .. }, _, true, _)) => Some(hash),
                _ => None,
            };

            let mut sy = list_r.y - self.scroll;
            if view.mines.is_empty() {
                let msg = if ru { "Наведите на ряд рун или на камень под ним" } else { "Point at the runes or the stone below them" };
                c.text(msg, F_BODY, Rect::new(PAD, sy, w - PAD * 2.0, 24.0), Align::Left, false, DIM);
            } else {
                let row_w = if self.max_scroll > 0.0 { w - 26.0 } else { w - 20.0 };
                let mut mi = 0usize;
                while mi < view.mines.len() && sy < list_r.y + list_r.h {
                    match &view.mines[mi].kind {
                        MineKind::Placeholder => {
                            let rr = Rect::new(10.0, sy, row_w, 24.0);
                            c.fill(rr, 4.0, Color(0x3A2D1A, 0.7));
                            c.stroke(rr, 4.0, 1.0, WARN_AMBER);
                            let txt = if ru {
                                format!("#{}  ⚠ пропущена мина (быстрый клик)", mi + 1)
                            } else {
                                format!("#{}  ⚠ missed mine (rapid click)", mi + 1)
                            };
                            c.text(&txt, F_SMALL, rr.inset(2.0), Align::Left, false, WARN_AMBER);
                            sy += 28.0;
                            mi += 1;
                        }
                        MineKind::Normal(stones) if stones.is_empty() => {
                            let start = mi;
                            while mi < view.mines.len()
                                && matches!(&view.mines[mi].kind, MineKind::Normal(s) if s.is_empty())
                            {
                                mi += 1;
                            }
                            let cnt = mi - start;
                            let rr = Rect::new(10.0, sy, row_w, 20.0);
                            let txt = if cnt == 1 {
                                if ru {
                                    format!("#{}  пустая мина", start + 1)
                                } else {
                                    format!("#{}  empty mine", start + 1)
                                }
                            } else if ru {
                                format!("#{}–#{}  пустые мины ({cnt})", start + 1, mi)
                            } else {
                                format!("#{}–#{}  empty mines ({cnt})", start + 1, mi)
                            };
                            c.fill(rr, 4.0, Color(0x161920, 0.55));
                            c.text(&txt, F_SMALL, Rect::new(rr.x + 7.0, rr.y, rr.w - 14.0, rr.h), Align::Left, false, FAINT);
                            sy += 24.0;
                        }
                        MineKind::Normal(stones) => {
                            for st in stones {
                                if sy >= list_r.y + list_r.h { break; }
                                if sy + ROW_STEP <= list_r.y {
                                    sy += ROW_STEP;
                                    continue;
                                }
                                let rh = ICON_SZ + 12.0;
                                let rr = Rect::new(10.0, sy, row_w, rh);
                                let grey = st.is_grey_dup();
                                let hot_match = hovered_sum_hash.is_some_and(|hh| {
                                    st.runes.iter().any(|sl| sl.has_crown && sl.kind == SlotKind::Known(hh))
                                });
                                let id = view.mines[mi].seq;
                                let bg_col = if hot_match {
                                    Color(0x352B1E, 0.96)
                                } else if self.hover_btn == Some(BtnId::Stone(id)) {
                                    CARD_HOT
                                } else if grey {
                                    Color(0x181A1F, 0.80)
                                } else {
                                    CARD
                                };
                                c.fill(rr, 5.0, bg_col);
                                let is_guess = view.manual.choosing && view.manual.best_guess_id == Some(id);
                                let is_target = !choosing && view.manual.manual_target == Some(id);
                                if is_target || is_guess || hot_match {
                                    let accent = if is_target { RUNE_TEAL } else if is_guess { WARN_AMBER } else { GOLD };
                                    c.stroke(rr, 5.0, 1.6, accent);
                                } else if !choosing && view.manual.changed == Some(id) {
                                    c.fill(Rect::new(rr.x + rr.w - 4.0, rr.y + 6.0, 3.0, rr.h - 12.0), 1.5, RUNE_TEAL);
                                }
                                if st.powered && !grey {
                                    c.fill(Rect::new(rr.x + 1.0, rr.y + 4.0, 3.0, rr.h - 8.0), 1.5, PURPLE);
                                }

                                let is_pending = view.manual.pending.contains(&id);
                                let tag = format!("#{}{}", id, if is_pending { "↻" } else { "" });
                                let tag_r = Rect::new(rr.x + 7.0, rr.y, 34.0, rr.h);
                                c.text(&tag, F_SMALL, tag_r, Align::Left, false, if is_pending { WARN_AMBER } else if grey { FAINT } else { DIM });
                                // Push CancelPending BEFORE Stone so clicking/right-clicking the ↻ badge never deletes the row!
                                if is_pending && rr.y + rr.h >= list_r.y && rr.y <= list_r.y + list_r.h {
                                    self.hits_btn.push(HitBtn {
                                        rect: tag_r,
                                        id: BtnId::CancelPending(id),
                                        enabled: view.mode == ExpedMode::Armed,
                                    });
                                }

                                let mut rx = rr.x + 42.0;
                                let ry = rr.y + 6.0;
                                let gap = if st.runes.len() >= 10 { 4.0 } else { GAP };
                                for (slot_idx, sl) in st.runes.iter().enumerate() {
                                    let slot_num = Some((slot_idx + 1) as u8);
                                    let is_locked = st.locked_slot == Some(slot_idx);
                                    let sr = Rect::new(rx, ry, ICON_SZ, ICON_SZ);
                                    let is_dup_crown = !grey && sl.has_crown && matches!(sl.kind, SlotKind::Known(h) if view.dup_hashes.contains(&h));
                                    let is_empty_crown = !grey && sl.has_crown && sl.kind == SlotKind::Empty;
                                    let is_unk_crown = !grey && sl.has_crown && sl.kind == SlotKind::Unknown;
                                    let bd = if grey {
                                        FAINT
                                    } else if is_dup_crown {
                                        DUP_RED
                                    } else if sl.has_crown {
                                        GOLD
                                    } else if sl.kind == SlotKind::Empty {
                                        Color(0x292E39, 1.0)
                                    } else {
                                        LINE
                                    };
                                    let fill_col = if is_empty_crown {
                                        Color(0x2B2313, 0.96)
                                    } else if is_unk_crown {
                                        Color(0x251E14, 0.94)
                                    } else if sl.kind == SlotKind::Empty {
                                        Color(0x111317, 0.72)
                                    } else {
                                        Color(0x121418, 0.9)
                                    };
                                    let stroke_w = if is_dup_crown {
                                        1.8
                                    } else if is_empty_crown {
                                        1.6
                                    } else if sl.has_crown && !grey {
                                        1.4
                                    } else {
                                        1.0
                                    };
                                    c.fill(sr, 4.0, fill_col);
                                    c.stroke(sr, 4.0, stroke_w, bd);
                                    if sl.has_crown && !grey {
                                        draw_crown_cap(&c, rx, ry, ICON_SZ, 1.0, bd);
                                    }
                                    if is_locked && !grey && matches!(sl.kind, SlotKind::Known(_)) {
                                        c.fill(Rect::new(rx + ICON_SZ * 0.5 - 4.0, ry + ICON_SZ - 1.0, 8.0, 2.0), 1.0, RUNE_TEAL);
                                    }
                                    let hv = match sl.kind {
                                        SlotKind::Known(h) => {
                                            if let Some(def) = self.db.get_by_hash(h) {
                                                let spr = if grey { &def.sprite_grey } else { &def.sprite };
                                                c.image(spr, sr.x + 1.0, sr.y + 1.0, sr.w - 2.0, if grey { 0.85 } else { 1.0 });
                                            }
                                            HoverRune::Known { hash: h, powered: st.powered, slot: slot_num, locked: is_locked }
                                        }
                                        SlotKind::Unknown => {
                                            c.text("?", F_BADGE, sr, Align::Center, false, if grey { FAINT } else { WARN_AMBER });
                                            HoverRune::Unknown { has_crown: sl.has_crown, slot: slot_num }
                                        }
                                        SlotKind::Empty => {
                                            if is_empty_crown {
                                                let ring = Rect::new(sr.x + 7.5, sr.y + 7.5, sr.w - 15.0, sr.h - 15.0);
                                                c.stroke(ring, ring.w * 0.5, 1.6, GOLD);
                                            } else {
                                                let ring = Rect::new(sr.x + 9.5, sr.y + 9.5, sr.w - 19.0, sr.h - 19.0);
                                                c.stroke(ring, ring.w * 0.5, 1.1, FAINT);
                                            }
                                            HoverRune::Empty { has_crown: sl.has_crown, slot: slot_num }
                                        }
                                    };
                                    if sr.y + sr.h >= list_r.y && sr.y <= list_r.y + list_r.h {
                                        self.hits_rune.push(HitRune {
                                            rect: sr,
                                            rune: hv,
                                            has_crown: sl.has_crown,
                                            from_summary: false,
                                        });
                                    }
                                    rx += ICON_SZ + gap;
                                }
                                let ret_hot = self.hover_btn == Some(BtnId::Retarget(id));
                                let action = if choosing {
                                    if ru { "Заменить" } else { "Replace" }
                                } else if is_target {
                                    if ru { "Выбран" } else { "Selected" }
                                } else if !ret_hot { "◎" }
                                else if ru { "Цель" } else { "Target" };
                                let ret_r = Rect::new(rr.x + rr.w - 74.0, rr.y + 6.0, 68.0, rr.h - 12.0);
                                if grey && rx + 34.0 < ret_r.x {
                                    c.text(if ru { "выкл" } else { "off" }, F_BADGE,
                                        Rect::new(ret_r.x - 38.0, rr.y, 32.0, rr.h), Align::Right, false, DIM);
                                }
                                if armed {
                                    let accent = if choosing { GOLD } else if is_target { RUNE_TEAL } else if ret_hot { TEXT } else { DIM };
                                    if is_target || ret_hot || is_guess {
                                        c.fill(ret_r, 5.0, if is_target { Color(0x203538, 1.0) } else { CARD_HOT });
                                        c.stroke(ret_r, 5.0, 1.0, accent);
                                    }
                                    let font = if choosing || is_target || ret_hot { F_BODY } else { Font { size: 17.0, bold: false } };
                                    c.text(action, font, ret_r, Align::Center, false, accent);
                                }
                                if armed && rr.y + rr.h >= list_r.y && rr.y <= list_r.y + list_r.h {
                                    // Test the action before the row so a right click here never deletes it.
                                    self.hits_btn.push(HitBtn { rect: ret_r, id: BtnId::Retarget(id), enabled: true });
                                    self.hits_btn.push(HitBtn { rect: rr, id: BtnId::Stone(id), enabled: true });
                                }
                                sy += ROW_STEP;
                            }
                            mi += 1;
                        }
                    }
                }
            }
            c.pop_clip();
            // Тонкий индикатор прокрутки справа, если список не влезает целиком
            if self.max_scroll > 0.0 && stone_rows_h > list_r.h {
                let track = Rect::new(w - 11.0, list_r.y + 2.0, 3.0, list_r.h - 4.0);
                c.fill(track, 1.5, Color(0x232732, 0.7));
                let thumb_h = ((list_r.h / stone_rows_h) * track.h).max(18.0).min(track.h);
                let frac = (self.scroll / self.max_scroll).clamp(0.0, 1.0);
                let thumb_y = track.y + frac * (track.h - thumb_h);
                c.fill(Rect::new(track.x, thumb_y, track.w, thumb_h), 1.5, Color(0x6C7486, 0.9));
            }
        }

        self.canvas = Some(c);
    }

    fn tool_label(&self, id: BtnId, ru: bool) -> Option<&'static str> {
        let choosing = self.view.as_ref().is_some_and(|v| v.manual.choosing);
        let (r, e) = match id {
            BtnId::Add if choosing => ("Добавить снимок как новый реликт", "Add the scan as a new remnant"),
            BtnId::Add if self.force_new => ("Отменить добавление отдельной записи", "Cancel new remnant mode"),
            BtnId::Add => ("Следующий ручной снимок — новый реликт", "Next manual scan adds a new remnant"),
            BtnId::Rows if self.quick_rows => ("Скрыть список реликтов", "Hide remnant list"),
            BtnId::Rows => ("Реликты · замена, учёт и удаление", "Remnants · replace, toggle or remove"),
            BtnId::Undo if choosing => ("Отменить выбор", "Cancel choice"),
            BtnId::Undo => ("Отменить последнее изменение", "Undo last change"),
            BtnId::Reset => ("Очистить коллекцию этой карты", "Clear this map’s collection"),
            BtnId::Upload if self.cfg.debug_upload => (
                "Отправка спорных снимков включена (возможны чат и ник) · Выключить",
                "Disputed screenshot upload ON (may include chat/name) · click to disable",
            ),
            BtnId::Upload => (
                "Отправлять спорные снимки для отладки (может включать чат/ник)",
                "Upload disputed screenshots for debugging (may include chat/name)",
            ),
            BtnId::Monitor if !self.layout.multiple => ("Нет второго монитора", "No other display connected"),
            BtnId::Monitor => ("Перенести на следующий монитор", "Move to next display"),
            BtnId::Collapse if !self.collapsed => ("Свернуть коллекцию", "Collapse collection"),
            BtnId::Collapse => ("Развернуть коллекцию", "Expand collection"),
            BtnId::Close => ("Закрыть коллекцию", "Close collection"),
            _ => return None,
        };
        Some(if ru { r } else { e })
    }

    fn redraw_tip(&mut self) {
        let Some((hv, has_crown, _, screen_pt)) = self.hover_rune else {
            unsafe {
                if !self.tip_hwnd.is_invalid() {
                    let _ = ShowWindow(self.tip_hwnd, SW_HIDE);
                }
            }
            return;
        };
        if self.tip_hwnd.is_invalid() {
            return;
        }
        let ru = self.is_ru();
        let dpi = self.dpi;
        let k = dpi / 96.0;
        let mut c = match self.tip_canvas.take() {
            Some(c) => c,
            None => match Canvas::new(dpi) {
                Ok(c) => c,
                Err(_) => return,
            },
        };

        let (title, badge, blocks): (String, Option<String>, Vec<(String, String, Color)>) = match hv {
            HoverRune::Tool(id) => (self.tool_label(id, ru).unwrap_or_default().into(), None, vec![]),
            HoverRune::Known { hash: h, powered, slot, locked } => {
                if let Some(def) = self.db.get_by_hash(h) {
                    let mut b = vec![
                        (
                            if ru { "Монстры (Normal)" } else { "Monsters (Normal)" }.into(),
                            def.monster_normal(ru).into(),
                            if powered { DIM } else { TEXT },
                        ),
                        (
                            if ru { "Монстры (7+ / Power)" } else { "Monsters (7+ / Power)" }.into(),
                            def.monster_power(ru).into(),
                            if powered { PURPLE } else { DIM },
                        ),
                    ];
                    let pl = def.player(ru);
                    if !pl.is_empty() {
                        b.push((if ru { "Игрок" } else { "Player" }.into(), pl.into(), RUNE_TEAL));
                    }
                    let bd = match (has_crown, locked) {
                        (true, true) => Some(if ru { "Золотая корона · Фиксированная руна" } else { "Gold crown · Fixed rune" }.into()),
                        (true, false) => Some(if ru { "Золотая корона (переносится)" } else { "Gold crown (carried)" }.into()),
                        (false, true) => Some(if ru { "Фиксированная руна" } else { "Fixed rune" }.into()),
                        (false, false) => None,
                    };
                    let name = match slot {
                        Some(s) => format!("#{s} · {}", def.name(ru)),
                        None => def.name(ru).into(),
                    };
                    (name, bd, b)
                } else {
                    ("?".into(), None, vec![])
                }
            }
            HoverRune::Unknown { has_crown: hc, slot } => (
                match slot {
                    Some(s) => if ru { format!("Слот #{s} · Не распознана") } else { format!("Slot #{s} · Unrecognized rune") },
                    None => if ru { "Нераспознанные короны" } else { "Unrecognized crowns" }.into(),
                },
                if hc { Some(if ru { "Золотая корона (переносится)" } else { "Gold crown (carried)" }.into()) } else { None },
                vec![(
                    String::new(),
                    if hc {
                        if ru { "Корона сохранена. Повторите снимок без перекрытия." } else { "Crown preserved. Rescan without occlusion." }
                    } else if ru {
                        "Возможно перекрыта эффектом или курсором."
                    } else {
                        "May be occluded by VFX or cursor."
                    }.into(),
                    DIM,
                )],
            ),
            HoverRune::Empty { has_crown: hc, slot } => (
                match (slot, hc) {
                    (Some(s), true) => if ru { format!("Слот #{s} · Пустой (корона)") } else { format!("Slot #{s} · Empty (crown)") },
                    (Some(s), false) => if ru { format!("Слот #{s} · Пустой слот") } else { format!("Slot #{s} · Empty slot") },
                    (None, _) => if ru { "Пустые слоты с короной" } else { "Empty crown slots" }.into(),
                },
                if hc { Some(if ru { "Золотая корона (переносится)" } else { "Gold crown (carried)" }.into()) } else { None },
                vec![(
                    String::new(),
                    if hc {
                        if ru { "Сюда встанет переносимая руна при выборе рецепта." } else { "The rune placed here by a recipe will carry over." }
                    } else if ru {
                        "Рецепт ещё не выбран на ремнанте."
                    } else {
                        "Recipe not yet selected on remnant."
                    }.into(),
                    if hc { TEXT } else { DIM },
                )],
            ),
        };

        let tw = 276.0;
        let inner_w = tw - 20.0;
        let mut th = 12.0 + 20.0;
        if badge.is_some() {
            th += 16.0;
        }
        let mut measured = Vec::new();
        for (lbl, body, col) in blocks {
            if !lbl.is_empty() {
                th += 14.0;
            }
            let mh = c.measure(&body, F_BODY, inner_w, true).1.max(15.0);
            th += mh + 6.0;
            measured.push((lbl, body, col, mh));
        }
        th += 6.0;

        let (tw_px, th_px) = ((tw * k).ceil() as i32, (th * k).ceil() as i32);
        let _ = c.begin(tw_px, th_px);
        let full = Rect::new(0.0, 0.0, tw, th);
        c.fill(full, 7.0, Color(0x101216, 0.985));
        c.stroke(full, 7.0, 1.0, if has_crown { GOLD } else { LINE });

        let mut y = 10.0;
        c.text(&title, F_TITLE, Rect::new(10.0, y, inner_w, 20.0), Align::Left, false, TEXT);
        y += 20.0;
        if let Some(bd) = badge {
            c.text(&bd, F_SMALL, Rect::new(10.0, y, inner_w, 14.0), Align::Left, false, GOLD);
            y += 16.0;
        }
        for (lbl, body, col, mh) in measured {
            if !lbl.is_empty() {
                c.text(&lbl, F_SMALL, Rect::new(10.0, y, inner_w, 14.0), Align::Left, false, DIM);
                y += 14.0;
            }
            c.text(&body, F_BODY, Rect::new(10.0, y, inner_w, mh), Align::Left, true, col);
            y += mh + 6.0;
        }

        // Позиционируем по `rcWork` через `stay::popup_fit`
        let mut work = (0, 0, 1920, 1080);
        unsafe {
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                work = (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right - mi.rcWork.left, mi.rcWork.bottom - mi.rcWork.top);
            }
        }
        let grow_left = screen_pt.x + 14 + tw_px > work.0 + work.2;
        let grow_up = screen_pt.y + 14 + th_px > work.1 + work.3;
        let anchor = (screen_pt.x + if grow_left { -10 } else { 14 }, screen_pt.y + if grow_up { -10 } else { 14 });
        let (tx, ty) = stay::popup_fit(anchor, (tw_px, th_px), work, 6, grow_up, grow_left);
        let _ = c.present(self.tip_hwnd, tx, ty, 255);
        unsafe {
            let _ = SetWindowPos(self.tip_hwnd, Some(HWND_TOPMOST), tx, ty, tw_px, th_px, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        self.tip_canvas = Some(c);
    }

    fn button_at(&self, x: f32, y: f32) -> Option<BtnId> {
        self.hits_btn.iter().find(|h| {
            let row = matches!(h.id, BtnId::Stone(_) | BtnId::Retarget(_) | BtnId::CancelPending(_));
            h.enabled && h.rect.has(x, y) && (!row || self.list_rect.has(x, y))
        }).map(|h| h.id)
    }

    fn on_move(&mut self, lx: f32, ly: f32) {
        if let Some((start_pt, start_pos)) = self.dragging {
            let mut cur = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut cur);
            }
            self.pos = (start_pos.0 + cur.x - start_pt.x, start_pos.1 + cur.y - start_pt.y);
            if let Some(c) = &self.canvas {
                let _ = c.present(self.hwnd, self.pos.0, self.pos.1, 255);
            }
            return;
        }
        let mut new_btn = self.button_at(lx, ly);
        let mut new_rune = self.hits_rune.iter().find(|h| h.rect.has(lx, ly) && (h.from_summary || self.list_rect.has(lx, ly))).map(|h| {
            let mut cur = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut cur);
            }
            (h.rune, h.has_crown, h.from_summary, cur)
        });
        if ly < HEADER_H {
            if let Some(hit) = self.hits_btn.iter().find(|h| h.rect.has(lx, ly)) {
                if self.collapsed && !self.quick_rows {
                    let mut cur = POINT::default();
                    unsafe { let _ = GetCursorPos(&mut cur); }
                    new_rune = Some((HoverRune::Tool(hit.id), false, false, cur));
                } else {
                    // Disabled buttons also explain their state, but button_at still blocks clicks.
                    new_btn = Some(hit.id);
                }
            }
        }
        let btn_changed = new_btn != self.hover_btn;
        let rune_changed = new_rune.map(|(r, c, s, _)| (r, c, s)) != self.hover_rune.map(|(r, c, s, _)| (r, c, s));
        let prev_sum = self.hover_rune.is_some_and(|(_, _, s, _)| s);
        let next_sum = new_rune.is_some_and(|(_, _, s, _)| s);
        self.hover_btn = new_btn;
        self.hover_rune = new_rune;
        if btn_changed || (rune_changed && (prev_sum || next_sum)) {
            self.redraw();
        } else if rune_changed {
            self.redraw_tip();
        }
    }

    fn on_lbutton_down(&mut self, lx: f32, ly: f32) {
        if let Some(hit) = self.button_at(lx, ly) {
            self.hover_rune = None;
            self.hover_btn = None;
            self.redraw_tip();
            if hit != BtnId::Add { self.force_new = false; }
            let toggling_row = matches!(hit, BtnId::Stone(_))
                && !self.view.as_ref().is_some_and(|v| v.manual.choosing);
            if self.quick_rows && !toggling_row && !matches!(hit, BtnId::Rows | BtnId::Monitor) {
                self.quick_rows = false;
                self.redraw();
                if let Some(cb) = &self.on_rects_changed { cb(); }
            }
            match hit {
                BtnId::Rows => {
                    self.quick_rows = !self.quick_rows;
                    self.redraw();
                    if let Some(cb) = &self.on_rects_changed { cb(); }
                }
                BtnId::Add if !self.view.as_ref().is_some_and(|v| v.manual.choosing) => {
                    self.force_new = !self.force_new;
                    self.redraw();
                }
                BtnId::Add => (self.owner_send)(ExpedCmd::AddChoice),
                BtnId::Undo => (self.owner_send)(ExpedCmd::ManualUndo),
                BtnId::Reset => (self.owner_send)(ExpedCmd::ManualReset),
                BtnId::Upload => {
                    self.cfg.debug_upload = !self.cfg.debug_upload;
                    ExpedCfg::set_debug_upload(self.cfg.debug_upload);
                    (self.owner_send)(ExpedCmd::SetDebugUpload {
                        on: self.cfg.debug_upload,
                        site: config::Config::load().site,
                    });
                    self.redraw_tip();
                }
                BtnId::Monitor => {
                    self.layout.cycle(self.last_game_hwnd);
                    self.layout_changed();
                }
                BtnId::Collapse => {
                    self.collapsed = !self.collapsed;
                    self.layout_changed();
                }
                BtnId::Close => (self.owner_send)(ExpedCmd::Toggle),
                BtnId::CancelPending(id) => {
                    (self.owner_send)(ExpedCmd::CancelPending { id });
                }
                BtnId::Retarget(id) => {
                    if self.view.as_ref().is_some_and(|v| v.manual.choosing) {
                        (self.owner_send)(ExpedCmd::Row { id, remove: false });
                    } else {
                        (self.owner_send)(ExpedCmd::Retarget { id });
                    }
                }
                BtnId::Stone(id) => {
                    (self.owner_send)(ExpedCmd::Row { id, remove:false });
                }
            }
            return;
        }
        if ly < HEADER_H && !self.hits_btn.iter().any(|b| b.rect.has(lx, ly)) {
            self.hover_rune = None;
            self.redraw_tip();
            let mut cur = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut cur);
                let _ = SetCapture(self.hwnd);
            }
            self.dragging = Some((cur, self.pos));
        }
    }

    fn on_lbutton_up(&mut self, game_hwnd: HWND) {
        if self.dragging.take().is_some() {
            unsafe {
                let _ = ReleaseCapture();
            }
            let mut cursor = POINT::default();
            if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                self.layout.drop_at(game_hwnd, cursor, self.pos, self.size.0, self.display);
            }
            self.layout_changed();
        }
    }

    fn on_wheel(&mut self, lx: f32, ly: f32, up: bool) {
        if (self.collapsed && !self.quick_rows) || self.max_scroll <= 0.0 || !self.list_rect.has(lx, ly) {
            return;
        }
        let step = ROW_STEP;
        let next = if up { self.scroll - step } else { self.scroll + step }.clamp(0.0, self.max_scroll);
        if (next - self.scroll).abs() >= 0.5 {
            self.scroll = next;
            self.hover_rune = None;
            self.hover_btn = None;
            self.redraw();
        }
    }
}

extern "system" fn tip_wnd_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

unsafe extern "system" fn exped_wnd_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut ExpedOverlay;
    if ptr.is_null() {
        return DefWindowProcW(h, m, wp, lp);
    }
    let ov = &mut *ptr;
    let k = (ov.dpi / 96.0).max(0.5);
    let at = |lp: LPARAM| ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k);
    match m {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            if !ov.tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                ov.tracking = true;
            }
            let (x, y) = at(lp);
            ov.on_move(x, y);
        }
        WM_MOUSELEAVE_ => {
            ov.tracking = false;
            if ov.hover_btn.is_some() || ov.hover_rune.is_some() {
                ov.hover_btn = None;
                ov.hover_rune = None;
                ov.redraw();
            }
        }
        WM_RBUTTONDOWN => {
            let (x,y) = at(lp);
            if (!ov.collapsed || ov.quick_rows) && ov.list_rect.has(x,y) && !ov.view.as_ref().is_some_and(|v| v.manual.choosing) {
                match ov.hits_btn.iter().find(|b| b.enabled && b.rect.has(x,y)).map(|b| b.id) {
                    Some(BtnId::CancelPending(id)) => (ov.owner_send)(ExpedCmd::CancelPending { id }),
                    Some(BtnId::Retarget(_)) => {},
                    Some(BtnId::Stone(id)) => (ov.owner_send)(ExpedCmd::Row { id, remove:true }),
                    _ => {}
                }
            }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = at(lp);
            ov.on_lbutton_down(x, y);
        }
        WM_CAPTURECHANGED => {
            if ov.dragging.take().is_some() { ov.redraw(); }
        }
        WM_LBUTTONUP => {
            ov.on_lbutton_up(ov.last_game_hwnd);
        }
        WM_MOUSEWHEEL => {
            let mut p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: (lp.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(h, &mut p);
            ov.on_wheel(p.x as f32 / k, p.y as f32 / k, (wp.0 >> 16) as i16 > 0);
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
#[test]
fn wraemap_defaults_on_and_survives_hotkey_changes() {
    assert!(ExpedCfg::parse("").wraemap);
    let saved = super::hotkeys::patch("exped_wraemap = false\n", &[("expedition_scan", "F7")]);
    assert!(!ExpedCfg::parse(&saved).wraemap);
}

#[cfg(test)]
#[test]
fn book_prices_need_their_own_opt_in() {
    let old = "expedition_click_updates=true\nexpedition_book_crop_consent=1\nexpedition_middle=true\n";
    assert!(!ExpedCfg::parse(old).book_prices);
    let saved = super::hotkeys::patch(old, &[("expedition_book_prices", "true")]);
    assert!(ExpedCfg::parse(&saved).book_prices);
    assert!(!ExpedCfg::parse(&(saved + "expedition_book_prices=true")).book_prices);
}

#[cfg(test)]
#[test]
fn expedition_panel_modes() {
    use crate::exped::{ExpedState, Mine, SlotRune, StoneEntry};
    let (db, _) = crate::exped_db::load_bytes(None);
    let mut view = ExpedState::new().view();
    view.mode = ExpedMode::Armed;
    view.mine_count = 9;
    view.manual.undo = true;
    view.manual.changed = Some(2);
    view.crowns.total_crowns = 12;
    view.crowns.dup_types = 2;
    for i in 0..10 {
        let h = db.runes[i].code_hash;
        view.crowns.known.push((h, if i < 2 { 2 } else { 1 }));
        if i < 2 { view.dup_hashes.insert(h); }
    }
    for i in 0..9 {
        let runes = (0..(3 + i % 4)).map(|j| SlotRune {
            has_crown: j == 1 || (i % 3 == 0 && j == 0),
            kind: SlotKind::Known(db.runes[(i + j) % 10].code_hash),
        }).collect();
        view.mines.push(Mine { seq: i as u32 + 1, kind: MineKind::Normal(vec![StoneEntry::new(runes, false, false)]) });
    }
    let cfg = ExpedCfg { lang: ExpedLang::Ru, ..Default::default() };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut panel = ExpedOverlay::new(Arc::new(db), cfg, DisplayCfg::default(), Box::new(move |cmd| tx.send(cmd).unwrap()));
    let click = |panel: &mut ExpedOverlay, id: BtnId| {
        let r = panel.hits_btn.iter().find(|b| b.id == id && b.enabled).unwrap().rect;
        panel.on_lbutton_down(r.x + r.w / 2.0, r.y + r.h / 2.0);
    };
    panel.layout.area = (-1920, 0, 1920, 1040);
    panel.layout.multiple = true;
    panel.score = Some(score::evaluate_mines(&panel.db, &view.mines));
    assert!(panel.score.as_ref().unwrap().has_waves);
    panel.view = Some(view);
    panel.dpi = 144.0;
    for mini in [false, true] {
        panel.collapsed = mini;
        panel.draw_panel();
        let mut edge = panel.size.0 as f32 * 96.0 / panel.dpi;
        for button in panel.hits_btn.iter().filter(|b| b.rect.y < HEADER_H) {
            let r = button.rect;
            assert!(r.x + r.w < edge);
            assert_eq!(panel.button_at(r.x + r.w / 2.0, r.y + r.h / 2.0), Some(button.id));
            edge = r.x;
        }
        assert_eq!(panel.size.1 == 60, mini);
        assert!(panel.hits_btn.iter().any(|b| b.id == BtnId::Add && b.enabled));
        if !mini {
            assert_eq!(panel.list_rect.h, 7.0 * ROW_STEP);
            assert_eq!(panel.max_scroll, 2.0 * ROW_STEP);
        }
        assert!(panel.hits_btn.iter().any(|b| b.id == BtnId::Reset && b.enabled));
        assert_eq!(panel.hits_rune.iter().filter(|h| h.from_summary).count(), 10);
        assert!(panel.pos.0 + panel.size.0 <= 0);
    }
    use crate::exped::collection::Action;
    click(&mut panel, BtnId::Add);
    assert!(rx.try_recv().is_err());
    assert_eq!(panel.scan_action(Action::Scan), Action::ForceNew);
    assert_eq!(panel.scan_action(Action::Scan), Action::Scan);
    click(&mut panel, BtnId::Rows);
    panel.draw_panel();
    assert!(panel.quick_rows && panel.collapsed);
    let rows = panel.hits_btn.iter().find(|b| b.id == BtnId::Rows).unwrap().rect;
    panel.on_move(rows.x + 5.0, rows.y + 5.0);
    assert_eq!(panel.hover_btn, Some(BtnId::Rows));
    assert!(panel.hover_rune.is_none());
    assert_eq!(panel.hits_btn.iter().filter(|b| matches!(b.id, BtnId::Stone(_))).count(), 4);
    for id in [1, 2, 1] {
        click(&mut panel, BtnId::Stone(id));
        assert!(matches!(rx.try_recv(), Ok(ExpedCmd::Row { id: row, remove: false }) if row == id));
        panel.draw_panel();
        assert!(panel.quick_rows && panel.collapsed);
    }
    click(&mut panel, BtnId::Retarget(1));
    assert!(matches!(rx.try_recv(), Ok(ExpedCmd::Retarget { id: 1 })));
    assert!(!panel.quick_rows);
    panel.layout.area.2 = 696;
    let v = panel.view.as_mut().unwrap();
    v.manual.choosing = true;
    v.crowns.unknown_crowns = 1;
    v.crowns.empty_crowns = 1;
    panel.draw_panel();
    assert_eq!(panel.hits_rune.len(), 12);
    assert_eq!(panel.size, (696, 60));
    let end = panel.hits_btn.last().unwrap().rect.x;
    for hit in &panel.hits_rune {
        let r = hit.rect;
        assert!(r.x >= Strip::START && r.x + r.w <= end);
        assert!((r.y + r.h / 2.0 - HEADER_H / 2.0).abs() < 0.01);
    }
    assert!(!panel.hits_btn.iter().any(|b| b.id == BtnId::Reset && b.enabled));
    click(&mut panel, BtnId::Add);
    assert!(matches!(rx.try_recv(), Ok(ExpedCmd::AddChoice)));
    click(&mut panel, BtnId::Rows);
    panel.draw_panel();
    click(&mut panel, BtnId::Retarget(1));
    assert!(matches!(rx.try_recv(), Ok(ExpedCmd::Row { id: 1, remove: false })));
    let v = panel.view.as_mut().unwrap();
    v.manual.choosing = false;
    v.mine_count = 0;
    v.mines.clear();
    v.crowns = Default::default();
    panel.draw_panel();
    assert!(panel.hits_btn.iter().any(|b| b.id == BtnId::Undo && b.enabled));
}

#[cfg(test)]
#[test]
fn expedition_panel_renders_empty_and_unknown_crowns_left_to_right() {
    use crate::exped::{ExpedState, Mine, SlotRune, StoneEntry};
    let (db, _) = crate::exped_db::load_bytes(None);
    let known_h = db.runes[0].code_hash;
    let mut view = ExpedState::new().view();
    view.mode = ExpedMode::Armed;
    view.mine_count = 1;
    view.crowns.known.push((known_h, 1));
    view.crowns.empty_crowns = 1;
    view.crowns.unknown_crowns = 1;
    view.crowns.total_crowns = 3;
    let slots = vec![
        SlotRune { kind: SlotKind::Empty, has_crown: false },
        SlotRune { kind: SlotKind::Empty, has_crown: true },
        SlotRune { kind: SlotKind::Known(known_h), has_crown: true },
        SlotRune { kind: SlotKind::Unknown, has_crown: true },
    ];
    let st = StoneEntry::new(slots, false, false);
    view.mines.push(Mine { seq: 1, kind: MineKind::Normal(vec![st]) });

    let cfg = ExpedCfg { lang: ExpedLang::Ru, ..Default::default() };
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut panel = ExpedOverlay::new(Arc::new(db), cfg, DisplayCfg::default(), Box::new(move |cmd| { let _ = tx.send(cmd); }));
    panel.layout.area = (0, 0, 1920, 1080);
    panel.collapsed = false;
    panel.score = Some(score::evaluate_mines(&panel.db, &view.mines));
    panel.view = Some(view);
    panel.draw_panel();

    let row_hits: Vec<_> = panel.hits_rune.iter().filter(|h| !h.from_summary).collect();
    assert_eq!(row_hits.len(), 4);
    for w in row_hits.windows(2) {
        assert!(w[0].rect.x < w[1].rect.x, "slots must be ordered left-to-right");
    }
    assert_eq!(row_hits[0].rune, HoverRune::Empty { has_crown: false, slot: Some(1) });
    assert_eq!(row_hits[1].rune, HoverRune::Empty { has_crown: true, slot: Some(2) });
    assert!(row_hits[1].has_crown);
    assert_eq!(row_hits[2].rune, HoverRune::Known { hash: known_h, powered: false, slot: Some(3), locked: false });
    assert!(row_hits[2].has_crown);
    assert_eq!(row_hits[3].rune, HoverRune::Unknown { has_crown: true, slot: Some(4) });
    assert!(row_hits[3].has_crown);

    let sum_hits: Vec<_> = panel.hits_rune.iter().filter(|h| h.from_summary).collect();
    assert_eq!(sum_hits.len(), 3); // known + unknown_crowns + empty_crowns
}
