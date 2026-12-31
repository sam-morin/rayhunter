//! Keeps track of the day: what was recorded, dropouts and bookmarks.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use log::warn;
use serde::{Deserialize, Serialize};

/// The modem reports its signal about once a second. The longest normal gap in
/// hours of recordings was 8 seconds.
const DROPOUT_AFTER: Duration = Duration::from_secs(30);
const MAX_DROPOUTS: usize = 50;
const MAX_MARKS: usize = 200;
/// The device starts with an old date until it learns the time
const TRUST_OLDER_DAY_AFTER: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Today {
    /// Such as "2026-12-30"
    pub day: String,
    pub recorded_ms: u64,
    /// Network and site
    pub towers: Vec<(String, u32)>,
    pub new_towers: u32,
    pub warnings: u32,
    pub dropouts: u32,
    pub marks: u32,
}

/// Network, site and signal in dBm
type LastTower = (String, u32, f32);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dropout {
    /// Such as "12-30 21:05"
    pub at: String,
    pub secs: u64,
    /// The last tower before it
    pub last: Option<LastTower>,
}

/// A moment that the user bookmarked
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Mark {
    /// Name of the recording, if there was one
    pub recording: Option<String>,
    /// Unix time in milliseconds, by the same clock as the recording
    pub ts_ms: i64,
    pub plmn: Option<String>,
    pub cell: Option<u32>,
    /// dBm
    pub rsrp: Option<f32>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    today: Today,
    /// Oldest first
    dropouts: Vec<Dropout>,
    /// Oldest first
    marks: Vec<Mark>,
}

#[derive(Default)]
pub struct Journal {
    path: Option<PathBuf>,
    saved: Saved,
    changed: bool,
    first_tick: Option<Instant>,
    last_tick: Option<Instant>,
    last_signal: Option<(Instant, Option<LastTower>)>,
    is_dropped: bool,
}

impl Journal {
    pub fn load(path: PathBuf) -> Self {
        let saved = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("starting a new journal, as {path:?} is broken: {e}");
                Saved::default()
            }),
            Err(_) => Saved::default(),
        };
        Journal {
            path: Some(path),
            saved,
            ..Default::default()
        }
    }

    /// Call this regularly.
    pub fn tick(&mut self, is_recording: bool, now: Instant, wall: DateTime<Local>) {
        let first_tick = *self.first_tick.get_or_insert(now);
        let day = wall.format("%Y-%m-%d").to_string();
        let today = &mut self.saved.today;
        let is_trusted = now.duration_since(first_tick) >= TRUST_OLDER_DAY_AFTER;
        if day > today.day || (day < today.day && is_trusted) {
            *today = Today {
                day,
                ..Default::default()
            };
            self.changed = true;
        }

        let elapsed = self.last_tick.replace(now).map(|at| now - at);
        if !is_recording {
            self.last_signal = None;
            self.is_dropped = false;
            return;
        }
        if let Some(elapsed) = elapsed {
            today.recorded_ms += elapsed.as_millis() as u64;
            self.changed = true;
        }
        let Some((at, last)) = &self.last_signal else {
            return;
        };
        let silence = now.duration_since(*at);
        if silence < DROPOUT_AFTER {
            return;
        }
        if !self.is_dropped {
            self.is_dropped = true;
            today.dropouts += 1;
            if self.saved.dropouts.len() >= MAX_DROPOUTS {
                self.saved.dropouts.remove(0);
            }
            self.saved.dropouts.push(Dropout {
                at: (wall - silence).format("%m-%d %H:%M").to_string(),
                secs: 0,
                last: last.clone(),
            });
        }
        if let Some(dropout) = self.saved.dropouts.last_mut() {
            dropout.secs = silence.as_secs();
        }
    }

    pub fn signal(&mut self, tower: Option<(&str, u32)>, rsrp: f32, now: Instant) {
        let last = tower.map(|(plmn, site)| (plmn.to_string(), site, rsrp));
        if let Some((plmn, site, _)) = &last {
            let towers = &mut self.saved.today.towers;
            if !towers.iter().any(|(p, s)| p == plmn && s == site) {
                towers.push((plmn.clone(), *site));
                self.changed = true;
            }
        }
        self.last_signal = Some((now, last));
        self.is_dropped = false;
    }

    /// A new recording says nothing about the time before it.
    pub fn recording_started(&mut self) {
        self.last_signal = None;
        self.is_dropped = false;
    }

    pub fn new_tower(&mut self) {
        self.saved.today.new_towers += 1;
        self.changed = true;
    }

    pub fn warning(&mut self) {
        self.saved.today.warnings += 1;
        self.changed = true;
    }

    pub fn mark(&mut self, mark: Mark) {
        if self.saved.marks.len() >= MAX_MARKS {
            self.saved.marks.remove(0);
        }
        self.saved.marks.push(mark);
        self.saved.today.marks += 1;
        self.changed = true;
    }

    pub fn today(&self) -> &Today {
        &self.saved.today
    }

    pub fn marks(&self) -> &[Mark] {
        &self.saved.marks
    }

    pub fn marked_recordings(&self) -> Vec<String> {
        let marks = self.saved.marks.iter();
        marks.filter_map(|mark| mark.recording.clone()).collect()
    }

    /// Latest first
    pub fn latest_dropouts(&self, count: usize) -> Vec<Dropout> {
        let dropouts = self.saved.dropouts.iter().rev();
        dropouts.take(count).cloned().collect()
    }

    pub fn is_dropped(&self) -> bool {
        self.is_dropped
    }

    /// What to save, if anything changed since the last call
    pub fn unsaved(&mut self) -> Option<(PathBuf, Vec<u8>)> {
        let path = self.path.clone()?;
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        Some((path, serde_json::to_vec(&self.saved).ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn wall(day: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 12, day, 12, minute, 0)
            .unwrap()
    }

    #[test]
    fn test_dropouts() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut journal = Journal::default();
        journal.tick(true, at(0), wall(30, 0));
        // nothing was heard yet, so nothing was lost
        journal.tick(true, at(100), wall(30, 2));
        assert_eq!(journal.today().dropouts, 0);
        journal.signal(Some(("311480", 7)), -119.0, at(100));
        journal.tick(true, at(120), wall(30, 2));
        assert!(!journal.is_dropped());
        journal.tick(true, at(160), wall(30, 3));
        journal.tick(true, at(220), wall(30, 4));
        assert!(journal.is_dropped());
        journal.signal(None, -100.0, at(221));
        journal.tick(true, at(222), wall(30, 4));
        assert!(!journal.is_dropped());
        assert_eq!(journal.today().dropouts, 1);
        let expected = Dropout {
            at: "12-30 12:02".to_string(),
            secs: 120,
            last: Some(("311480".to_string(), 7, -119.0)),
        };
        assert_eq!(journal.latest_dropouts(9), [expected]);
        // stopping the recording isn't a dropout
        journal.tick(false, at(300), wall(30, 5));
        journal.tick(true, at(400), wall(30, 6));
        assert_eq!(journal.today().dropouts, 1);
    }

    #[test]
    fn test_days() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let mut journal = Journal::load(path.clone());
        journal.tick(true, at(0), wall(30, 0));
        journal.tick(true, at(60), wall(30, 1));
        journal.new_tower();
        let (path, json) = journal.unsaved().unwrap();
        std::fs::write(&path, json).unwrap();

        // after a restart, the date is wrong at first
        let mut journal = Journal::load(path);
        journal.tick(true, at(100), wall(8, 0));
        journal.tick(true, at(110), wall(30, 2));
        assert_eq!(journal.today().new_towers, 1);
        assert_eq!(journal.today().recorded_ms, 70_000);
        journal.tick(true, at(120), wall(31, 0));
        assert_eq!(journal.today().new_towers, 0);
        assert_eq!(journal.today().recorded_ms, 10_000);
        // but a date that was too late doesn't stay forever
        journal.tick(true, at(1000), wall(30, 9));
        assert_eq!(journal.today().day, "2026-12-30");
    }
}
