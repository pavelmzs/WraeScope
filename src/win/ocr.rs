//! Один снимок игры на одно нажатие клавиши: значки в окне ритуала или текст книги экспедиции.
//! Текст читают средства самой Windows, значки сравнивает `icons.rs`.
//! Снимок остаётся в памяти программы, на диск и в сеть не попадает.

use super::net::{log, post, Reply};
use crate::icons::{under, Frame, Icons, Under, COLS, ROWS};
use crate::pack::Pack;
use crate::price::Market;
use crate::scan::{self, Found, Gray, Names, Word};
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

pub struct Shot {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

/// Источник снимка для фонового разбора: готовый кадр (когда окно оверлея прятали) или захват прямо в фоновом потоке.
pub enum Source {
    Ready(Shot),
    Capture(RECT),
}

/// Где открывается книга: у левого края окна игры, размеры зависят только от его высоты.
pub fn book(game: RECT) -> RECT {
    let h = (game.bottom - game.top) as f32;
    let y = |k: f32| game.top + (h * k) as i32;
    RECT { left: game.left + (h * 0.045) as i32, top: y(0.08), right: game.left + (h * 0.502) as i32, bottom: y(0.68) }
}
/// Правый край строк книги в долях ширины снимка.
const EDGE: std::ops::Range<f32> = 0.96..1.01;

/// Снимок прямоугольника экрана. Память игры не трогаем: это обычная картинка с рабочего стола.
pub fn capture(r: RECT) -> Option<Shot> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w < 200 || h < 200 {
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
        (got == h).then_some(Shot { w: w as usize, h: h as usize, px })
    }
}

/// Язык, который подошёл в прошлый раз: второй раз оба языка не читаем.
static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);
const LANGS: [&str; 2] = ["ru", "en-US"];

fn recognize(lang: &str, g: &Gray) -> Result<Vec<Vec<Word>>> {
    let engine = OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(lang))?)?;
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

impl Shot {
    /// Часть снимка. Прямоугольник — в пикселях снимка.
    fn cut(&self, r: RECT) -> Option<Shot> {
        let fit = |v: i32, max: usize| (v.max(0) as usize).min(max);
        let (x0, x1, y0, y1) = (fit(r.left, self.w), fit(r.right, self.w), fit(r.top, self.h), fit(r.bottom, self.h));
        if x1 < x0 + 200 || y1 < y0 + 200 {
            return None;
        }
        let px = (y0..y1).flat_map(|y| &self.px[(y * self.w + x0) * 4..(y * self.w + x1) * 4]).copied().collect();
        Some(Shot { w: x1 - x0, h: y1 - y0, px })
    }
}

fn work(shot: Shot, pack: &Pack, market: &Market) -> std::result::Result<Vec<Found>, String> {
    // Среду WinRT держим до конца работы программы. Если включать её только для этого потока, Windows после него
    // выгружает распознавание текста, а сохранённые ссылки на него остаются, и следующее чтение роняет программу.
    static WINRT: std::sync::Once = std::sync::Once::new();
    WINRT.call_once(|| {
        if let Err(e) = unsafe { CoIncrementMTAUsage() } {
            log(&format!("WinRT: {e}"));
        }
    });
    let t = Instant::now();
    let have: Vec<usize> = (0..LANGS.len()).filter(|&i| Language::CreateLanguage(&HSTRING::from(LANGS[i])).and_then(|l| OcrEngine::IsLanguageSupported(&l)).unwrap_or(false)).collect();
    if have.is_empty() {
        return Err("В Windows нет распознавания текста для русского и английского. Открой «Параметры» → «Время и язык» → «Язык и регион» и добавь языку игры распознавание текста (OCR).".into());
    }
    let max = OcrEngine::MaxImageDimension().unwrap_or(2600) as usize;
    let g = scan::prepare(&shot.px, shot.w, shot.h, max);
    let shrink = shot.w as f32 / g.w as f32;
    drop(shot);
    let names = Names::new(pack, market);
    let last = LAST.load(Ordering::Relaxed);
    let mut order = have.clone();
    order.sort_by_key(|i| *i != last);
    let mut best: Vec<Found> = vec![];
    let mut why = None;
    for i in order {
        let lines = match recognize(LANGS[i], &g) {
            Ok(l) => l,
            Err(e) => {
                log(&format!("чтение экрана {}: {e}", LANGS[i]));
                why = Some(e.message());
                continue;
            }
        };
        let mut f = scan::page(&names, market, &g, EDGE, &lines, |g| recognize(LANGS[i], g).unwrap_or_default(), |s| log(&s));
        if f.is_empty() {
            log(&format!("чтение экрана {}: на книгу не похоже, строк {}", LANGS[i], lines.len()));
        }
        scan::doubt(&mut f, market);
        log(&format!("чтение экрана {}: снимок {}x{}, строк {}, узнано {}, {:.1} с", LANGS[i], g.w, g.h, lines.len(), f.len(), t.elapsed().as_secs_f32()));
        // незнакомые строки есть на любом языке, поэтому сравниваем по узнанным
        let known = |v: &[Found]| v.iter().filter(|f| f.clear()).count();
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
/// на снимке, `book` — место книги, если курсор был над ней, `nothing` — что сказать в остальных случаях.
#[allow(clippy::too_many_arguments)]
pub fn start(hwnd: HWND, gen: u32, source: Source, at: (f32, f32), book: Option<RECT>, nothing: String, pack: &'static Pack, market: Market) {
    let target = hwnd.0 as isize;
    let started = std::thread::Builder::new().name("ocr".into()).stack_size(1 << 20).spawn(move || {
        let t = Instant::now();
        let shot = match source {
            Source::Ready(s) => s,
            Source::Capture(r) => match capture(r) {
                Some(s) => s,
                None => {
                    post(target, Reply::Scan(gen, Err("Не удалось сделать снимок экрана.".into()), false));
                    return;
                }
            },
        };
        let frame = Frame { w: shot.w, h: shot.h, px: &shot.px };
        let found = Icons::shared().read(&frame);
        let place = found.as_ref().map(|f| under(&frame, &f.0, at.0, at.1));
        if let Some(p) = place {
            log(&format!("окно ритуала видно, курсор: {p:?}"));
        }
        match (found.filter(|_| place == Some(Under::Window)), book.filter(|_| place != Some(Under::Item))) {
            (Some((g, seen)), _) => {
                let known = seen.iter().filter(|s| !s.names.is_empty()).count();
                log(&format!("ритуал: снимок {}x{}, вещей {}, узнано {known}, {:.2} с", shot.w, shot.h, seen.len(), t.elapsed().as_secs_f32()));
                let (w, h) = (g.cell * COLS as f32, g.cell * ROWS as f32);
                drop(shot);
                post(target, Reply::Ritual(gen, seen, RECT { left: g.x as i32, top: g.y as i32, right: (g.x + w) as i32, bottom: (g.y + h) as i32 }));
            }
            (None, Some(b)) => {
                let bar = scan::bar(&shot.px, shot.w, shot.h);
                let part = shot.cut(b);
                drop(shot);
                match part {
                    None => post(target, Reply::Scan(gen, Err("Окно игры слишком маленькое.".into()), bar)),
                    Some(s) if !scan::looks_like_book(&s.px, s.w, s.h) => {
                        log("область книги: пергамент не найден, OCR пропущен");
                        post(target, Reply::Nothing(gen, nothing));
                    }
                    Some(s) => {
                        let r = work(s, pack, &market);
                        // книги нет: в этом месте мог быть тайник или описание вещи
                        let empty = matches!(&r, Ok(f) if f.is_empty());
                        post(target, if empty { Reply::Nothing(gen, nothing) } else { Reply::Scan(gen, r, bar) });
                    }
                }
            }
            (None, None) => post(target, Reply::Nothing(gen, nothing)),
        }
    });
    if let Err(e) = started {
        post(target, Reply::Scan(gen, Err(format!("Не удалось начать чтение экрана: {e}")), false));
    }
}
