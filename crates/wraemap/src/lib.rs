//! Passive map registration. World coordinates have the pixel pitch of
//! the reference at 1440p, positive x to the right and positive y down.
//! The caller owns all inputs and explicitly commits confident observations.
#![forbid(unsafe_code)]

pub mod extract;
pub type Point = (f32, f32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    TabMap,
    Minimap,
    Unknown,
}
pub mod anchor;
pub mod canon;
pub mod localize;
pub mod session;
pub use anchor::{
    mini_offset, screen_to_world, world_to_screen, AnchorStore, Pose, Transform, UpsertResult,
};
pub use canon::CanonicalMap;
pub use extract::{Contours, Frame, Terrain, TerrainExtractor};
pub use localize::{localize, Hint, Location, TrackStatus};
pub use session::{IngestResult, MapCluster, MergeEvent, SessionStats, WraeMapSession};
#[cfg(test)]
mod tests;
