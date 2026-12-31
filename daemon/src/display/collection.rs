//! Remembers all towers that this device has ever used.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use log::warn;
use serde::{Deserialize, Serialize};

use crate::display::settings::write_file;

/// Coming back to a tower sooner than this isn't a new visit
const SAME_VISIT: Duration = Duration::from_secs(5 * 60);
const MAX_TOWERS: usize = 5000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeenTower {
    pub plmn: String,
    /// eNodeB, which is one place with several cells
    pub site: u32,
    pub visits: u32,
    /// Day such as "2026-12-30"
    pub first_seen: String,
}

#[derive(Default)]
pub struct Collection {
    path: Option<PathBuf>,
    /// Latest visit last
    towers: Vec<SeenTower>,
    last_used: HashMap<(String, u32), Instant>,
    changed: bool,
}

impl Collection {
    pub fn load(path: PathBuf) -> Self {
        let towers = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("starting a new tower collection, as {path:?} is broken: {e}");
                // keep it, as it may be possible to repair
                std::fs::rename(&path, path.with_extension("broken")).ok();
                vec![]
            }),
            Err(_) => vec![],
        };
        Collection {
            path: Some(path),
            towers,
            ..Default::default()
        }
    }

    /// Call this for each reading of the tower in use. Returns true if it was
    /// never seen before.
    pub fn using(&mut self, plmn: &str, site: u32, day: &str, now: Instant) -> bool {
        let last_used = self.last_used.insert((plmn.to_string(), site), now);
        let is_same_visit = last_used.is_some_and(|at| now.duration_since(at) < SAME_VISIT);
        let index = self
            .towers
            .iter()
            .rposition(|t| t.site == site && t.plmn == plmn);
        if is_same_visit {
            // still keep the one in use last
            if let Some(index) = index {
                self.towers[index..].rotate_left(1);
            }
            return false;
        }
        self.changed = true;
        match index {
            Some(index) => {
                let mut tower = self.towers.remove(index);
                tower.visits += 1;
                self.towers.push(tower);
                false
            }
            None => {
                if self.towers.len() >= MAX_TOWERS {
                    self.towers.remove(0);
                }
                self.towers.push(SeenTower {
                    plmn: plmn.to_string(),
                    site,
                    visits: 1,
                    first_seen: day.to_string(),
                });
                true
            }
        }
    }

    pub fn count(&self) -> usize {
        self.towers.len()
    }

    pub fn get(&self, plmn: &str, site: u32) -> Option<&SeenTower> {
        self.towers
            .iter()
            .find(|t| t.site == site && t.plmn == plmn)
    }

    pub fn latest(&self, count: usize) -> Vec<SeenTower> {
        self.towers.iter().rev().take(count).cloned().collect()
    }

    /// What to save, if anything changed since the last call
    pub fn unsaved(&mut self) -> Option<(PathBuf, Vec<u8>)> {
        let path = self.path.clone()?;
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        Some((path, serde_json::to_vec(&self.towers).ok()?))
    }
}

pub async fn save(unsaved: impl IntoIterator<Item = (PathBuf, Vec<u8>)>) {
    for (path, json) in unsaved {
        if let Err(e) = write_file(&path, json).await {
            warn!("couldn't save {path:?}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_visits_and_saving() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("towers.json");
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let mut collection = Collection::load(path.clone());
        assert!(collection.using("311480", 1, "2026-12-30", at(0)));
        // staying on it is one visit, however long it takes
        for minute in 1..20 {
            assert!(!collection.using("311480", 1, "2026-12-30", at(minute)));
        }
        assert!(collection.using("310410", 1, "2026-12-30", at(20)));
        assert!(!collection.using("311480", 1, "2026-12-30", at(40)));
        assert_eq!(collection.get("311480", 1).unwrap().visits, 2);
        // going back and forth isn't a visit, but changes which one is in use
        assert!(!collection.using("310410", 1, "2026-12-30", at(41)));
        assert!(!collection.using("311480", 1, "2026-12-30", at(42)));
        assert!(!collection.using("310410", 1, "2026-12-30", at(43)));
        assert_eq!(collection.latest(1)[0].plmn, "310410");
        assert!(!collection.using("311480", 1, "2026-12-30", at(44)));

        save(collection.unsaved()).await;
        assert!(collection.unsaved().is_none());
        let mut loaded = Collection::load(path);
        assert_eq!(loaded.count(), 2);
        assert_eq!(loaded.latest(1)[0].plmn, "311480");
        assert!(!loaded.using("311480", 1, "2026-12-31", at(41)));
        assert_eq!(loaded.get("311480", 1).unwrap().first_seen, "2026-12-30");
    }

    #[test]
    fn test_broken_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("towers.json");
        std::fs::write(&path, "nonsense").unwrap();
        assert_eq!(Collection::load(path).count(), 0);
        assert!(dir.path().join("towers.broken").exists());
    }
}
