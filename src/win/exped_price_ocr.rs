//! Separate Alt+E book reader for clicks. No panel, network, OCR text logs or writes to LAST.
use super::*;
/// Owned by the expedition worker. No network, diagnostic images or OCR text logs.
pub(crate) struct BookReader {
    names: Names,
    market: Market,
    engines: [Option<OcrEngine>; 2],
    order: Vec<usize>,
    max_dim: usize,
}

impl BookReader {
    pub fn prepare(pack: &Pack, market: Market) -> Option<Self> {
        let (mut order, max_dim) = init_winrt().ok()?;
        let last = LAST.load(Ordering::Relaxed);
        order.sort_by_key(|&i| i != last);
        let mut engines = [None, None];
        let _ = ensure_engine(&mut engines, order[0]);
        Some(Self {
            names: Names::new(pack, &market),
            market,
            engines,
            order,
            max_dim,
        })
    }

    pub fn update_market(&mut self, pack: &Pack, market: Market) {
        self.names = Names::new(pack, &market);
        self.market = market;
    }

    pub fn rewards(&mut self, part: Shot, layout: &BookLayout, dx: f32) -> Option<Vec<Found>> {
        let max_dim = self.max_dim;
        let market = &self.market;
        let names = &self.names;
        let engines = &mut self.engines;
        let order = self.order.clone();
        let last = order[0];
        let has_ru = order.contains(&0);
        let known = |v: &[Found]| v.iter().filter(|f| f.clear()).count();
        // 1. Новый конвейер: собираем чистый лист ровно 1 раз вне цикла по языкам.
        let mut best: Vec<Found> = vec![];
        let mut best_unknown = 0usize;

        if let Some(sheet) = scan::compose_sheet(&part.px, part.w, part.h, layout, max_dim) {
            for &i in &order {
                let lines =
                    match ensure_engine(engines, i).and_then(|eng| recognize(eng, &sheet.gray)) {
                        Ok(l) => l,
                        Err(_) => continue,
                    };
                let mut pass = scan::read_sheet_pass(
                    names,
                    market,
                    &sheet,
                    &lines,
                    dx,
                    max_dim,
                    |en, crop| {
                        let tl = engines[i]
                            .as_ref()
                            .and_then(|eng| recognize(eng, crop).ok())
                            .unwrap_or_default();
                        if let Some(n) = scan::extract_tail_count(en, &tl) {
                            return Some(n);
                        }
                        // Если en-US не прочитал изолированное `(1)` — одна попытка через ленивый движок `ru` (не меняя LAST).
                        if i == 1 && has_ru {
                            if let Ok(ru_eng) = ensure_engine(engines, 0) {
                                if let Ok(tl_ru) = recognize(ru_eng, crop) {
                                    return scan::extract_tail_count(en, &tl_ru);
                                }
                            }
                        }
                        None
                    },
                );
                scan::doubt(&mut pass.found, market);
                let k = known(&pass.found);
                let active = pass.total_strips.saturating_sub(pass.unknown_strips);
                if (k, pass.found.len()) > (known(&best), best.len()) {
                    best = pass.found;
                    best_unknown = pass.unknown_strips;
                    if k > 0 {
                        self.order.sort_by_key(|&j| j != i);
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
                return (!best.is_empty()).then_some(best);
            }
        }

        // 2. Резервный классический fallback: вырезаем точный sub-rect `ocr::book` (с безопасным клампом),
        // чтобы EDGE = 0.96..1.01 совпал с правым краем карточек.
        let rect = book(RECT {
            bottom: layout.game_h as i32,
            ..Default::default()
        });
        let x0 = dx as usize;
        let sub = part.cut_sub(
            x0,
            x0 + (rect.right - rect.left) as usize,
            0,
            (rect.bottom - rect.top) as usize,
        )?;
        drop(part);
        let g = scan::prepare(&sub.px, sub.w, sub.h, max_dim);
        let shrink = sub.w as f32 / g.w as f32;
        drop(sub);

        for &i in &order {
            let lines = match ensure_engine(engines, i).and_then(|eng| recognize(eng, &g)) {
                Ok(l) => l,
                Err(_) => continue,
            };
            let mut f = scan::page(
                names,
                market,
                &g,
                EDGE,
                &lines,
                |crop| {
                    engines[i]
                        .as_ref()
                        .and_then(|eng| recognize(eng, crop).ok())
                        .unwrap_or_default()
                },
                |_| {},
            );

            scan::doubt(&mut f, market);
            if (known(&f), f.len()) > (known(&best), best.len()) {
                best = f;
                self.order.sort_by_key(|&j| j != i);
            }
            if i == last && known(&best) > 0 {
                break;
            }
        }
        best.iter_mut().for_each(|f| f.stretch(shrink));
        (!best.is_empty()).then_some(best)
    }
}
