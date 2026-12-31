//! Холст: фигуры считаем сами прямо в картинку в памяти, буквы даёт DirectWrite, Windows показывает
//! результат поверх игры. Direct3D не загружается: видеокарта остаётся игре, а памяти нужно
//! в разы меньше. Холст живёт, пока окно открыто, и ещё минуту после.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::{implement, w, Ref, Result, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn inset(&self, d: f32) -> Self {
        Rect::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
}

/// 0xRRGGBB и непрозрачность.
#[derive(Clone, Copy)]
pub struct Color(pub u32, pub f32);

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Font {
    pub size: f32,
    pub bold: bool,
}

/// Картинка BGRA с умноженной прозрачностью.
#[derive(Clone, Copy)]
struct Pixels {
    p: *mut u32,
    w: i32,
    h: i32,
    /// Куда можно рисовать: x0, y0, x1, y1.
    clip: [i32; 4],
}

impl Pixels {
    /// Смешать цвет с точкой; `a` — покрытие 0..1.
    #[inline(always)]
    fn put(&self, x: i32, y: i32, c: [f32; 4], a: f32) {
        // границы проверены вызывающим через span()
        let p = unsafe { &mut *self.p.add((y * self.w + x) as usize) };
        let a = a * c[3];
        if a >= 0.999 {
            *p = 0xFF000000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
            return;
        }
        let k = 1.0 - a;
        let old = |s: u32| (*p >> s & 255) as f32;
        let mix = |new: f32, s: u32| ((new * a + old(s) * k + 0.5) as u32).min(255);
        *p = mix(255.0, 24) << 24 | mix(c[0], 16) << 16 | mix(c[1], 8) << 8 | mix(c[2], 0);
    }

    fn span(&self, a: f32, b: f32, axis: usize) -> std::ops::Range<i32> {
        (a.floor() as i32).max(self.clip[axis])..(b.ceil() as i32).min(self.clip[axis + 2])
    }
}

/// Готовые буквы одного куска текста: место относительно начала и непрозрачность точек.
struct Mask {
    x: i32,
    y: i32,
    w: i32,
    a: Vec<u8>,
}

/// Текст, кегль, жирность, перенос, выравнивание, ширина, высота, доли точки по x и y.
type TextKey = (String, u32, bool, bool, u8, u32, u32, u32, u32);
/// Больше надписей не храним: на экране их бывает до трёхсот.
const KEEP: usize = 1500;

pub struct Canvas {
    /// Готовая подложка: тень и фон меняются только вместе с размером окна.
    back: Option<(Rect, Vec<u32>)>,
    /// Буквы и размеры уже встречавшихся надписей. DirectWrite — самая медленная часть кадра,
    /// а при движении мыши меняются только цвета.
    texts: HashMap<TextKey, Rc<Vec<Mask>>>,
    sizes: HashMap<(String, u32, bool, bool, u32, u32), (f32, f32)>,
    clips: Vec<[i32; 4]>,
    dw: IDWriteFactory,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    px: Pixels,
    k: f32,
    formats: Vec<(Font, IDWriteTextFormat)>,
}

fn rgb(c: Color) -> [f32; 4] {
    let f = |s: u32| (c.0 >> s & 255) as f32;
    [f(16), f(8), f(0), c.1]
}

impl Canvas {
    pub fn new(dpi: f32) -> Result<Canvas> {
        unsafe {
            Ok(Canvas {
                back: None,
                texts: HashMap::new(),
                sizes: HashMap::new(),
                clips: Vec::new(),
                dw: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                dc: CreateCompatibleDC(None),
                bmp: HBITMAP::default(),
                old: HGDIOBJ::default(),
                px: Pixels { p: std::ptr::null_mut(), w: 0, h: 0, clip: [0; 4] },
                k: dpi / 96.0,
                formats: vec![],
            })
        }
    }

    pub fn begin(&mut self, w: i32, h: i32) -> Result<()> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            if (self.px.w, self.px.h) != (w, h) || self.px.p.is_null() {
                self.free_bitmap();
                let bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                self.bmp = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
                self.old = SelectObject(self.dc, self.bmp.into());
                self.px = Pixels { p: bits as *mut u32, w, h, clip: [0, 0, w, h] };
            }
            std::ptr::write_bytes(self.px.p, 0, (w * h) as usize);
        }
        self.unclip();
        Ok(())
    }

    /// Подложка окна: первый раз рисует `paint`, дальше берётся готовая. Звать сразу после begin().
    pub fn backdrop(&mut self, r: Rect, paint: impl Fn(&Canvas)) {
        let n = (self.px.w * self.px.h) as usize;
        if self.px.p.is_null() {
            return;
        }
        match &self.back {
            Some((old, b)) if *old == r && b.len() == n => unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), self.px.p, n) },
            _ => {
                paint(self);
                self.back = Some((r, unsafe { std::slice::from_raw_parts(self.px.p, n) }.to_vec()));
            }
        }
    }

    /// Показать нарисованное; повторный вызов только меняет место и прозрачность.
    pub fn present(&self, hwnd: HWND, x: i32, y: i32, alpha: u8) -> Result<()> {
        let b = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
        let (p, s, z) = (POINT { x, y }, SIZE { cx: self.px.w, cy: self.px.h }, POINT::default());
        unsafe {
            let _ = GdiFlush();
            UpdateLayeredWindow(hwnd, None, Some(&p), Some(&s), Some(self.dc), Some(&z), COLORREF(0), Some(&b), ULW_ALPHA)
        }
    }

    /// Общая часть заливки и обводки: `cover` получает расстояние до края (внутри отрицательное).
    fn shape(&self, r: Rect, radius: f32, c: Color, hollow: f32, cover: impl Fn(f32) -> f32) {
        let k = self.k;
        let (x0, y0, x1, y1) = (r.x * k, r.y * k, (r.x + r.w) * k, (r.y + r.h) * k);
        let (cx, cy, hw, hh) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0);
        let rad = (radius * k).min(hw).min(hh).max(0.0);
        let c = rgb(c);
        let edge = rad.max(hollow) + 2.0;
        for y in self.px.span(y0 - 1.0, y1 + 1.0, 1) {
            let qy = (y as f32 + 0.5 - cy).abs() - hh + rad;
            let near = qy > rad - edge; // ряд у верхнего или нижнего края
            let mut x = self.px.span(x0 - 1.0, x1 + 1.0, 0);
            let (a, b) = ((x0 + edge).ceil() as i32, (x1 - edge).floor() as i32);
            while let Some(i) = x.next() {
                if !near && i >= a && i < b {
                    // середина ряда: заливка сплошная, у обводки пусто
                    let to = b.min(x.end).max(i + 1);
                    if hollow == 0.0 {
                        for j in i..to {
                            self.px.put(j, y, c, 1.0)
                        }
                    }
                    x.start = to;
                    continue;
                }
                let qx = (i as f32 + 0.5 - cx).abs() - hw + rad;
                let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - rad;
                let v = cover(d);
                if v > 0.003 {
                    self.px.put(i, y, c, v)
                }
            }
        }
    }

    pub fn fill(&self, r: Rect, radius: f32, c: Color) {
        self.shape(r, radius, c, 0.0, |d| (0.5 - d).clamp(0.0, 1.0));
    }

    /// Обводка внутри прямоугольника.
    pub fn stroke(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let w = (width * self.k).max(1.0) / 2.0;
        self.shape(r, radius, c, w * 2.0, |d| (0.5 + w - (d + w).abs()).clamp(0.0, 1.0));
    }

    /// Мягкая тень вокруг прямоугольника.
    pub fn shadow(&self, r: Rect, radius: f32, size: f32, strength: f32) {
        let k = self.k;
        let (x0, y0, x1, y1) = (r.x * k, r.y * k, (r.x + r.w) * k, (r.y + r.h) * k);
        let (cx, cy, hw, hh, rad, s) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0, radius * k, size * k);
        for y in self.px.span(y0 - s, y1 + s, 1) {
            let qy = (y as f32 + 0.5 - cy).abs() - hh + rad;
            for x in self.px.span(x0 - s, x1 + s, 0) {
                let qx = (x as f32 + 0.5 - cx).abs() - hw + rad;
                let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() - rad;
                if d > -1.5 && d < s && (qx > 0.0 || qy > 0.0) {
                    let t = 1.0 - (d / s).max(0.0);
                    self.px.put(x, y, [0.0, 0.0, 0.0, 1.0], strength * t * t);
                }
            }
        }
    }

    pub fn dot(&self, x: f32, y: f32, r: f32, c: Color) {
        self.line((x, y), (x, y), r * 2.0, c);
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, c: Color) {
        let k = self.k;
        let (ax, ay, bx, by, w) = (a.0 * k, a.1 * k, b.0 * k, b.1 * k, width * k / 2.0);
        let (dx, dy) = (bx - ax, by - ay);
        let len = (dx * dx + dy * dy).max(1e-6);
        let c = rgb(c);
        for y in self.px.span(ay.min(by) - w - 1.0, ay.max(by) + w + 1.0, 1) {
            for x in self.px.span(ax.min(bx) - w - 1.0, ax.max(bx) + w + 1.0, 0) {
                let (px, py) = (x as f32 + 0.5 - ax, y as f32 + 0.5 - ay);
                let t = ((px * dx + py * dy) / len).clamp(0.0, 1.0);
                let d = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt() - w;
                let v = (0.5 - d).clamp(0.0, 1.0);
                if v > 0.003 {
                    self.px.put(x, y, c, v)
                }
            }
        }
    }

    /// Картинка, уменьшенная до `size`: каждая точка — среднее по накрытому участку, поэтому мелкие детали не рябят.
    pub fn image(&self, i: &crate::png::Img, x: f32, y: f32, size: f32, alpha: f32) {
        self.picture(i, Rect::new(x, y, size, size), alpha)
    }

    /// То же для картинки любой формы: она заполняет весь прямоугольник.
    pub fn picture(&self, i: &crate::png::Img, r: Rect, alpha: f32) {
        let k = self.k;
        let (x0, y0, wide, high) = ((r.x * k).round(), (r.y * k).round(), (r.w * k).round().max(1.0), (r.h * k).round().max(1.0));
        let (sx, sy) = (i.w as f32 / wide, i.h as f32 / high);
        for ty in self.px.span(y0, y0 + high, 1) {
            let (v0, v1) = ((ty as f32 - y0) * sy, (ty as f32 - y0 + 1.0) * sy);
            for tx in self.px.span(x0, x0 + wide, 0) {
                let (u0, u1) = ((tx as f32 - x0) * sx, (tx as f32 - x0 + 1.0) * sx);
                let (mut c, mut a, mut all) = ([0.0f32; 3], 0.0, 0.0);
                for v in v0 as usize..(v1.ceil() as usize).min(i.h) {
                    let wv = v1.min(v as f32 + 1.0) - v0.max(v as f32);
                    for u in u0 as usize..(u1.ceil() as usize).min(i.w) {
                        let w = wv * (u1.min(u as f32 + 1.0) - u0.max(u as f32));
                        let p = &i.px[(v * i.w + u) * 4..][..4];
                        let pa = w * p[3] as f32 / 255.0;
                        for n in 0..3 {
                            c[n] += p[n] as f32 * pa
                        }
                        a += pa;
                        all += w;
                    }
                }
                if a > 0.002 * all {
                    self.px.put(tx, ty, [c[0] / a, c[1] / a, c[2] / a, alpha], a / all)
                }
            }
        }
    }

    /// Отдельная картинка для меню Windows; удалить её должен получатель.
    pub fn bitmap(mut self) -> HBITMAP {
        unsafe {
            let _ = GdiFlush();
            SelectObject(self.dc, self.old);
        }
        std::mem::take(&mut self.bmp)
    }

    pub fn clip(&mut self, r: Rect) {
        let k = self.k;
        let (w, h) = (self.px.w, self.px.h);
        let i = |v: f32, max: i32| ((v * k).round() as i32).clamp(0, max);
        self.px.clip = [i(r.x, w), i(r.y, h), i(r.x + r.w, w), i(r.y + r.h, h)];
    }
    /// Вложенный клип: пересекает `r` с текущим `self.px.clip` и сохраняет прежний на стеке.
    pub fn push_clip(&mut self, r: Rect) {
        self.clips.push(self.px.clip);
        let k = self.k;
        let (w, h) = (self.px.w, self.px.h);
        let i = |v: f32, max: i32| ((v * k).round() as i32).clamp(0, max);
        let next = [i(r.x, w), i(r.y, h), i(r.x + r.w, w), i(r.y + r.h, h)];
        let cur = self.px.clip;
        self.px.clip = [cur[0].max(next[0]), cur[1].max(next[1]), cur[2].min(next[2]), cur[3].min(next[3])];
    }
    pub fn pop_clip(&mut self) {
        if let Some(prev) = self.clips.pop() {
            self.px.clip = prev;
        }
    }
    pub fn unclip(&mut self) {
        self.clips.clear();
        self.px.clip = [0, 0, self.px.w, self.px.h];
    }

    fn format(&mut self, f: Font) -> Option<IDWriteTextFormat> {
        if let Some(x) = self.formats.iter().find(|x| x.0 == f) {
            return Some(x.1.clone());
        }
        let t = unsafe {
            let w = if f.bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
            self.dw.CreateTextFormat(w!("Segoe UI"), None, w, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, f.size, w!("ru-ru")).ok()?
        };
        self.formats.push((f, t.clone()));
        Some(t)
    }

    fn layout_h(&mut self, s: &str, f: Font, w: f32, wrap: bool, max_h: f32) -> Option<IDWriteTextLayout> {
        let u: Vec<u16> = s.encode_utf16().collect();
        let fmt = self.format(f)?;
        unsafe {
            let l = self.dw.CreateTextLayout(&u, &fmt, w.max(1.0), max_h.max(1.0)).ok()?;
            let _ = l.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            if !wrap {
                if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&fmt) {
                    let _ = l.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &sign);
                }
            }
            Some(l)
        }
    }

    fn layout(&mut self, s: &str, f: Font, w: f32, wrap: bool) -> Option<IDWriteTextLayout> {
        self.layout_h(s, f, w, wrap, 16384.0)
    }

    /// Размер текста при данной ширине и максимальной высоте.
    pub fn measure_max_h(&mut self, s: &str, f: Font, w: f32, wrap: bool, max_h: f32) -> (f32, f32) {
        let key = (s.to_string(), f.size.to_bits(), f.bold, wrap, w.to_bits(), max_h.to_bits());
        if let Some(m) = self.sizes.get(&key) {
            return *m;
        }
        let Some(l) = self.layout_h(s, f, w, wrap, max_h) else { return (0.0, f.size * 1.3) };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = l.GetMetrics(&mut m);
        }
        let size = (m.widthIncludingTrailingWhitespace, m.height);
        if self.sizes.len() >= KEEP {
            self.sizes.clear();
        }
        self.sizes.insert(key, size);
        size
    }

    /// Размер текста при данной ширине.
    pub fn measure(&mut self, s: &str, f: Font, w: f32, wrap: bool) -> (f32, f32) {
        self.measure_max_h(s, f, w, wrap, 16384.0)
    }

    /// Текст по центру высоты прямоугольника. Одна строка обрезается многоточием.
    pub fn text(&mut self, s: &str, f: Font, r: Rect, a: Align, wrap: bool, c: Color) {
        let (top, bottom) = (self.px.clip[1] as f32, self.px.clip[3] as f32);
        if (r.y + r.h) * self.k < top || r.y * self.k > bottom {
            return; // прокручено за край
        }
        // целая часть места в ключ не входит: прокрутка сдвигает готовые буквы
        let (px, py) = (r.x * self.k, r.y * self.k);
        let (x0, y0) = (px.floor(), py.floor());
        let part = |v: f32| (v * 64.0).round() as u32;
        let key = (s.to_string(), f.size.to_bits(), f.bold, wrap, a as u8, r.w.to_bits(), r.h.to_bits(), part(px - x0), part(py - y0));
        let masks = match self.texts.get(&key) {
            Some(m) => m.clone(),
            None => {
                let Some(m) = self.letters(s, f, Rect { x: (px - x0) / self.k, y: (py - y0) / self.k, ..r }, a, wrap) else { return };
                if self.texts.len() >= KEEP {
                    self.texts.clear();
                }
                let m = Rc::new(m);
                self.texts.insert(key, m.clone());
                m
            }
        };
        let c = rgb(c);
        let clip = self.px.clip;
        for m in masks.iter() {
            let (x, y, h) = (m.x + x0 as i32, m.y + y0 as i32, m.a.len() as i32 / m.w);
            for ty in y.max(clip[1])..(y + h).min(clip[3]) {
                for tx in x.max(clip[0])..(x + m.w).min(clip[2]) {
                    let v = m.a[((ty - y) * m.w + tx - x) as usize];
                    if v > 0 {
                        self.px.put(tx, ty, c, v as f32 / 255.0)
                    }
                }
            }
        }
    }

    fn letters(&mut self, s: &str, f: Font, r: Rect, a: Align, wrap: bool) -> Option<Vec<Mask>> {
        let l = self.layout(s, f, r.w, wrap)?;
        let out = Rc::new(RefCell::new(vec![]));
        unsafe {
            let _ = l.SetTextAlignment(match a {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            });
            let _ = l.SetMaxHeight(r.h.max(1.0));
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let pen: IDWriteTextRenderer = Pen { dw: self.dw.clone(), k: self.k, out: out.clone() }.into();
            l.Draw(None, &pen, r.x, r.y).ok()?;
        }
        Some(out.take())
    }

    fn free_bitmap(&mut self) {
        unsafe {
            if !self.bmp.is_invalid() {
                SelectObject(self.dc, self.old);
                let _ = DeleteObject(self.bmp.into());
                self.bmp = HBITMAP::default();
                self.px.p = std::ptr::null_mut();
            }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.free_bitmap();
        unsafe {
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Принимает от DirectWrite готовые буквы и складывает их в список.
#[implement(IDWriteTextRenderer)]
struct Pen {
    dw: IDWriteFactory,
    k: f32,
    out: Rc<RefCell<Vec<Mask>>>,
}

impl IDWritePixelSnapping_Impl for Pen_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const core::ffi::c_void) -> Result<BOOL> {
        Ok(false.into())
    }
    fn GetCurrentTransform(&self, _: *const core::ffi::c_void, m: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { *m = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const core::ffi::c_void) -> Result<f32> {
        Ok(self.k)
    }
}

impl IDWriteTextRenderer_Impl for Pen_Impl {
    fn DrawGlyphRun(&self, _: *const core::ffi::c_void, x: f32, y: f32, mode: DWRITE_MEASURING_MODE, run: *const DWRITE_GLYPH_RUN, _: *const DWRITE_GLYPH_RUN_DESCRIPTION, _: Ref<'_, windows::core::IUnknown>) -> Result<()> {
        unsafe {
            let a = self.dw.CreateGlyphRunAnalysis(run, self.k, None, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, mode, x, y)?;
            let b = a.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1)?;
            let (w, h) = (b.right - b.left, b.bottom - b.top);
            if w <= 0 || h <= 0 {
                return Ok(());
            }
            // три доли на точку усредняем: обычное сглаживание без цветной каймы
            let mut t = vec![0u8; (w * h * 3) as usize];
            a.CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &b, &mut t)?;
            let a = t.chunks_exact(3).map(|p| ((p[0] as u32 + p[1] as u32 + p[2] as u32 + 1) / 3) as u8).collect();
            self.out.borrow_mut().push(Mask { x: b.left, y: b.top, w, a });
        }
        Ok(())
    }
    fn DrawUnderline(&self, _: *const core::ffi::c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<'_, windows::core::IUnknown>) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(&self, _: *const core::ffi::c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<'_, windows::core::IUnknown>) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(&self, _: *const core::ffi::c_void, x: f32, y: f32, o: Ref<'_, IDWriteInlineObject>, side: BOOL, rtl: BOOL, _: Ref<'_, windows::core::IUnknown>) -> Result<()> {
        // многоточие в конце обрезанной строки
        let pen: IDWriteTextRenderer = Pen { dw: self.dw.clone(), k: self.k, out: self.out.clone() }.into();
        unsafe { o.ok()?.Draw(None, &pen, x, y, side.as_bool(), rtl.as_bool(), None) }
    }
}
