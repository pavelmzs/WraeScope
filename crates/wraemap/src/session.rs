//! A session owns independent world coordinate systems, ordered by last use.
use crate::{
    localize, AnchorStore, CanonicalMap, Location, Point, Pose, Terrain, TrackStatus, Transform,
    UpsertResult, ViewMode,
};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};

const MAX_CLUSTERS: usize = 32;

#[derive(Debug)]
pub struct MapCluster {
    pub id: u32,
    pub map: CanonicalMap,
    pub pins: AnchorStore,
    pub last_pose: Pose,
}

#[derive(Debug)]
pub struct MergeEvent {
    pub source_id: u32,
    pub target_id: u32,
    pub transform: Transform,
    /// Indexed by source pin ID, contains the resulting target pin ID.
    pub pin_ids: Vec<usize>,
}

#[derive(Debug)]
pub struct IngestResult {
    pub cluster_id: u32,
    pub created: bool,
    pub pose: Pose,
    /// No prior registration exists for a new island.
    pub location: Option<Location>,
    pub merged: Vec<MergeEvent>,
    /// Map size limit prevented these merges. The islands remain intact.
    pub deferred: Vec<u32>,
    pub evicted: Option<u32>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub clusters: usize,
    pub active_id: Option<u32>,
    pub pins: usize,
    pub map_bytes: usize,
}

#[derive(Debug)]
pub struct WraeMapSession {
    clusters: Vec<MapCluster>,
    next_id: u32,
    merge_radius: f32,
}
impl Default for WraeMapSession {
    fn default() -> Self {
        Self {
            clusters: Vec::new(),
            next_id: 0,
            merge_radius: 6.,
        }
    }
}

impl WraeMapSession {
    /// Radius in target world units, shared by insertion and bridging.
    pub fn new(merge_radius: f32) -> Result<Self, &'static str> {
        if !merge_radius.is_finite() || merge_radius < 0. {
            return Err("invalid merge radius");
        }
        Ok(Self {
            merge_radius,
            ..Self::default()
        })
    }
    pub fn clusters(&self) -> &[MapCluster] {
        &self.clusters
    }
    pub fn cluster(&self, id: u32) -> Option<&MapCluster> {
        self.clusters.iter().find(|c| c.id == id)
    }
    pub fn stats(&self) -> SessionStats {
        SessionStats {
            clusters: self.clusters.len(),
            active_id: self.clusters.last().map(|c| c.id),
            pins: self.clusters.iter().map(|c| c.pins.len()).sum(),
            map_bytes: self.clusters.iter().map(|c| c.map.heap_bytes()).sum(),
        }
    }
    pub fn upsert_pin(
        &mut self,
        cluster_id: u32,
        point: Point,
    ) -> Result<UpsertResult, &'static str> {
        if !point.0.is_finite() || !point.1.is_finite() {
            return Err("invalid pin");
        }
        let cluster = self
            .clusters
            .iter_mut()
            .find(|c| c.id == cluster_id)
            .ok_or("unknown cluster")?;
        Ok(cluster.pins.upsert(point, self.merge_radius))
    }

    /// Register against every island before modifying any of them. In particular
    /// a lock on the active island must not hide a bridge to an older one.
    pub fn ingest(&mut self, t: &Terrain) -> Result<IngestResult, &'static str> {
        if !t.usable() {
            return Err("insufficient wall evidence");
        }
        let mut matches = Vec::new();
        for c in self.clusters.iter().rev() {
            // Cleanup can erase all walls but leave the observed canvas.
            // Its dot product is zero at every position and zoom.
            if !c.map.cells().iter().any(|cell| cell.wall != 0) {
                continue;
            }
            let r = localize(&c.map, t, c.last_pose.hint_for(t.mode));
            if r.status == TrackStatus::Locked {
                matches.push((c.id, r))
            }
        }
        matches.sort_by_key(|m| m.0);
        for (id, r) in &matches {
            let index = self.clusters.iter().position(|c| c.id == *id).unwrap();
            if !self.clusters[index].map.integrate(t, r) {
                continue;
            }
            let mut active = self.clusters.remove(index);
            active.last_pose = r.pose;
            self.clusters.push(active);
            let mut merged = Vec::new();
            let mut deferred = Vec::new();
            for (source, other) in &matches {
                if source == id {
                    continue;
                }
                let transform = Transform::between(other.pose, r.pose);
                match self.merge_clusters(*id, *source, transform) {
                    Ok(event) => merged.push(event),
                    Err(_) => deferred.push(*source),
                }
            }
            let cluster_id = *id;
            let pose = r.pose;
            return Ok(IngestResult {
                cluster_id,
                pose,
                created: false,
                location: matches.into_iter().find(|m| m.0 == cluster_id).map(|m| m.1),
                merged,
                deferred,
                evicted: None,
            });
        }

        let map = CanonicalMap::seed(t)?;
        let cluster_id = self.next_id;
        let next = cluster_id.checked_add(1).ok_or("cluster IDs exhausted")?;
        let evicted = if self.clusters.len() == MAX_CLUSTERS {
            let oldest = self
                .clusters
                .iter()
                .position(|c| c.pins.is_empty())
                .ok_or("all clusters pinned")?;
            Some(self.clusters.remove(oldest).id)
        } else {
            None
        };
        self.next_id = next;
        let pose = Pose::calibrated(t.mode, (0., 0.), 1.);
        self.clusters.push(MapCluster {
            id: cluster_id,
            map,
            pins: AnchorStore::default(),
            last_pose: pose,
        });
        Ok(IngestResult {
            cluster_id,
            pose,
            created: true,
            location: None,
            merged: Vec::new(),
            deferred: Vec::new(),
            evicted,
        })
    }

    /// Explicitly transform source into target. A rejected merge changes neither.
    pub fn merge_clusters(
        &mut self,
        target_id: u32,
        source_id: u32,
        transform: Transform,
    ) -> Result<MergeEvent, &'static str> {
        let index = |id| {
            self.clusters
                .iter()
                .position(|c| c.id == id)
                .ok_or("unknown cluster")
        };
        let (i, j) = (index(target_id)?, index(source_id)?);
        let [dst, src] = self
            .clusters
            .get_disjoint_mut([i, j])
            .map_err(|_| "cannot merge into self")?;
        if !dst.map.merge(&src.map, transform) {
            return Err("invalid transform or map limit");
        }
        let pin_ids = dst.pins.merge(&src.pins, transform, self.merge_radius);
        self.clusters.remove(j);
        Ok(MergeEvent {
            source_id,
            target_id,
            transform,
            pin_ids,
        })
    }

    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let mut out = BufWriter::new(File::create(path)?);
        out.write_all(b"WRS2")?;
        out.write_all(&self.merge_radius.to_le_bytes())?;
        out.write_all(&self.next_id.to_le_bytes())?;
        out.write_all(&(self.clusters.len() as u32).to_le_bytes())?;
        for c in &self.clusters {
            out.write_all(&c.id.to_le_bytes())?;
            let pose = c.last_pose;
            out.write_all(&[u8::from(pose.mode == ViewMode::Minimap)])?;
            for f in [
                pose.view_center_world.0,
                pose.view_center_world.1,
                pose.scale,
            ] {
                out.write_all(&f.to_le_bytes())?;
            }
            c.map.write_to(&mut out)?;
            let count =
                u32::try_from(c.pins.len()).map_err(|_| io::Error::other("too many pins"))?;
            out.write_all(&count.to_le_bytes())?;
            for &((x, y), n) in &c.pins.0 {
                out.write_all(&x.to_le_bytes())?;
                out.write_all(&y.to_le_bytes())?;
                out.write_all(&n.to_le_bytes())?;
            }
        }
        out.flush()
    }
    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        fn number(r: &mut impl Read) -> io::Result<u32> {
            let mut b = [0; 4];
            r.read_exact(&mut b)?;
            Ok(u32::from_le_bytes(b))
        }
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid WRS2 snapshot");
        let mut input = BufReader::new(File::open(path)?);
        if number(&mut input)? != u32::from_le_bytes(*b"WRS2") {
            return Err(invalid());
        }
        let float = |r: &mut BufReader<File>| number(r).map(f32::from_bits);
        let mut session = Self::new(float(&mut input)?).map_err(|_| invalid())?;
        session.next_id = number(&mut input)?;
        let count = number(&mut input)? as usize;
        if count > MAX_CLUSTERS {
            return Err(invalid());
        }
        for _ in 0..count {
            let id = number(&mut input)?;
            let mut tag = [0];
            input.read_exact(&mut tag)?;
            let mode = match tag[0] {
                0 => ViewMode::TabMap,
                1 => ViewMode::Minimap,
                _ => return Err(invalid()),
            };
            let (x, y, s) = (float(&mut input)?, float(&mut input)?, float(&mut input)?);
            if id >= session.next_id
                || session.cluster(id).is_some()
                || !(x.abs() < 1e7 && y.abs() < 1e7 && (0.25..=3.).contains(&s))
            {
                return Err(invalid());
            }
            let map = CanonicalMap::read_from(&mut input)?;
            if map.cells().is_empty() {
                return Err(invalid());
            }
            let mut pins = AnchorStore::default();
            for _ in 0..number(&mut input)? {
                let (x, y, n) = (float(&mut input)?, float(&mut input)?, number(&mut input)?);
                if !x.is_finite() || !y.is_finite() || n == 0 {
                    return Err(invalid());
                }
                pins.0.push(((x, y), n));
            }
            session.clusters.push(MapCluster {
                id,
                map,
                pins,
                last_pose: Pose::calibrated(mode, (x, y), s),
            });
        }
        if input.read(&mut [0])? != 0 {
            return Err(invalid());
        }
        Ok(session)
    }
}
