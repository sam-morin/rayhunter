//! Where the device has been and how well it heard which tower there, for the
//! map. Only grows when a phone sends its location.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use log::warn;
use serde::{Deserialize, Serialize};

use crate::display::places::distance_m;

const MAX_POINTS: usize = 3000;
/// Closer points at the same tower say nothing new
const MIN_DISTANCE_M: f64 = 25.0;
/// The whole file is written each time, so not too often
pub const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct TrailPoint {
    /// Unix milliseconds by the modem's clock, same as bookmarks
    pub ts_ms: i64,
    pub lat: f64,
    pub lon: f64,
    /// dBm, or none if there was no signal
    pub rsrp: Option<f32>,
    pub plmn: Option<String>,
    /// eNodeB, which is one place with several cells
    pub site: Option<u32>,
}

impl TrailPoint {
    fn is_same_spot(&self, other: &TrailPoint) -> bool {
        (&self.plmn, self.site, self.rsrp.is_some())
            == (&other.plmn, other.site, other.rsrp.is_some())
            && distance_m((self.lat, self.lon), (other.lat, other.lon)) < MIN_DISTANCE_M
    }
}

#[derive(Default)]
pub struct Trail {
    path: Option<PathBuf>,
    /// Oldest first
    points: VecDeque<TrailPoint>,
    changed: bool,
    saved_at: Option<Instant>,
}

impl Trail {
    pub fn load(path: PathBuf) -> Self {
        let points = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("starting an empty map, as {path:?} is broken: {e}");
                VecDeque::new()
            }),
            Err(_) => VecDeque::new(),
        };
        Trail {
            path: Some(path),
            points,
            ..Default::default()
        }
    }

    /// Returns whether the point says something new.
    pub fn add(&mut self, mut point: TrailPoint) -> bool {
        // about a metre, and it keeps the file small
        point.lat = (point.lat * 1e5).round() / 1e5;
        point.lon = (point.lon * 1e5).round() / 1e5;
        point.rsrp = point.rsrp.map(f32::round);
        if self
            .points
            .back()
            .is_some_and(|last| last.is_same_spot(&point))
        {
            return false;
        }
        if self.points.len() >= MAX_POINTS {
            self.points.pop_front();
        }
        self.points.push_back(point);
        self.changed = true;
        true
    }

    pub fn forget_without_signal(&mut self) {
        let before = self.points.len();
        self.points.retain(|point| point.rsrp.is_some());
        self.changed |= self.points.len() != before;
    }

    /// Oldest first
    pub fn points(&self) -> Vec<TrailPoint> {
        self.points.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.points.clear();
        self.changed = true;
        self.saved_at = None;
    }

    /// What to save, if it's time to
    pub fn unsaved(&mut self, now: Instant, is_last: bool) -> Option<(PathBuf, Vec<u8>)> {
        let path = self.path.clone()?;
        let is_recent = self
            .saved_at
            .is_some_and(|at| now.duration_since(at) < SAVE_EVERY);
        if !self.changed || (is_recent && !is_last) {
            return None;
        }
        self.changed = false;
        self.saved_at = Some(now);
        Some((path, serde_json::to_vec(&self.points).ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(lat: f64, site: Option<u32>) -> TrailPoint {
        TrailPoint {
            ts_ms: 1,
            lat,
            lon: -75.0,
            rsrp: site.map(|_| -90.4),
            plmn: site.map(|_| "311480".to_string()),
            site,
        }
    }

    #[test]
    fn test_only_keeps_what_is_new() {
        let mut trail = Trail::default();
        // 0.0001 degrees are about 11 m
        for (lat, site) in [
            (40.0, Some(1)),
            (40.0001, Some(1)),
            (40.0003, Some(1)),
            (40.0003, Some(2)),
            (40.0003, None),
            (40.0003, None),
        ] {
            trail.add(point(lat, site));
        }
        let sites: Vec<_> = trail.points().iter().map(|point| point.site).collect();
        assert_eq!(sites, [Some(1), Some(1), Some(2), None]);
        assert_eq!(trail.points()[0].rsrp, Some(-90.0));
        for i in 0..MAX_POINTS {
            trail.add(point(41.0 + i as f64 / 1000.0, Some(3)));
        }
        assert_eq!(trail.points().len(), MAX_POINTS);
        assert_eq!(trail.points()[0].site, Some(3));
    }

    #[test]
    fn test_saving() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trail.json");
        let now = Instant::now();
        let mut trail = Trail::load(path.clone());
        assert!(trail.unsaved(now, false).is_none());
        trail.add(point(40.0, Some(1)));
        let (path, json) = trail.unsaved(now, false).unwrap();
        std::fs::write(&path, json).unwrap();
        assert_eq!(Trail::load(path).points, trail.points);
        trail.add(point(41.0, Some(1)));
        assert!(trail.unsaved(now, false).is_none());
        assert!(trail.unsaved(now + SAVE_EVERY, false).is_some());
        trail.add(point(42.0, Some(1)));
        assert!(trail.unsaved(now + SAVE_EVERY, true).is_some());
        // forgetting is saved right away
        trail.clear();
        assert!(trail.unsaved(now + SAVE_EVERY, false).is_some());
        assert!(trail.points().is_empty());
    }
}
