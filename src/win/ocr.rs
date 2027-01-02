//! Один снимок игры на одно нажатие клавиши: значки в окне ритуала или текст книги экспедиции.
//! Текст читают средства самой Windows, значки сравнивает `icons.rs`.
//! Снимок остаётся в памяти программы, на диск и в сеть не попадает.

use super::net::{log, post, Reply};
use crate::icons::{under_kind, Frame, Icons, Kind, Scan, Under, COLS};
use crate::pack::Pack;
use crate::price::Market;
use crate::scan::{self, BookLayout, Found, Gray, Names, Word};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use windows::core::{Result, HSTRING};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO, CURSOR_SHOWING};

#[derive(Clone)]
pub struct Shot {
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) px: std::sync::Arc<Vec<u8>>,
}

/// Источник снимка для фонового разбора: готовый кадр (когда окно оверлея прятали) или захват прямо в фоновом потоке.
pub enum Source {
    Ready(Shot),
    Capture(RECT),
}

/// Базовая область карточек книги у левого края окна игры (совместимость и классический fallback).
pub fn book(game: RECT) -> RECT {
    let h = (game.bottom - game.top) as f32;
    let y = |k: f32| game.top + (h * k) as i32;
    RECT { left: game.left + (h * 0.045) as i32, top: y(0.08), right: game.left + (h * 0.502) as i32, bottom: y(0.68) }
}

/// Зона наведения курсора (`over_book()` и колесо мыши `WM_INPUT`): включает полосу прокрутки (`0.511..0.521×H`) и переплёт.
pub fn book_hit(game: RECT) -> RECT {
    let h = (game.bottom - game.top) as f32;
    let y = |k: f32| game.top + (h * k) as i32;
    RECT {
        left: (game.left + (h * 0.035) as i32).max(game.left),
        top: y(0.08).max(game.top),
        right: (game.left + (h * 0.535) as i32).min(game.right),
        bottom: y(0.72).min(game.bottom),
    }
}

/// Расширенная вырезка книги для нового конвейера (`top` совпадает с `book(game).top`, чтобы не сдвигать Y).
pub fn book_capture(game: RECT) -> RECT {
    let h = (game.bottom - game.top) as f32;
    let y = |k: f32| game.top + (h * k) as i32;
    RECT {
        left: (game.left + (h * 0.035) as i32).max(game.left),
        top: y(0.08).max(game.top),
        right: (game.left + (h * 0.532) as i32).min(game.right),
        bottom: y(0.72).min(game.bottom),
    }
}

/// Правый край строк книги в долях ширины классического снимка `book(game)` (для fallback).
const EDGE: std::ops::Range<f32> = 0.96..1.01;

/// Снимок прямоугольника экрана. Память игры не трогаем: это обычная картинка с рабочего стола.
pub fn capture(r: RECT) -> Option<Shot> {
    capture_min(r, 200)
}

/// Снимок малого локального ROI вокруг курсора (для автоопределения иконки неопознанного уника).
pub fn capture_roi(r: RECT) -> Option<Shot> {
    capture_min(r, 32)
}

/// Проверка, рисует ли игра собственный программный курсор (системный курсор скрыт).
pub fn software_cursor() -> bool {
    let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
    unsafe { GetCursorInfo(&mut ci).is_ok() && (ci.flags.0 & CURSOR_SHOWING.0) == 0 }
}

fn capture_min(r: RECT, min_side: i32) -> Option<Shot> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w < min_side || h < min_side {
        return None;
    }
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bmp.into());
        let ok = BitBlt(dc, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY).is_ok();
        SelectObject(dc, old);
        let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let got = if ok { GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS) } else { 0 };
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        (got == h).then_some(Shot { w: w as usize, h: h as usize, px: std::sync::Arc::new(px) })
    }
}

/// Язык, который подошёл в прошлый раз: второй раз оба языка не читаем.
static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);
const LANGS: [&str; 2] = ["ru", "en-US"];

/// Последний распознанный язык OCR (`Some(true)` = RU, `Some(false)` = EN, `None` = ещё не запускался).
pub fn last_ru() -> Option<bool> {
    match LAST.load(Ordering::Relaxed) {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}

fn recognize(engine: &OcrEngine, g: &Gray) -> Result<Vec<Vec<Word>>> {
    if g.w == 0 || g.h == 0 || g.px.len() < g.w * g.h {
        return Ok(vec![]);
    }
    let w = DataWriter::new()?;
    w.WriteBytes(&g.px)?;
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(&w.DetachBuffer()?, BitmapPixelFormat::Gray8, g.w as i32, g.h as i32)?;
    let mut out = vec![];
    for l in engine.RecognizeAsync(&bmp)?.get()?.Lines()? {
        let mut line = vec![];
        for w in l.Words()? {
            let r = w.BoundingRect()?;
            line.push(Word { text: w.Text()?.to_string(), x: r.X, y: r.Y, w: r.Width, h: r.Height });
        }
        out.push(line);
    }
    Ok(out)
}

fn ensure_engine(engines: &mut [Option<OcrEngine>; 2], i: usize) -> Result<&OcrEngine> {
    if engines[i].is_none() {
        engines[i] = Some(OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(LANGS[i]))?)?);
    }
    Ok(engines[i].as_ref().unwrap())
}

impl Shot {
    /// Часть снимка. Прямоугольник — в пикселях снимка. Возвращает вырезку и фактический `x0`.
    pub(super) fn cut_at(&self, r: RECT) -> Option<(Shot, usize)> {
        let fit = |v: i32, max: usize| (v.max(0) as usize).min(max);
        let (x0, x1, y0, y1) = (fit(r.left, self.w), fit(r.right, self.w), fit(r.top, self.h), fit(r.bottom, self.h));
        if x1 < x0 + 200 || y1 < y0 + 200 {
            return None;
        }
        let px = (y0..y1).flat_map(|y| &self.px[(y * self.w + x0) * 4..(y * self.w + x1) * 4]).copied().collect();
        Some((Shot { w: x1 - x0, h: y1 - y0, px: std::sync::Arc::new(px) }, x0))
    }

    /// Безопасная под-вырезка без жёсткого порога `>= 200` (для fallback `ocr::book` внутри `part`).
    fn cut_sub(&self, x0: usize, x1: usize, y0: usize, y1: usize) -> Option<Shot> {
        let (x0, x1) = (x0.min(self.w), x1.min(self.w));
        let (y0, y1) = (y0.min(self.h), y1.min(self.h));
        if x1 <= x0 + 64 || y1 <= y0 + 64 {
            return None;
        }
        let px = (y0..y1).flat_map(|y| &self.px[(y * self.w + x0) * 4..(y * self.w + x1) * 4]).copied().collect();
        Some(Shot { w: x1 - x0, h: y1 - y0, px: std::sync::Arc::new(px) })
    }
}

fn ensure_winrt() {
    // Среду WinRT держим до конца работы программы. Если включать её только для этого потока, Windows после него
    // выгружает распознавание текста, а сохранённые ссылки на него остаются, и следующее чтение роняет программу.
    static WINRT: std::sync::Once = std::sync::Once::new();
    WINRT.call_once(|| {
        if let Err(e) = unsafe { CoIncrementMTAUsage() } {
            log(&format!("WinRT: {e}"));
        }
    });
}

fn init_winrt() -> std::result::Result<(Vec<usize>, usize), String> {
    ensure_winrt();
    let have: Vec<usize> = (0..LANGS.len())
        .filter(|&i| Language::CreateLanguage(&HSTRING::from(LANGS[i])).and_then(|l| OcrEngine::IsLanguageSupported(&l)).unwrap_or(false))
        .collect();
    if have.is_empty() {
        return Err("В Windows нет распознавания текста для русского и английского. Открой «Параметры» → «Время и язык» → «Язык и регион» и добавь языку игры распознавание текста (OCR).".into());
    }
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600) as usize;
    Ok((have, max_dim))
}

struct BookFallback {
    part: Shot,
    layout: BookLayout,
    cap_x0: usize,
    rel_book: RECT,
    bar: bool,
    card_right: Option<i32>,
}

fn prepare_book_fallback(shot: &Shot, rel_cap: RECT, rel_book: RECT) -> Option<BookFallback> {
    let (part, cap_x0) = shot.cut_at(rel_cap)?;
    if !scan::looks_like_book(&part.px, part.w, part.h) {
        return None;
    }
    let layout = scan::segment_book(&part.px, part.w, part.h, shot.h, cap_x0);
    let bar = match layout.card_right_game_x {
        Some(gx) => scan::bar_near(&shot.px, shot.w, shot.h, gx),
        None => scan::bar(&shot.px, shot.w, shot.h),
    };
    let card_right = layout.card_right_game_x.map(|x| x as i32);
    Some(BookFallback { part, layout, cap_x0, rel_book, bar, card_right })
}

fn work_waters(sheet: &crate::waters::WatersSheet) -> std::result::Result<Option<crate::waters::Report>, String> {
    let (have, _) = init_winrt()?;
    let t = Instant::now();
    let last = LAST.load(Ordering::Relaxed);
    let mut order = have.clone();
    order.sort_by_key(|i| *i != last);

    let mut engines: [Option<OcrEngine>; 2] = [None, None];
    let mut best: Option<crate::waters::Report> = None;
    let mut why: Option<String> = None;

    for (step, &i) in order.iter().enumerate() {
        let lines = match ensure_engine(&mut engines, i).and_then(|eng| recognize(eng, &sheet.gray)) {
            Ok(l) => l,
            Err(e) => {
                log(&format!("неизведанные воды {}: {e}", LANGS[i]));
                why = Some(e.message());
                continue;
            }
        };
        let rep = crate::waters::parse_card(&lines, sheet.rumours_y0, sheet.band2_h);
        log(&format!(
            "неизведанные воды {}: {}x{}, шапка={}, строк={}, узнано={} (s1={}), {:.2} с",
            LANGS[i],
            sheet.gray.w,
            sheet.gray.h,
            rep.header_ok,
            rep.rumour_lines,
            rep.matched_lines,
            rep.stage1_lines,
            t.elapsed().as_secs_f32()
        ));
        let lang_mismatch = rep.matched_lang_idx().is_some_and(|l| l != i);
        let need_second = !rep.header_ok || rep.matched_lines < rep.rumour_lines || lang_mismatch;
        if best.as_ref().is_none_or(|b| rep.score() > b.score()) {
            best = Some(rep);
        }
        if step == 0 && !need_second {
            break;
        }
    }

    let Some(best) = best else {
        return match why {
            Some(e) => Err(format!("Windows не смогла прочитать экран: {e}")),
            None => Ok(None),
        };
    };
    if !best.header_ok {
        return Ok(None);
    }
    if best.matched_lines > 0 {
        let lang_idx = if best.russian { 0 } else { 1 };
        if have.contains(&lang_idx) {
            LAST.store(lang_idx, Ordering::Relaxed);
        }
    }
    Ok(Some(best))
}

#[path = "exped_price_ocr.rs"]
mod exped_price_ocr;
pub(super) use exped_price_ocr::BookReader;


fn work(part: Shot, layout: BookLayout, cap_x0: usize, rel_book: RECT, pack: &Pack, market: &Market) -> std::result::Result<Vec<Found>, String> {
    let t = Instant::now();
    let (have, max_dim) = init_winrt()?;
    let names = Names::new(pack, market);
    let last = LAST.load(Ordering::Relaxed);
    let mut order = have.clone();
    order.sort_by_key(|i| *i != last);
    let has_ru = have.contains(&0);

    let mut engines: [Option<OcrEngine>; 2] = [None, None];
    let known = |v: &[Found]| v.iter().filter(|f| f.clear()).count();
    let dx = (rel_book.left.max(0) as usize).saturating_sub(cap_x0) as f32;

    // 1. Новый конвейер: собираем чистый лист ровно 1 раз вне цикла по языкам.
    let mut best: Vec<Found> = vec![];
    let mut best_unknown = 0usize;
    let mut why: Option<String> = None;

    if let Some(sheet) = scan::compose_sheet(&part.px, part.w, part.h, &layout, max_dim) {
        for &i in &order {
            let lines = match ensure_engine(&mut engines, i).and_then(|eng| recognize(eng, &sheet.gray)) {
                Ok(l) => l,
                Err(e) => {
                    log(&format!("чтение листа {}: {e}", LANGS[i]));
                    why = Some(e.message());
                    continue;
                }
            };
            let mut pass = scan::read_sheet_pass(&names, market, &sheet, &lines, dx, max_dim, |en, crop| {
                let tl = engines[i].as_ref().and_then(|eng| recognize(eng, crop).ok()).unwrap_or_default();
                let txt: String = tl.iter().flatten().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
                log(&format!("кроп хвоста ({}, {}): {}", LANGS[i], en, txt));
                if let Some(n) = scan::extract_tail_count(en, &tl) {
                    return Some(n);
                }
                // Если en-US не прочитал изолированное `(1)` — одна попытка через ленивый движок `ru` (не меняя LAST).
                if i == 1 && has_ru {
                    if let Ok(ru_eng) = ensure_engine(&mut engines, 0) {
                        if let Ok(tl_ru) = recognize(ru_eng, crop) {
                            let txt_ru: String = tl_ru.iter().flatten().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
                            log(&format!("кроп хвоста (ru-fallback, {}): {}", en, txt_ru));
                            return scan::extract_tail_count(en, &tl_ru);
                        }
                    }
                }
                None
            });
            scan::doubt(&mut pass.found, market);
            let k = known(&pass.found);
            let active = pass.total_strips.saturating_sub(pass.unknown_strips);
            log(&format!(
                "чтение листа {}: {}x{}, полос {} (неизв. {}), строк OCR {}, узнано {}, {:.2} с",
                LANGS[i],
                sheet.gray.w,
                sheet.gray.h,
                pass.total_strips,
                pass.unknown_strips,
                lines.len(),
                pass.found.len(),
                t.elapsed().as_secs_f32()
            ));
            if (k, pass.found.len()) > (known(&best), best.len()) {
                best = pass.found;
                best_unknown = pass.unknown_strips;
                if k > 0 {
                    LAST.store(i, Ordering::Relaxed);
                }
            } else if k == 0 && best.is_empty() && pass.unknown_strips > best_unknown {
                best_unknown = pass.unknown_strips;
            }
            if i == last && (active == 0 || (k > 0 && k * 2 >= active)) {
                break;
            }
        }
        drop(sheet);
        // Если на листе есть узнанные строки ИЛИ все полосы были «Неизвестно», fallback не нужен.
        if known(&best) > 0 || best_unknown > 0 {
            drop(part);
            return Ok(best);
        }
    }

    // 2. Резервный классический fallback: вырезаем точный sub-rect `ocr::book` (с безопасным клампом),
    // чтобы EDGE = 0.96..1.01 совпал с правым краем карточек.
    let x0 = (rel_book.left.max(0) as usize).saturating_sub(cap_x0);
    let book_w = (rel_book.right - rel_book.left).max(0) as usize;
    let book_h = (rel_book.bottom - rel_book.top).max(0) as usize;
    let Some(sub) = part.cut_sub(x0, x0 + book_w, 0, book_h) else {
        drop(part);
        return match why {
            Some(e) => Err(format!("Windows не смогла прочитать экран: {e}")),
            None => Ok(vec![]),
        };
    };
    drop(part);
    let g = scan::prepare(&sub.px, sub.w, sub.h, max_dim);
    let shrink = sub.w as f32 / g.w as f32;
    drop(sub);

    for &i in &order {
        let lines = match ensure_engine(&mut engines, i).and_then(|eng| recognize(eng, &g)) {
            Ok(l) => l,
            Err(e) => {
                log(&format!("чтение экрана (fallback) {}: {e}", LANGS[i]));
                why = Some(e.message());
                continue;
            }
        };
        let mut f = scan::page(&names, market, &g, EDGE, &lines, |crop| engines[i].as_ref().and_then(|eng| recognize(eng, crop).ok()).unwrap_or_default(), |s| log(&s));
        if f.is_empty() {
            log(&format!("чтение экрана (fallback) {}: на книгу не похоже, строк {}", LANGS[i], lines.len()));
        }
        scan::doubt(&mut f, market);
        log(&format!("чтение экрана (fallback) {}: снимок {}x{}, строк {}, узнано {}, {:.2} с", LANGS[i], g.w, g.h, lines.len(), f.len(), t.elapsed().as_secs_f32()));
        if (known(&f), f.len()) > (known(&best), best.len()) {
            best = f;
            LAST.store(i, Ordering::Relaxed);
        }
        if i == last && known(&best) > 0 {
            break;
        }
    }
    best.iter_mut().for_each(|f| f.stretch(shrink));
    match why {
        Some(e) if best.is_empty() => Err(format!("Windows не смогла прочитать экран: {e}")),
        _ => Ok(best),
    }
}

/// Разобрать снимок игры в отдельном потоке, ответ придёт окну сообщением.
/// Список открываем, только если курсор на самом окне ритуала или книге и не на вещи. `at` — место курсора
/// на снимке, `book` — пара `(rel_capture, rel_book)` в пикселях окна игры, `nothing` — что сказать в остальных случаях.
#[allow(clippy::too_many_arguments)]
pub fn start(hwnd: HWND, gen: u32, source: Source, at: (f32, f32), book: Option<(RECT, RECT)>, nothing: String, pack: &'static Pack, market: Market) {
    let target = hwnd.0 as isize;
    let started = std::thread::Builder::new().name("ocr".into()).stack_size(1 << 20).spawn(move || {
        let t = Instant::now();
        let shot = match source {
            Source::Ready(s) => s,
            Source::Capture(r) => match capture(r) {
                Some(s) => s,
                None => {
                    post(target, Reply::Scan(gen, Err("Не удалось сделать снимок экрана.".into()), false, None));
                    return;
                }
            },
        };
        let frame = Frame { w: shot.w, h: shot.h, px: &shot.px };
        let place = match Icons::shared().read_scan(&frame) {
            Scan::Hit(kind, g, seen) => {
                let p = under_kind(&frame, &g, kind, at.0, at.1);
                let label = match kind { Kind::Ritual => "ритуала", Kind::Vendor => "торговца" };
                log(&format!("окно {label} видно, курсор: {p:?}"));
                if p == Under::Window {
                    let known = seen.iter().filter(|s| !s.names.is_empty()).count();
                    let label = match kind { Kind::Ritual => "ритуал", Kind::Vendor => "торговец" };
                    log(&format!("{label}: снимок {}x{}, вещей {}, узнано {known}, {:.2} с", shot.w, shot.h, seen.len(), t.elapsed().as_secs_f32()));
                    let (w, h) = (g.cell * COLS as f32, g.cell * kind.rows() as f32);
                    drop(shot);
                    post(target, Reply::Ritual(gen, kind, seen, RECT { left: g.x as i32, top: g.y as i32, right: (g.x + w) as i32, bottom: (g.y + h) as i32 }));
                    return;
                }
                Some(p)
            }
            Scan::OtherVendor => {
                drop(shot);
                log("обычный торговец (12×11): уников мало, пропуск");
                post(target, Reply::Nothing(gen, nothing));
                return;
            }
            Scan::None => None,
        };

        let book_allowed = book.filter(|_| place != Some(Under::Item));
        // Неизведанные воды проверяем ДО книги (< 0.5 мс), чтобы левые кораблики не перехватывались `over_book`/`looks_like_book`.
        if place != Some(Under::Item) {
            if let Some(card) = crate::waters::find_card(&shot.px, shot.w, shot.h, at) {
                ensure_winrt();
                let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600) as usize;
                if let Some(sheet) = crate::waters::prepare_card(&shot.px, shot.w, shot.h, &card, max_dim) {
                    // Если курсор в зоне книги, заранее собираем полный BookFallback ДО `drop(shot)`.
                    let fallback = book_allowed.and_then(|(rel_cap, rel_book)| prepare_book_fallback(&shot, rel_cap, rel_book));
                    let card_rect = RECT {
                        left: card.card.x0 as i32,
                        top: card.card.y0 as i32,
                        right: card.card.x1 as i32,
                        bottom: card.card.y1 as i32,
                    };
                    // Полный кадр окна игры (8–33 МБ) освобождается строго ДО WinRT OCR.
                    drop(shot);
                    match work_waters(&sheet) {
                        Ok(Some(rep)) => {
                            post(target, Reply::Waters(gen, Ok(rep), card_rect));
                            return;
                        }
                        Err(e) => {
                            post(target, Reply::Waters(gen, Err(e), card_rect));
                            return;
                        }
                        Ok(None) => {
                            log("неизведанные воды: шапка не подтверждена");
                            if let Some(fb) = fallback {
                                let r = work(fb.part, fb.layout, fb.cap_x0, fb.rel_book, pack, &market);
                                let empty = matches!(&r, Ok(f) if f.is_empty());
                                post(target, if empty { Reply::Nothing(gen, nothing) } else { Reply::Scan(gen, r, fb.bar, fb.card_right) });
                            } else {
                                post(target, Reply::Nothing(gen, nothing));
                            }
                            return;
                        }
                    }
                }
            }
        }

        match book_allowed {
            Some((rel_cap, rel_book)) => {
                let Some((part, cap_x0)) = shot.cut_at(rel_cap) else {
                    drop(shot);
                    post(target, Reply::Scan(gen, Err("Окно игры слишком маленькое.".into()), false, None));
                    return;
                };
                if !scan::looks_like_book(&part.px, part.w, part.h) {
                    drop(shot);
                    drop(part);
                    log("область книги: пергамент не найден, OCR пропущен");
                    post(target, Reply::Nothing(gen, nothing));
                    return;
                }
                let layout = scan::segment_book(&part.px, part.w, part.h, shot.h, cap_x0);
                let bar = match layout.card_right_game_x {
                    Some(gx) => scan::bar_near(&shot.px, shot.w, shot.h, gx),
                    None => scan::bar(&shot.px, shot.w, shot.h),
                };
                let card_right = layout.card_right_game_x.map(|x| x as i32);
                // Полный кадр окна игры (8–33 МБ) освобождается ДО инициализации WinRT.
                drop(shot);
                let r = work(part, layout, cap_x0, rel_book, pack, &market);
                // книги нет: в этом месте мог быть тайник или описание вещи
                let empty = matches!(&r, Ok(f) if f.is_empty());
                post(target, if empty { Reply::Nothing(gen, nothing) } else { Reply::Scan(gen, r, bar, card_right) });
            }
            None => post(target, Reply::Nothing(gen, nothing)),
        }
    });
    if let Err(e) = started {
        post(target, Reply::Scan(gen, Err(format!("Не удалось начать чтение экрана: {e}")), false, None));
    }
}

/// Фоновое распознавание иконки неопознанного уника по малому ROI вокруг курсора.
/// Гарантированно шлёт `Reply::UnidMatch(gen, ...)` даже при ошибке захвата или запуска потока.
#[allow(clippy::too_many_arguments)]
pub fn start_unid(
    hwnd: HWND,
    gen: u32,
    source: Source,
    cursor_in_roi: (f32, f32),
    game_w: usize,
    game_h: usize,
    candidates: Vec<crate::unid::Candidate>,
    sockets: u32,
    software_cursor: bool,
) {
    let target = hwnd.0 as isize;
    let started = std::thread::Builder::new().name("unid".into()).stack_size(512 << 10).spawn(move || {
        let shot = match source {
            Source::Ready(s) => s,
            Source::Capture(r) => match capture_roi(r) {
                Some(s) => s,
                None => {
                    log("unid: не удалось снять локальный ROI");
                    post(target, Reply::UnidMatch(gen, crate::unid::MatchResult::none(candidates, "capture_roi == None")));
                    return;
                }
            },
        };
        let frame = Frame { w: shot.w, h: shot.h, px: &shot.px };
        let res = crate::unid::match_icon(Icons::shared(), &frame, cursor_in_roi, game_w, game_h, candidates, sockets, software_cursor);
        drop(shot);
        log(&res.log_line);
        post(target, Reply::UnidMatch(gen, res));
    });
    if let Err(e) = started {
        log(&format!("unid: не удалось запустить поток: {e}"));
        post(target, Reply::UnidMatch(gen, crate::unid::MatchResult::none(vec![], "spawn failed")));
    }
}
