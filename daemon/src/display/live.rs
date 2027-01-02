//! What the pages show, collected while recording.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rayhunter::analysis::analyzer::Event;
use rayhunter::measurements::{Measurement, Reading};
use rayhunter::sim::{ServingCell, ServingSignal};

use crate::battery::BatteryState;
use crate::network::VpnInfo;
use crate::network::guest::GuestInfo;
use wifi_station::WifiStatus;

use crate::display::DisplayState;
use crate::display::collection::Collection;
use crate::display::coverage::Coverage;
use crate::display::encounters::{CellKey, Clue, Encounters, Whereabouts};
use crate::display::journal::{Journal, Mark};
use crate::display::layout::ScreenLayout;
use crate::display::pages::{GRAPH_SPAN, Neighbor, ScreenData, Storage, Tower, Warning};
use crate::display::places::{Mode, Places};
use crate::display::score::{Sign, Signs};
use crate::display::settings::ScreenSettings;
use crate::display::traffic::{Traffic, TrafficMessage};
use crate::display::trail::{Trail, TrailPoint};

/// Time between points of the signal graph
const SIGNAL_INTERVAL: Duration = Duration::from_secs(5);
const NEIGHBOR_MAX_AGE: Duration = Duration::from_secs(60);
/// How much must be recorded to tell how fast the storage fills up
const MEASURE_RATE_FOR: Duration = Duration::from_secs(10 * 60);
/// Without a newer reading there's no signal
const READING_MAX_AGE: Duration = Duration::from_secs(30);
/// An idle modem reports its signal more often than this on its own
const ASK_SIGNAL_AFTER: Duration = Duration::from_secs(6);
const MAX_WARNINGS: usize = 10;
const MAX_TOWERS: usize = 256;
/// How much stronger a tower must be than the last one to stand out
const JUMP_DB: f32 = 20.0;
/// A tower with fewer visits is hardly known
const KNOWN_AFTER_VISITS: u32 = 3;

#[derive(Default)]
pub struct LiveData {
    recording_since: Option<Instant>,
    serving: Option<CellKey>,
    towers: HashMap<CellKey, Tower>,
    signal: Vec<(Instant, f32)>,
    neighbors: HashMap<CellKey, (Instant, f32)>,
    warnings: Vec<Warning>,
    warning_count: usize,
    pub collection: Collection,
    /// Set once for each new one
    pub found_new_tower: bool,
    pub found_unusual_tower: bool,
    pub journal: Journal,
    pub places: Places,
    pub traffic: Traffic,
    pub encounters: Encounters,
    pub trail: Trail,
    pub coverage: Coverage,
    /// When the modem last reported its signal on its own
    reported_at: Option<Instant>,
    /// When the modem last said that there's no signal
    no_signal_at: Option<Instant>,
    signs: Signs,
    /// Site and signal of the last reading
    last_serving: Option<(Instant, u32, f32)>,
    recording: Option<String>,
    /// The recording's own clock
    last_ts_ms: Option<(Instant, i64)>,
    recordings: usize,
    recordings_bytes: u64,
    bytes_per_hour: Option<f64>,
}

#[derive(Clone, Copy)]
pub struct Disk {
    pub total: u64,
    pub free: u64,
    /// Free bytes at which old recordings are deleted, or recording stops
    pub limit: u64,
    pub deletes_old: bool,
}

/// The part of what's on the screen that doesn't come from the recording
#[derive(Clone, Default)]
pub struct Surroundings {
    pub battery: Option<BatteryState>,
    pub disk: Option<Disk>,
    pub wifi: WifiStatus,
    pub vpn: VpnInfo,
    pub guest: GuestInfo,
    pub is_hotspot_on: bool,
    pub port: u16,
    pub settings: ScreenSettings,
    pub layout: Arc<ScreenLayout>,
    pub colorblind_mode: bool,
    /// Whether a phone may send its location
    pub uses_location: bool,
}

#[derive(Clone, Default)]
pub struct SharedLiveData(Arc<Mutex<LiveData>>);

impl SharedLiveData {
    pub fn new(
        collection: Collection,
        journal: Journal,
        places: Places,
        encounters: Encounters,
        trail: Trail,
        coverage: Coverage,
    ) -> Self {
        let live = LiveData {
            trail,
            coverage,
            encounters,
            collection,
            journal,
            places,
            ..Default::default()
        };
        SharedLiveData(Arc::new(Mutex::new(live)))
    }

    /// Never panics, as a problem with the screen must not stop the recording.
    pub fn lock(&self) -> MutexGuard<'_, LiveData> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LiveData {
    pub fn recording_started(&mut self, name: Option<String>, now: Instant) {
        self.recording_continued(name, now);
        self.last_ts_ms = None;
        self.journal.recording_started();
        self.warnings.clear();
        self.warning_count = 0;
    }

    /// The last recording got long, so this one goes on where it ended.
    pub fn recording_continued(&mut self, name: Option<String>, now: Instant) {
        self.recording_since = Some(now);
        self.recording = name;
    }

    /// Tells how much is stored, all in bytes.
    pub fn stored(&mut self, recordings: usize, total: u64, current: Option<u64>, now: Instant) {
        self.recordings = recordings;
        self.recordings_bytes = total;
        if let (Some(current), Some(since)) = (current, self.recording_since) {
            let time = now.duration_since(since);
            if time >= MEASURE_RATE_FOR && current > 0 {
                self.bytes_per_hour = Some(current as f64 * 3600.0 / time.as_secs_f64());
            }
        }
    }

    pub fn recording_stopped(&mut self) {
        self.recording_since = None;
        self.recording = None;
        self.last_ts_ms = None;
    }

    /// Call this regularly.
    pub fn tick(&mut self, now: Instant) {
        let wall = rayhunter::clock::get_adjusted_now();
        let was_dropped = self.journal.is_dropped();
        self.journal.tick(self.recording_since.is_some(), now, wall);
        if self.journal.is_dropped() && !was_dropped {
            self.signs.add(Sign::Dropout, now);
        }
    }

    /// How fast the current recording grows, once that's known
    pub fn bytes_per_hour(&self) -> Option<f64> {
        self.bytes_per_hour
    }

    /// The time by the recording's clock, if there's a recording
    fn modem_ms(&self, now: Instant) -> i64 {
        match self.last_ts_ms {
            Some((at, ts_ms)) => ts_ms + now.duration_since(at).as_millis() as i64,
            None => rayhunter::clock::get_adjusted_now().timestamp_millis(),
        }
    }

    /// Adds where the phone is, and how well the tower is heard there.
    pub fn located(&mut self, latitude: f64, longitude: f64, now: Instant) {
        self.places.located(latitude, longitude, now);
        // without a recording, nobody knows about the signal
        if self.recording_since.is_none() {
            return;
        }
        let signal = self
            .signal
            .last()
            .filter(|(at, _)| now.duration_since(*at) <= READING_MAX_AGE);
        // not hearing from the modem isn't the same as having no signal
        let is_certain = signal.is_some()
            || self
                .no_signal_at
                .is_some_and(|at| now.duration_since(at) <= READING_MAX_AGE);
        if !is_certain {
            return;
        }
        let tower = self
            .serving
            .filter(|_| signal.is_some())
            .and_then(|key| self.towers.get(&key));
        let rsrp = signal.map(|(_, rsrp)| *rsrp);
        let ts_ms = self.modem_ms(now);
        let is_new = self.trail.add(TrailPoint {
            ts_ms,
            lat: latitude,
            lon: longitude,
            rsrp,
            plmn: tower.map(|tower| tower.plmn.clone()),
            site: tower.map(|tower| tower.cell >> 8),
        });
        // waiting somewhere for hours doesn't count more than passing by
        if let Some(rsrp) = rsrp.filter(|_| is_new) {
            self.coverage.add(latitude, longitude, rsrp.round(), ts_ms);
        }
    }

    /// Whether the modem didn't report its signal on its own for a while, as
    /// happens when data flows
    pub fn must_ask_signal(&self, now: Instant) -> bool {
        self.recording_since.is_some()
            && self
                .reported_at
                .is_none_or(|at| now.duration_since(at) >= ASK_SIGNAL_AFTER)
    }

    /// Adds the signal that the modem told when asked, or that it has none.
    pub fn answered_signal(&mut self, signal: Option<ServingSignal>, now: Instant) {
        // it may just have reported a better one
        if !self.must_ask_signal(now) {
            return;
        }
        let Some(ServingSignal { pci, earfcn, rsrp }) = signal else {
            self.no_signal_at = Some(now);
            return;
        };
        self.no_signal_at = None;
        self.add_signal((pci, earfcn), rsrp, self.modem_ms(now), now);
    }

    /// Bookmarks this moment.
    pub fn mark(&mut self, now: Instant) -> Mark {
        let ts_ms = self.modem_ms(now);
        let tower = self.serving.and_then(|key| self.towers.get(&key));
        let mark = Mark {
            recording: self.recording.clone(),
            ts_ms,
            plmn: tower.map(|tower| tower.plmn.clone()),
            cell: tower.map(|tower| tower.cell),
            rsrp: self.signal.last().map(|(_, rsrp)| *rsrp),
        };
        self.journal.mark(mark.clone());
        mark
    }

    /// Files to write, if anything changed
    /// or if this is the last chance to write them
    pub fn unsaved(&mut self, is_last: bool) -> Vec<(PathBuf, Vec<u8>)> {
        [
            self.collection.unsaved(),
            self.journal.unsaved(),
            self.places.unsaved(),
            self.places.unsaved_modes(),
            self.trail.unsaved(Instant::now(), is_last),
            self.coverage.unsaved(Instant::now(), is_last),
            self.encounters.unsaved(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn add_measurement(&mut self, measurement: Measurement, now: Instant) {
        let ts_ms = measurement.ts_ms;
        self.last_ts_ms = Some((now, ts_ms));
        match measurement.reading {
            Reading::Cell {
                plmn,
                tac,
                cell,
                pci,
                earfcn,
            } => {
                if self.towers.len() >= MAX_TOWERS {
                    self.towers.clear();
                }
                let tower = Tower {
                    plmn: plmn.replace('-', ""),
                    tac,
                    cell,
                    earfcn,
                };
                self.towers.insert((pci, earfcn), tower);
            }
            Reading::Serving(signal) => {
                self.reported_at = Some(now);
                self.no_signal_at = None;
                self.add_signal((signal.pci, signal.earfcn), signal.rsrp, ts_ms, now);
            }
            Reading::Neighbor(signal) => {
                self.neighbors
                    .retain(|_, (at, _)| now.duration_since(*at) <= NEIGHBOR_MAX_AGE);
                self.neighbors
                    .insert((signal.pci, signal.earfcn), (now, signal.rsrp));
            }
        }
    }

    /// Adds how well the cell in use is heard.
    fn add_signal(&mut self, key: CellKey, rsrp: f32, ts_ms: i64, now: Instant) {
        self.serving = Some(key);
        if let Some(tower) = self.towers.get(&key) {
            let day = rayhunter::clock::get_adjusted_now().format("%Y-%m-%d");
            let (plmn, site) = (&tower.plmn, tower.cell >> 8);
            if self.collection.using(plmn, site, &day.to_string(), now) {
                self.found_new_tower = true;
                self.journal.new_tower();
            }
            if self.places.using(plmn, site, now) {
                self.found_unusual_tower = true;
                self.signs.add(Sign::OddTower, now);
                self.encounters
                    .stands_out(plmn, site, Clue::UnusualTower, ts_ms);
            }
            let visits = self
                .collection
                .get(plmn, site)
                .map_or(0, |seen| seen.visits);
            if let Some((at, last_site, last_rsrp)) = self.last_serving
                && last_site != site
                && now.duration_since(at) <= Duration::from_secs(30)
                && rsrp >= last_rsrp + JUMP_DB
                && visits < KNOWN_AFTER_VISITS
            {
                self.signs.add(Sign::StrongTower, now);
                self.encounters
                    .stands_out(plmn, site, Clue::SignalJump, ts_ms);
            }
            self.last_serving = Some((now, site, rsrp));
            self.journal.signal(Some((plmn, site)), rsrp, now);
        } else {
            self.journal.signal(None, rsrp, now);
        }
        self.signal
            .retain(|(at, _)| now.duration_since(*at) <= GRAPH_SPAN);
        // the last point keeps moving until its time is over
        let previous = self.signal.len().checked_sub(2);
        let is_new = match previous.map(|i| self.signal[i].0) {
            Some(at) => now.duration_since(at) >= SIGNAL_INTERVAL * 2,
            None => true,
        };
        if !is_new {
            self.signal.pop();
            let at = previous.map_or(now, |i| self.signal[i].0 + SIGNAL_INTERVAL);
            self.signal.push((at.min(now), rsrp));
        } else {
            self.signal.push((now, rsrp));
        }
    }

    /// The cell in use, if it didn't identify itself
    pub fn unknown_serving(&self, now: Instant) -> Option<CellKey> {
        let (at, _) = self.signal.last()?;
        let is_recent = now.duration_since(*at) <= READING_MAX_AGE;
        self.serving.filter(|key| {
            self.recording_since.is_some() && is_recent && !self.towers.contains_key(key)
        })
    }

    /// Adds what the modem told about a cell. Returns false if that's no longer
    /// the one in use, as it could then be about another one.
    pub fn identified(&mut self, key: CellKey, cell: &ServingCell, now: Instant) -> bool {
        if self.unknown_serving(now) != Some(key) {
            return false;
        }
        let tower = Tower {
            plmn: cell.plmn.replace('-', ""),
            tac: cell.tac,
            cell: cell.cell,
            earfcn: key.1,
        };
        self.towers.insert(key, tower);
        true
    }

    /// Adds a message between the device and a tower, from the cell with this key
    /// if it's known. Returns suspicious encounters, as warnings.
    pub fn add_message(
        &mut self,
        key: Option<CellKey>,
        message: TrafficMessage,
        now: Instant,
    ) -> Vec<Event> {
        let ts_ms = message.ts_ms;
        self.encounters.add(key, message);
        self.find_encounters(ts_ms, now)
    }

    /// Call this after adding measurements.
    pub fn find_encounters(&mut self, ts_ms: i64, now: Instant) -> Vec<Event> {
        let whereabouts = || Whereabouts {
            place: match self.places.mode() {
                Mode::Travel => Some("Travel".to_string()),
                _ => self.places.current().map(|place| place.name.clone()),
            },
            location: self.places.location(now),
            recording: self.recording.clone(),
        };
        self.encounters.judge(ts_ms, &self.towers, whereabouts);
        let found = self.encounters.take_found();
        for event in &found {
            self.signs.add(Sign::Encounter(event.event_type), now);
        }
        found
    }

    pub fn add_warning(&mut self, event: Event, time: String) {
        self.signs
            .add(Sign::Warning(event.event_type), Instant::now());
        self.list_warning(event, time);
    }

    /// Lists a warning that the score already knows about.
    pub fn list_warning(&mut self, event: Event, time: String) {
        self.warning_count += 1;
        self.journal.warning();
        // the same thing often happens many times in a row
        if let Some(last) = self.warnings.first_mut()
            && last.message == event.message
        {
            last.time = time;
            return;
        }
        let warning = Warning {
            event_type: event.event_type,
            time,
            message: event.message,
        };
        self.warnings.insert(0, warning);
        self.warnings.truncate(MAX_WARNINGS);
    }

    pub fn snapshot(
        &self,
        state: DisplayState,
        surroundings: Surroundings,
        now: Instant,
    ) -> ScreenData {
        let mut neighbors: Vec<Neighbor> = self
            .neighbors
            .iter()
            .filter(|(key, (at, _))| {
                now.duration_since(*at) <= NEIGHBOR_MAX_AGE && Some(**key) != self.serving
            })
            .map(|((pci, _), (_, rsrp))| Neighbor {
                pci: *pci,
                rsrp: *rsrp,
            })
            .collect();
        neighbors.sort_by(|a, b| b.rsrp.total_cmp(&a.rsrp));
        let tower = self.serving.and_then(|key| self.towers.get(&key)).cloned();
        let visits = tower
            .as_ref()
            .and_then(|t| self.collection.get(&t.plmn, t.cell >> 8))
            .map(|seen| seen.visits);
        ScreenData {
            state,
            battery: surroundings.battery,
            recording_for: self.recording_since.map(|at| now.duration_since(at)),
            tower,
            signal: self
                .signal
                .iter()
                .map(|(at, rsrp)| (now.duration_since(*at), *rsrp))
                .filter(|(age, _)| *age <= GRAPH_SPAN)
                .collect(),
            serving_pci: self.serving.map(|(pci, _)| pci),
            neighbors,
            visits,
            collected: self.collection.count(),
            latest_towers: self.collection.latest(4),
            wifi: surroundings.wifi,
            vpn: surroundings.vpn,
            guest: surroundings.guest,
            is_hotspot_on: surroundings.is_hotspot_on,
            port: surroundings.port,
            settings: surroundings.settings,
            layout: surroundings.layout,
            storage: surroundings.disk.map(|disk| Storage {
                disk,
                recordings: self.recordings,
                recordings_bytes: self.recordings_bytes,
                bytes_per_hour: self.bytes_per_hour,
            }),
            today: self.journal.today().clone(),
            dropouts: self.journal.latest_dropouts(4),
            is_dropped: self.journal.is_dropped(),
            place: self.places.current().cloned(),
            mode: self.places.mode().clone(),
            modes: self.places.all_modes(),
            is_away: self.places.is_away(),
            location_age: self.places.location_age(now),
            uses_location: surroundings.uses_location,
            score: self.signs.score(now),
            warnings: self.warnings.clone(),
            warning_count: self.warning_count,
            colorblind_mode: surroundings.colorblind_mode,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayhunter::analysis::analyzer::EventType;
    use rayhunter::measurements::Signal;

    fn signal(pci: u16, rsrp: f32) -> Signal {
        Signal {
            pci,
            earfcn: 5230,
            rsrp,
            rsrq: -10.0,
            rssi: -60.0,
        }
    }

    fn measurement(reading: Reading) -> Measurement {
        Measurement { ts_ms: 0, reading }
    }

    #[test]
    fn test_storage_rate() {
        let start = Instant::now();
        let mut live = LiveData::default();
        let minutes = |m: u64| start + Duration::from_secs(m * 60);
        live.recording_started(None, start);
        live.stored(3, 900, Some(100), minutes(5));
        assert_eq!(live.bytes_per_hour, None);
        live.stored(3, 1300, Some(500), minutes(30));
        assert_eq!(live.bytes_per_hour, Some(1000.0));
        // a new one keeps the last known rate until it's long enough
        live.recording_continued(Some("next".to_string()), minutes(40));
        live.stored(4, 1310, Some(10), minutes(41));
        assert_eq!(live.bytes_per_hour, Some(1000.0));
        assert_eq!((live.recordings, live.recordings_bytes), (4, 1310));
    }

    #[test]
    fn test_warnings_stay_in_the_next_recording() {
        let now = Instant::now();
        let mut live = LiveData::default();
        live.recording_started(Some("a".to_string()), now);
        live.add_warning(event("x"), "10:00".to_string());
        live.recording_continued(Some("b".to_string()), now);
        assert_eq!(live.warning_count, 1);
        assert_eq!(live.mark(now).recording.as_deref(), Some("b"));
        live.recording_started(Some("c".to_string()), now);
        assert_eq!(live.warning_count, 0);
    }

    fn event(message: &str) -> Event {
        Event {
            event_type: EventType::Low,
            message: message.to_string(),
        }
    }

    fn snapshot(live: &LiveData, now: Instant) -> ScreenData {
        live.snapshot(DisplayState::Recording, Surroundings::default(), now)
    }

    #[test]
    fn test_signal_jump_to_an_unknown_tower() {
        let start = Instant::now();
        let mut live = LiveData::default();
        for pci in 1..=3 {
            let reading = Reading::Cell {
                plmn: "311-480".to_string(),
                tac: 1,
                cell: (pci as u32) << 8,
                pci,
                earfcn: 5230,
            };
            live.add_measurement(measurement(reading), start);
        }
        let at = |secs| start + Duration::from_secs(secs);
        live.add_measurement(measurement(Reading::Serving(signal(1, -110.0))), at(0));
        live.add_measurement(measurement(Reading::Serving(signal(2, -95.0))), at(1));
        assert_eq!(live.signs.score(at(1)).total, 0);
        live.add_measurement(measurement(Reading::Serving(signal(3, -70.0))), at(2));
        assert_eq!(live.signs.score(at(2)).reasons[0].sign, Sign::StrongTower);
    }

    #[test]
    fn test_tower_is_the_serving_one() {
        let start = Instant::now();
        let mut live = LiveData::default();
        for (pci, cell) in [(1, 100), (2, 200)] {
            let reading = Reading::Cell {
                plmn: "311-480".to_string(),
                tac: 1,
                cell,
                pci,
                earfcn: 5230,
            };
            live.add_measurement(measurement(reading), start);
        }
        assert!(snapshot(&live, start).tower.is_none());
        live.add_measurement(measurement(Reading::Serving(signal(1, -90.0))), start);
        let tower = snapshot(&live, start).tower.unwrap();
        assert_eq!((tower.cell, tower.plmn.as_str()), (100, "311480"));
        assert!(std::mem::take(&mut live.found_new_tower));
        assert_eq!(snapshot(&live, start).visits, Some(1));
        assert_eq!(snapshot(&live, start).collected, 1);
        live.add_measurement(measurement(Reading::Serving(signal(3, -90.0))), start);
        assert!(snapshot(&live, start).tower.is_none());
    }

    #[test]
    fn test_modem_identifies_the_tower() {
        let now = Instant::now();
        let mut live = LiveData::default();
        let cell = ServingCell {
            plmn: "310-410".to_string(),
            tac: 7,
            cell: 300 << 8,
        };
        live.add_measurement(measurement(Reading::Serving(signal(1, -90.0))), now);
        assert_eq!(live.unknown_serving(now), None);
        live.recording_started(None, now);
        let key = live.unknown_serving(now).unwrap();
        assert_eq!(key.0, 1);
        assert_eq!(live.unknown_serving(now + READING_MAX_AGE * 2), None);

        // it moved on meanwhile
        live.add_measurement(measurement(Reading::Serving(signal(2, -90.0))), now);
        assert!(!live.identified(key, &cell, now));
        live.add_measurement(measurement(Reading::Serving(signal(1, -90.0))), now);
        assert!(live.identified(key, &cell, now));
        assert_eq!(live.unknown_serving(now), None);
        live.add_measurement(measurement(Reading::Serving(signal(1, -90.0))), now);
        let data = snapshot(&live, now);
        assert_eq!(data.tower.unwrap().plmn, "310410");
        assert_eq!(data.visits, Some(1));
    }

    #[test]
    fn test_signal_graph_is_thinned_and_expires() {
        let start = Instant::now();
        let mut live = LiveData::default();
        for i in 0..6000 {
            let now = start + Duration::from_millis(i * 100);
            live.add_measurement(
                measurement(Reading::Serving(signal(1, -(i as f32) / 100.0))),
                now,
            );
        }
        let end = start + Duration::from_millis(599_900);
        let data = snapshot(&live, end);
        assert!(
            (55..=65).contains(&data.signal.len()),
            "{}",
            data.signal.len()
        );
        assert_eq!(data.signal.last().unwrap().1, -59.99);
        assert!(data.signal.is_sorted_by(|a, b| a.0 >= b.0));
        assert!(snapshot(&live, end + GRAPH_SPAN * 2).signal.is_empty());
    }

    #[test]
    fn test_neighbors() {
        let start = Instant::now();
        let mut live = LiveData::default();
        live.add_measurement(measurement(Reading::Serving(signal(1, -80.0))), start);
        for (pci, rsrp) in [(1, -80.0), (2, -110.0), (3, -95.0), (2, -105.0)] {
            live.add_measurement(measurement(Reading::Neighbor(signal(pci, rsrp))), start);
        }
        let neighbors = snapshot(&live, start).neighbors;
        let rsrps: Vec<_> = neighbors.iter().map(|n| n.rsrp).collect();
        assert_eq!(rsrps, [-95.0, -105.0]);
        let later = start + NEIGHBOR_MAX_AGE * 2;
        assert!(snapshot(&live, later).neighbors.is_empty());
    }

    #[test]
    fn test_mark_uses_the_recordings_clock() {
        let start = Instant::now();
        let mut live = LiveData::default();
        live.recording_started(Some("123".to_string()), start);
        let mut reading = measurement(Reading::Serving(signal(1, -90.0)));
        reading.ts_ms = 5_000;
        live.add_measurement(reading, start);
        let mark = live.mark(start + Duration::from_millis(700));
        assert_eq!((mark.ts_ms, mark.rsrp), (5_700, Some(-90.0)));
        assert_eq!(mark.recording.as_deref(), Some("123"));
        assert_eq!(live.journal.marks(), [mark]);
        assert_eq!(snapshot(&live, start).today.marks, 1);
    }

    #[test]
    fn test_trail_has_the_signal_at_each_location() {
        let start = Instant::now();
        let mut live = LiveData::default();
        live.located(40.0, -75.0, start);
        assert!(live.trail.points().is_empty());
        live.recording_started(None, start);
        let reading = Reading::Cell {
            plmn: "311-480".to_string(),
            tac: 1,
            cell: 5 << 8,
            pci: 1,
            earfcn: 5230,
        };
        live.add_measurement(measurement(reading), start);
        live.add_measurement(measurement(Reading::Serving(signal(1, -90.0))), start);
        live.located(40.0, -75.0, start);
        // it's silent, which doesn't mean anything until the modem says so
        let later = start + READING_MAX_AGE * 2;
        live.located(41.0, -75.0, later);
        assert_eq!(live.trail.points().len(), 1);
        live.answered_signal(None, later);
        live.located(40.0, -75.0, later);
        assert_eq!(live.coverage.cells().len(), 1);
        let points = live.trail.points();
        assert_eq!((points[0].site, points[0].rsrp), (Some(5), Some(-90.0)));
        assert_eq!((points[1].site, points[1].rsrp), (None, None));
    }

    #[test]
    fn test_asks_for_the_signal_while_data_flows() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let answer = |pci, rsrp| {
            Some(ServingSignal {
                pci,
                earfcn: 5230,
                rsrp,
            })
        };
        let mut live = LiveData::default();
        assert!(!live.must_ask_signal(start));
        live.recording_started(None, start);
        assert!(live.must_ask_signal(start));

        live.add_measurement(measurement(Reading::Serving(signal(1, -90.0))), start);
        assert!(!live.must_ask_signal(at(5)));
        // what the modem reports on its own is better
        live.answered_signal(answer(1, -70.0), at(5));
        assert_eq!(live.signal.last().unwrap().1, -90.0);
        for secs in (8..120).step_by(4) {
            assert!(live.must_ask_signal(at(secs)));
            live.answered_signal(answer(2, -101.0), at(secs));
            live.tick(at(secs));
            assert!(!live.journal.is_dropped());
        }
        assert_eq!(live.signal.last().unwrap().1, -101.0);
        assert_eq!(live.serving, Some((2, 5230)));
        // now it really lost it
        live.answered_signal(None, at(160));
        live.tick(at(160));
        assert!(live.journal.is_dropped());
    }

    #[test]
    fn test_warnings() {
        let start = Instant::now();
        let mut live = LiveData::default();
        live.recording_started(Some("1".to_string()), start);
        for (message, time) in [("a", "1"), ("b", "2"), ("b", "3")] {
            live.add_warning(event(message), time.to_string());
        }
        let data = snapshot(&live, start + Duration::from_secs(9));
        let shown: Vec<_> = data
            .warnings
            .iter()
            .map(|w| (w.message.as_str(), w.time.as_str()))
            .collect();
        assert_eq!(shown, [("b", "3"), ("a", "1")]);
        assert_eq!(data.warning_count, 3);
        assert_eq!(data.recording_for, Some(Duration::from_secs(9)));

        live.recording_stopped();
        assert_eq!(snapshot(&live, start).warning_count, 3);
        live.recording_started(Some("1".to_string()), start);
        assert_eq!(snapshot(&live, start).warning_count, 0);
    }

    /// Draws the pages as they'd have looked at the end of a recording:
    /// `QMDL=file.qmdl.gz PREVIEW_DIR=folder cargo test --lib replay_recording -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn replay_recording() {
        use crate::display::pages::{Page, render};
        let path = std::env::var("QMDL").unwrap();
        let file = tokio::fs::File::open(&path).await.unwrap();
        let reader = tokio::io::BufReader::new(file);
        let mut reader = rayhunter::qmdl::QmdlMessageReader::new(reader)
            .await
            .unwrap();

        let start = Instant::now();
        let mut live = LiveData::default();
        live.recording_started(Some("1".to_string()), start);
        let (mut first_ms, mut now) = (None, start);
        while let Some(message) = reader.get_next_message().await.unwrap() {
            let Ok(message) = message else { continue };
            for measurement in rayhunter::measurements::extract(message) {
                let first = *first_ms.get_or_insert(measurement.ts_ms);
                let age = Duration::from_millis((measurement.ts_ms - first).max(0) as u64);
                now = now.max(start + age);
                live.add_measurement(measurement, now);
            }
        }
        let data = snapshot(&live, now);
        println!(
            "{} points, {} neighbors, tower known: {}, {:?}",
            data.signal.len(),
            data.neighbors.len(),
            data.tower.is_some(),
            data.recording_for
        );
        for page in Page::ALL {
            crate::display::pages::save_preview(&format!("real-{page:?}"), &render(page, &data, 4));
        }
    }
}
