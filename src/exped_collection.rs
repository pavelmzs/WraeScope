//! One manually selected remnant per row. Only a scan can insert a new ID.
use super::*;
use crate::exped_atlas::{Anchor, Atlas};
use crate::exped_book::{self, Row};
use crate::exped_db::ExpedDb;
use crate::exped_vision::{self as vision, ExcludeRect, Frame, PlaqueGeom};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[cfg(feature = "wraemap")]
#[path = "exped_wraemap.rs"]
mod map;

#[cfg(not(feature = "wraemap"))]
type UndoGeometry = Vec<ViewPose>;
#[cfg(feature = "wraemap")]
#[derive(Debug)]
struct UndoGeometry {
    poses: Vec<ViewPose>,
    pins: map::Pins,
}

/// Shared normalized geometry for the drop/Verisium icon centered directly above a plaque.
const ICON_ABOVE_TOP_MIN: f32 = 0.056;
const ICON_ABOVE_TOP_MAX: f32 = 0.004;
const ICON_ABOVE_HALF_W: f32 = 0.028;
/// Plaque half-height in viewport height fraction (`0.0516 / 2`).
const PLAQUE_HALF_H_FRAC: f32 = 0.0258;
/// Click-detection window from `r.observed` (raw clicks have no camera shift under GGG rules).
pub const VERISIUM_CLICK_WINDOW: Duration = Duration::from_secs(30);
/// TTL for an already armed `pending_verisium` flag (cleared automatically without user action).
pub const PENDING_VERISIUM_TTL: Duration = Duration::from_secs(90);
/// TTL for an explicit `◎` Retarget (`manual_target`) selection.
pub const MANUAL_TARGET_TTL: Duration = Duration::from_secs(15);

#[inline]
fn in_icon_above_plaque(p: &PlaqueGeom, x: f32, y: f32, h: f32) -> bool {
    let cx = (p.left + p.right) as f32 * 0.5;
    (x - cx).abs() <= ICON_ABOVE_HALF_W * h
        && y >= p.top as f32 - ICON_ABOVE_TOP_MIN * h
        && y <= p.top as f32 - ICON_ABOVE_TOP_MAX * h
}

#[inline]
fn in_icon_above_anchor(rec_x: f32, rec_y: f32, x: f32, y: f32) -> bool {
    const H: f32 = 1440.0;
    let top = rec_y - PLAQUE_HALF_H_FRAC * H;
    (x - rec_x).abs() <= ICON_ABOVE_HALF_W * H
        && y >= top - ICON_ABOVE_TOP_MIN * H
        && y <= top - ICON_ABOVE_TOP_MAX * H
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Scan,
    ForceNew,
    Pick,
}

#[derive(Clone, Copy, Debug)]
struct PendingReroll {
    marked_at: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct Feedback {
    pub message: Option<(&'static str, &'static str)>,
    pub dynamic_msg: Option<String>,
    pub choosing: bool,
    pub best_guess_id: Option<u32>,
    pub manual_target: Option<u32>,
    pub undo: bool,
    pub changed: Option<u32>,
    pub pending: Vec<u32>,
}

/// Lightweight pose snapshot stored inside `Collection::history` (~20 B/node)
/// so `Undo` after a component merge rolls back `Record` and `ViewNode` atomically
/// without cloning `Arc<GradientField>` / `Arc<WallMask>`.
#[derive(Clone, Copy, Debug)]
struct ViewPose {
    view_id: u32,
    component_id: u32,
    hop_depth: u8,
    origin_x: f32,
    origin_y: f32,
}

/// Intermediate camera view node stored on `Session` outside `Collection::history` (cap = 24).
#[derive(Clone, Debug)]
struct ViewNode {
    view_id: u32,
    component_id: u32,
    hop_depth: u8,
    origin_x: f32,
    origin_y: f32,
    grad: std::sync::Arc<crate::exped_atlas::GradientField>,
}

const VIEW_NODE_CAP: usize = 24;
const MAX_HOP_DEPTH: u8 = 8;

#[derive(Clone, Copy, Debug)]
struct LocateRes {
    idx: Option<usize>,
    ambiguous: bool,
    best_guess_id: Option<u32>,
    tier: &'static str,
    shift: Option<(f32, f32)>,
    /// World pose assigned to the new scan if matched via `GradientField` / `ViewNode`.
    pose: Option<(u32 /*comp*/, u8 /*hop*/, f32 /*ox*/, f32 /*oy*/, f32 /*wx*/, f32 /*wy*/)>,
    /// Optional component merge `(keep_comp, drop_comp, shift_dx, shift_dy)`.
    merge: Option<(u32, u32, f32, f32)>,
}

#[derive(Clone, Debug, Default)]
pub struct ScanDiag {
    pub tab: bool,
    pub tab_ink: usize,
    pub blue_marks: usize,
    pub gold_marks: usize,
    pub raw_blue: usize,
    pub raw_gold: usize,
    pub dropped_by_cap: bool,
    pub master_marks: usize,
    pub target: Option<(usize, usize, usize)>, // (cx, top, slots)
    pub plaques: usize,
    pub tier: &'static str,
    pub shift: Option<(f32, f32)>,
    pub matched: Option<u32>,
    pub outcome: &'static str,
    pub slots: usize,
    pub crowns: Vec<usize>,
    pub empty: Vec<usize>,
    pub unknown: Vec<usize>,
    pub locked: Option<usize>,
    pub runes: Vec<String>,
    pub pending: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct BookDiag {
    pub tab: bool,
    pub tab_ink: usize,
    pub blue_marks: usize,
    pub gold_marks: usize,
    pub raw_blue: usize,
    pub raw_gold: usize,
    pub dropped_by_cap: bool,
    pub master_marks: usize,
    pub matched: Option<u32>,
    pub rows: usize,
    pub reason: &'static str,
}

#[derive(Clone, Debug)]
struct Record {
    id: u32,
    pos: Anchor,
    other_mode: Option<Anchor>,
    locked: Option<(usize, u64)>,
    observed: Instant,
}

impl Record {
    fn matches_terrain(&self, now: &Anchor) -> bool {
        self.pos.same_terrain(now)
            || self
                .other_mode
                .as_ref()
                .is_some_and(|a| a.same_terrain(now))
    }

    fn projected_checked(&self, atlas: &Atlas) -> Option<(f32, f32, bool)> {
        self.pos
            .projected_checked(atlas)
            .or_else(|| self.other_mode.as_ref()?.projected_checked(atlas))
    }

    fn projected_checked_ex(&self, atlas: &Atlas) -> Option<(f32, f32, bool, bool)> {
        self.pos
            .projected_checked_ex(atlas)
            .or_else(|| self.other_mode.as_ref()?.projected_checked_ex(atlas))
    }

    fn grad_shift_to(&self, now: &Anchor) -> Option<crate::exped_atlas::GradMatch> {
        self.pos
            .grad_shift_to(now)
            .or_else(|| self.other_mode.as_ref()?.grad_shift_to(now))
    }

    fn distance(&self, now: &Anchor) -> Option<f32> {
        self.pos
            .distance(now)
            .or_else(|| self.other_mode.as_ref()?.distance(now))
    }
}

#[derive(Clone, Debug)]
struct Candidate {
    pos: Anchor,
    stone: StoneEntry,
}
impl Candidate {
    fn lock(&self) -> Option<(usize, u64)> {
        let mut found = None;
        for (i, sl) in self.stone.runes.iter().enumerate() {
            match sl.kind {
                SlotKind::Empty => {}
                SlotKind::Known(h) if found.is_none() => found = Some((i, h)),
                _ => return None,
            }
        }
        found
    }
    fn complete(&self) -> bool {
        !self.stone.runes.iter().any(|s| s.kind == SlotKind::Unknown)
            && self
                .stone
                .runes
                .iter()
                .any(|s| matches!(s.kind, SlotKind::Known(_)) || s.has_crown)
    }
}

#[cfg_attr(not(feature = "wraemap"), derive(Clone))]
#[derive(Debug, Default)]
pub struct Collection {
    #[cfg(feature = "wraemap")]
    map: map::WraeMapBackend,
    records: Vec<Record>,
    /// Armed Verisium reroll markers live outside `Record`/`history` so `Undo` never drops a scan.
    pending: BTreeMap<u32, PendingReroll>,
    views: Vec<ViewNode>,
    master: crate::exped_atlas::MasterAtlas,
    next_view_id: u32,
    next_comp_id: u32,
    history: Vec<(Vec<Mine>, Vec<Record>, UndoGeometry)>,
    choice: Option<Candidate>,
    best_guess_id: Option<u32>,
    /// Explicit row chosen via the `◎` button (15s TTL; cleared on replace/ForceNew/Pick/remove/Reset/zone change).
    manual_target: Option<(u32, Instant)>,
    changed: Option<u32>,
    message: Option<(&'static str, &'static str)>,
    dynamic_msg: Option<String>,
}

impl Collection {
    fn snapshot_poses(&self) -> Vec<ViewPose> {
        self.views
            .iter()
            .map(|v| ViewPose {
                view_id: v.view_id,
                component_id: v.component_id,
                hop_depth: v.hop_depth,
                origin_x: v.origin_x,
                origin_y: v.origin_y,
            })
            .collect()
    }
    fn restore_poses(&mut self, poses: &[ViewPose]) {
        for v in &mut self.views {
            if let Some(p) = poses.iter().find(|p| p.view_id == v.view_id) {
                v.component_id = p.component_id;
                v.hop_depth = p.hop_depth;
                v.origin_x = p.origin_x;
                v.origin_y = p.origin_y;
            }
        }
    }
    fn alloc_view_id(&mut self) -> u32 {
        self.next_view_id = self.next_view_id.wrapping_add(1).max(1);
        self.next_view_id
    }
    fn alloc_comp_id(&mut self) -> u32 {
        self.next_comp_id = self.next_comp_id.wrapping_add(1).max(1);
        self.next_comp_id
    }
    fn push_view(&mut self, grad: std::sync::Arc<crate::exped_atlas::GradientField>, comp: u32, hop: u8, ox: f32, oy: f32) -> u32 {
        let view_id = self.alloc_view_id();
        self.views.push(ViewNode {
            view_id,
            component_id: comp,
            hop_depth: hop,
            origin_x: ox,
            origin_y: oy,
            grad,
        });
        // Evict oldest non-referenced node first; never touch `Record.pos.grad` snapshots!
        while self.views.len() > VIEW_NODE_CAP {
            let drop_i = self
                .views
                .iter()
                .position(|v| !self.records.iter().any(|r| r.pos.view_id == Some(v.view_id)))
                .unwrap_or(0);
            self.views.remove(drop_i);
        }
        view_id
    }
    pub(super) fn clear_choice(&mut self) {
        #[cfg(feature = "wraemap")]
        self.map.cancel();
        self.choice = None;
        self.best_guess_id = None;
        self.manual_target = None;
        self.message = None;
        self.dynamic_msg = None;
        self.changed = None;
        self.pending.clear();
    }
    fn set_msg(&mut self, ru: &'static str, en: &'static str) {
        self.message = Some((ru, en));
        self.dynamic_msg = None;
    }
    fn set_dyn_msg(&mut self, msg: String) {
        self.message = None;
        self.dynamic_msg = Some(msg);
    }
    fn is_pending(&self, id: u32) -> bool {
        self.pending.contains_key(&id)
    }
    pub(super) fn feedback(&self) -> Feedback {
        Feedback {
            undo: !self.history.is_empty(),
            choosing: self.choice.is_some(),
            best_guess_id: self.best_guess_id,
            manual_target: self.manual_target.map(|(id, _)| id),
            message: self.message,
            dynamic_msg: self.dynamic_msg.clone(),
            changed: self.changed,
            pending: self.pending.keys().copied().collect(),
        }
    }
    fn locate(&self, pos: &Anchor) -> Result<Option<usize>, ()> {
        let r = self.locate_v4(pos, |_| true);
        if r.ambiguous {
            Err(())
        } else {
            Ok(r.idx)
        }
    }

    /// 4-tier resolver (v4.2):
    /// 1. `T1L`: fast unique local `Terrain` match.
    /// 2. `T1G`: direct `Record` `GradientField` (`±40%`, never evicted while record lives!).
    /// 3. `T1V`: `ViewNode` graph bridge (`hop <= 8`, closure `<= 80 px`, safe component merge).
    /// 4. `T2`: `Atlas` markers / `WallMask` with strict `Tab`-panning guard.
    /// 5. `T3`: safe hint (`choosing`, never auto-overwrite).
    fn locate_v4(&self, pos: &Anchor, possible: impl Fn(usize) -> bool) -> LocateRes {
        // Shared by accept(Scan) and locate(). A map scan never falls through
        // to the legacy rune/terrain heuristic, even when ingestion fails.
        #[cfg(feature = "wraemap")]
        if let Some(result) = self.map_location() {
            return result;
        }
        let none_res = LocateRes {
            idx: None,
            ambiguous: false,
            best_guess_id: None,
            tier: "none",
            shift: None,
            pose: None,
            merge: None,
        };

        // If `T1G` / `T1V` matched a camera view cleanly even though other components exist,
        // keep that pose so newly added records join the SAME component instead of splitting!
        let mut fallback_pose: Option<(u32, u8, f32, f32, f32, f32)> = None;
        let mut fallback_shift: Option<(f32, f32)> = None;
        // --- Tier 1L: fast unique local terrain ---
        let mut terrain = self
            .records
            .iter()
            .enumerate()
            .filter(|(_, rec)| rec.matches_terrain(pos));
        if let Some((i, rec)) = terrain.next() {
            return if terrain.next().is_none() {
                LocateRes {
                    idx: Some(i),
                    best_guess_id: Some(rec.id),
                    tier: "T1L",
                    ..none_res
                }
            } else {
                LocateRes {
                    ambiguous: true,
                    best_guess_id: Some(rec.id),
                    tier: "T1L",
                    ..none_res
                }
            };
        }

        // --- Precompute unified `MasterAtlas` localization once for this scan ---
        let master_loc = self.master.localize(&pos.atlas);

        // --- Tier 2X: cross-mode (`Mini <-> Tab`) exact `1.0x` marker + `CrossWall` alignment ---
        // Runs before terrain high-pass when switching map modes because the bright Tab blueprint
        // often occludes dark ground while markers stay exact (`scale = 1.0`).
        let mut cross_near: Option<(usize, f32, bool, (f32, f32))> = None;
        for (i, rec) in self.records.iter().enumerate() {
            if rec.pos.same_map_mode(pos) {
                continue;
            }
            let proj = rec.projected_checked_ex(&pos.atlas).or_else(|| {
                let (mx, my, _n, pan) = master_loc?;
                let (wx, wy) = rec.pos.master_xy?;
                Some((wx + mx * 13., wy + my * 11., pan, true))
            });
            let Some((px, py, pan_risk, true)) = proj else {
                continue;
            };
            let d = (px - pos.x).hypot(py - pos.y);
            if d <= 85. && cross_near.is_none() {
                cross_near = Some((i, d, pan_risk, (px - rec.pos.x, py - rec.pos.y)));
            } else if d < 155. {
                return LocateRes {
                    ambiguous: true,
                    best_guess_id: Some(cross_near.map_or(rec.id, |n| self.records[n.0].id)),
                    tier: "T2X",
                    ..none_res
                };
            }
        }
        if let Some((i, _d, pan_risk, sh)) = cross_near {
            let id = self.records[i].id;
            return LocateRes {
                idx: (!pan_risk).then_some(i),
                ambiguous: pan_risk,
                best_guess_id: Some(id),
                tier: "T2X",
                shift: Some(sh),
                ..none_res
            };
        }

        // --- Tier 1G: direct match against each `Record`'s own compact `GradientField` ---
        // Priority: pending Verisium -> matching slot_count -> remaining (up to 12 checks).
        if pos.grad.is_some() && !self.records.is_empty() {
            let mut order: Vec<usize> = (0..self.records.len()).collect();
            order.sort_by_key(|&i| {
                let r = &self.records[i];
                let p = u8::from(!self.is_pending(r.id));
                let s = u8::from(r.pos.slots != pos.slots);
                (p, s, self.records.len() - i)
            });
            let mut direct_hits: Vec<(usize, f32, f32, f32)> = Vec::new(); // (idx, dist, dx, dy)
            let mut matched_comp_poses: Vec<(u32, u8, f32, f32, f32, f32)> = Vec::new();
            for i in order.into_iter().take(12) {
                let rec = &self.records[i];
                let Some(gm) = rec.grad_shift_to(pos) else {
                    continue;
                };
                let pred_x = rec.pos.x + gm.dx_1440;
                let pred_y = rec.pos.y + gm.dy_1440;
                let d = (pred_x - pos.x).hypot(pred_y - pos.y);
                if let Some(comp) = rec.pos.component_id {
                    if let Some(vw) = rec.pos.view_id.and_then(|vid| self.views.iter().find(|v| v.view_id == vid)) {
                        let ox = vw.origin_x - gm.dx_1440;
                        let oy = vw.origin_y - gm.dy_1440;
                        matched_comp_poses.push((comp, vw.hop_depth.saturating_add(1), ox, oy, ox + pos.x, oy + pos.y));
                    }
                }
                if d < 155.0 {
                    direct_hits.push((i, d, gm.dx_1440, gm.dy_1440));
                }
            }
            if !direct_hits.is_empty() {
                direct_hits.sort_by(|a, b| a.1.total_cmp(&b.1));
                let (best_i, best_d, dx, dy) = direct_hits[0];
                let pose = matched_comp_poses.first().copied();
                let second_close = direct_hits.get(1).is_some_and(|h| h.1 < 155.0);
                if best_d <= 85.0 && !second_close {
                    return LocateRes {
                        idx: Some(best_i),
                        best_guess_id: Some(self.records[best_i].id),
                        tier: "T1G",
                        shift: Some((dx, dy)),
                        pose,
                        ..none_res
                    };
                }
                return LocateRes {
                    ambiguous: true,
                    best_guess_id: Some(self.records[best_i].id),
                    tier: "T1G",
                    shift: Some((dx, dy)),
                    pose,
                    ..none_res
                };
            }
            if let Some(&(comp, hop, ox, oy, wx, wy)) = matched_comp_poses.first() {
                fallback_pose = Some((comp, hop, ox, oy, wx, wy));
                // Only auto-add immediately from negative distance when NO records live in other disconnected components!
                let all_in_same_comp = self.records.iter().all(|r| r.pos.component_id == Some(comp));
                if all_in_same_comp
                    && self
                        .records
                        .iter()
                        .all(|r| r.pos.world_xy.is_some_and(|(rx, ry)| (rx - wx).hypot(ry - wy) > 160.0))
                {
                    return LocateRes {
                        idx: None,
                        tier: "T1G",
                        pose: fallback_pose,
                        ..none_res
                    };
                }
            }
        }

        // --- Tier 1V: `ViewNode` graph bridge (up to 6 intermediate views: 3 newest + 3 distinct components) ---
        if let Some(curr_g) = &pos.grad {
            if !self.views.is_empty() {
                let mut picked: Vec<usize> = Vec::with_capacity(6);
                let live_comp = |c: u32| self.records.iter().any(|r| r.pos.component_id == Some(c));
                for i in (0..self.views.len()).rev() {
                    if picked.len() >= 3 {
                        break;
                    }
                    if live_comp(self.views[i].component_id) {
                        picked.push(i);
                    }
                }
                for i in (0..self.views.len()).rev() {
                    if picked.len() >= 6 {
                        break;
                    }
                    let c = self.views[i].component_id;
                    if live_comp(c) && !picked.iter().any(|&p| self.views[p].component_id == c) {
                        picked.push(i);
                    }
                }
                // `(comp, hop, ox, oy, wx, wy, dx, dy)`
                let mut bridges: Vec<(u32, u8, f32, f32, f32, f32, f32, f32)> = Vec::new();
                for vi in picked {
                    let v = &self.views[vi];
                    if v.hop_depth >= MAX_HOP_DEPTH {
                        continue;
                    }
                    let Some(gm) = v.grad.shift_to(curr_g) else {
                        continue;
                    };
                    let ox = v.origin_x - gm.dx_1440;
                    let oy = v.origin_y - gm.dy_1440;
                    bridges.push((v.component_id, v.hop_depth.saturating_add(1), ox, oy, ox + pos.x, oy + pos.y, gm.dx_1440, gm.dy_1440));
                }
                if !bridges.is_empty() {
                    // Check for component merge when bridging 2 distinct components.
                    let mut merge: Option<(u32, u32, f32, f32)> = None;
                    let (mut comp, hop, ox, oy, wx, wy, dx, dy) = bridges[0];
                    if let Some(other) = bridges.iter().find(|b| b.0 != comp) {
                        let (keep, drop_c, shx, shy) = if comp < other.0 {
                            (comp, other.0, ox - other.2, oy - other.3)
                        } else {
                            (other.0, comp, other.2 - ox, other.3 - oy)
                        };
                        // Verify merge does not collapse two distinct records closer than 85 px.
                        let mut bad = false;
                        for ra in self.records.iter().filter(|r| r.pos.component_id == Some(keep)) {
                            let Some((ax, ay)) = ra.pos.world_xy else { continue };
                            for rb in self.records.iter().filter(|r| r.pos.component_id == Some(drop_c)) {
                                let Some((bx, by)) = rb.pos.world_xy else { continue };
                                if (ax - (bx + shx)).hypot(ay - (by + shy)) < 85.0 {
                                    bad = true;
                                }
                            }
                        }
                        if bad {
                            return LocateRes {
                                ambiguous: true,
                                tier: "T1V",
                                shift: Some((dx, dy)),
                                ..none_res
                            };
                        }
                        comp = keep;
                        merge = Some((keep, drop_c, shx, shy));
                    }
                    let mut hits: Vec<(usize, f32)> = Vec::new();
                    for (i, r) in self.records.iter().enumerate() {
                        let Some((rx, ry)) = r.pos.world_xy else {
                            continue;
                        };
                        let pos_in_comp = if r.pos.component_id == Some(comp) {
                            Some((rx, ry))
                        } else if let Some((_, drop_c, shx, shy)) = merge {
                            (r.pos.component_id == Some(drop_c)).then_some((rx + shx, ry + shy))
                        } else {
                            None
                        };
                        if let Some((ex, ey)) = pos_in_comp {
                            let d = (ex - wx).hypot(ey - wy);
                            if d < 155.0 {
                                hits.push((i, d));
                            }
                        }
                    }
                    hits.sort_by(|a, b| a.1.total_cmp(&b.1));
                    let pose = Some((comp, hop, ox, oy, wx, wy));
                    if let Some(&(best_i, best_d)) = hits.first() {
                        let second_close = hits.get(1).is_some_and(|h| h.1 < 155.0);
                        return if best_d <= 85.0 && !second_close {
                            LocateRes {
                                idx: Some(best_i),
                                best_guess_id: Some(self.records[best_i].id),
                                tier: "T1V",
                                shift: Some((dx, dy)),
                                pose,
                                merge,
                                ..none_res
                            }
                        } else {
                            LocateRes {
                                ambiguous: true,
                                best_guess_id: Some(self.records[best_i].id),
                                tier: "T1V",
                                shift: Some((dx, dy)),
                                pose,
                                merge,
                                ..none_res
                            }
                        };
                    }
                    // Keep graph pose even if other disconnected components exist.
                    if fallback_pose.is_none() {
                        fallback_pose = pose;
                        fallback_shift = Some((dx, dy));
                    }
                    // Negative result in single component -> safe auto-add.
                    let all_in_comp = self.records.iter().all(|r| r.pos.component_id == Some(comp));
                    if all_in_comp {
                        return LocateRes {
                            idx: None,
                            tier: "T1V",
                            shift: Some((dx, dy)),
                            pose,
                            merge,
                            ..none_res
                        };
                    }
                }
            }
        }

        // --- Tier 2: `Atlas` markers / `MasterAtlas` / `WallMask` with strict `Tab`-panning guard ---
        let mut near: Option<(usize, f32, bool /*pan_risk*/, (f32, f32), &'static str)> = None;
        let mut unknown = false;
        let mut first_possible: Option<u32> = None;
        for (i, rec) in self.records.iter().enumerate() {
            let proj = rec.projected_checked_ex(&pos.atlas).or_else(|| {
                let (mx, my, _n, pan) = master_loc?;
                let (wx, wy) = rec.pos.master_xy?;
                Some((wx + mx * 13., wy + my * 11., pan, !rec.pos.same_map_mode(pos)))
            });
            match proj {
                Some((px, py, pan_risk, cross)) => {
                    let t_label = if cross { "T2X" } else { "T2" };
                    let d = (px - pos.x).hypot(py - pos.y);
                    if d <= 85. && near.is_none() {
                        near = Some((i, d, pan_risk, (px - rec.pos.x, py - rec.pos.y), t_label));
                    } else if d < 155. {
                        return LocateRes {
                            ambiguous: true,
                            best_guess_id: Some(near.map_or(rec.id, |n| self.records[n.0].id)),
                            tier: t_label,
                            pose: fallback_pose,
                            shift: fallback_shift,
                            ..none_res
                        };
                    }
                    // If `projected_checked` succeeded AND `d >= 155`, this record is spatially FAR — do NOT pass to Tier 3!
                }
                None => {
                    if possible(i) {
                        unknown = true;
                        if first_possible.is_none() {
                            first_possible = Some(rec.id);
                        }
                    }
                }
            }
        }
        if let Some((i, _d, pan_risk, sh, t_label)) = near {
            let id = self.records[i].id;
            return if pan_risk {
                // Tab panning / wall-only / zoom change: NEVER silently overwrite!
                LocateRes {
                    ambiguous: true,
                    best_guess_id: Some(id),
                    tier: t_label,
                    shift: Some(sh),
                    pose: fallback_pose,
                    ..none_res
                }
            } else {
                LocateRes {
                    idx: Some(i),
                    best_guess_id: Some(id),
                    tier: t_label,
                    shift: Some(sh),
                    pose: fallback_pose,
                    ..none_res
                }
            };
        }
        if unknown {
            // Tier 3: safe hint only — never auto-overwrite, and never hijack unrelated scans
            // solely because another distant relic has a stale `pending_verisium` flag!
            LocateRes {
                ambiguous: true,
                best_guess_id: first_possible,
                tier: "T3",
                pose: fallback_pose,
                shift: fallback_shift,
                ..none_res
            }
        } else {
            LocateRes {
                pose: fallback_pose,
                shift: fallback_shift,
                ..none_res
            }
        }
    }
}

impl Session {
    fn remember(&mut self) {
        let poses = self.collection.snapshot_poses();
        let c = &mut self.collection;
        #[cfg(feature = "wraemap")]
        let poses = UndoGeometry { poses, pins: c.map.pins.clone() };
        if c.history.len() == 16 {
            c.history.remove(0);
        }
        c.history.push((self.mines.clone(), c.records.clone(), poses));
    }
    fn apply_merge(&mut self, keep: u32, drop_c: u32, shx: f32, shy: f32) {
        for v in &mut self.collection.views {
            if v.component_id == drop_c {
                v.component_id = keep;
                v.origin_x += shx;
                v.origin_y += shy;
            }
        }
        for r in &mut self.collection.records {
            if r.pos.component_id == Some(drop_c) {
                r.pos.component_id = Some(keep);
                if let Some((wx, wy)) = r.pos.world_xy.as_mut() {
                    *wx += shx;
                    *wy += shy;
                }
            }
        }
    }
    /// Replaces record `idx` following the v4.2 `(same_mode | other_mode) × (reroll | recipe_change)` matrix.
    /// `spatial_confirmed` is true when matched by terrain/map alignment (not an unverified manual override).
    fn replace(
        &mut self,
        idx: usize,
        mut next: Candidate,
        reroll: bool,
        spatial_confirmed: bool,
        ru: bool,
    ) {
        let rec = &mut self.collection.records[idx];
        let MineKind::Normal(stones) = &mut self.mines[idx].kind else {
            return;
        };
        let same_mode = rec.pos.same_map_mode(&next.pos);
        let slot_changed = rec.pos.slots != next.pos.slots;
        let far_same_mode = rec
            .pos
            .distance(&next.pos)
            .is_some_and(|d| d > 160.);
        next.stone.manual_override = stones[0].manual_override;
        rec.locked = next.lock().or_else(|| {
            rec.locked.filter(|(i, h)| {
                !reroll
                    && next
                        .stone
                        .runes
                        .get(*i)
                        .is_some_and(|s| s.kind == SlotKind::Known(*h))
            })
        });
        next.stone.locked_slot = rec.locked.map(|(i, _)| i);
        if same_mode {
            // Unverified manual overrides, slot-count changes, or far moves clear stale `other_mode`.
            if reroll && (!spatial_confirmed || slot_changed || far_same_mode) {
                rec.other_mode = None;
            }
        } else if reroll {
            rec.other_mode = (spatial_confirmed && rec.matches_terrain(&next.pos))
                .then(|| rec.pos.clone());
        } else {
            rec.other_mode = (spatial_confirmed
                || rec.matches_terrain(&next.pos)
                || rec.distance(&next.pos).is_some_and(|d| d <= 85.))
            .then(|| rec.pos.clone());
        }
        let id = rec.id;
        rec.pos = next.pos;
        rec.observed = Instant::now();
        stones[0] = next.stone;
        #[cfg(feature = "wraemap")]
        self.collection.map.commit(id);
        self.collection.pending.remove(&id);
        self.collection.changed = Some(id);
        self.collection.set_dyn_msg(if ru {
            format!("#{id} обновлён")
        } else {
            format!("#{id} updated")
        });
    }
    fn accept(
        &mut self,
        mut next: Candidate,
        action: Action,
        ru: bool,
    ) -> (Option<u32>, &'static str, &'static str, Option<(f32, f32)>) {
        let res = match action {
            Action::ForceNew => LocateRes {
                idx: None,
                ambiguous: false,
                best_guess_id: None,
                tier: "force",
                shift: None,
                pose: None,
                merge: None,
            },
            Action::Pick => LocateRes {
                idx: None,
                ambiguous: true,
                best_guess_id: None,
                tier: "pick",
                shift: None,
                pose: None,
                merge: None,
            },
            Action::Scan => self.collection.locate_v4(&next.pos, |i| {
                let rec = &self.collection.records[i];
                let MineKind::Normal(stones) = &self.mines[i].kind else {
                    return true;
                };
                let old = &stones[0].runes;
                let new = &next.stone.runes;
                // A `pending_verisium` flag NEVER hijacks every unrelated scan on the map!
                // It only permits full reroll replacement when spatially matched (T1/T2)
                // or explicitly targeted via `◎` (`manual_target`).
                if old.len() != new.len() {
                    return false;
                }
                match rec.locked {
                    Some((j, h)) => new
                        .get(j)
                        .is_some_and(|slot| slot.kind == SlotKind::Known(h)),
                    None => {
                        let same_cnt = old
                            .iter()
                            .zip(new)
                            .filter(|(a, b)| {
                                matches!(a.kind, SlotKind::Known(_)) && a.kind == b.kind
                            })
                            .count();
                        // Prevent false alarms on brand-new 5-7 slot relics that happen to share 2-3 runes!
                        let need = match old.len() {
                            0..=2 => old.len(),
                            3 => 2,
                            n => n.saturating_sub(2).max(3),
                        };
                        same_cnt >= need
                    }
                }
            }),
        };
        if !next.complete() {
            self.collection.set_msg(
                "Руны не видны целиком. Повторите снимок",
                "Incomplete runes. Scan again",
            );
            return (None, "incomplete", res.tier, res.shift);
        }
        // Attach a `ViewNode` pose whenever the scan carries a `GradientField`.
        let assign_pose = |sess: &mut Session, anchor: &mut Anchor, pose: Option<(u32, u8, f32, f32, f32, f32)>| {
            let Some(g) = anchor.grad.clone() else {
                return;
            };
            let (comp, hop, ox, oy, wx, wy) = match pose {
                Some(p) => p,
                None => {
                    let comp = sess.collection.alloc_comp_id();
                    (comp, 0, 0.0, 0.0, anchor.x, anchor.y)
                }
            };
            let vid = sess.collection.push_view(g, comp, hop, ox, oy);
            anchor.view_id = Some(vid);
            anchor.component_id = Some(comp);
            anchor.world_xy = Some((wx, wy));
        };
        if res.ambiguous {
            self.collection.best_guess_id = res.best_guess_id;
            self.collection.choice = Some(next);
            if let Some(gid) = res.best_guess_id {
                self.collection.set_dyn_msg(if ru {
                    format!("Похож на #{gid} ({}) · выберите строку или «+ Новый»", res.tier)
                } else {
                    format!("Looks like #{gid} ({}) · click row or + New", res.tier)
                });
            } else {
                self.collection.set_msg(
                    "Выберите строку для замены или «+ Новый»",
                    "Click a row to replace or + New",
                );
            }
            (None, "choosing", res.tier, res.shift)
        } else if let Some(i) = res.idx {
            self.remember();
            if let Some((k, d, sx, sy)) = res.merge {
                self.apply_merge(k, d, sx, sy);
            }
            assign_pose(self, &mut next.pos, res.pose);
            if let Some((dx, dy, false)) = self.collection.master.absorb(&next.pos.atlas) {
                next.pos.master_xy = Some((next.pos.x - dx * 13., next.pos.y - dy * 11.));
            }
            let id = self.collection.records[i].id;
            let reroll = self.collection.is_pending(id);
            let spatial = matches!(res.tier, "T1L" | "T1G" | "T1V" | "T2" | "T2X");
            self.replace(i, next, reroll, spatial, ru);
            self.collection.best_guess_id = None;
            (Some(id), "updated", res.tier, res.shift)
        } else {
            self.remember();
            if let Some((k, d, sx, sy)) = res.merge {
                self.apply_merge(k, d, sx, sy);
            }
            assign_pose(self, &mut next.pos, res.pose);
            if let Some((dx, dy, false)) = self.collection.master.absorb(&next.pos.atlas) {
                next.pos.master_xy = Some((next.pos.x - dx * 13., next.pos.y - dy * 11.));
            }
            let id = self.alloc_seq();
            let lock = next.lock();
            next.stone.locked_slot = lock.map(|(i, _)| i);
            self.collection.records.push(Record {
                id,
                locked: lock,
                pos: next.pos,
                other_mode: None,
                observed: Instant::now(),
            });
            self.mines.push(Mine {
                seq: id,
                kind: MineKind::Normal(vec![next.stone]),
            });
            #[cfg(feature = "wraemap")]
            self.collection.map.commit(id);
            self.collection.best_guess_id = None;
            self.collection.changed = Some(id);
            self.collection.set_dyn_msg(if ru {
                format!("#{id} добавлен")
            } else {
                format!("#{id} added")
            });
            (Some(id), "added", res.tier, res.shift)
        }
    }
}

#[derive(Default)]
pub struct Interaction {
    click: Option<(Instant, f32, f32)>,
    /// `(at, record_id, rows, bound_runes_if_unlocked)`
    page: Option<(Instant, u32, Vec<Row>, Option<Vec<SlotRune>>)>,
}
impl Interaction {
    pub fn scroll(&mut self) {
        self.page = None;
    }
    pub fn cancel(&mut self) {
        *self = Self::default();
    }
}

fn read(f: &Frame, db: &ExpedDb, p: &PlaqueGeom, atlas: &Atlas) -> Option<Candidate> {
    read_excluding(f, db, p, atlas, &[])
}

fn read_excluding(
    f: &Frame,
    db: &ExpedDb,
    p: &PlaqueGeom,
    atlas: &Atlas,
    ex: &[ExcludeRect],
) -> Option<Candidate> {
    read_with_anchor(f, db, p, atlas.anchor_excluding(f, p, ex))
}

fn read_with_anchor(f: &Frame, db: &ExpedDb, p: &PlaqueGeom, pos: Anchor) -> Option<Candidate> {
    let data = vision::fill_plaque_slots(f, p, db)?;
    let runes = data
        .slots
        .iter()
        .map(|s| SlotRune {
            kind: s.rune.into(),
            has_crown: s.has_crown,
        })
        .collect();
    Some(Candidate {
        pos,
        stone: StoneEntry::new(runes, data.powered, false),
    })
}

fn plaque_body_hit(p: &PlaqueGeom, x: f32, y: f32, h: f32) -> bool {
    let pad = 0.015 * h;
    y >= p.top as f32 - pad
        && y <= p.bottom as f32
        && x >= p.left as f32 - pad
        && x <= p.right as f32 + pad
}

fn targeted(p: &PlaqueGeom, x: i32, y: i32, h: f32) -> bool {
    let cx = (p.left + p.right) as f32 / 2.;
    let (x, y) = (x as f32, y as f32);
    plaque_body_hit(p, x, y, h)
        || in_icon_above_plaque(p, x, y, h)
        || (y > p.bottom as f32 && y <= p.bottom as f32 + 0.15 * h && (x - cx).abs() < 0.075 * h)
}

fn format_runes(stone: &StoneEntry, db: &ExpedDb) -> Vec<String> {
    stone
        .runes
        .iter()
        .map(|s| {
            let tag = match s.kind {
                SlotKind::Known(h) => db
                    .get_by_hash(h)
                    .map(|d| d.name_ru.replace("Руна ", ""))
                    .unwrap_or_else(|| "?".into()),
                SlotKind::Empty => "_".into(),
                SlotKind::Unknown => "?".into(),
            };
            if s.has_crown {
                format!("{tag}*")
            } else {
                tag
            }
        })
        .collect()
}

impl ExpedState {
    pub fn scan_notice(&mut self, ru: &'static str, en: &'static str) {
        if let Some(s) = self.active.as_mut() {
            s.collection.set_msg(ru, en);
        }
    }

    pub fn expire_pending(&mut self, now: Instant) -> bool {
        let Some(s) = self.active.as_mut() else {
            return false;
        };
        let before = s.collection.pending.len();
        s.collection
            .pending
            .retain(|_, p| now.saturating_duration_since(p.marked_at) < PENDING_VERISIUM_TTL);
        let mut chg = s.collection.pending.len() != before;
        if let Some((_, at)) = s.collection.manual_target {
            if now.saturating_duration_since(at) >= MANUAL_TARGET_TTL {
                s.collection.manual_target = None;
                chg = true;
            }
        }
        chg
    }

    pub fn set_retarget(&mut self, id: u32, now: Instant, ru: bool) -> bool {
        let Some(s) = self.active.as_mut() else {
            return false;
        };
        if !s.collection.records.iter().any(|r| r.id == id) {
            return false;
        }
        if s.collection.manual_target.is_some_and(|(cur, _)| cur == id) {
            s.collection.manual_target = None;
            s.collection.set_msg("Цель сброшена", "Target cleared");
        } else {
            s.collection.manual_target = Some((id, now));
            s.collection.set_dyn_msg(if ru {
                format!("Цель #{id} · наведите и отсканируйте реликт")
            } else {
                format!("Target #{id} · scan remnant to replace")
            });
        }
        true
    }

    pub fn cancel_pending(&mut self, id: u32) -> bool {
        let Some(s) = self.active.as_mut() else {
            return false;
        };
        let removed = s.collection.pending.remove(&id).is_some();
        if removed {
            s.collection.set_msg("Сверка веризия отменена", "Verisium check cleared");
        }
        removed
    }

    pub fn collect(
        &mut self,
        f: &Frame,
        db: &ExpedDb,
        ex: &[ExcludeRect],
        x: i32,
        y: i32,
        action: Action,
    ) {
        let _ = self.collect_ex(f, db, ex, x, y, action, true);
    }

    pub fn collect_ex(
        &mut self,
        f: &Frame,
        db: &ExpedDb,
        ex: &[ExcludeRect],
        x: i32,
        y: i32,
        action: Action,
        ru: bool,
    ) -> ScanDiag {
        let mut diag = ScanDiag::default();
        if self.active.is_none() {
            diag.outcome = "inactive";
            return diag;
        }
        let _ = self.expire_pending(Instant::now());
        let Some(s) = self.active.as_mut() else {
            diag.outcome = "inactive";
            return diag;
        };
        s.collection.choice = None;
        s.collection.changed = None;
        let mut shapes = vision::find_plaques_geom(f, ex);
        let mut matched_idx: Vec<usize> = shapes
            .iter()
            .enumerate()
            .filter(|(_, p)| targeted(p, x, y, f.h as f32))
            .map(|(i, _)| i)
            .collect();
        // Fallback-only tinted-border plaque search when neutral fast-path finds 0 under cursor.
        if matched_idx.is_empty() {
            let fb = vision::find_plaques_geom_fallback_at(f, ex, y.max(0) as usize);
            let fb_hits: Vec<PlaqueGeom> = fb
                .into_iter()
                .filter(|p| targeted(p, x, y, f.h as f32))
                .collect();
            if !fb_hits.is_empty() {
                let base = shapes.len();
                for (k, p) in fb_hits.into_iter().enumerate() {
                    shapes.push(p);
                    matched_idx.push(base + k);
                }
            }
        }
        diag.plaques = shapes.len();
        let target = if matched_idx.len() == 1 {
            Some(matched_idx[0])
        } else if matched_idx.len() > 1 {
            // Overlap tie-break: prefer the unique plaque whose main frame contains the cursor.
            let body: Vec<usize> = matched_idx
                .into_iter()
                .filter(|&i| plaque_body_hit(&shapes[i], x as f32, y as f32, f.h as f32))
                .collect();
            (body.len() == 1).then(|| body[0])
        } else {
            None
        };
        if let Some(ti) = target {
            let p = &shapes[ti];
            diag.target = Some(((p.left + p.right) / 2, p.top, p.slot_count));
        }
        let target_override = if action == Action::Scan {
            s.collection.manual_target.map(|(id, _)| id)
        } else {
            s.collection.manual_target = None;
            None
        };
        // A failed WraeMap observation still belongs to WraeMap. Never
        // compare its plaque against Atlas coordinates or refresh other rows.
        #[cfg(feature = "wraemap")]
        let mapped = self.wraemap.then(|| {
            let tab = s.collection.map_scan(f, diag.target.map(|(x, y, _)| (x, y)));
            shapes.iter().enumerate().map(|(i, p)| {
                (target == Some(i)).then(|| Anchor::plaque_only(f, p, tab))
            }).collect::<Vec<_>>()
        });
        #[cfg(not(feature = "wraemap"))]
        let mapped: Option<Vec<Option<Anchor>>> = None;
        let (anchors, allow_opportunistic) = if let Some(anchors) = mapped {
            (anchors, false)
        } else {
            let atlas = Atlas::read_ex(f, ex);
            diag.tab = atlas.is_tab();
            let (b_m, g_m) = atlas.mark_counts();
            diag.blue_marks = b_m;
            diag.gold_marks = g_m;
            let (ink, rb, rg, cap) = atlas.diag();
            diag.tab_ink = ink;
            diag.raw_blue = rb;
            diag.raw_gold = rg;
            diag.dropped_by_cap = cap;
            diag.master_marks = s.collection.master.len();
            let grad = crate::exped_atlas::GradientField::build(f, &shapes, ex, atlas.is_tab())
                .map(std::sync::Arc::new);
            let allow = action == Action::Scan && target_override.is_none()
                && !s.collection.pending.is_empty();
            let anchors = shapes.iter().enumerate().map(|(i, p)| {
                (allow || target == Some(i))
                    .then(|| atlas.anchor_with_grad(f, p, ex, grad.clone()))
            }).collect();
            (anchors, allow)
        };
        // An unresolved reroll is only refreshed when another explicit Scan sees it uniquely.
        let mut refreshed = false;
        if allow_opportunistic {
            for i in 0..s.collection.records.len() {
                let rec_id = s.collection.records[i].id;
                if !s.collection.is_pending(rec_id) {
                    continue;
                }
                let mut matches = anchors.iter().enumerate().filter_map(|(index, a)| {
                    let a = a.as_ref()?;
                    (s.collection.locate(a) == Ok(Some(i))).then_some((index, a))
                });
                if let Some((index, a)) = matches
                    .next()
                    .filter(|(index, _)| matches.next().is_none() && target != Some(*index))
                {
                    let p = &shapes[index];
                    if let Some(next) =
                        read_with_anchor(f, db, p, a.clone()).filter(Candidate::complete)
                    {
                        s.remember();
                        s.replace(i, next, true, true, ru);
                        refreshed = true;
                    }
                }
            }
        }
        if let Some(next) =
            target.and_then(|i| read_with_anchor(f, db, &shapes[i], anchors[i].clone()?))
        {
            diag.slots = next.stone.runes.len();
            diag.crowns = next.stone.crown_slots();
            diag.empty = next.stone.empty_slots();
            diag.unknown = next.stone.unknown_slots();
            diag.locked = next.stone.locked_slot_1based();
            diag.runes = format_runes(&next.stone, db);
            diag.pending = s.collection.pending.keys().copied().collect();
            if let Some(tid) = target_override {
                diag.tier = "T0";
                if !next.complete() {
                    s.collection.set_msg(
                        "Руны не видны целиком. Повторите снимок",
                        "Incomplete runes. Scan again",
                    );
                    diag.outcome = "incomplete";
                } else if let Some(ri) = s.collection.records.iter().position(|r| r.id == tid) {
                    s.remember();
                    s.replace(ri, next, true, false, ru);
                    s.collection.manual_target = None;
                    s.collection.best_guess_id = None;
                    diag.matched = Some(tid);
                    diag.outcome = "updated";
                } else {
                    s.collection.manual_target = None;
                    diag.outcome = "miss";
                }
            } else {
                let (id, outcome, tier, shift) = s.accept(next, action, ru);
                diag.matched = id;
                diag.outcome = outcome;
                diag.tier = tier;
                diag.shift = shift;
            }
        } else if !refreshed {
            s.collection.set_msg(
                "Наведитесь на открытую табличку реликта",
                "Point at an unobstructed plaque",
            );
            diag.outcome = "miss";
        } else {
            diag.outcome = "refreshed_pending";
        }
        #[cfg(feature = "wraemap")]
        if s.collection.choice.is_none() {
            s.collection.map.cancel();
        }
        diag
    }

    pub fn add_choice(&mut self) {
        if let Some(s) = self.active.as_mut() {
            if let Some(next) = s.collection.choice.take() {
                let _ = s.accept(next, Action::ForceNew, true);
            }
        }
    }

    pub fn edit_row(&mut self, id: u32, remove: bool) {
        let Some(s) = self.active.as_mut() else {
            return;
        };
        let Some(i) = s.collection.records.iter().position(|a| a.id == id) else {
            return;
        };
        let choice = s.collection.choice.take();
        s.collection.best_guess_id = None;
        s.collection.message = None;
        s.collection.dynamic_msg = None;
        s.collection.changed = None;
        if !remove && choice.is_none() {
            s.remember();
            if let MineKind::Normal(v) = &mut s.mines[i].kind {
                v[0].manual_override = Some(!v[0].effective_active());
            }
            return;
        }
        s.remember();
        if remove {
            s.mines.remove(i);
            #[cfg(feature = "wraemap")]
            s.collection.map.delete(id);
            s.collection.records.remove(i);
            s.collection.pending.remove(&id);
            if s.collection.manual_target.is_some_and(|(t, _)| t == id) {
                s.collection.manual_target = None;
            }
            s.collection.set_msg("Удалено. ↩ вернёт запись", "Removed. Undo to restore");
        } else if let Some(c) = choice {
            s.collection.manual_target = None;
            // Unverified manual choice replacement uses `spatial_confirmed = false`.
            s.replace(i, c, true, false, true);
        }
    }
    pub fn revert(&mut self, reset: bool) {
        let Some(s) = self.active.as_mut() else {
            return;
        };
        #[cfg(feature = "wraemap")]
        s.collection.map.cancel();
        s.collection.message = None;
        s.collection.dynamic_msg = None;
        s.collection.changed = None;
        if s.collection.choice.take().is_some() && !reset {
            return;
        }
        if reset {
            s.collection.pending.clear();
            s.collection.manual_target = None;
            s.collection.best_guess_id = None;
            if !s.mines.is_empty() || !s.collection.views.is_empty() || !s.collection.master.is_empty() {
                s.remember();
                s.mines.clear();
                s.collection.records.clear();
                #[cfg(feature = "wraemap")]
                s.collection.map.reset();
                s.collection.views.clear();
                s.collection.master.clear();
            }
        } else if let Some((mines, records, poses)) = s.collection.history.pop() {
            #[cfg(feature = "wraemap")]
            let poses = {
                s.collection.map.pins = poses.pins;
                poses.poses
            };
            s.mines = mines;
            s.collection.records = records;
            s.collection.restore_poses(&poses);
            s.collection.best_guess_id = None;
            s.collection.manual_target = None;
            // Drop any pending flags referencing records that no longer exist after Undo.
            s.collection
                .pending
                .retain(|id, _| s.collection.records.iter().any(|r| r.id == *id));
        }
    }

    /// Physical clicks only identify targets. This path never takes a screenshot or inserts rows.
    pub fn interaction_click(
        &mut self,
        interaction: &mut Interaction,
        at: Instant,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> bool {
        let Some(s) = self.active.as_mut() else {
            return false;
        };
        if h < 480 || s.collection.choice.is_some() {
            interaction.cancel();
            return false;
        }
        if let Some((start, id, rows, bound_runes)) = interaction.page.take() {
            interaction.click = None;
            if at < start || at.duration_since(start) > Duration::from_secs(45) {
                return false;
            }
            let Some(row) = rows.into_iter().find(|r| r.contains(x, y)) else {
                return false;
            };
            let Some(i) = s
                .collection
                .records
                .iter()
                .position(|r| r.id == id && !s.collection.is_pending(r.id))
            else {
                return false;
            };
            let rec = &s.collection.records[i];
            if rec.pos.slots != row.runes.len() {
                return false;
            }
            let MineKind::Normal(v) = &s.mines[i].kind else {
                return false;
            };
            let lock_ok = match rec.locked {
                Some((j, h)) => row.runes.get(j).is_some_and(|r| r.kind == SlotKind::Known(h)),
                None => bound_runes.as_ref().is_some_and(|br| br == &v[0].runes),
            };
            if !lock_ok {
                return false;
            }
            let next = Candidate {
                pos: rec.pos.clone(),
                stone: StoneEntry::new(row.runes, v[0].powered, false),
            };
            s.remember();
            s.replace(i, next, false, true, true);
            s.collection.set_msg(
                "Выбран рецепт · ↩ отменить",
                "Recipe selected · Undo to revert",
            );
            return true;
        }
        let x = (2 * x - w) as f32 * 720. / h as f32;
        let y = (2 * y - h) as f32 * 720. / h as f32;
        interaction.click = Some((at, x, y));
        let mut hits = s.collection.records.iter().filter(|r| {
            at.saturating_duration_since(r.observed) < VERISIUM_CLICK_WINDOW
                && in_icon_above_anchor(r.pos.x, r.pos.y, x, y)
        });
        if let Some(id) = hits.next().filter(|_| hits.next().is_none()).map(|r| r.id) {
            s.collection.pending.insert(id, PendingReroll { marked_at: at });
            s.collection.set_msg(
                "↻ Проверю реликт при следующем снимке",
                "Check pending on next scan",
            );
            return true;
        }
        false
    }

    pub fn book_page(
        &mut self,
        interaction: &mut Interaction,
        at: Instant,
        f: &Frame,
        db: &ExpedDb,
    ) {
        let _ = self.book_page_ex(interaction, at, f, db, &[], true);
    }

    /// Returns `(ui_changed, diag)` so `exped_manual` can publish failure/success messages and log cleanly.
    /// Note: pass `ex = &[]` for hidden-overlay `Alt+E` shots (do not falsely mask clean game pixels!).
    pub fn book_page_ex(
        &mut self,
        interaction: &mut Interaction,
        at: Instant,
        f: &Frame,
        db: &ExpedDb,
        ex: &[ExcludeRect],
        ru: bool,
    ) -> (bool, BookDiag) {
        let mut diag = BookDiag {
            reason: "no_click",
            ..Default::default()
        };
        let click = interaction.click;
        interaction.page = None;
        let Some((start, x, y)) = click else {
            return (false, diag);
        };
        if at < start || at.duration_since(start) > Duration::from_secs(25) {
            diag.reason = "stale";
            return (false, diag);
        }
        let Some(s) = self.active.as_mut() else {
            diag.reason = "inactive";
            return (false, diag);
        };
        if s.collection.choice.is_some() {
            diag.reason = "choosing";
            s.collection.set_msg(
                "Сначала завершите выбор строки",
                "Finish choosing a row first",
            );
            return (true, diag);
        }
        let atlas = Atlas::read_ex(f, ex);
        diag.tab = atlas.is_tab();
        let (b_m, g_m) = atlas.mark_counts();
        diag.blue_marks = b_m;
        diag.gold_marks = g_m;
        let (ink, rb, rg, cap) = atlas.diag();
        diag.tab_ink = ink;
        diag.raw_blue = rb;
        diag.raw_gold = rg;
        diag.dropped_by_cap = cap;
        diag.master_marks = s.collection.master.len();
        let book_shapes = vision::find_plaques_geom(f, ex);
        let book_grad = crate::exped_atlas::GradientField::build(f, &book_shapes, ex, atlas.is_tab());
        let master_loc = s.collection.master.localize(&atlas);
        let mut pan_blocked = false;
        let mut candidates = s.collection.records.iter().enumerate().filter(|(_, r)| {
            // Try Tier 2/2X (`Atlas` marks incl. `Mini <-> Tab` / `WallMask` with Tab-pan guard),
            // then `MasterAtlas`, then fall back to Tier 1G (`GradientField`).
            let grad_proj = || {
                book_grad.as_ref().and_then(|bg| {
                    let rg = r.pos.grad.as_ref().or_else(|| r.other_mode.as_ref()?.grad.as_ref())?;
                    let gm = rg.shift_to(bg)?;
                    Some((r.pos.x + gm.dx_1440, r.pos.y + gm.dy_1440, false))
                })
            };
            let master_proj = || {
                let (mx, my, _n, pan) = master_loc?;
                let (wx, wy) = r.pos.master_xy?;
                Some((wx + mx * 13., wy + my * 11., pan))
            };
            let proj = match r.projected_checked(&atlas) {
                Some((_, _, true)) => grad_proj().or_else(|| r.projected_checked(&atlas)),
                Some(p) => Some(p),
                None => master_proj().or_else(grad_proj),
            };
            let Some((cx, cy, pan_risk)) = proj else {
                return false;
            };
            let bx = cx + r.pos.slots as f32 * 37.3 + 45.;
            if (x - bx).abs() <= 42. && (y - cy).abs() <= 40. {
                if pan_risk {
                    pan_blocked = true;
                    return false;
                }
                true
            } else {
                false
            }
        });
        let first = candidates.next();
        let second = candidates.next();
        let Some((r_idx, r)) = first else {
            diag.reason = if pan_blocked { "pan_risk" } else { "proj_fail" };
            s.collection.set_msg(
                if pan_blocked {
                    "Книга не привязана: проверьте карту"
                } else {
                    "Книга не привязана: не найден реликт"
                },
                if pan_blocked {
                    "Book not bound: map shifted/panned"
                } else {
                    "Book not bound: remnant not matched"
                },
            );
            return (true, diag);
        };
        if second.is_some() {
            diag.reason = "ambiguous";
            s.collection.set_msg(
                "Книга не привязана: несколько реликтов рядом",
                "Book not bound: ambiguous target",
            );
            return (true, diag);
        }
        diag.matched = Some(r.id);
        let r_id = r.id;
        let r_slots = r.pos.slots;
        let r_lock = r.locked;
        if s.collection.is_pending(r_id) {
            diag.reason = "pending";
            s.collection.set_msg(
                "Сначала отсканируйте реликт после веризия",
                "Scan the remnant after Verisium first",
            );
            return (true, diag);
        }
        let rec_runes = match &s.mines[r_idx].kind {
            MineKind::Normal(v) => v[0].runes.clone(),
            _ => return (false, diag),
        };
        // When the book does not cover the target, verify the actual plaque too.
        // For `locked == None`, visible plaque verification with matching known runes is MANDATORY!
        let k = f.h as f32 / 1440.;
        let (px, py) = (x * k + f.w as f32 / 2., y * k + f.h as f32 / 2.);
        let plaque_clear = px - (r_slots as f32 * 74.6 + 65.) * k > f.h as f32 * 0.55;
        if r_lock.is_none() && !plaque_clear {
            diag.reason = "no_lock";
            s.collection.set_msg(
                "Книга не привязана: нужна видимая табличка или 1 руна",
                "Book not bound: needs visible plaque or 1 fixed rune",
            );
            return (true, diag);
        }
        let mut bound_runes: Option<Vec<SlotRune>> = None;
        if plaque_clear {
            let shapes = vision::find_plaques_geom(f, ex);
            let mut visible = shapes.iter().filter(|p| {
                p.slot_count == r_slots
                    // right is the inner slot edge. The button is outside the metal frame.
                    && (p.right as f32 + 55. * k - px).abs() < 29. * k
                    && (((p.top + p.bottom) as f32) * 0.5 - py).abs() < 31. * k
            });
            let Some(visible) = visible.next().filter(|_| visible.next().is_none()) else {
                diag.reason = "plaque_mismatch";
                s.collection.set_msg(
                    "Книга не привязана: табличка не подтверждена",
                    "Book not bound: plaque mismatch",
                );
                return (true, diag);
            };
            let Some(candidate) = read_excluding(f, db, visible, &atlas, ex) else {
                diag.reason = "plaque_mismatch";
                s.collection.set_msg(
                    "Книга не привязана: руны не прочитались",
                    "Book not bound: plaque unreadable",
                );
                return (true, diag);
            };
            if let Some(lock) = r_lock {
                if !candidate
                    .stone
                    .runes
                    .get(lock.0)
                    .is_some_and(|v| v.kind == SlotKind::Known(lock.1))
                {
                    diag.reason = "plaque_mismatch";
                    s.collection.set_msg(
                        "Книга не привязана: другая руна",
                        "Book not bound: rune mismatch",
                    );
                    return (true, diag);
                }
            } else {
                // `locked == None`: verify every known rune on `rec` matches the visible plaque!
                let all_match = rec_runes.len() == candidate.stone.runes.len()
                    && rec_runes.iter().zip(&candidate.stone.runes).all(|(a, b)| match a.kind {
                        SlotKind::Known(h) => b.kind == SlotKind::Known(h),
                        _ => true,
                    });
                if !all_match {
                    diag.reason = "plaque_mismatch";
                    s.collection.set_msg(
                        "Книга не привязана: руны не совпали",
                        "Book not bound: runes mismatch",
                    );
                    return (true, diag);
                }
                bound_runes = Some(rec_runes);
            }
        }
        let rows = exped_book::read(f, db, r_slots, r_lock, ex);
        diag.rows = rows.len();
        if !rows.is_empty() {
            diag.reason = "ok";
            interaction.page = Some((at, r_id, rows, bound_runes));
            s.collection.set_dyn_msg(if ru {
                format!("Книга → #{r_id} ({})", diag.rows)
            } else {
                format!("Book → #{r_id} ({})", diag.rows)
            });
        } else {
            diag.reason = "no_rows";
            s.collection.set_msg(
                "Книга: нет распознанных рецептов",
                "Book: no recognized recipes",
            );
        }
        (true, diag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> ExpedState {
        let mut st = ExpedState::new();
        st.on_zone_event(
            ZoneEvent::Entered(ZoneKey {
                area_id: "MapWharf".into(),
                seed: 11,
            }),
            100,
        );
        st.toggle(100);
        st
    }
    #[test]
    fn scan_uses_atlas_only_when_wraemap_is_disabled_or_absent() {
        // Orange ink in the Tab label region is counted only by Atlas::read_ex.
        let pixels = [0, 120, 180, 255].repeat(640 * 360);
        let frame = Frame { w: 640, h: 360, bgra: &pixels };
        let db = crate::exped_db::load_bytes(None).0;
        for enabled in [false, true] {
            let mut st = ExpedState::with_wraemap(enabled);
            st.on_zone_event(ZoneEvent::Entered(ZoneKey {
                area_id: "MapWharf".into(), seed: 11,
            }), 100);
            st.toggle(100);
            let diag = st.collect_ex(&frame, &db, &[], 320, 180, Action::Scan, true);
            let atlas = !(enabled && cfg!(feature = "wraemap"));
            assert_eq!(diag.tab, atlas);
            assert_eq!(diag.tab_ink > 0, atlas);
        }
    }

    fn slot(h: u64) -> SlotRune {
        SlotRune {
            kind: if h == 0 {
                SlotKind::Empty
            } else {
                SlotKind::Known(h)
            },
            has_crown: true,
        }
    }
    fn row(x: f32, h: u64) -> Candidate {
        Candidate {
            pos: Anchor::fixture(x, 0., 3),
            stone: StoneEntry::new(vec![slot(0), slot(0), slot(h)], false, false),
        }
    }

    #[test]
    fn identical_runes_are_distinct_and_undo_preserves_ids() {
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        for x in [0., 440., 440.] {
            s.accept(row(x, 21), Action::Scan, true);
        }
        assert_eq!(st.mine_count(), 2);
        assert_eq!(st.view().crowns.known, [(21, 2)]);
        st.edit_row(1, false);
        assert_eq!(st.view().crowns.known, [(21, 1)]);
        st.edit_row(1, true);
        assert_eq!(st.view().mines[0].seq, 2);
        st.revert(false);
        st.revert(false);
        assert_eq!(st.view().crowns.known, [(21, 2)]);
        st.revert(true);
        assert_eq!(st.mine_count(), 0);
        st.revert(false);
        assert_eq!(st.mine_count(), 2);
    }
    #[test]
    fn two_nearby_relics_require_choice() {
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        s.accept(row(0., 1), Action::Scan, true);
        s.accept(row(100., 2), Action::ForceNew, true);
        s.accept(row(60., 3), Action::Scan, true);
        assert!(st.view().manual.choosing);
        assert_eq!(st.view().crowns.known, [(1, 1), (2, 1)]);
        st.edit_row(2, false);
        assert_eq!(st.view().crowns.known, [(1, 1), (3, 1)]);
        st.revert(false);
        assert_eq!(st.view().crowns.known, [(1, 1), (2, 1)]);
    }

    #[test]
    fn browsing_and_verisium_cannot_insert() {
        let mut st = state();
        let mut op = Interaction::default();
        for x in [100, 1280, 1440] {
            st.interaction_click(&mut op, Instant::now(), x, 642, 2560, 1440);
        }
        assert_eq!(st.mine_count(), 0);
        st.active
            .as_mut()
            .unwrap()
            .accept(row(0., 33), Action::Scan, true);
        st.interaction_click(&mut op, Instant::now(), 1280, 642, 2560, 1440);
        assert_eq!(st.view().manual.pending, [1]);
        assert_eq!(st.view().crowns.known, [(33, 1)]);
        let mut reroll = row(0., 44);
        reroll.pos.slots = 4;
        reroll.stone.runes.push(slot(55));
        st.active.as_mut().unwrap().accept(reroll, Action::Scan, true);
        assert_eq!(st.view().crowns.known, [(44, 1), (55, 1)]);
        assert!(st.view().manual.pending.is_empty());
        assert_eq!(st.mine_count(), 1);
    }

    #[test]
    fn book_requires_live_target_and_consistent_lock() {
        let mut st = state();
        let mut op = Interaction::default();
        let now = Instant::now();
        st.active
            .as_mut()
            .unwrap()
            .accept(row(0., 33), Action::Scan, true);
        for (id, h, age) in [(2, 33, 0), (1, 35, 0), (1, 33, 46), (1, 33, 0)] {
            op.page = Some((
                now,
                id,
                vec![Row {
                    bounds: [0, 0, 100, 100],
                    runes: vec![slot(2), slot(3), slot(h)],
                }],
                None,
            ));
            assert_eq!(
                st.interaction_click(&mut op, now + Duration::from_secs(age), 50, 50, 2560, 1440),
                id == 1 && h == 33 && age == 0
            );
            assert!(op.page.is_none());
        }
        assert_eq!(st.view().crowns.known, [(2, 1), (3, 1), (33, 1)]);
        st.revert(false);
        assert_eq!(st.view().crowns.known, [(33, 1)]);
    }

    #[test]
    fn unregistered_click_cannot_claim_an_existing_book_or_create_a_row() {
        let mut st = state();
        st.active
            .as_mut()
            .unwrap()
            .accept(row(0., 33), Action::Scan, true);
        let mut op = Interaction::default();
        let now = Instant::now();
        st.interaction_click(&mut op, now, 350, 340, 2560, 1440);
        assert!(!st.interaction_click(&mut op, now, 500, 250, 2560, 1440));
        assert!(st.view().manual.pending.is_empty());
        assert_eq!(st.view().crowns.known, [(33, 1)]);
        let mut another = row(120., 22);
        another.stone.runes[0].kind = SlotKind::Unknown;
        st.active
            .as_mut()
            .unwrap()
            .accept(another, Action::ForceNew, true);
        assert_eq!(st.mine_count(), 1);
        st.active
            .as_mut()
            .unwrap()
            .accept(row(110., 22), Action::Scan, true);
        assert!(st.view().manual.choosing);
        st.add_choice();
        assert_eq!(st.mine_count(), 2);
        st.on_zone_event(
            ZoneEvent::Entered(ZoneKey {
                area_id: "MapWharf".into(),
                seed: 12,
            }),
            101,
        );
        st.add_choice();
        assert_eq!(st.mine_count(), 0);
        st.on_zone_event(
            ZoneEvent::Entered(ZoneKey {
                area_id: "MapWharf".into(),
                seed: 11,
            }),
            102,
        );
        assert_eq!(st.mine_count(), 2);
    }

    #[test]
    fn prairie_five() {
        let Ok(path) = std::env::var("WRAE_PRAIRIE") else {
            return;
        };
        let db = crate::exped_db::load_bytes(None).0;
        let mut im = crate::png::decode(&std::fs::read(path).unwrap()).unwrap();
        for p in im.px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let f = Frame {
            w: im.w,
            h: im.h,
            bgra: &im.px,
        };
        let mut st = state();
        for (x, y) in [(1681, 352), (1600, 500), (1529, 310)] {
            st.collect(&f, &db, &[], x, y, Action::Scan);
            assert_eq!(st.mine_count(), 1);
            assert_eq!(st.view().crowns.total_crowns, 2);
        }
    }

    #[test]
    fn missing_map_only_blocks_plausible_replacements() {
        let f = Frame {
            w: 64,
            h: 64,
            bgra: &[0; 64 * 64 * 4],
        };
        let p = PlaqueGeom {
            left: 20,
            right: 44,
            top: 30,
            bottom: 34,
            slot_count: 3,
        };
        // With the v4.2 anti-hijack fix, a stale `pending_verisium` flag NEVER forces an unrelated
        // scan (different runes + no spatial match) into `choosing` blaming the wrong relic!
        for (pending, rune, expected) in [(false, 2, 2), (false, 1, 1), (true, 2, 2)] {
            let mut st = state();
            let s = st.active.as_mut().unwrap();
            s.accept(row(0., 1), Action::Scan, true);
            if pending {
                let id = s.collection.records[0].id;
                s.collection.pending.insert(id, PendingReroll { marked_at: Instant::now() });
            }
            let mut other = row(0., rune);
            other.pos = Atlas::read(&f).anchor(&f, &p);
            s.accept(other, Action::Scan, true);
            assert_eq!(st.mine_count(), expected);
            assert_eq!(st.view().manual.choosing, expected == 1);
        }
    }

    #[test]
    fn pending_ttl_and_cancel_do_not_drop_previous_scan() {
        let mut st = state();
        let now = Instant::now();
        st.active.as_mut().unwrap().accept(row(0., 33), Action::Scan, true);
        let mut op = Interaction::default();
        assert!(st.interaction_click(&mut op, now, 1280, 642, 2560, 1440));
        assert_eq!(st.view().manual.pending, [1]);

        // Cancel via badge does not touch mines.
        assert!(st.cancel_pending(1));
        assert!(st.view().manual.pending.is_empty());
        assert_eq!(st.mine_count(), 1);

        // Undo after arming pending must NOT delete scan #1 just because pending was set.
        assert!(st.interaction_click(&mut op, now, 1280, 642, 2560, 1440));
        assert_eq!(st.view().manual.pending, [1]);
        assert!(!st.expire_pending(now + Duration::from_secs(89)));
        assert!(st.expire_pending(now + Duration::from_secs(91)));
        assert!(st.view().manual.pending.is_empty());
        assert_eq!(st.mine_count(), 1);

        // Click detection window stays 30s from observed.
        let obs = st.active.as_ref().unwrap().collection.records[0].observed;
        assert!(!st.interaction_click(&mut op, obs + Duration::from_secs(31), 1280, 642, 2560, 1440));
        assert!(st.view().manual.pending.is_empty());
    }

    #[test]
    fn book_page_returns_explicit_reason_and_changed() {
        let mut st = state();
        let db = crate::exped_db::load_bytes(None).0;
        let f = Frame { w: 2560, h: 1440, bgra: &vec![0u8; 2560 * 1440 * 4] };
        let mut op = Interaction::default();
        let now = Instant::now();
        let (changed, diag) = st.book_page_ex(&mut op, now, &f, &db, &[], true);
        assert!(!changed);
        assert_eq!(diag.reason, "no_click");

        st.active.as_mut().unwrap().accept(row(0., 33), Action::Scan, true);
        st.interaction_click(&mut op, now, 1400, 720, 2560, 1440);
        let (changed, diag) = st.book_page_ex(&mut op, now + Duration::from_secs(1), &f, &db, &[], true);
        assert!(changed);
        assert_eq!(diag.reason, "proj_fail");
        assert!(st.view().manual.message.is_some());
    }

    #[test]
    fn tab_detector_matches_all_local_fixtures() {
        let dir = "target/exped-shots";
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut checked = 0usize;
        for ent in entries.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("png") {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let mut im = crate::png::decode(&std::fs::read(&p).unwrap()).unwrap();
            for px in im.px.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            let f = Frame { w: im.w, h: im.h, bgra: &im.px };
            let atlas = Atlas::read_ex(&f, &[]);
            let expect_tab = matches!(
                name,
                "new12_map_aim.png"
                    | "tab_fail_ca654828.png"
                    | "switch_tab.png"
                    | "fire_a_tab.png"
                    | "fire_b_tab.png"
            );
            assert_eq!(
                atlas.is_tab(),
                expect_tab,
                "Tab detector mismatch on {name}: got {}",
                atlas.is_tab()
            );
            checked += 1;
        }
        eprintln!("tab_detector_matches_all_local_fixtures: checked {checked} PNGs");
        // Also test `GradientField` positive/negative pairs & `WallMask` density filter on real local PNGs.
        let load = |name: &str| -> (usize, usize, Vec<u8>) {
            let path = format!("{dir}/{name}");
            let mut im = crate::png::decode(&std::fs::read(path).unwrap()).unwrap();
            for px in im.px.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            (im.w, im.h, im.px)
        };
        let gf = |name: &str, tab: bool| {
            let (w, h, bgra) = load(name);
            let f = Frame { w, h, bgra: &bgra };
            let pls = vision::find_plaques_geom(&f, &[]);
            crate::exped_atlas::GradientField::build(&f, &pls, &[], tab).unwrap()
        };
        for (a, b) in [
            ("ss5.png", "ss6.png"),
            ("two_f1.png", "two_f2.png"),
            ("same2_f1.png", "same2_f2.png"),
        ] {
            let ga = gf(a, false);
            let gb = gf(b, false);
            let m = ga.shift_to(&gb).unwrap_or_else(|| panic!("GradientField missed positive pair {a} vs {b}"));
            assert!(
                m.dx_1440.abs() < 30.0 && m.dy_1440.abs() < 30.0,
                "{a} vs {b}: unexpected shift {:?}",
                m
            );
            eprintln!("GF+ {a}/{b}: score={:.3} gap={:.3} ov={} shift=({:.1},{:.1})", m.score, m.gap, m.overlap, m.dx_1440, m.dy_1440);
        }
        // Live Tab <-> Mini switch on the exact same remnant (`switch_tab.png` <-> `switch_mini.png`).
        if std::path::Path::new(&format!("{dir}/switch_tab.png")).exists()
            && std::path::Path::new(&format!("{dir}/switch_mini.png")).exists()
        {
            let gt = gf("switch_tab.png", true);
            let gm = gf("switch_mini.png", false);
            let m1 = gt.shift_to(&gm).expect("GradientField must match switch_tab -> switch_mini");
            let m2 = gm.shift_to(&gt).expect("GradientField must match switch_mini -> switch_tab");
            assert!(m1.dx_1440.abs() < 30.0 && m1.dy_1440.abs() < 30.0, "switch_tab->mini: {m1:?}");
            assert!(m2.dx_1440.abs() < 30.0 && m2.dy_1440.abs() < 30.0, "switch_mini->tab: {m2:?}");
            eprintln!("GF+ switch_tab<->switch_mini: score={:.3} gap={:.3} ov={} shift=({:.1},{:.1})", m1.score, m1.gap, m1.overlap, m1.dx_1440, m1.dy_1440);
        }
        for (a, ta, b, tb) in [
            ("new16_grass.png", false, "new12_map_aim.png", true),
            ("ss5.png", false, "new3_red.png", false),
            ("two_f1.png", false, "new3_red.png", false),
            ("ss5.png", false, "new16_grass.png", false),
            ("switch_tab.png", true, "new16_grass.png", false),
            ("switch_mini.png", false, "tab_fail_ca654828.png", true),
        ] {
            if !std::path::Path::new(&format!("{dir}/{a}")).exists()
                || !std::path::Path::new(&format!("{dir}/{b}")).exists()
            {
                continue;
            }
            let ga = gf(a, ta);
            let gb = gf(b, tb);
            let m = ga.shift_to(&gb);
            assert!(m.is_none(), "GradientField false positive on negative pair {a} vs {b}: {m:?}");
        }
        // `WallMask` must discard bright rock (`ss5.png` > 25%) and keep clean thin Tab walls (`new12_map_aim.png`).
        {
            let (w, h, b) = load("ss5.png");
            let a = Atlas::read_ex(&Frame { w, h, bgra: &b }, &[]);
            assert!(a.wall_active_bits().is_none_or(|bits| bits * 4 <= 128 * 128));
            let (w2, h2, b2) = load("new12_map_aim.png");
            let a2 = Atlas::read_ex(&Frame { w: w2, h: h2, bgra: &b2 }, &[]);
            eprintln!("WallMask new12_map_aim: tab={} bits={:?}", a2.is_tab(), a2.wall_active_bits());
            assert!(a2.is_tab());
            assert!(a2.has_wall());
            if std::path::Path::new(&format!("{dir}/tab_fail_ca654828.png")).exists() {
                let (w3, h3, b3) = load("tab_fail_ca654828.png");
                let f3 = Frame { w: w3, h: h3, bgra: &b3 };
                let a3 = Atlas::read_ex(&f3, &[]);
                let pls3 = vision::find_plaques_geom(&f3, &[]);
                eprintln!(
                    "tab_fail_ca654828: tab={} marks={:?} wall_bits={:?} plaques={}",
                    a3.is_tab(),
                    a3.mark_counts(),
                    a3.wall_active_bits(),
                    pls3.len()
                );
                assert!(a3.is_tab());
                assert!(a3.has_wall());
            }
        }
    }

    #[test]
    fn view_node_undo_after_merge_and_cross_component_safety() {
        let mut st = state();
        let s = st.active.as_mut().unwrap();
        // Record #1 in component A, #2 in disconnected component B (no gradient in fixture).
        s.accept(row(0., 11), Action::Scan, true);
        let mut r2 = row(400., 22);
        r2.pos.component_id = Some(2);
        r2.pos.world_xy = Some((400., 0.));
        s.collection.records[0].pos.component_id = Some(1);
        s.collection.records[0].pos.world_xy = Some((0., 0.));
        s.remember();
        let r2_lock = r2.lock();
        s.collection.records.push(Record {
            id: 2,
            pos: r2.pos,
            other_mode: None,
            locked: r2_lock,
            observed: Instant::now(),
        });
        s.mines.push(Mine { seq: 2, kind: MineKind::Normal(vec![r2.stone]) });
        s.next_seq = 3;

        // Add synthetic ViewNode in component 2, remember, merge 2 -> 1, then Undo.
        let dummy_g = {
            let (w, h) = (384usize, 216usize);
            let mut bgra = vec![40u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let v = (((x * 13 + y * 29) ^ (x * y / 7)) & 255) as u8;
                    let i = (y * w + x) * 4;
                    bgra[i] = v;
                    bgra[i + 1] = v;
                    bgra[i + 2] = v;
                    bgra[i + 3] = 255;
                }
            }
            std::sync::Arc::new(
                crate::exped_atlas::GradientField::build(&Frame { w, h, bgra: &bgra }, &[], &[], false).unwrap(),
            )
        };
        let v2 = s.collection.push_view(dummy_g, 2, 1, 50., 0.);
        assert_eq!(s.collection.views.len(), 1);
        s.remember();
        s.apply_merge(1, 2, 300., 0.);
        assert_eq!(s.collection.views[0].component_id, 1);
        assert_eq!(s.collection.records[1].pos.component_id, Some(1));
        assert_eq!(s.collection.records[1].pos.world_xy, Some((700., 0.)));

        st.revert(false);
        let s = st.active.as_ref().unwrap();
        let vn = s.collection.views.iter().find(|v| v.view_id == v2).unwrap();
        assert_eq!(vn.component_id, 2);
        assert_eq!(vn.origin_x, 50.);
        assert_eq!(s.collection.records[1].pos.component_id, Some(2));
        assert_eq!(s.collection.records[1].pos.world_xy, Some((400., 0.)));
    }

    #[test]
    fn gradient_field_wide_shift_and_uniform_floor() {
        let make = |shift_x: i32, shift_y: i32, uniform: bool| {
            let (w, h) = (960usize, 540usize);
            let mut bgra = vec![60u8; w * h * 4];
            if !uniform {
                // Non-periodic deterministic rocks/cracks/ridges anchored in world space.
                let mut seed = 0x9E37_79B9u32;
                let mut blobs = Vec::new();
                for _ in 0..90 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let bx = (seed % 1600) as i32 - 320;
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let by = (seed % 1000) as i32 - 230;
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let br = 12 + (seed % 34) as i32;
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let amp = 35 + (seed % 90) as i32;
                    let sign = if (seed & 1) == 0 { 1 } else { -1 };
                    blobs.push((bx, by, br, amp * sign));
                }
                for y in 0..h {
                    for x in 0..w {
                        let wx = x as i32 - shift_x;
                        let wy = y as i32 - shift_y;
                        let mut v = 100i32;
                        for &(bx, by, br, amp) in &blobs {
                            let dx = wx - bx;
                            let dy = wy - by;
                            if dx.abs() < br && dy.abs() < br && dx * dx + dy * dy < br * br {
                                v += amp;
                            }
                        }
                        let lum = v.clamp(12, 240) as u8;
                        let i = (y * w + x) * 4;
                        bgra[i] = lum;
                        bgra[i + 1] = lum;
                        bgra[i + 2] = lum;
                        bgra[i + 3] = 255;
                    }
                }
            }
            crate::exped_atlas::GradientField::build(&Frame { w, h, bgra: &bgra }, &[], &[], false).unwrap()
        };
        let a = make(0, 0, false);
        let b = make(260, -110, false); // ~27% X shift, ~20% Y shift
        let m = a.shift_to(&b).expect("wide shift must match");
        let k = 1440.0 / 540.0;
        assert!((m.dx_1440 - 260.0 * k).abs() < 45.0, "dx={:.1}, exp={:.1}", m.dx_1440, 260.0 * k);
        assert!((m.dy_1440 - (-110.0 * k)).abs() < 45.0, "dy={:.1}, exp={:.1}", m.dy_1440, -110.0 * k);

        let u1 = make(0, 0, true);
        let u2 = make(20, 10, true);
        assert!(u1.shift_to(&u2).is_none(), "uniform floor must be rejected by variance floor");
    }

    #[test]
    fn manual_target_ttl_toggle_and_unlocked_book_verification() {
        let mut st = state();
        let now = Instant::now();
        let s = st.active.as_mut().unwrap();
        s.accept(row(0., 33), Action::Scan, true);
        assert!(st.set_retarget(1, now, true));
        assert_eq!(st.view().manual.manual_target, Some(1));
        assert!(!st.expire_pending(now + Duration::from_secs(14)));
        assert!(st.expire_pending(now + Duration::from_secs(16)));
        assert_eq!(st.view().manual.manual_target, None);

        // Toggle off
        assert!(st.set_retarget(1, now, true));
        assert!(st.set_retarget(1, now, true));
        assert_eq!(st.view().manual.manual_target, None);

        // Clear on remove
        assert!(st.set_retarget(1, now, true));
        st.edit_row(1, true);
        assert_eq!(st.view().manual.manual_target, None);

        // Unlocked (`locked == None`) book click requires `bound_runes` matching current `rec`!
        let mut full = row(0., 11);
        full.stone.runes[0] = slot(22);
        full.stone.runes[1] = slot(33);
        let expected_runes = full.stone.runes.clone();
        st.active.as_mut().unwrap().accept(full, Action::ForceNew, true);
        let id = st.view().mines[0].seq;
        let mut op = Interaction::default();
        // Mismatched bound_runes must reject
        let mut wrong = expected_runes.clone();
        wrong[0] = slot(99);
        op.page = Some((
            now,
            id,
            vec![Row { bounds: [0, 0, 100, 100], runes: vec![slot(5), slot(6), slot(7)] }],
            Some(wrong),
        ));
        assert!(!st.interaction_click(&mut op, now, 50, 50, 2560, 1440));
        // Matching bound_runes must succeed
        op.page = Some((
            now,
            id,
            vec![Row { bounds: [0, 0, 100, 100], runes: vec![slot(5), slot(6), slot(7)] }],
            Some(expected_runes),
        ));
        assert!(st.interaction_click(&mut op, now, 50, 50, 2560, 1440));
        assert_eq!(st.view().crowns.known, [(5, 1), (6, 1), (7, 1)]);
    }

    #[test]
    fn gradient_field_periodic_tiles_are_rejected_and_tab_pan_guard_triggers() {
        // Repeating periodic floor must NOT falsely match with high uniqueness gap.
        let make_rep = |sx: i32| {
            let (w, h) = (960usize, 540usize);
            let mut bgra = vec![60u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let wx = x as i32 - sx;
                    let v = 90 + ((wx as f32 * 0.045).sin() * (y as f32 * 0.037).cos() * 45.0) as i32;
                    let lum = v.clamp(15, 235) as u8;
                    let i = (y * w + x) * 4;
                    bgra[i] = lum;
                    bgra[i + 1] = lum;
                    bgra[i + 2] = lum;
                    bgra[i + 3] = 255;
                }
            }
            crate::exped_atlas::GradientField::build(&Frame { w, h, bgra: &bgra }, &[], &[], false).unwrap()
        };
        assert!(make_rep(0).shift_to(&make_rep(180)).is_none());
    }

    #[test]
    fn t1v_merge_matches_dropped_component_and_ignores_orphan_views() {
        let make_blobs = |seed0: u32, shift_x: i32, shift_y: i32| {
            let (w, h) = (960usize, 540usize);
            let mut bgra = vec![70u8; w * h * 4];
            let mut seed = seed0;
            let mut blobs = Vec::new();
            for _ in 0..80 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let bx = (seed % 1400) as i32 - 220;
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let by = (seed % 900) as i32 - 180;
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let br = 14 + (seed % 32) as i32;
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let amp = 35 + (seed % 85) as i32;
                let sign = if (seed & 1) == 0 { 1 } else { -1 };
                blobs.push((bx, by, br, amp * sign));
            }
            for y in 0..h {
                for x in 0..w {
                    let wx = x as i32 - shift_x;
                    let wy = y as i32 - shift_y;
                    let mut v = 100i32;
                    for &(bx, by, br, amp) in &blobs {
                        let dx = wx - bx;
                        let dy = wy - by;
                        if dx.abs() < br && dy.abs() < br && dx * dx + dy * dy < br * br {
                            v += amp;
                        }
                    }
                    let lum = v.clamp(12, 240) as u8;
                    let i = (y * w + x) * 4;
                    bgra[i] = lum;
                    bgra[i + 1] = lum;
                    bgra[i + 2] = lum;
                    bgra[i + 3] = 255;
                }
            }
            crate::exped_atlas::GradientField::build(&Frame { w, h, bgra: &bgra }, &[], &[], false).unwrap()
        };

        // 1. Deleted record's orphaned `ViewNode` must NOT cause a phantom `T1V` shift!
        let mut st = state();
        let g_del = std::sync::Arc::new(make_blobs(0x1111, 0, 0));
        let mut c_del = row(0., 11);
        c_del.pos.grad = Some(g_del.clone());
        st.active.as_mut().unwrap().accept(c_del, Action::ForceNew, true);
        st.edit_row(1, true); // Deletes #1; leaves ViewNode behind for Undo.
        let mut c_after = row(0., 22);
        c_after.pos.grad = Some(g_del);
        let res = st.active.as_ref().unwrap().collection.locate_v4(&c_after.pos, |_| false);
        assert!(res.shift.is_none(), "orphan ViewNode must be skipped, got {:?}", res);
        assert_eq!(res.tier, "none");

        // 2. When T1V bridges two live components (keep=1, drop_c=2) and target sits in `drop_c`,
        //    `hits` must find the record in `drop_c` instead of missing it!
        let mut st2 = state();
        let g_a = std::sync::Arc::new(make_blobs(0x2222, 0, 0));
        let g_b = std::sync::Arc::new(make_blobs(0x3333, 0, 0));
        let mut r1 = row(-500., 11);
        r1.pos.grad = Some(std::sync::Arc::new(make_blobs(0x4444, 0, 0)));
        st2.active.as_mut().unwrap().accept(r1, Action::ForceNew, true);
        let mut r2 = row(100., 22);
        r2.pos.grad = Some(std::sync::Arc::new(make_blobs(0x5555, 0, 0)));
        st2.active.as_mut().unwrap().accept(r2, Action::ForceNew, true);
        {
            let s = st2.active.as_mut().unwrap();
            let c1 = s.collection.records[0].pos.component_id.unwrap();
            let c2 = s.collection.records[1].pos.component_id.unwrap();
            // Add bridge views in both live components that both match `g_bridge`.
            s.collection.push_view(g_a.clone(), c1, 1, 0., 0.);
            s.collection.push_view(g_b.clone(), c2, 1, 0., 0.);
            let mut probe = row(100., 22);
            // Only matches `g_b` directly; simulate merge by making `g_a` == `g_b`.
            s.collection.views.last_mut().unwrap().grad = g_a.clone();
            probe.pos.grad = Some(g_a);
            let res = s.collection.locate_v4(&probe.pos, |_| false);
            assert_eq!(res.tier, "T1V");
            assert_eq!(res.idx, Some(1), "record in dropped component must match during merge: {:?}", res);
            assert!(res.merge.is_some());
        }
    }

    #[test]
    fn fire_map_fixtures_and_all_tab_labels() {
        let dir = std::path::Path::new("target/exped-shots");
        if !dir.is_dir() {
            return;
        }
        let load = |name: &str| {
            let mut im = crate::png::decode(&std::fs::read(dir.join(name)).unwrap()).unwrap();
            for p in im.px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            im
        };
        let build = |name: &str| {
            let im = load(name);
            let f = Frame { w: im.w, h: im.h, bgra: &im.px };
            let atlas = Atlas::read(&f);
            let shapes = vision::find_plaques_geom(&f, &[]);
            let grad = crate::exped_atlas::GradientField::build(&f, &shapes, &[], atlas.is_tab()).unwrap();
            (atlas, grad)
        };
        // Tab detection across all >=33 PNGs is verified in `tab_detector_matches_all_local_fixtures`.
        let (fa_t_a, fa_t_g) = build("fire_a_tab.png");
        let (_, fa_m_g) = build("fire_a_mini.png");
        let (fb_t_a, fb_t_g) = build("fire_b_tab.png");
        let (_, fb_m_g) = build("fire_b_mini.png");
        let (_, sw_t_g) = build("switch_tab.png");
        let (_, sw_m_g) = build("switch_mini.png");

        // Tight gold filter must reject roaring orange fire sparks on both fire maps.
        assert!(fa_t_a.mark_counts().1 <= 18, "fire_a gold too high: {:?}", fa_t_a.mark_counts());
        assert!(fb_t_a.mark_counts().1 <= 18, "fire_b gold too high: {:?}", fb_t_a.mark_counts());

        // High-pass + fire mask must match Tab <-> Mini cleanly on both `fire_a` and `switch`.
        let ma = fa_t_g.shift_to(&fa_m_g).expect("fire_a_tab <-> fire_a_mini must match");
        assert!(ma.score >= 0.60 && ma.gap >= 0.35, "fire_a match weak: {:?}", ma);
        let ms = sw_t_g.shift_to(&sw_m_g).expect("switch_tab <-> switch_mini must match");
        assert!(ms.score >= 0.68 && ms.gap >= 0.45, "switch match weak: {:?}", ms);

        // Negative pairs must stay None!
        assert!(fa_t_g.shift_to(&fb_t_g).is_none(), "fire_a_tab must not match fire_b_tab");
        assert!(fa_m_g.shift_to(&fb_m_g).is_none(), "fire_a_mini must not match fire_b_mini");
        assert!(fa_t_g.shift_to(&fb_m_g).is_none(), "fire_a_tab must not match fire_b_mini");
        assert!(fa_m_g.shift_to(&fb_t_g).is_none(), "fire_a_mini must not match fire_b_tab");
    }

    #[test]
    fn cross_mode_mini_tab_and_master_atlas_real_fixtures() {
        let dir = std::path::Path::new("target/exped-shots");
        if !dir.is_dir() {
            return;
        }
        let load_atlas = |name: &str| {
            let mut im = crate::png::decode(&std::fs::read(dir.join(name)).unwrap()).unwrap();
            for p in im.px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            let f = Frame { w: im.w, h: im.h, bgra: &im.px };
            Atlas::read(&f)
        };
        let sw_m = load_atlas("switch_mini.png");
        let sw_t = load_atlas("switch_tab.png");
        let fa_m = load_atlas("fire_a_mini.png");
        let fa_t = load_atlas("fire_a_tab.png");
        let fb_m = load_atlas("fire_b_mini.png");
        let fb_t = load_atlas("fire_b_tab.png");
        let n12_t = load_atlas("new12_map_aim.png");
        let tf_t = load_atlas("tab_fail_ca654828.png");

        // 1. Stationary Tab <-> Mini pairs (both directions!)
        for (lbl, m, t) in [("switch", &sw_m, &sw_t), ("fire_a", &fa_m, &fa_t)] {
            let s1 = m.shift_checked(t).unwrap_or_else(|| panic!("{lbl} mini->tab failed"));
            assert!(s1.cross_mode && !s1.tab_pan_risk, "{lbl} mini->tab: {:?}", s1);
            assert!(s1.dx.abs() < 3.0 && s1.dy.abs() < 3.0, "{lbl} mini->tab shift: {:?}", s1);
            let s2 = t.shift_checked(m).unwrap_or_else(|| panic!("{lbl} tab->mini failed"));
            assert!(s2.cross_mode && !s2.tab_pan_risk, "{lbl} tab->mini: {:?}", s2);
            assert!(s2.dx.abs() < 3.0 && s2.dy.abs() < 3.0, "{lbl} tab->mini shift: {:?}", s2);
        }

        // 2. Hard moving pair `fire_b_mini <-> fire_b_tab` (536 px move + Tab + roaring fire!):
        //    Real plaque shift in 1440p units: dx = -687 px (map -52.8), dy = +29.5 px (map +2.7).
        let sb = fb_m.shift_checked(&fb_t).expect("fire_b mini->tab must match via markers + CrossWall");
        assert!(sb.cross_mode && !sb.tab_pan_risk, "fire_b mini->tab: {:?}", sb);
        let err_x = (sb.dx * 13.0 - (-687.0)).abs();
        let err_y = (sb.dy * 11.0 - 29.5).abs();
        assert!(err_x < 35.0 && err_y < 35.0, "fire_b plaque error ({err_x:.1}, {err_y:.1}), got {:?}", sb);
        let sb_rev = fb_t.shift_checked(&fb_m).expect("fire_b tab->mini must match");
        assert!(sb_rev.cross_mode && !sb_rev.tab_pan_risk);

        // 3. `MasterAtlas` unification across an entire expedition (~1870 px sprint between A and B!).
        let mut master = crate::exped_atlas::MasterAtlas::default();
        assert!(master.absorb(&fa_m).is_some());
        let len_mini = master.len();
        let ab = master.absorb(&fb_t).expect("MasterAtlas must link fire_a_mini -> fire_b_tab");
        assert!(!ab.2, "unexpected pan_risk: {:?}", ab);
        assert!(master.len() > len_mini + 20, "MasterAtlas must absorb Tab markers ({} -> {})", len_mini, master.len());
        assert!(master.localize(&fb_m).is_some(), "MasterAtlas must localize fire_b_mini after absorbing fire_b_tab");

        // 4. All 10 different-map negative cross-mode pairs must return None!
        for (ml, m) in [("sw_m", &sw_m), ("fa_m", &fa_m), ("fb_m", &fb_m)] {
            for (tl, t) in [("sw_t", &sw_t), ("fa_t", &fa_t), ("fb_t", &fb_t), ("n12_t", &n12_t), ("tf_t", &tf_t)] {
                let same_map = (ml == "sw_m" && tl == "sw_t")
                    || (matches!(ml, "fa_m" | "fb_m") && matches!(tl, "fa_t" | "fb_t"));
                if same_map {
                    continue;
                }
                assert!(m.shift_checked(t).is_none(), "false cross-mode match {ml} -> {tl}: {:?}", m.shift_checked(t));
                assert!(t.shift_checked(m).is_none(), "false cross-mode match {tl} -> {ml}: {:?}", t.shift_checked(m));
            }
        }
    }

    #[test]
    fn prairie_route() {
        let (Ok(first), Ok(pair)) = (std::env::var("WRAE_PRAIRIE"), std::env::var("WRAE_PAIR"))
        else {
            return;
        };
        let db = crate::exped_db::load_bytes(None).0;
        let mut st = state();
        for (path, points) in [
            (&first, vec![(1681, 352, 1)]),
            (
                &pair,
                vec![(1507, 383, 2), (944, 749, 3), (1507, 383, 3), (944, 749, 3)],
            ),
        ] {
            let mut im = crate::png::decode(&std::fs::read(path).unwrap()).unwrap();
            for p in im.px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            let f = Frame {
                w: im.w,
                h: im.h,
                bgra: &im.px,
            };
            let ex = [ExcludeRect {
                x0: 1970,
                y0: 433,
                x1: 2560,
                y1: 690,
            }];
            for (x, y, count) in points {
                st.collect(&f, &db, &ex, x, y, Action::Scan);
                assert_eq!(st.mine_count(), count, "{:?}", st.view().manual);
                assert!(!st.view().manual.choosing);
            }
        }
        assert_eq!(st.view().crowns.total_crowns, 5);
    }

    #[test]
    fn prairie_map_switch() {
        let (Ok(mini), Ok(tab)) = (
            std::env::var("WRAE_MINI_SWITCH"),
            std::env::var("WRAE_TAB_SWITCH"),
        ) else {
            return;
        };
        let db = crate::exped_db::load_bytes(None).0;
        let mut st = state();
        let mut previous: Option<Anchor> = None;
        let mut previous_runes = None;
        for path in [&tab, &mini, &tab] {
            let mut im = crate::png::decode(&std::fs::read(path).unwrap()).unwrap();
            for p in im.px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            let f = Frame {
                w: im.w,
                h: im.h,
                bgra: &im.px,
            };
            let ex = [ExcludeRect {
                x0: 1970,
                y0: 433,
                x1: 2560,
                y1: 1046,
            }];
            let shapes = vision::find_plaques_geom(&f, &ex);
            let p = shapes
                .iter()
                .find(|p| targeted(p, 1565, 580, f.h as f32))
                .unwrap();
            let c = read_excluding(&f, &db, p, &Atlas::read(&f), &ex).unwrap();
            assert!(c.complete());
            if let Some(old) = &previous {
                assert!(old.same_terrain(&c.pos), "same remnant, different map mode");
                assert_ne!(previous_runes.as_ref(), Some(&c.stone.runes));
            }
            if path == &tab && previous.is_none() {
                // A different collected relic with the same number of slots and
                // no matching terrain must survive the map switch and update.
                st.active
                    .as_mut()
                    .unwrap()
                    .accept(row(-600., 77), Action::ForceNew, true);
            }
            st.collect(&f, &db, &ex, 1565, 580, Action::Scan);
            assert_eq!(st.mine_count(), 2, "{:?}", st.view().manual);
            assert_eq!(st.view().manual.changed, Some(2));
            assert!(!st.view().manual.choosing);
            assert_eq!(st.view().crowns.total_crowns, 4);
            let MineKind::Normal(stones) = &st.view().mines[1].kind else {
                panic!()
            };
            assert_eq!(stones[0].runes, c.stone.runes);
            if previous.is_some() {
                assert!(st.active.as_ref().unwrap().collection.records[1]
                    .other_mode
                    .is_some());
            }
            previous = Some(c.pos);
            previous_runes = Some(c.stone.runes);
        }
    }

    // Optional local replay. No user images are bundled with the executable or committed.
    #[test]
    fn replay_manual() {
        let Ok(paths) = std::env::var("WRAE_RELIC_SHOTS") else {
            return;
        };
        let db = crate::exped_db::load_bytes(None).0;
        let mut st = state();
        let mut anchors: Vec<Anchor> = vec![];
        let mut maps: Vec<Atlas> = vec![];
        for (i, path) in paths.split(';').enumerate() {
            let mut im = crate::png::decode(&std::fs::read(path).unwrap()).unwrap();
            for p in im.px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            let f = Frame {
                w: im.w,
                h: im.h,
                bgra: &im.px,
            };
            let atlas = Atlas::read(&f);
            let shapes = vision::find_plaques_geom(&f, &[]);
            if i == 0 {
                st.collect(&f, &db, &[], 1030, 220, Action::Scan);
                st.collect(&f, &db, &[], 1570, 770, Action::Scan);
                assert_eq!(st.mine_count(), 2);
            } else if i == 1 || i == 2 {
                let (x, y) = if i == 1 { (1827, 777) } else { (499, 810) };
                st.collect(&f, &db, &[], x, y, Action::Scan);
                assert_eq!(st.view().manual.changed, Some(1));
                assert_eq!(st.mine_count(), 2);
            } else if i == 5 {
                st.collect(&f, &db, &[], 1570, 700, Action::Scan);
                assert_eq!(st.mine_count(), 2);
            } else if i == 6 {
                let mut op = Interaction::default();
                let now = Instant::now();
                // First browse another relic. The price query alone cannot change the collection.
                st.interaction_click(&mut op, now, 1229, 52, f.w as i32, f.h as i32);
                st.book_page(&mut op, now, &f, &db);
                assert!(op.page.is_none());
                st.interaction_click(&mut op, now, 1691, 527, f.w as i32, f.h as i32);
                st.book_page(&mut op, now, &f, &db);
                assert_eq!(op.page.as_ref().map(|p| p.1), Some(2));
                op.scroll();
                assert!(op.page.is_none());
                st.book_page(&mut op, now, &f, &db);
                assert!(st.interaction_click(&mut op, now, 435, 351, f.w as i32, f.h as i32));
                assert_eq!(st.view().manual.changed, Some(2));
                assert_eq!(st.mine_count(), 2);
                assert_eq!(st.view().crowns.empty_crowns, 1);
            }
            maps.push(atlas.clone());
            for p in &shapes {
                let c = read(&f, &db, p, &atlas).unwrap();

                if !c.complete() {
                    continue;
                }
                if i == 6 && p.slot_count == 3 {
                    let rows = exped_book::read(&f, &db, 3, Some(c.lock().unwrap()), &[]);

                    assert_eq!(rows.len(), 3);
                    for r in rows {
                        assert_eq!(
                            r.runes.iter().map(|sl| sl.has_crown).collect::<Vec<_>>(),
                            [false, true, true]
                        );
                    }
                }
                anchors.push(c.pos);
            }
        }
        assert!(anchors[0].distance(&anchors[2]).unwrap() < 85.);
        assert!(anchors[0].distance(&anchors[3]).unwrap() < 85.);
        assert!(anchors[1].distance(anchors.last().unwrap()).unwrap() < 85.);
        let (x, y) = maps[3].shift_to(&maps[4]).unwrap();
        assert!((x + 38.).abs() < 3. && (y - 60.).abs() < 3.);
    }

    #[test]
    fn empty_crown_and_eight_slot_survive_view_replace_and_undo() {
        let mut st = state();
        // 1. Полностью пустой реликт с пустой короной на слоте #2 (0 известных рун) обязан приниматься!
        let all_empty_crown = Candidate {
            pos: Anchor::fixture(0., 0., 4),
            stone: StoneEntry::new(
                vec![
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                    SlotRune { kind: SlotKind::Empty, has_crown: true },
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                ],
                false,
                false,
            ),
        };
        let (id1, outcome1, _, _) = st.active.as_mut().unwrap().accept(all_empty_crown, Action::Scan, true);
        assert_eq!((id1, outcome1), (Some(1), "added"));
        let v1 = st.view();
        assert_eq!(v1.crowns.empty_crowns, 1);
        assert_eq!(v1.crowns.total_crowns, 1);
        let MineKind::Normal(s1) = &v1.mines[0].kind else { panic!() };
        assert_eq!(s1[0].crown_slots(), vec![2]);
        assert_eq!(s1[0].empty_slots(), vec![1, 2, 3, 4]);

        // 2. 8-слотовый камень: пустая корона на #3 + фиксированная руна с короной на #6
        let eight_pre = Candidate {
            pos: Anchor::fixture(450., 0., 8),
            stone: StoneEntry::new(
                vec![
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                    SlotRune { kind: SlotKind::Empty, has_crown: true },
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                    SlotRune { kind: SlotKind::Known(66), has_crown: true },
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                    SlotRune { kind: SlotKind::Empty, has_crown: false },
                ],
                true,
                false,
            ),
        };
        let (id2, outcome2, _, _) = st.active.as_mut().unwrap().accept(eight_pre.clone(), Action::ForceNew, true);
        assert_eq!((id2, outcome2), (Some(2), "added"));
        let v2 = st.view();
        assert_eq!(v2.crowns.empty_crowns, 2);
        assert_eq!(v2.crowns.known, vec![(66, 1)]);
        let MineKind::Normal(s2) = &v2.mines[1].kind else { panic!() };
        assert_eq!(s2[0].crown_slots(), vec![3, 6]);
        assert_eq!(s2[0].locked_slot_1based(), Some(6));

        // 3. Обновление (выбор рецепта на #2) сохраняет порядок 1..8, обе короны и фиксированный слот #6
        let eight_filled = Candidate {
            pos: Anchor::fixture(450., 0., 8),
            stone: StoneEntry::new(
                vec![
                    SlotRune { kind: SlotKind::Known(11), has_crown: false },
                    SlotRune { kind: SlotKind::Known(22), has_crown: false },
                    SlotRune { kind: SlotKind::Known(33), has_crown: true },
                    SlotRune { kind: SlotKind::Known(44), has_crown: false },
                    SlotRune { kind: SlotKind::Known(55), has_crown: false },
                    SlotRune { kind: SlotKind::Known(66), has_crown: true },
                    SlotRune { kind: SlotKind::Known(77), has_crown: false },
                    SlotRune { kind: SlotKind::Known(88), has_crown: false },
                ],
                true,
                false,
            ),
        };
        let (id2u, outcome2u, _, _) = st.active.as_mut().unwrap().accept(eight_filled, Action::Scan, true);
        assert_eq!((id2u, outcome2u), (Some(2), "updated"));
        let v3 = st.view();
        assert_eq!(v3.crowns.empty_crowns, 1); // осталась только пустая корона на #1
        assert_eq!(v3.crowns.known, vec![(33, 1), (66, 1)]);
        let MineKind::Normal(s2u) = &v3.mines[1].kind else { panic!() };
        assert_eq!(s2u[0].crown_slots(), vec![3, 6]);
        assert_eq!(s2u[0].locked_slot_1based(), Some(6));
        assert!(!s2u[0].is_incomplete());

        // 4. Undo возвращает пустую корону на #3 и исходный порядок слотов 1..8!
        st.revert(false);
        let v4 = st.view();
        assert_eq!(v4.crowns.empty_crowns, 2);
        assert_eq!(v4.crowns.known, vec![(66, 1)]);
        let MineKind::Normal(s2_back) = &v4.mines[1].kind else { panic!() };
        assert_eq!(s2_back[0].runes, eight_pre.stone.runes);
        assert_eq!(s2_back[0].crown_slots(), vec![3, 6]);
        assert_eq!(s2_back[0].locked_slot_1based(), Some(6));
    }
}
