//! Допуск и одноразовое задание ЛКМ. Время задаёт вызывающая сторона.
use super::{ExpedMode, ExpedState, ZoneKey};
use std::time::{Duration, Instant};

pub const DELAY: Duration = Duration::from_millis(250);
const MAX_AGE: Duration = Duration::from_millis(350);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub zone: ZoneKey,
    pub pid: u32,
    pub hwnd: isize,
    pub rect: [i32; 4],
    pub dpi: u32,
    pub generation: u64,
}

impl Session {
    /// self — разрешение после явного открытия, live — свежая проверка журнала и окна.
    pub fn allowed(&self, enabled: bool, state: &ExpedState, live: Option<&Self>) -> bool {
        let [l, t, r, b] = self.rect;
        enabled
            && live == Some(self)
            && self.pid != 0
            && self.hwnd != 0
            && self.dpi != 0
            && r > l
            && b > t
            && self.zone.is_logbook()
            && self
                .zone
                .area_id
                .strip_prefix("ExpeditionLogBook_")
                .is_some_and(|id| !id.is_empty())
            && state.mode == ExpedMode::Armed
            && state.current_zone() == Some(&self.zone)
            && state.active.as_ref().is_some_and(|s| s.key == self.zone)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub generation: u64,
    pub action: u64,
}

#[derive(Clone, Copy)]
pub struct Pair {
    pub stamp: Stamp,
    pub down: (Instant, [i32; 2]),
    pub up: (Instant, [i32; 2]),
}

impl Pair {
    pub fn deadline(&self) -> Instant {
        self.up.0 + DELAY
    }

    pub fn fresh(&self, now: Instant) -> bool {
        now >= self.deadline() && now.duration_since(self.up.0) <= MAX_AGE
    }

    pub fn hits_plaque(&self, plaques: &[crate::exped_vision::PlaqueGeom], h: usize) -> bool {
        let hit = |p: &crate::exped_vision::PlaqueGeom, [x, y]: [i32; 2]| {
            // Same stone region as the manual scan, directly below the rune strip.
            let cx = (p.left + p.right) as f32 / 2.;
            if y > p.bottom as i32
                && y as f32 <= p.bottom as f32 + 0.15 * h as f32
                && (x as f32 - cx).abs() < 0.075 * h as f32
            {
                return true;
            }
            let pad = (h as f32 * 0.008).round() as i32;
            let button = (h as f32 * 0.067).round() as i32;
            x >= p.left as i32 - pad
                && x <= p.right as i32 + button
                && y >= p.top as i32 - pad
                && y <= p.bottom as i32 + pad
        };
        let mut hits = plaques
            .iter()
            .filter(|p| hit(p, self.down.1) || hit(p, self.up.1));
        hits.next()
            .is_some_and(|p| hit(p, self.down.1) && hit(p, self.up.1))
            && hits.next().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exped_log::ZoneEvent;

    #[test]
    fn session_requires_live_logbook_and_explicit_permission() {
        let mut st = ExpedState::new();
        let mut s = Session {
            zone: ZoneKey {
                area_id: "ExpeditionLogBook_Tundra".into(),
                seed: 1,
            },
            pid: 23,
            hwnd: 2,
            rect: [-1920, 0, 0, 1080],
            dpi: 96,
            generation: 1,
        };
        st.on_zone_event(ZoneEvent::Entered(s.zone.clone()), 1);
        assert!(!s.allowed(true, &st, Some(&s)));
        st.toggle(2);
        assert!(!s.allowed(false, &st, Some(&s)));
        assert!(!s.allowed(true, &st, None));
        assert!(s.allowed(true, &st, Some(&s)));
        for other in [
            Session {
                pid: 24,
                ..s.clone()
            },
            Session {
                generation: 2,
                ..s.clone()
            },
            Session {
                dpi: 144,
                ..s.clone()
            },
            Session {
                rect: [0, 0, 1920, 1080],
                ..s.clone()
            },
        ] {
            assert!(!s.allowed(true, &st, Some(&other)));
        }
        let old = s.clone();
        s.zone.seed += 1;
        st.on_zone_event(ZoneEvent::Entered(s.zone.clone()), 3);
        assert!(!old.allowed(true, &st, Some(&old)));
        for area in ["MapWharf", "ExpeditionLogBookFake", "ExpeditionLogBook_"] {
            let mut map = ExpedState::new();
            s.zone.area_id = area.into();
            map.on_zone_event(ZoneEvent::Entered(s.zone.clone()), 4);
            map.toggle(5);
            assert!(!s.allowed(true, &map, Some(&s)));
        }
    }

    #[test]
    fn only_a_unique_plaque_at_both_edges_and_one_deadline() {
        use crate::exped_vision::PlaqueGeom;
        let at = Instant::now();
        let mut pair = Pair {
            stamp: Stamp {
                generation: 1,
                action: 2,
            },
            down: (at, [600, 350]),
            up: (at, [601, 350]),
        };
        let p = PlaqueGeom {
            left: 500,
            right: 700,
            top: 330,
            bottom: 380,
            slot_count: 3,
        };
        assert!(pair.hits_plaque(std::slice::from_ref(&p), 1080));
        assert!(!pair.hits_plaque(&[p.clone(), p.clone()], 1080));
        let stone = (at, [600, 500]);
        let below = Pair {
            down: stone,
            up: stone,
            ..pair
        };
        assert!(below.hits_plaque(std::slice::from_ref(&p), 1080));
        assert!(!below.hits_plaque(&[p.clone(), p.clone()], 1080));
        pair.up.1 = [800, 400];
        assert!(!pair.hits_plaque(&[p], 1080));
        for (ms, want) in [(249, false), (250, true), (350, true), (351, false)] {
            assert_eq!(pair.fresh(at + Duration::from_millis(ms)), want);
        }
    }
}
