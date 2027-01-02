use crate::{Point, ViewMode};

#[derive(Debug, Clone, Copy)]
pub struct Pose {
    pub view_center_world: Point,
    pub player_world: Point,
    /// Zoom relative to the initial frame, normalized for screen height.
    pub scale: f32,
    pub mode: ViewMode,
}
impl Pose {
    pub fn new(mode: ViewMode, center: Point, scale: f32) -> Self {
        Self {
            view_center_world: center,
            player_world: center,
            scale,
            mode,
        }
    }
    pub fn with_player_offset(mut self, offset: Point) -> Self {
        self.player_world = (
            self.view_center_world.0 + offset.0,
            self.view_center_world.1 + offset.1,
        );
        self
    }
    fn center(self, w: u32, h: u32) -> Point {
        let (w, h) = (w as f32, h as f32);
        if self.mode == ViewMode::Minimap {
            let r = h * 95. / 720.;
            (w - r, r)
        } else {
            (w / 2., h / 2.)
        }
    }
}
pub fn screen_to_world(pose: Pose, sx: f32, sy: f32, frame_w: u32, frame_h: u32) -> Point {
    let (x, y) = pose.center(frame_w, frame_h);
    let factor = 1440. / (frame_h as f32 * pose.scale);
    (
        pose.view_center_world.0 + (sx - x) * factor,
        pose.view_center_world.1 + (sy - y) * factor,
    )
}
pub fn world_to_screen(pose: Pose, wx: f32, wy: f32, frame_w: u32, frame_h: u32) -> Point {
    let (x, y) = pose.center(frame_w, frame_h);
    let factor = frame_h as f32 * pose.scale / 1440.;
    (
        x + (wx - pose.view_center_world.0) * factor,
        y + (wy - pose.view_center_world.1) * factor,
    )
}
#[derive(Debug, PartialEq)]
pub enum UpsertResult {
    MatchedExisting { id: usize, dist: f32 },
    Inserted { id: usize },
}
#[derive(Default, Debug)]
pub struct AnchorStore(pub(crate) Vec<(Point, u32)>);
impl AnchorStore {
    pub fn get(&self, id: usize) -> Option<Point> {
        self.0.get(id).map(|e| e.0)
    }
    pub fn upsert(&mut self, p: Point, merge_radius: f32) -> UpsertResult {
        self.insert_weighted(p, 1, merge_radius)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn merge(&mut self, src: &Self, tr: Transform, radius: f32) -> Vec<usize> {
        src.0
            .iter()
            .map(
                |&(p, n)| match self.insert_weighted(tr.apply(p), n, radius) {
                    UpsertResult::Inserted { id } | UpsertResult::MatchedExisting { id, .. } => id,
                },
            )
            .collect()
    }
    fn insert_weighted(&mut self, p: Point, count: u32, merge_radius: f32) -> UpsertResult {
        let nearest = self
            .0
            .iter()
            .enumerate()
            .map(|(id, &((x, y), _))| (id, (p.0 - x).hypot(p.1 - y)))
            .filter(|&(_, d)| d <= merge_radius)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, dist)) = nearest {
            let (q, n) = &mut self.0[id];
            let weight = count as f32 / (*n as f32 + count as f32);
            *n = n.saturating_add(count);
            q.0 += (p.0 - q.0) * weight;
            q.1 += (p.1 - q.1) * weight;
            UpsertResult::MatchedExisting { id, dist }
        } else {
            let id = self.0.len();
            self.0.push((p, count));
            UpsertResult::Inserted { id }
        }
    }
}

/// Source world -> destination world, p' = scale * p + (dx,dy).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
}
impl Transform {
    pub fn apply(self, p: Point) -> Point {
        (p.0 * self.scale + self.dx, p.1 * self.scale + self.dy)
    }
    pub(crate) fn between(src: Pose, dst: Pose) -> Self {
        // Both poses describe the same frame. World units per pixel are inverse zoom.
        let scale = src.scale / dst.scale;
        Self {
            scale,
            dx: dst.view_center_world.0 - scale * src.view_center_world.0,
            dy: dst.view_center_world.1 - scale * src.view_center_world.1,
        }
    }
}

/// Measured Mini view center relative to the Tab center, in screen pixels.
pub fn mini_offset(height: u32) -> Point {
    let h = height as f32;
    (-h / 720., -h / 72.)
}

impl Pose {
    pub(crate) fn calibrated(mode: ViewMode, center: Point, scale: f32) -> Self {
        let pose = Self::new(mode, center, scale);
        if mode == ViewMode::Minimap {
            let (x, y) = mini_offset(1440);
            pose.with_player_offset((-x / scale, -y / scale))
        } else {
            pose
        }
    }

    pub fn hint_for(self, next: ViewMode) -> crate::Hint {
        let (x, y) = if next == ViewMode::Minimap {
            mini_offset(1440)
        } else {
            (0., 0.)
        };
        crate::Hint {
            hint_pos: Some((
                self.player_world.0 + x / self.scale,
                self.player_world.1 + y / self.scale,
            )),
            hint_scale: Some(self.scale),
        }
    }
}
