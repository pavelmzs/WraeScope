//! Цены прямо на наградах: отдельное прозрачное окно поверх игры, щелчки проходят сквозь него.
//! Экран за ним не следит: плашки стоят, пока открыт список, а новый снимок бывает только по клавише.

use super::coin;
use super::paint::{Align, Canvas, Color, Font, Rect};
use crate::tags::Tag;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_SPACE};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const PLATE: Color = Color(0x0B0D12, 0.88);
const TEXT: Color = Color(0xEDE9DF, 1.0);
const DIM: Color = Color(0x989DA9, 1.0);
const GOLD: Color = Color(0xF0C25E, 1.0);

/// Где плашка относительно награды.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    /// В правом нижнем углу вещи.
    Corner,
    /// Справа от строки.
    Right,
}

pub struct Marks {
    hwnd: HWND,
    canvas: Option<Canvas>,
    tags: Vec<Tag>,
    side: Side,
    font: f32,
    shown: bool,
    /// Сколько проверок подряд курсор стоит на награде: там открывается описание вещи, и мешать ему нельзя.
    over: u32,
    /// Клавиша уже была нажата: ждём, пока её отпустят.
    held: bool,
    expedition: bool,
}

extern "system" fn idle(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

impl Marks {
    pub fn new() -> Marks {
        Marks { hwnd: HWND::default(), canvas: None, tags: vec![], side: Side::Corner, font: 14.0, shown: false, over: 0, held: true, expedition: false }
    }

    /// Окно нужно не всем, поэтому появляется при первых плашках.
    fn window(&mut self) -> bool {
        if self.hwnd.is_invalid() {
            unsafe {
                let inst = GetModuleHandleW(None).unwrap_or_default();
                let class = w!("WraeScopeMarks");
                RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(idle), hInstance: inst.into(), lpszClassName: class, ..Default::default() });
                let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                self.hwnd = CreateWindowExW(style, class, w!("WraeScope"), WS_POPUP, 0, 0, 10, 10, None, None, Some(inst.into()), None).unwrap_or_default();
            }
        }
        !self.hwnd.is_invalid()
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    pub fn screen_rect(&self) -> Option<crate::exped_vision::ExcludeRect> {
        if !self.shown || self.hwnd.is_invalid() {
            return None;
        }
        let mut r = RECT::default();
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() || GetWindowRect(self.hwnd, &mut r).is_err() {
                return None;
            }
        }
        Some(crate::exped_vision::ExcludeRect {
            x0: r.left,
            y0: r.top,
            x1: r.right,
            y1: r.bottom,
        })
    }

    /// Новые плашки. `font` — высота букв в пикселях.
    pub fn set(&mut self, tags: Vec<Tag>, side: Side, font: f32) {
        self.clear();
        if tags.is_empty() || !self.window() {
            return;
        }
        (self.tags, self.side, self.font) = (tags, side, font.clamp(9.0, 48.0));
        (self.over, self.held) = (0, true);
        self.listen(side == Side::Right);
        self.draw();
    }

    /// Обновить размер шрифта уже показанных плашек (живое превью из настроек).
    pub fn rescale(&mut self, font: f32) {
        let next = font.clamp(9.0, 48.0);
        if !self.is_empty() && (next - self.font).abs() >= 0.5 {
            self.font = next;
            self.draw();
        }
    }

    /// Те же места, новые цены.
    pub fn update(&mut self, tags: Vec<Tag>) {
        if !self.is_empty() {
            self.tags = tags;
            self.draw();
        }
    }

    pub fn clear(&mut self) {
        if self.is_empty() {
            return;
        }
        self.tags.clear();
        self.canvas = None;
        self.listen(false);
        self.appear(false, HWND::default());
    }

    // One registration per process. A price panel can vanish while the collection stays open.
    pub fn expedition(&mut self, on: bool) {
        if self.expedition == on { return; }
        self.expedition = on;
        self.listen(!self.tags.is_empty() && self.side == Side::Right);
    }
    fn listen(&self, on: bool) {
        let on = on || self.expedition;
        let panel = unsafe { FindWindowW(super::CLASS, None) }.unwrap_or_default();
        let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE }, hwndTarget: if on { panel } else { HWND::default() } };
        let _ = unsafe { RegisterRawInputDevices(&[d], std::mem::size_of::<RAWINPUTDEVICE>() as u32) };
    }

    /// Показать или спрятать, не забывая плашки. Панель с описанием остаётся выше.
    pub fn appear(&mut self, on: bool, panel: HWND) {
        let on = on && !self.is_empty() && self.over < 2;
        if self.hwnd.is_invalid() || on == self.shown {
            return;
        }
        self.shown = on;
        unsafe {
            if on {
                let _ = SetWindowPos(self.hwnd, Some(panel), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    /// Сбросить «удержание» клавиш после закрытия всплывающего меню, чтобы Esc/пробел не закрыли плашки.
    pub fn reset_keys(&mut self) {
        self.held = true;
    }

    /// Раз в 50 мс, пока открыта панель. true — игрок нажал Esc или пробел, окно игры закрылось.
    pub fn check(&mut self, cursor: POINT) -> bool {
        if self.is_empty() {
            return false;
        }
        let (x, y) = (cursor.x as f32, cursor.y as f32);
        let on = self.side == Side::Corner && self.tags.iter().any(|t| Rect::new(t.on.0, t.on.1, t.on.2, t.on.3).has(x, y));
        self.over = if on { self.over + 1 } else { 0 };
        let (down, pressed) = keys();
        let fresh = pressed && !self.held;
        self.held = down;
        fresh
    }

    pub fn draw(&mut self) {
        if self.is_empty() {
            return;
        }
        let Some(mut c) = self.canvas.take().or_else(|| Canvas::new(96.0).ok()) else { return };
        let f = Font { size: self.font, bold: true };
        let (size, pad) = (self.font, (self.font * 0.3).round());
        let (step, pic) = ((size * 1.35).round(), (size * 1.25).round());
        // размеры плашек известны до рисования, по ним и размер окна
        let mut plates = vec![];
        for t in &self.tags {
            let wide: Vec<f32> = t.lines.iter().map(|l| c.measure(&l.0, f, 400.0, false).0.ceil()).collect();
            let coins = t.lines.iter().any(|l| !l.1.is_empty());
            let w = wide.iter().copied().fold(0.0, f32::max) + 2.0 * pad + if coins { pic + 2.0 } else { 0.0 };
            let h = step * t.lines.len() as f32 + (pad * 0.6).round();
            let (x, y, tw, th) = t.on;
            plates.push(match self.side {
                Side::Corner => Rect::new((x + tw - w - 2.0).round(), (y + th - h - 2.0).round(), w, h),
                Side::Right => Rect::new((x + tw + pad).round(), (y + (th - h) / 2.0).round(), w, h),
            });
        }
        let edge = |v: &dyn Fn(&Rect) -> f32| plates.iter().map(v).fold(f32::MAX, f32::min) - 2.0;
        let (x0, y0) = (edge(&|r| r.x), edge(&|r| r.y));
        let (x1, y1) = (-edge(&|r| -r.x - r.w), -edge(&|r| -r.y - r.h));
        if c.begin((x1 - x0) as i32, (y1 - y0) as i32).is_err() {
            return;
        }
        for (t, p) in self.tags.iter().zip(&plates) {
            let r = Rect::new(p.x - x0, p.y - y0, p.w, p.h);
            c.fill(r, 4.0, PLATE);
            if t.best {
                c.stroke(r, 4.0, 1.5, GOLD);
            }
            for (i, (text, coin)) in t.lines.iter().enumerate() {
                let y = r.y + (pad * 0.3).round() + step * i as f32;
                let mut right = r.x + r.w - pad;
                if !coin.is_empty() {
                    if coin::ready(coin) {
                        coin::draw(&c, coin, right - pic / 2.0, y + step / 2.0, pic, 1.0);
                    } else {
                        c.text(coin::short(coin), Font { size: size * 0.75, bold: false }, Rect::new(right - pic, y, pic, step), Align::Right, false, GOLD);
                    }
                    right -= pic + 2.0;
                }
                let ink = if t.best { GOLD } else if coin.is_empty() { DIM } else { TEXT };
                c.text(text, f, Rect::new(r.x + pad - 2.0, y, right - r.x - pad + 3.0, step), Align::Right, false, ink);
            }
        }
        let _ = c.present(self.hwnd, x0 as i32, y0 as i32, 255);
        self.canvas = Some(c);
    }
}

/// Убрать окна программы с экрана на время снимка: дождаться, пока Windows перерисует его без них.
pub fn settle() {
    unsafe {
        let _ = DwmFlush();
        let _ = DwmFlush();
    }
}

/// Esc и пробел закрывают окна игры, остальные клавиши наград не трогают: держат ли их сейчас и нажимали ли с прошлой проверки.
fn keys() -> (bool, bool) {
    // отметка «нажимали» снимается чтением, поэтому читаем обе
    let all = [VK_ESCAPE, VK_SPACE].iter().fold(0, |a, k| a | unsafe { GetAsyncKeyState(k.0 as i32) } as u16);
    (all & 0x8000 != 0, all & 0x8001 != 0)
}

pub fn mouse_flags(lp: LPARAM) -> u32 {
    let mut r = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    unsafe {
        let n = GetRawInputData(HRAWINPUT(lp.0 as *mut _), RID_INPUT, Some(&mut r as *mut _ as *mut _), &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32);
        if n != u32::MAX && n > 0 && r.header.dwType == RIM_TYPEMOUSE.0 { r.data.mouse.Anonymous.Anonymous.usButtonFlags as u32 } else { 0 }
    }
}
