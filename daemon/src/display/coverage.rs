//! How strong the signal usually is at each place, for the heatmap. The trail
//! forgets old points, but this adds up all trips.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use log::warn;
use serde::{Deserialize, Serialize};

use crate::display::trail::{SAVE_EVERY, Trail};

/// The size of a cell, as on the web page's map
const CELL_M: f64 = 100.0;
const CELL_DEGREES: f64 = CELL_M / 111_195.0;
/// Roads of about 1000 km
const MAX_CELLS: usize = 10_000;

/// Counted from the equator and from Greenwich
type Key = (i32, i32);

/// What's kept of each cell
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Cell {
    /// The sum of all readings, in dBm
    sum: f64,
    count: u32,
    worst: f32,
    best: f32,
    /// Unix minutes of the last reading
    at: i64,
}

/// A square of about 100 m, with what was measured there on every visit
#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct CoverageCell {
    /// Its middle
    pub lat: f64,
    pub lon: f64,
    /// The average, in dBm
    pub rsrp: f64,
    /// dBm
    pub worst: f32,
    /// dBm
    pub best: f32,
    /// How many readings there are
    pub count: u32,
}

#[derive(Default)]
pub struct Coverage {
    path: Option<PathBuf>,
    cells: HashMap<Key, Cell>,
    changed: bool,
    saved_at: Option<Instant>,
}

/// Degrees of longitude that a cell covers, the same for its whole row
fn column_degrees(row: i32) -> f64 {
    let lat = (row as f64 + 0.5) * CELL_DEGREES;
    // whole degrees, so that columns mostly line up. Nobody drives at the poles.
    CELL_DEGREES / lat.round().to_radians().cos().max(0.01)
}

fn key_of(lat: f64, lon: f64) -> Key {
    let row = (lat / CELL_DEGREES).floor() as i32;
    (row, (lon / column_degrees(row)).floor() as i32)
}

impl Coverage {
    /// Without a file, it starts with what the trail has. Those points without
    /// a signal were mostly wrong before there was such a file, so they go.
    pub fn load(path: PathBuf, trail: &mut Trail) -> Self {
        let saved = std::fs::read(&path);
        let is_first = matches!(&saved, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        let cells: Vec<(Key, Cell)> = match saved {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("starting an empty heatmap, as {path:?} is broken: {e}");
                vec![]
            }),
            Err(_) => vec![],
        };
        let mut coverage = Coverage {
            path: Some(path),
            cells: cells.into_iter().collect(),
            ..Default::default()
        };
        if is_first {
            trail.forget_without_signal();
            for point in trail.points() {
                if let Some(rsrp) = point.rsrp {
                    coverage.add(point.lat, point.lon, rsrp, point.ts_ms);
                }
            }
            coverage.changed = true;
        }
        coverage
    }

    pub fn add(&mut self, lat: f64, lon: f64, rsrp: f32, ts_ms: i64) {
        let key = key_of(lat, lon);
        if self.cells.len() >= MAX_CELLS
            && !self.cells.contains_key(&key)
            && let Some(oldest) = self.cells.iter().min_by_key(|(_, cell)| cell.at)
        {
            let oldest = *oldest.0;
            self.cells.remove(&oldest);
        }
        let cell = self.cells.entry(key).or_insert(Cell {
            sum: 0.0,
            count: 0,
            worst: rsrp,
            best: rsrp,
            at: 0,
        });
        cell.sum += rsrp as f64;
        cell.count += 1;
        cell.worst = cell.worst.min(rsrp);
        cell.best = cell.best.max(rsrp);
        cell.at = cell.at.max(ts_ms / 60_000);
        self.changed = true;
    }

    pub fn cells(&self) -> Vec<CoverageCell> {
        let round = |value: f64, by: f64| (value * by).round() / by;
        self.cells
            .iter()
            .map(|((row, column), cell)| CoverageCell {
                lat: round((*row as f64 + 0.5) * CELL_DEGREES, 1e5),
                lon: round((*column as f64 + 0.5) * column_degrees(*row), 1e5),
                rsrp: round(cell.sum / cell.count.max(1) as f64, 10.0),
                worst: cell.worst,
                best: cell.best,
                count: cell.count,
            })
            .collect()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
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
        let cells: Vec<_> = self.cells.iter().collect();
        Some((path, serde_json::to_vec(&cells).ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::places::distance_m;
    use crate::display::trail::TrailPoint;

    #[test]
    fn test_adds_up_visits() {
        let mut coverage = Coverage::default();
        for rsrp in [-90.0, -100.0, -95.0] {
            coverage.add(40.71281, -74.00601, rsrp, 1);
        }
        coverage.add(40.71281, -74.01, -120.0, 1);
        coverage.add(-33.9, 151.2, -80.0, 1);
        let cells = coverage.cells();
        assert_eq!(cells.len(), 3);
        let often = cells.iter().find(|cell| cell.count == 3).unwrap();
        assert_eq!(
            (often.rsrp, often.worst, often.best),
            (-95.0, -100.0, -90.0)
        );
        for (lat, lon) in [(40.71281, -74.00601), (-33.9, 151.2)] {
            let near = |c: &&CoverageCell| distance_m((c.lat, c.lon), (lat, lon)) < 75.0;
            assert_eq!(cells.iter().filter(near).count(), 1);
        }
    }

    #[test]
    fn test_forgets_where_it_was_longest_ago() {
        let mut coverage = Coverage::default();
        for i in 0..=MAX_CELLS {
            // the second one was visited again later
            let at = if i == 1 { MAX_CELLS } else { i } as i64 * 60_000;
            coverage.add(40.0 + i as f64 * 0.001, -75.0, -90.0, at);
        }
        assert_eq!(coverage.cells.len(), MAX_CELLS);
        assert!(!coverage.cells.contains_key(&key_of(40.0, -75.0)));
        assert!(coverage.cells.contains_key(&key_of(40.001, -75.0)));
    }

    #[test]
    fn test_starts_with_the_trail_and_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coverage.json");
        let mut trail = Trail::default();
        for (lat, rsrp) in [(40.0, Some(-90.0)), (40.1, None), (40.2, Some(-100.0))] {
            trail.add(TrailPoint {
                ts_ms: 1,
                lat,
                lon: -75.0,
                rsrp,
                plmn: None,
                site: None,
            });
        }
        let mut coverage = Coverage::load(path.clone(), &mut trail);
        assert_eq!((coverage.cells.len(), trail.points().len()), (2, 2));
        let now = Instant::now();
        let (path, json) = coverage.unsaved(now, false).unwrap();
        std::fs::write(&path, json).unwrap();
        assert!(coverage.unsaved(now, true).is_none());
        // from now on, both are independent
        trail.clear();
        let mut loaded = Coverage::load(path, &mut trail);
        assert_eq!(loaded.cells, coverage.cells);
        loaded.add(41.0, -75.0, -90.0, 1);
        loaded.saved_at = Some(now);
        assert!(loaded.unsaved(now, false).is_none());
        assert!(loaded.unsaved(now, true).is_some());
        loaded.clear();
        assert!(loaded.unsaved(now, false).is_some());
    }
}
