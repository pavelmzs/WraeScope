//! One map per expedition session. Only the active bindings are searchable.
//! The WraeMap 2.1.1 store is append-only: a pin can outlive a row or be
//! shared by several rows. Neither a cluster ID nor a pin ID is a UI ID.
use super::{Collection, Frame, LocateRes};
use std::{cell::RefCell, collections::BTreeMap, time::Instant};
use wraemap::{
    Contours, IngestResult, MergeEvent, Point, TerrainExtractor, UpsertResult, ViewMode,
    WraeMapSession,
};

// Minimize the worst repeated-plaque error on the 1440p route below.
const PX_PER_MAP_UNIT_1440: f32 = 12.56;
const MATCH_RADIUS: f32 = 12.;
// Only suggest a preferred row in a multi-pin choice with a clear lead.
const MIN_GAP: f32 = 6.;

fn relic_world(player: Point, f: &Frame, target: Option<(usize, usize)>) -> Point {
    // Use the same top-center as ScanDiag.target, not the cursor or map center.
    let Some((x, y)) = target else { return player };
    let px_per_unit = PX_PER_MAP_UNIT_1440 * (f.h as f32 / 1440.);
    (
        player.0 + (x as f32 - f.w as f32 * 0.5) / px_per_unit,
        player.1 + (y as f32 - f.h as f32 * 0.5) / px_per_unit,
    )
}

thread_local! {
    // Reuse one conversion buffer on the worker, never one per LRU entry.
    static RGB: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn rgb8(f: &Frame, out: &mut Vec<u8>) -> Result<(), &'static str> {
    let n = f.w.checked_mul(f.h).ok_or("frame overflow")?;
    if n == 0 || n.checked_mul(4) != Some(f.bgra.len()) {
        return Err("invalid BGRA length");
    }
    out.clear();
    out.reserve(n * 3);
    for &[b, g, r, _] in f.bgra.as_chunks::<4>().0 {
        out.extend_from_slice(&[r, g, b]);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PinEntry {
    cluster_id: u32,
    pin_id: usize,
    world_xy: Point,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Pins(BTreeMap<u32, PinEntry>);

impl Pins {
    // Reverse lookup is deliberately one-to-many, including after a merge.
    fn records_for(&self, cluster: u32, pin: usize) -> impl Iterator<Item = u32> + '_ {
        self.0
            .iter()
            .filter_map(move |(&id, p)| (p.cluster_id == cluster && p.pin_id == pin).then_some(id))
    }

    fn merge(&mut self, event: &MergeEvent) {
        self.0.retain(|_, p| {
            if p.cluster_id == event.source_id {
                let Some(&id) = event.pin_ids.get(p.pin_id) else {
                    log("wraemap missing pin remap");
                    return false;
                };
                p.cluster_id = event.target_id;
                p.pin_id = id;
                p.world_xy = event.transform.apply(p.world_xy);
            }
            true
        });
    }

    fn update(&mut self, event: &IngestResult) {
        for m in &event.merged {
            self.merge(m);
        }
        if let Some(id) = event.evicted {
            self.0.retain(|_, p| p.cluster_id != id);
        }
    }
}

#[derive(Debug, PartialEq)]
enum Decision {
    Match(u32),
    Ambiguous(Vec<u32>),
    New,
    Unavailable,
}

#[derive(Debug)]
struct Scan {
    fix: Option<(u32, Point)>,
    decision: Decision,
    hint: Option<u32>,
}

#[derive(Debug, Default)]
pub(super) struct WraeMapBackend {
    session: WraeMapSession,
    pub(super) pins: Pins,
    scan: Option<Scan>,
}

fn log(_line: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win::log_wraemap(_line);
}

impl WraeMapBackend {
    fn match_world(&self, cluster: u32, (x, y): Point) -> (Decision, [Option<f32>; 2]) {
        let mut near: Vec<_> = self
            .pins
            .0
            .iter()
            .filter(|(_, p)| p.cluster_id == cluster)
            .map(|(&id, p)| (id, (p.world_xy.0 - x).hypot(p.world_xy.1 - y)))
            .collect();
        near.sort_by(|a, b| a.1.total_cmp(&b.1));
        let distances = [near.first().map(|p| p.1), near.get(1).map(|p| p.1)];
        near.retain(|p| p.1 <= MATCH_RADIUS);
        let decision = match near.as_slice() {
            [] => Decision::New,
            [(id, _)] => Decision::Match(*id),
            _ => Decision::Ambiguous(near.into_iter().map(|p| p.0).collect()),
        };
        (decision, distances)
    }

    fn ingest(&mut self, f: &Frame) -> Result<IngestResult, &'static str> {
        let terrain = RGB.with_borrow_mut(|buf| {
            rgb8(f, buf)?;
            Contours.extract(
                wraemap::Frame {
                    width: f.w,
                    height: f.h,
                    rgb: buf,
                },
                None,
            )
        })?;
        self.session.ingest(&terrain)
    }

    pub(super) fn commit(&mut self, id: u32) {
        let Some(scan) = self.scan.take() else { return };
        let Some((cluster_id, world_xy)) = scan.fix else {
            return;
        };
        let pin_id = match self.session.upsert_pin(cluster_id, world_xy) {
            Ok(UpsertResult::Inserted { id } | UpsertResult::MatchedExisting { id, .. }) => id,
            Err(e) => {
                self.delete(id);
                log(&format!("wraemap upsert #{id} error={e}"));
                return;
            }
        };
        self.pins.0.insert(
            id,
            PinEntry {
                cluster_id,
                pin_id,
                world_xy,
            },
        );
        if self.pins.records_for(cluster_id, pin_id).nth(1).is_some() {
            log(&format!(
                "wraemap shared pin cluster_id={cluster_id} pin_id={pin_id} record=#{id}"
            ));
        }
    }

    pub(super) fn delete(&mut self, id: u32) {
        self.cancel();
        self.pins.0.remove(&id);
    }

    pub(super) fn cancel(&mut self) {
        self.scan = None;
    }

    pub(super) fn reset(&mut self) {
        // Geometry stays in this zone for Undo. Dropping Collection frees it.
        self.pins.0.clear();
        self.scan = None;
    }
}

impl Collection {
    fn apply_event(&mut self, event: &IngestResult) {
        self.map.pins.update(event);
        // Geometry is never rolled back. Move historical pins into the
        // current coordinate system before the source IDs become stale.
        if !event.merged.is_empty() || event.evicted.is_some() {
            for (_, _, snapshot) in &mut self.history {
                snapshot.pins.update(event);
            }
        }
    }

    pub(super) fn map_scan(&mut self, f: &Frame, target: Option<(usize, usize)>) -> bool {
        let start = Instant::now();
        let result = self.map.ingest(f);
        self.finish_scan(result, f, target, start)
    }

    fn finish_scan(
        &mut self,
        result: Result<IngestResult, &'static str>,
        f: &Frame,
        target: Option<(usize, usize)>,
        start: Instant,
    ) -> bool {
        let event = match result {
            Ok(event) => event,
            Err(e) => {
                self.map.scan = Some(Scan {
                    fix: None,
                    decision: Decision::Unavailable,
                    hint: None,
                });
                log(&format!(
                    "wraemap status=error error={e} decision=manual elapsed_ms={}",
                    start.elapsed().as_millis()
                ));
                return false;
            }
        };
        self.apply_event(&event);
        let player = event.pose.player_world;
        let relic = relic_world(player, f, target);
        let (decision, [d1, d2]) = self.map.match_world(event.cluster_id, relic);
        let hint = match (&decision, d1, d2) {
            (Decision::Ambiguous(ids), Some(a), Some(b)) if b - a >= MIN_GAP => {
                ids.first().copied()
            }
            _ => None,
        };
        let status = event.location.as_ref().map_or("Seed", |l| match l.status {
            wraemap::TrackStatus::Locked => "Locked",
            wraemap::TrackStatus::Uncertain => "Uncertain",
            wraemap::TrackStatus::Lost => "Lost",
        });
        log(&format!("wraemap mode={:?} cluster_id={} created={} merged={} evicted={:?} status={status} world_xy={player:.1?} player_xy={player:.1?} target_xy={target:?} relic_xy={relic:.2?} d1={d1:.1?} d2={d2:.1?} decision={decision:?} elapsed_ms={}",
            event.pose.mode, event.cluster_id, event.created, event.merged.len(), event.evicted, start.elapsed().as_millis()));
        self.map.scan = Some(Scan {
            fix: Some((event.cluster_id, relic)),
            decision,
            hint,
        });
        event.pose.mode == ViewMode::TabMap
    }

    pub(super) fn map_location(&self) -> Option<LocateRes> {
        let scan = self.map.scan.as_ref()?;
        let (idx, ambiguous, best_guess_id) = match &scan.decision {
            Decision::Match(id) => {
                let i = self.records.iter().position(|r| r.id == *id);
                (i, i.is_none(), None)
            }
            Decision::New => (None, false, None),
            Decision::Ambiguous(_) => (None, true, scan.hint),
            Decision::Unavailable => (None, true, None),
        };
        Some(LocateRes {
            idx,
            ambiguous,
            best_guess_id,
            tier: "WM",
            shift: None,
            pose: None,
            merge: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Action, Anchor, Candidate, ExpedState, Session, SlotKind, SlotRune, StoneEntry, ZoneKey,
    };
    use super::*;
    use wraemap::{Terrain, Transform};

    const FRAME: Frame<'static> = Frame {
        w: 2560,
        h: 1440,
        bgra: &[],
    };

    fn terrain(vertical: bool) -> Terrain {
        let walls = (0..128 * 128)
            .map(|i| {
                let axis = if vertical { i % 128 } else { i / 128 };
                if axis == 64 {
                    255
                } else {
                    0
                }
            })
            .collect();
        Terrain::new(
            ViewMode::TabMap,
            (128, 128),
            (-64., -64.),
            walls,
            vec![255; 128 * 128],
        )
        .unwrap()
    }

    fn state() -> ExpedState {
        let mut st = ExpedState::new();
        st.active = Some(Session::new(
            ZoneKey {
                area_id: "ExpeditionLogBook".into(),
                seed: 1,
            },
            0,
        ));
        st
    }

    fn candidate() -> Candidate {
        Candidate {
            pos: Anchor::default(),
            stone: StoneEntry::new(
                vec![SlotRune {
                    kind: SlotKind::Known(123),
                    has_crown: true,
                }],
                false,
                false,
            ),
        }
    }

    fn observe(s: &mut Session, cluster: u32, xy: Point, action: Action) -> Option<u32> {
        let m = &mut s.collection.map;
        m.scan = Some(Scan {
            fix: Some((cluster, xy)),
            decision: m.match_world(cluster, xy).0,
            hint: None,
        });
        s.accept(candidate(), action, true).0
    }

    #[test]
    fn packed_rgb_reuses_storage_and_checks_length() {
        let f = Frame {
            w: 2,
            h: 1,
            bgra: &[3, 2, 1, 255, 6, 5, 4, 0],
        };
        let mut buf = Vec::new();
        rgb8(&f, &mut buf).unwrap();
        let ptr = buf.as_ptr();
        rgb8(&f, &mut buf).unwrap();
        assert_eq!(ptr, buf.as_ptr());
        assert_eq!(buf, [1, 2, 3, 4, 5, 6]);
        assert!(rgb8(&Frame { w: 1, ..f }, &mut buf).is_err());
        assert!(rgb8(&Frame { w: usize::MAX, ..f }, &mut buf).is_err());
    }

    #[test]
    fn match_new_ambiguity_and_gap_are_cluster_local() {
        let mut m = WraeMapBackend::default();
        for (id, cluster_id, x) in [(1, 0, 0.), (2, 0, 22.), (3, 1, 0.)] {
            m.pins.0.insert(
                id,
                PinEntry {
                    cluster_id,
                    pin_id: 0,
                    world_xy: (x, 0.),
                },
            );
        }
        assert_eq!(m.match_world(0, (1., 2.)).0, Decision::Match(1));
        assert_eq!(m.match_world(1, (1., 2.)).0, Decision::Match(3));
        assert_eq!(m.match_world(0, (0., 25.)).0, Decision::New);
        assert_eq!(
            m.match_world(0, (12., 0.)).0,
            Decision::Ambiguous(vec![2, 1])
        );
        // A second pin outside the radius must not trigger a choice.
        assert_eq!(m.match_world(0, (9., 0.)).0, Decision::Match(1));
    }

    #[test]
    fn merge_remaps_active_and_deleted_rows_before_undo() {
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        let mut event = s.collection.map.session.ingest(&terrain(true)).unwrap();
        assert_eq!(observe(s, 0, (10., 20.), Action::Scan), Some(1));
        let other = s.collection.map.session.ingest(&terrain(false)).unwrap();
        assert_eq!(other.cluster_id, 1);
        assert_eq!(observe(s, 1, (30., 10.), Action::Scan), Some(2));
        assert_eq!(observe(s, 1, (5., 10.), Action::ForceNew), Some(3));
        st.edit_row(3, true);
        let s = st.active.as_mut().unwrap();
        let tr = Transform {
            scale: 2.,
            dx: 1.,
            dy: -1.,
        };
        let merged = s.collection.map.session.merge_clusters(0, 1, tr).unwrap();
        assert_eq!(merged.pin_ids, [1, 0]);
        event.merged.push(merged);
        s.collection.apply_event(&event);
        assert_eq!(
            s.collection.map.pins.0[&2],
            PinEntry {
                cluster_id: 0,
                pin_id: 1,
                world_xy: (61., 19.)
            }
        );
        st.revert(false);
        let s = st.active.as_mut().unwrap();
        let m = &s.collection.map;
        assert_eq!(
            m.pins.0[&3],
            PinEntry {
                cluster_id: 0,
                pin_id: 0,
                world_xy: (11., 19.)
            }
        );
        assert_eq!(m.pins.records_for(0, 0).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(
            m.match_world(0, (10., 20.)).0,
            Decision::Ambiguous(vec![1, 3])
        );
        assert_eq!(s.mines.iter().map(|m| m.seq).collect::<Vec<_>>(), [1, 2, 3]);
        event.merged.clear();
        event.evicted = Some(0);
        s.collection.apply_event(&event);
        assert!(s.collection.map.pins.0.is_empty());
        assert!(s.collection.history.iter().all(|h| h.2.pins.0.is_empty()));
    }

    #[test]
    fn choice_delete_reset_undo_only_restore_bindings() {
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        s.collection.map.session.ingest(&terrain(true)).unwrap();
        let cells = s
            .collection
            .map
            .session
            .cluster(0)
            .unwrap()
            .map
            .cells()
            .as_ptr();
        assert_eq!(observe(s, 0, (0., 0.), Action::Scan), Some(1));
        assert_eq!(observe(s, 0, (2., 0.), Action::Scan), Some(1));
        assert_eq!(observe(s, 0, (20., 0.), Action::Pick), None);
        assert_eq!(s.collection.map.session.stats().pins, 1);
        st.add_choice();
        let s = st.active.as_mut().unwrap();
        assert_eq!(observe(s, 0, (11., 0.), Action::Scan), None);
        assert!(s.collection.feedback().choosing);
        assert_eq!(s.collection.map.session.stats().pins, 2);
        st.edit_row(2, false);
        assert_eq!(
            st.active.as_ref().unwrap().collection.map.pins.0[&2].world_xy,
            (11., 0.)
        );
        st.revert(false);
        assert_eq!(
            st.active.as_ref().unwrap().collection.map.pins.0[&2].world_xy,
            (20., 0.)
        );
        st.edit_row(2, true);
        assert_eq!(
            st.active
                .as_ref()
                .unwrap()
                .collection
                .map
                .match_world(0, (11., 0.))
                .0,
            Decision::Match(1)
        );
        st.revert(true);
        assert_eq!(
            st.active
                .as_ref()
                .unwrap()
                .collection
                .map
                .match_world(0, (0., 0.))
                .0,
            Decision::New
        );
        st.revert(false);
        st.revert(false);
        let s = st.active.as_mut().unwrap();
        assert_eq!(s.collection.map.pins.0.len(), 2);
        for _ in 0..20 {
            s.remember();
        }
        assert_eq!(s.collection.history.len(), 16);
        assert_eq!(
            s.collection
                .map
                .session
                .cluster(0)
                .unwrap()
                .map
                .cells()
                .as_ptr(),
            cells
        );
    }

    #[test]
    fn projection_uses_player_and_scales_with_frame_height() {
        let player = (30., -524.);
        assert_eq!(relic_world(player, &FRAME, None), player);
        let half = Frame {
            w: 1280,
            h: 720,
            bgra: &[],
        };
        assert_eq!(
            relic_world(player, &FRAME, Some((1710, 416))),
            relic_world(player, &half, Some((855, 208)))
        );
        let a = relic_world(player, &FRAME, Some((1710, 416)));
        let b = relic_world(player, &FRAME, Some((1409, 700)));
        assert!(((a.0 - b.0).hypot(a.1 - b.1) - 32.95).abs() < 0.1);
    }

    fn scan_at(s: &mut Session, player: Point, target: (usize, usize)) {
        let mut pose = s.collection.map.session.cluster(0).unwrap().last_pose;
        pose.player_world = player;
        let event = IngestResult {
            cluster_id: 0,
            created: false,
            location: None,
            pose,
            merged: vec![],
            deferred: vec![],
            evicted: None,
        };
        s.collection
            .finish_scan(Ok(event), &FRAME, Some(target), Instant::now());
    }

    #[test]
    fn replay_1440p_route_keeps_neighboring_four_and_five_slot_rows_separate() {
        // Player, top-center of plaque, slots, expected row (0 = incomplete).
        let route = [
            ((0., 0.), (1414, 982), 4, 1),
            ((248., 264.), (1377, 870), 4, 2),
            ((410., 102.), (453, 362), 4, 0),
            ((370., 92.), (929, 480), 4, 3),
            ((582., 56.), (1792, 440), 4, 4),
            ((458., -36.), (1217, 488), 4, 5),
            ((30., -524.), (1710, 416), 4, 6),
            ((30., -524.), (1409, 700), 5, 7),
            ((42., -522.), (1231, 680), 5, 7),
            ((42., -522.), (1547, 400), 4, 6),
            ((48., -524.), (1486, 414), 4, 6),
            ((54., -630.), (1321, 278), 3, 8),
            ((170., -616.), (1123, 482), 7, 9),
            ((366., -584.), (1553, 466), 4, 10),
            ((534., -502.), (1181, 542), 8, 11),
            ((606., 54.), (1494, 466), 4, 4),
            ((606., 54.), (1494, 466), 4, 4),
            ((606., 54.), (1494, 466), 4, 4),
        ];
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        s.collection.map.session.ingest(&terrain(true)).unwrap();
        for (i, (player, target, slots, row)) in route.into_iter().enumerate() {
            let n = i + 1;
            let mut runes = vec![
                SlotRune {
                    kind: SlotKind::Known(123),
                    has_crown: false
                };
                slots
            ];
            if n == 3 {
                runes[0].kind = SlotKind::Unknown;
            }
            let mut pos = Anchor::default();
            pos.slots = slots;
            let next = Candidate {
                pos,
                stone: StoneEntry::new(runes, false, false),
            };
            let before = s.collection.map.session.stats().pins;
            scan_at(s, player, target);
            let expected = match n {
                9 | 10 | 11 | 16..=18 => Decision::Match(row),
                _ => Decision::New,
            };
            assert_eq!(
                s.collection.map.scan.as_ref().unwrap().decision,
                expected,
                "scan #{n}"
            );
            assert_eq!(s.collection.map.session.stats().pins, before);
            let (id, outcome, ..) = s.accept(next, Action::Scan, true);
            assert_eq!(id, (row != 0).then_some(row), "scan #{n}");
            if n == 3 {
                assert_eq!(outcome, "incomplete");
                assert_eq!(s.collection.map.session.stats().pins, before);
                assert_eq!(s.collection.map.pins.0.len(), 2);
            }
        }
        assert_eq!(s.collection.map.pins.0.len(), 11);
        assert_eq!(s.collection.records[5].pos.slots, 4);
        assert_eq!(s.collection.records[6].pos.slots, 5);
    }

    #[test]
    fn repeated_16_to_18_see_a_fresh_pin_immediately_without_delete() {
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        s.collection.map.session.ingest(&terrain(true)).unwrap();
        s.next_seq = 12;
        for expected in [Decision::New, Decision::Match(12), Decision::Match(12)] {
            scan_at(s, (606., 54.), (1494, 466));
            assert_eq!(s.collection.map.scan.as_ref().unwrap().decision, expected);
            assert_eq!(s.accept(candidate(), Action::Scan, true).0, Some(12));
        }
        assert_eq!(s.collection.map.session.stats().pins, 1);
        assert_eq!(s.mines.len(), 1);
    }

    #[test]
    fn bad_frame_or_insufficient_walls_do_not_reuse_a_fix() {
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        let c = &mut s.collection;
        let event = c.map.session.ingest(&terrain(true)).unwrap();
        c.finish_scan(Ok(event), &FRAME, None, Instant::now());
        let empty = Terrain::new(
            ViewMode::TabMap,
            (16, 16),
            (0., 0.),
            vec![0; 256],
            vec![255; 256],
        )
        .unwrap();
        let failed = c.map.session.ingest(&empty);
        assert!(failed.is_err());
        c.finish_scan(failed, &FRAME, None, Instant::now());
        assert!(c.map_location().unwrap().ambiguous);
        c.map_scan(&FRAME, None);
        assert_eq!(s.accept(candidate(), Action::Scan, true).1, "choosing");
        assert!(s.mines.is_empty());
        assert_eq!(s.collection.map.session.stats().pins, 0);
    }
}
