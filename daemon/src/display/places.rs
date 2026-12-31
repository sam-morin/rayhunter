//! Learns which towers are normal at a place. The Wi-Fi network that the device
//! is connected to tells which place it's at.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use log::warn;
use serde::{Deserialize, Serialize};

/// How long to watch a place before saying what's unusual there
pub const LEARN_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// A network with more towers than this moves around, such as a phone's hotspot
const MAX_TOWERS: usize = 40;
const MAX_PLACES: usize = 20;
/// Longer times without a reading don't count
const LONGEST_STEP: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    ssid: String,
    pub watched_ms: u64,
    /// Network and site
    pub towers: Vec<(String, u32)>,
}

impl Place {
    pub fn is_learned(&self) -> bool {
        self.watched_ms >= LEARN_FOR.as_millis() as u64
    }

    pub fn is_moving(&self) -> bool {
        self.towers.len() > MAX_TOWERS
    }
}

#[derive(Default)]
pub struct Places {
    path: Option<PathBuf>,
    /// Latest visit last
    places: Vec<Place>,
    last_reading: Option<Instant>,
    changed: bool,
}

impl Places {
    pub fn load(path: PathBuf) -> Self {
        let places = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("learning places from scratch, as {path:?} is broken: {e}");
                vec![]
            }),
            Err(_) => vec![],
        };
        Places {
            path: Some(path),
            places,
            ..Default::default()
        }
    }

    pub fn get(&self, ssid: &str) -> Option<&Place> {
        self.places.iter().find(|place| place.ssid == ssid)
    }

    /// Call this for each reading of the tower in use. Returns true once for each
    /// tower that's unusual here.
    pub fn using(&mut self, ssid: &str, plmn: &str, site: u32, now: Instant) -> bool {
        self.changed = true;
        let last_reading = self.last_reading.replace(now);
        if self.places.last().is_none_or(|place| place.ssid != ssid) {
            let place = match self.places.iter().position(|place| place.ssid == ssid) {
                Some(index) => self.places.remove(index),
                None => Place {
                    ssid: ssid.to_string(),
                    watched_ms: 0,
                    towers: vec![],
                },
            };
            if self.places.len() >= MAX_PLACES {
                self.places.remove(0);
            }
            self.places.push(place);
        } else if let Some(step) = last_reading.map(|at| now.duration_since(at))
            && step <= LONGEST_STEP
            && let Some(place) = self.places.last_mut()
        {
            place.watched_ms += step.as_millis() as u64;
        }
        let Some(place) = self.places.last_mut() else {
            return false;
        };
        if place.is_moving() || place.towers.iter().any(|(p, s)| p == plmn && *s == site) {
            return false;
        }
        place.towers.push((plmn.to_string(), site));
        place.is_learned() && !place.is_moving()
    }

    /// What to save, if anything changed since the last call
    pub fn unsaved(&mut self) -> Option<(PathBuf, Vec<u8>)> {
        let path = self.path.clone()?;
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        Some((path, serde_json::to_vec(&self.places).ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(places: &mut Places, ssid: &str, from: Instant, hours: u64) -> Instant {
        let mut now = from;
        for _ in 0..hours * 360 {
            now += Duration::from_secs(10);
            assert!(!places.using(ssid, "311480", 1, now));
        }
        now
    }

    #[test]
    fn test_unusual_only_after_learning() {
        let mut places = Places::default();
        let now = watch(&mut places, "home", Instant::now(), 23);
        assert!(!places.using("home", "311480", 2, now));
        let now = watch(&mut places, "home", now, 2);
        assert!(places.get("home").unwrap().is_learned());
        assert!(!places.using("home", "311480", 2, now));
        assert!(places.using("home", "311480", 3, now));
        // only once
        assert!(!places.using("home", "311480", 3, now));
        // another place has to be learned first
        assert!(!places.using("work", "311480", 4, now));
        assert!(places.using("home", "311480", 4, now));
    }

    #[test]
    fn test_time_away_does_not_count() {
        let mut places = Places::default();
        let start = Instant::now();
        places.using("home", "311480", 1, start);
        places.using("home", "311480", 1, start + LEARN_FOR * 2);
        assert_eq!(places.get("home").unwrap().watched_ms, 0);
    }

    #[test]
    fn test_moving_network_is_never_unusual() {
        let mut places = Places::default();
        let now = watch(&mut places, "phone", Instant::now(), 1);
        for site in 0..60 {
            assert!(!places.using("phone", "310410", site, now));
        }
        let now = watch(&mut places, "phone", now, 25);
        assert!(!places.using("phone", "310410", 1000, now));
    }

    #[test]
    fn test_saving() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("places.json");
        let mut places = Places::load(path.clone());
        assert!(places.unsaved().is_none());
        watch(&mut places, "home", Instant::now(), 1);
        let (path, json) = places.unsaved().unwrap();
        std::fs::write(&path, json).unwrap();
        assert_eq!(Places::load(path).places, places.places);
    }
}
