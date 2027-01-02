//! Short shared input state. No file or screen reads in WM_INPUT.
use super::*;
use crate::exped::click::{Pair, Session, Stamp};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Default)]
pub struct Gate {
    pub enabled: bool,
    pub prices: Option<(Stamp, Vec<crate::scan::Found>, Option<usize>)>,
    generation: u64,
    action: u64,
    pub session: Option<Session>,
    down: Option<(Instant, [i32; 2])>,
}
impl Gate {
    pub fn disable(&mut self) {
        self.enabled = false;
        self.revoke();
    }
    pub fn arm_generation(&self) -> Option<u64> {
        (self.enabled && self.session.is_none()).then_some(self.generation)
    }
    pub fn stamp(&self) -> Stamp {
        Stamp {
            generation: self.generation,
            action: self.action,
        }
    }
    pub fn invalidate(&mut self) {
        self.prices = None;
        self.action = self.action.wrapping_add(1);
        self.down = None;
    }
    pub fn revoke(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.session = None;
        self.invalidate();
    }
    pub fn active(&self, stamp: Stamp) -> bool {
        self.session.is_some() && self.stamp() == stamp
    }
}

pub fn geometry(game: HWND) -> Option<([i32; 4], u32, u32)> {
    unsafe {
        if game.is_invalid()
            || GetForegroundWindow() != game
            || IsIconic(game).as_bool()
            || !IsWindowVisible(game).as_bool()
        {
            return None;
        }
        let mut r = RECT::default();
        let mut pt = POINT::default();
        let mut pid = 0;
        GetClientRect(game, &mut r).ok()?;
        if !ClientToScreen(game, &mut pt).as_bool() {
            return None;
        }
        GetWindowThreadProcessId(game, Some(&mut pid));
        Some((
            [pt.x, pt.y, pt.x + r.right, pt.y + r.bottom],
            GetDpiForWindow(game),
            pid,
        ))
    }
}

pub fn window_ok(s: &Session) -> bool {
    geometry(HWND(s.hwnd as *mut _)) == Some((s.rect, s.dpi, s.pid))
}

pub fn unobscured(game: HWND, point: [i32; 2]) -> bool {
    unsafe {
        GetAncestor(
            WindowFromPoint(POINT {
                x: point[0],
                y: point[1],
            }),
            GA_ROOT,
        ) == game
    }
}

pub fn escape_pressed() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8001 != 0 }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Skip {
    Overlay,
    Crop,
    NoBook,
    NoPlaque,
}

/// Only a book and a matching plaque on the same frame may start local OCR.
pub fn price_book(
    shot: &ocr::Shot,
    pair: Pair,
    game: RECT,
    overlays: &[ExcludeRect],
) -> Result<(ocr::Shot, crate::scan::BookLayout), Skip> {
    let cap = ocr::book_capture(game);
    if overlays
        .iter()
        .any(|r| r.x0 < cap.right && r.x1 > cap.left && r.y0 < cap.bottom && r.y1 > cap.top)
    {
        return Err(Skip::Overlay);
    }
    let local = RECT {
        left: cap.left - game.left,
        top: cap.top - game.top,
        right: cap.right - game.left,
        bottom: cap.bottom - game.top,
    };
    let (part, x0) = shot.cut_at(local).ok_or(Skip::Crop)?;
    if !crate::scan::looks_like_book(&part.px, part.w, part.h) {
        return Err(Skip::NoBook);
    }
    let f = Frame {
        w: shot.w,
        h: shot.h,
        bgra: &shot.px,
    };
    let mut ex: Vec<_> = overlays
        .iter()
        .map(|r| ExcludeRect {
            x0: r.x0 - game.left,
            x1: r.x1 - game.left,
            y0: r.y0 - game.top,
            y1: r.y1 - game.top,
        })
        .collect();
    ex.push(ExcludeRect {
        x0: local.left,
        x1: local.right,
        y0: local.top,
        y1: local.bottom,
    });
    let plaques =
        crate::exped_vision::find_plaques_geom_fallback_at(&f, &ex, pair.up.1[1] as usize);
    if !pair.hits_plaque(&plaques, shot.h)
        && !pair.hits_plaque(&crate::exped_vision::find_plaques_geom(&f, &ex), shot.h)
    {
        return Err(Skip::NoPlaque);
    }
    let layout = crate::scan::segment_book(&part.px, part.w, part.h, shot.h, x0);
    // As in Alt+E, the classic reader can still recover an unsegmented book.
    Ok((part, layout))
}

impl ExpedWorker {
    pub fn mouse(&self, game: HWND, flags: u32, allowed: bool) {
        let bits = flags
            & (RI_MOUSE_LEFT_BUTTON_DOWN
                | RI_MOUSE_LEFT_BUTTON_UP
                | RI_MOUSE_RIGHT_BUTTON_DOWN
                | RI_MOUSE_WHEEL
                | RI_MOUSE_HWHEEL
                | RI_MOUSE_MIDDLE_BUTTON_DOWN);
        if bits == 0 {
            return;
        }
        let Ok(mut g) = self.gate.lock() else { return };
        let Some(s) = g.session.as_ref() else { return };
        if !allowed || s.hwnd != game.0 as isize || !window_ok(s) {
            g.invalidate();
            drop(g);
            self.send(ExpedCmd::Cancel);
            return;
        }
        let [l, t, r, b] = s.rect;
        let mut p = POINT::default();
        let age = unsafe {
            windows::Win32::System::SystemInformation::GetTickCount()
                .wrapping_sub(GetMessageTime() as u32)
        };
        let at = Instant::now().checked_sub(Duration::from_millis(age as u64));
        if !matches!(bits, RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_LEFT_BUTTON_UP)
            || age > 80
            || escape_pressed()
            || at.is_none()
            || unsafe { GetCursorPos(&mut p) }.is_err()
            || !(l..r).contains(&p.x)
            || !(t..b).contains(&p.y)
            || !unobscured(game, [p.x, p.y])
        {
            drop(g);
            self.send(ExpedCmd::Cancel);
            return;
        }
        let edge = (at.unwrap(), [p.x - l, p.y - t]);
        // Ignore the HUD and clicks within the book itself (reward selection).
        let book = ocr::book_hit(RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        });
        if p.y - t >= (b - t) * 86 / 100
            || ((book.left..book.right).contains(&p.x) && (book.top..book.bottom).contains(&p.y))
        {
            g.invalidate();
            return;
        }
        if bits == RI_MOUSE_LEFT_BUTTON_DOWN && g.down.is_none() {
            g.invalidate();
            g.down = Some(edge);
            return;
        }
        if bits == RI_MOUSE_LEFT_BUTTON_UP {
            if let Some(down) = g.down.take() {
                let drag = unsafe { [GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)] };
                if down.0 <= edge.0
                    && (0..2).all(|i| drag[i] > 0 && down.1[i].abs_diff(edge.1[i]) < drag[i] as u32)
                {
                    let pair = Pair {
                        stamp: g.stamp(),
                        down,
                        up: edge,
                    };
                    drop(g);
                    self.send(ExpedCmd::Pair(pair));
                    return;
                }
            }
        }
        drop(g);
        self.send(ExpedCmd::Cancel);
    }
}

// Independent cursor for click permission. A partial line, file replacement,
// unreadable tail, log opening or even a same-zone portal requires a new grant.
pub struct Journal {
    path: PathBuf,
    created: SystemTime,
    offset: u64,
}
impl Journal {
    pub fn start(game: HWND, state: &ExpedState, generation: u64) -> Option<(Session, Self)> {
        let _ = escape_pressed();
        let (pid, path) = client_txt_for_hwnd(game)?;
        let mut f = open_shared(&path)?;
        let meta = f.metadata().ok()?;
        let len = meta.len();
        f.seek(SeekFrom::End(-1)).ok()?;
        let mut last = [0];
        f.read_exact(&mut last).ok()?;
        if last[0] != b'\n' {
            return None;
        }
        let crate::exped_log::ZoneEvent::Entered(zone) =
            scan_backward_for_event(len, pid, |offset, n| {
                f.seek(SeekFrom::Start(offset)).ok()?;
                let mut buf = vec![0; n];
                f.read_exact(&mut buf).ok()?;
                Some(buf)
            })?
        else {
            return None;
        };
        let (rect, dpi, current) = geometry(game)?;
        let s = Session {
            zone,
            pid,
            hwnd: game.0 as isize,
            rect,
            dpi,
            generation,
        };
        if pid != current || !s.allowed(true, state, Some(&s)) {
            return None;
        }
        Some((
            s,
            Self {
                path,
                created: meta.created().ok()?,
                offset: len,
            },
        ))
    }
    pub fn valid(&mut self, s: &Session, state: &ExpedState) -> Option<()> {
        if !window_ok(s) || !s.allowed(true, state, Some(s)) {
            return None;
        }
        self.check_tail(s.pid)
    }
    fn check_tail(&mut self, pid: u32) -> Option<()> {
        let mut f = open_shared(&self.path)?;
        let meta = f.metadata().ok()?;
        let n = meta.len().checked_sub(self.offset)?;
        if meta.created().ok()? != self.created || n > 256 * 1024 {
            return None;
        }
        if n == 0 {
            return Some(());
        }
        let mut data = vec![0; n as usize];
        f.seek(SeekFrom::Start(self.offset)).ok()?;
        f.read_exact(&mut data).ok()?;
        if data.last() != Some(&b'\n')
            || String::from_utf8_lossy(&data).lines().any(|line| {
                line.contains("***** LOG FILE OPENING *****")
                    || crate::exped_log::parse_line(line, pid).is_some()
            })
        {
            return None;
        }
        self.offset = meta.len();
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_and_zone_changes_keep_opt_in_but_cancel_old_clicks() {
        let mut g = Gate::default();
        assert!(g.arm_generation().is_none());
        g.enabled = true;
        let first = g.arm_generation().unwrap();
        g.invalidate();
        assert_eq!(g.arm_generation(), Some(first));
        g.revoke();
        assert_ne!(g.arm_generation().unwrap(), first);
        g.disable();
        assert!(g.arm_generation().is_none());
    }
    fn fixture() -> (ocr::Shot, Pair, RECT) {
        let game = RECT {
            left: 0,
            top: 0,
            right: 2000,
            bottom: 1124,
        };
        let mut shot = ocr::Shot {
            w: 2000,
            h: 1124,
            px: Arc::new(vec![0; 2000 * 1124 * 4]),
        };
        let paste = |shot: &mut ocr::Shot, file: &str, x: usize, y: usize| {
            let bytes =
                std::fs::read(format!("{}/src/shots/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
            let img = crate::png::decode(&bytes).unwrap();
            let px = Arc::make_mut(&mut shot.px);
            for (i, c) in img.px.chunks_exact(4).enumerate() {
                let j = ((y + i / img.w) * shot.w + x + i % img.w) * 4;
                px[j..j + 4].copy_from_slice(&[c[2], c[1], c[0], c[3]]);
            }
        };
        let edge = (Instant::now(), [1292, 354]);
        let pair = Pair {
            stamp: Gate::default().stamp(),
            down: edge,
            up: edge,
        };
        paste(&mut shot, "exped/plaque_ss5r.png", 1145, 300);
        assert_eq!(price_book(&shot, pair, game, &[]).err(), Some(Skip::NoBook));
        paste(&mut shot, "book_one_row.png", 50, 89);
        (shot, pair, game)
    }

    #[test]
    #[ignore = "local full-screen book PNG, prices.cache and Russian OCR"]
    fn replay_price_click() {
        let mut img =
            crate::png::decode(&std::fs::read(std::env::var_os("WRAE_BOOK_PNG").unwrap()).unwrap())
                .unwrap();
        for p in img.px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let shot = ocr::Shot {
            w: img.w,
            h: img.h,
            px: Arc::new(img.px),
        };
        let game = RECT {
            left: 0,
            top: 0,
            right: shot.w as i32,
            bottom: shot.h as i32,
        };
        let edge = (Instant::now(), [1560, 875]);
        let pair = Pair {
            stamp: Gate::default().stamp(),
            down: edge,
            up: edge,
        };
        let (part, layout) = price_book(&shot, pair, game, &[]).unwrap();
        let market =
            crate::league::load(&std::fs::read(std::env::var_os("WRAE_PRICES").unwrap()).unwrap())
                .1;
        let mut reader =
            ocr::BookReader::prepare(&crate::pack::Pack::load(), market.clone()).unwrap();
        let rows = reader
            .rewards(
                part,
                &layout,
                (ocr::book(game).left - ocr::book_capture(game).left) as f32,
            )
            .unwrap();
        let dir = PathBuf::from(std::env::var_os("WRAE_PRICES").unwrap());
        let load = |name: &str| {
            crate::uniq::Quotes::load(
                &std::fs::read_to_string(dir.with_file_name(name)).unwrap_or_default(),
            )
        };
        let mut quotes = load("uniques_v2.cache");
        let now = crate::win::net::now();
        quotes.merge(load("uniques.cache"), now);
        let prices = crate::scan::price(&market, &rows, |n| {
            quotes.get(&market.league, n, now).cloned()
        });
        for p in &prices {
            eprintln!("{} {:?}", p.found.en, p.total());
        }
        let labels = crate::tags::book(&prices, &market, None, (65., 115., 660.));
        eprintln!("rows {} labels {}", rows.len(), labels.len());
        assert!(!labels.is_empty());
    }

    #[test]
    #[ignore = "requires Windows Russian OCR"]
    fn price_label_from_windows_ocr() {
        let (shot, pair, game) = fixture();
        let pack = crate::pack::Pack::load();
        let market = crate::price::Market::from_site(
            br#"{"league":"L","latest_epoch":5,"items":[
            {"name":"Divine Orb","price_ex":300,"total_vol_ex":9000000},
            {"name":"Chaos Orb","price_ex":12,"total_vol_ex":900000},
            {"name":"Farrul's Rune of the Chase","price_ex":42,"total_vol_ex":90000}
        ]}"#,
        )
        .unwrap();
        let mut reader = ocr::BookReader::prepare(&pack, market.clone()).unwrap();
        let dx = (ocr::book(game).left - ocr::book_capture(game).left) as f32;
        for _ in 0..2 {
            let start = Instant::now();
            let (part, layout) = price_book(&shot, pair, game, &[]).unwrap();
            let rows = reader
                .rewards(part, &layout, dx)
                .expect("no clear OCR result");
            let prices = crate::scan::price(&market, &rows, |_| None);
            assert_eq!(prices[0].total(), Some(42.0));
            assert_eq!(
                crate::tags::book(&prices, &market, None, (50., 89., 493.)).len(),
                1
            );
            eprintln!("fixture to label {:?}", start.elapsed());
        }
    }

    #[test]
    fn prices_require_book_and_clicked_plaque_in_one_frame() {
        let (shot, pair, game) = fixture();
        let edge = pair.up;
        assert!(price_book(&shot, pair, game, &[]).is_ok());
        let miss = (edge.0, [900, 354]);
        assert!(price_book(
            &shot,
            Pair {
                down: miss,
                up: miss,
                ..pair
            },
            game,
            &[]
        )
        .is_err());
        assert!(price_book(
            &shot,
            pair,
            game,
            &[ExcludeRect {
                x0: 100,
                y0: 100,
                x1: 200,
                y1: 200
            }]
        )
        .is_err());
    }
    #[test]
    fn journal_rejects_partial_rotation_and_portal() {
        let path =
            std::env::temp_dir().join(format!("wrae-click-{}-journal.txt", std::process::id()));
        std::fs::write(&path, b"initial\n").unwrap();
        let mut j = Journal {
            path: path.clone(),
            created: std::fs::metadata(&path).unwrap().created().unwrap(),
            offset: 8,
        };
        assert!(j.check_tail(23).is_some());
        std::fs::write(&path, b"initial\npartial").unwrap();
        assert!(j.check_tail(23).is_none());
        std::fs::write(&path, b"initial\nnormal\n").unwrap();
        assert!(j.check_tail(23).is_some());
        std::fs::write(&path,b"initial\nnormal\n2026/12/30 21:03:45 16555296 2caa061b [DEBUG Client 23] Generating level 80 area \"ExpeditionLogBook_Tundra\" with seed 1\n").unwrap();
        assert!(j.check_tail(23).is_none());
        std::fs::write(&path, b"").unwrap();
        assert!(j.check_tail(23).is_none());
        std::fs::remove_file(path).unwrap();
        assert!(j.check_tail(23).is_none());
    }

    #[test]
    fn full_queue_revokes_in_flight_work() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let w = ExpedWorker {
            db: Arc::new(load_bytes(None).0),
            gate: Default::default(),
            view_slot: Default::default(),
            latest_display: Default::default(),
            latest_overlays: Default::default(),
            stop: Default::default(),
            tx,
            join: None,
        };
        let stamp = w.gate.lock().unwrap().stamp();
        w.send(ExpedCmd::SetDebug(false));
        w.send(ExpedCmd::SetDebug(false));
        assert_ne!(w.gate.lock().unwrap().stamp().generation, stamp.generation);
    }
}
