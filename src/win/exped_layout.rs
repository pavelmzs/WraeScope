//! Game-relative placement by default, work-area placement on a separate display.
use super::*;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, MonitorFromPoint, HDC, HMONITOR, MONITORINFOEXW};

struct Screen {
    id: String,
    handle: HMONITOR,
    work: Area,
    height: i32,
}

fn screen(handle: HMONITOR) -> Option<Screen> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of_val(&info) as u32;
    unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo) }
        .as_bool()
        .then(|| Screen {
            id: String::from_utf16_lossy(&info.szDevice)
                .trim_end_matches('\0')
                .to_owned(),
            handle,
            work: super::super::area_of(info.monitorInfo.rcWork),
            height: super::super::area_of(info.monitorInfo.rcMonitor).3,
        })
}

fn screens() -> Vec<Screen> {
    unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> windows::core::BOOL {
        if let Some(s) = screen(h) {
            (*(data.0 as *mut Vec<Screen>)).push(s);
        }
        true.into()
    }
    let mut list: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list.sort_by_key(|s| (s.work.0, s.work.1));
    list
}

fn game_monitor(game: HWND) -> HMONITOR {
    unsafe { MonitorFromWindow(game, MONITOR_DEFAULTTONEAREST) }
}

#[derive(Default)]
pub(super) struct Layout {
    game_place: Option<Place>,
    other_place: Option<Place>,
    device: String,
    pub external: bool,
    pub multiple: bool,
    pub area: Area,
    pub dpi: f32,
}

impl Layout {
    fn path() -> std::path::PathBuf {
        config::dir().join("exped_window.txt")
    }

    pub fn load() -> (Self, bool) {
        Self::parse(&std::fs::read_to_string(Self::path()).unwrap_or_default())
    }

    fn parse(text: &str) -> (Self, bool) {
        let mut lines = text.lines();
        let game_place = lines.next().and_then(Place::load);
        let mini = lines.next() == Some("mini");
        let device = lines.next().unwrap_or_default().to_owned();
        let other_place = lines.next().and_then(Place::load);
        (
            Self {
                game_place,
                device,
                other_place,
                ..Self::default()
            },
            mini,
        )
    }

    fn encode(&self, mini: bool) -> String {
        let place = |p: Option<Place>| p.map(|v| v.save()).unwrap_or_else(|| "default\n".into());
        format!(
            "{}{}\n{}\n{}",
            place(self.game_place),
            if mini { "mini" } else { "full" },
            self.device,
            place(self.other_place)
        )
    }

    pub fn save(&self, mini: bool) {
        let _ = std::fs::write(Self::path(), self.encode(mini));
    }

    pub fn refresh(&mut self, game: HWND, display: DisplayCfg) {
        let home = game_monitor(game);
        let list = screens();
        self.multiple = list.len() > 1;
        let other = list.iter().find(|s| s.id == self.device && s.handle != home);
        self.external = other.is_some();
        let target = other
            .or_else(|| list.iter().find(|s| s.handle == home))
            .or_else(|| list.first());
        let mut area = target.map_or((0, 0, 1920, 1080), |s| s.work);
        let mut height = target.map_or(area.3, |s| s.height);
        let (mut dx, mut dy) = (96, 96);
        unsafe {
            let _ = GetDpiForMonitor(target.map_or(home, |s| s.handle), MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let mut r = RECT::default();
            let mut pt = POINT::default();
            if !self.external
                && !game.is_invalid()
                && !IsIconic(game).as_bool()
                && GetClientRect(game, &mut r).is_ok()
                && ClientToScreen(game, &mut pt).as_bool()
                && r.right > 0
                && r.bottom > 0
            {
                let client = (pt.x, pt.y, r.right, r.bottom);
                if stay::overlap(client, area) {
                    let left = pt.x.max(area.0);
                    let top = pt.y.max(area.1);
                    let width = (pt.x + r.right).min(area.0 + area.2) - left;
                    let h = (pt.y + r.bottom).min(area.1 + area.3) - top;
                    if width >= 360 && h >= 240 {
                        area = (left, top, width, h);
                        height = r.bottom;
                    }
                }
            }
        }
        self.area = area;
        self.dpi = settings::effective_dpi(dx, height, display.auto_scale, display.scale)
            .min(96.0 * area.2 as f32 / PANEL_W)
            .min(96.0 * area.3 as f32 / 300.0)
            .max(48.0);
    }

    pub fn position(&self, size: (i32, i32)) -> (i32, i32) {
        let a = self.area;
        let saved = if self.external {
            self.other_place
        } else {
            self.game_place
        };
        let default = Place {
            right: true,
            x: 24,
            y: if self.external { 24 } else { a.3 * 28 / 100 },
        };
        stay::fit(saved.unwrap_or(default).at(a, size.0), size, a)
    }

    pub fn cycle(&mut self, game: HWND) {
        let home = game_monitor(game);
        let mut ids = screens().into_iter().filter(|s| s.handle != home).map(|s| s.id);
        if self.external {
            let _ = ids.find(|id| id == &self.device);
        }
        self.device = ids.next().unwrap_or_default();
    }

    pub fn drop_at(&mut self, game: HWND, cursor: POINT, pos: (i32, i32), width: i32, display: DisplayCfg) {
        let handle = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        let Some(dest) = screen(handle) else { return };
        if handle == game_monitor(game) {
            self.device.clear();
            self.external = false;
            // Recompute the game bounds when returning from another monitor.
            self.refresh(game, display);
            self.game_place = Some(Place::moved(self.area, pos, width));
        } else {
            self.device = dest.id;
            self.other_place = Some(Place::moved(dest.work, pos, width));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_position_and_secondary_screen_round_trip() {
        let (mut l, mini) = Layout::parse("right 30 40\n");
        assert!(!mini);
        l.device = "display2".into();
        l.other_place = Some(Place {
            right: true,
            x: 20,
            y: 850,
        });
        let (mut l, mini) = Layout::parse(&l.encode(true));
        assert!(mini);
        assert_eq!(l.device, "display2");
        l.external = true;
        l.area = (-1920, -100, 1920, 1040);
        assert_eq!(l.position((464, 40)), (-484, 750));
        assert_eq!(l.position((696, 600)), (-716, 340));
        l.external = false;
        l.area = (0, 0, 1920, 1080);
        assert_eq!(l.position((464, 40)), (1426, 40));
    }
}
