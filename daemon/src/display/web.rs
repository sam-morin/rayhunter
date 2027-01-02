//! What the web page shows of the data behind the pages.

use std::time::Instant;

use rayhunter::analysis::analyzer::EventType;
use serde::Serialize;

use crate::display::DisplayState;
use crate::display::coverage::CoverageCell;
use crate::display::live::{LiveData, Surroundings};
use crate::display::pages::{band, carrier};
use crate::display::places::{LEARN_FOR, Mode, Place, Places};
use crate::display::trail::TrailPoint;

/// What's going on right now
#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Live {
    /// How long the current recording has been going on
    pub recording_secs: Option<u64>,
    pub score: LiveScore,
    pub tower: Option<LiveTower>,
    /// Oldest first, for the last 5 minutes
    pub signal: Vec<SignalPoint>,
    /// Strongest first
    pub neighbors: Vec<LiveNeighbor>,
    pub place: Option<LivePlace>,
    pub today: LiveToday,
    /// Whether there's no signal right now
    pub is_dropped: bool,
    /// How many towers were ever seen
    pub collected: usize,
    /// How fast the current recording grows, once that's known
    pub bytes_per_hour: Option<f64>,
    /// Of the current recording, latest first
    pub warnings: Vec<LiveWarning>,
    pub warning_count: usize,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LiveScore {
    /// 0 to 100
    pub total: u32,
    pub level: &'static str,
    /// Most points first
    pub reasons: Vec<LiveReason>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LiveReason {
    pub text: &'static str,
    pub points: u32,
    pub age_secs: u64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LiveTower {
    pub plmn: String,
    pub carrier: Option<&'static str>,
    pub tac: u32,
    pub cell: u32,
    /// eNodeB, which is one place with several cells
    pub site: u32,
    pub pci: Option<u16>,
    pub band: Option<u32>,
    pub mhz: Option<f32>,
    /// How often this device has used it
    pub visits: Option<u32>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct SignalPoint {
    pub age_secs: f32,
    /// dBm
    pub rsrp: f32,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LiveNeighbor {
    pub pci: u16,
    /// dBm
    pub rsrp: f32,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LivePlace {
    pub name: String,
    pub towers: usize,
    pub watched_secs: u64,
    /// For how long a place is watched before unusual towers are reported
    pub learn_secs: u64,
    pub is_learned: bool,
    /// Whether it seems to move around, such as a phone's hotspot
    pub is_moving: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LiveToday {
    pub recorded_secs: u64,
    pub towers: usize,
    pub new_towers: u32,
    pub warnings: u32,
    pub dropouts: u32,
    pub marks: u32,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LiveWarning {
    pub severity: EventType,
    /// Local time such as "20:14"
    pub time: String,
    pub message: String,
}

/// The modes to choose from
#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Modes {
    pub mode: Mode,
    /// Whether the device seems to be elsewhere than the mode says
    pub is_away: bool,
    /// The places that the user named
    pub places: Vec<LivePlace>,
}

impl Modes {
    pub fn new(places: &Places) -> Self {
        Modes {
            mode: places.mode().clone(),
            is_away: places.is_away(),
            places: places.own_places().iter().map(LivePlace::from).collect(),
        }
    }
}

impl From<&Place> for LivePlace {
    fn from(place: &Place) -> Self {
        LivePlace {
            towers: place.towers.len(),
            watched_secs: place.watched_ms / 1000,
            learn_secs: LEARN_FOR.as_secs(),
            is_learned: place.is_learned(),
            is_moving: place.is_moving(),
            name: place.name.clone(),
        }
    }
}

/// What the map shows. Encounters and bookmarks have their own lists.
#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Map {
    /// Oldest first
    pub points: Vec<TrailPoint>,
    /// The signal everywhere that it was measured, on all trips
    pub coverage: Vec<CoverageCell>,
    /// Where the phone is, unless it's been a while
    pub here: Option<(f64, f64)>,
    /// Where the places that the user named are, if that's known
    pub places: Vec<MapPlace>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct MapPlace {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

impl Map {
    pub fn new(live: &LiveData, now: Instant) -> Self {
        let places = live.places.own_places().iter();
        Map {
            points: live.trail.points(),
            coverage: live.coverage.cells(),
            here: live.places.location(now),
            places: places
                .filter_map(|place| {
                    let (lat, lon) = place.spot?;
                    let name = place.name.clone();
                    Some(MapPlace { name, lat, lon })
                })
                .collect(),
        }
    }
}

/// Every tower that this device has used, and when it had no signal
#[derive(Default, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Towers {
    /// Latest visit first
    pub towers: Vec<CollectedTower>,
    /// Latest first
    pub dropouts: Vec<LiveDropout>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct CollectedTower {
    pub plmn: String,
    pub carrier: Option<&'static str>,
    pub site: u32,
    pub visits: u32,
    /// Day such as "2026-12-30"
    pub first_seen: String,
    /// Whether it was used today
    pub is_today: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LiveDropout {
    /// Such as "12-30 21:05"
    pub at: String,
    pub secs: u64,
    pub is_ongoing: bool,
    /// The last tower before it
    pub last: Option<LastTower>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LastTower {
    pub plmn: String,
    pub carrier: Option<&'static str>,
    pub site: u32,
    /// dBm
    pub rsrp: f32,
}

impl Live {
    pub fn new(live: &LiveData, now: Instant) -> Self {
        // the state only matters to the device's own screen
        let data = live.snapshot(DisplayState::Recording, Surroundings::default(), now);
        let reasons = data.score.reasons.iter().map(|reason| LiveReason {
            text: reason.sign.text(),
            points: reason.points,
            age_secs: reason.age.as_secs(),
        });
        Live {
            recording_secs: data.recording_for.map(|time| time.as_secs()),
            score: LiveScore {
                total: data.score.total,
                level: data.score.level(),
                reasons: reasons.collect(),
            },
            tower: data.tower.map(|tower| {
                let band = band(tower.earfcn);
                LiveTower {
                    carrier: carrier(&tower.plmn),
                    plmn: tower.plmn,
                    tac: tower.tac,
                    cell: tower.cell,
                    site: tower.cell >> 8,
                    pci: data.serving_pci,
                    band: band.map(|(band, _)| band),
                    mhz: band.map(|(_, mhz)| mhz),
                    visits: data.visits,
                }
            }),
            signal: data
                .signal
                .iter()
                .map(|(age, rsrp)| SignalPoint {
                    age_secs: age.as_secs_f32(),
                    rsrp: *rsrp,
                })
                .collect(),
            neighbors: data
                .neighbors
                .iter()
                .map(|neighbor| LiveNeighbor {
                    pci: neighbor.pci,
                    rsrp: neighbor.rsrp,
                })
                .collect(),
            place: data.place.as_ref().map(LivePlace::from),
            today: LiveToday {
                recorded_secs: data.today.recorded_ms / 1000,
                towers: data.today.towers.len(),
                new_towers: data.today.new_towers,
                warnings: data.today.warnings,
                dropouts: data.today.dropouts,
                marks: data.today.marks,
            },
            is_dropped: data.is_dropped,
            collected: data.collected,
            bytes_per_hour: live.bytes_per_hour(),
            warnings: data
                .warnings
                .into_iter()
                .map(|warning| LiveWarning {
                    severity: warning.event_type,
                    time: warning.time,
                    message: warning.message,
                })
                .collect(),
            warning_count: data.warning_count,
        }
    }
}

impl Towers {
    pub fn new(live: &LiveData) -> Self {
        let today = &live.journal.today().towers;
        let is_dropped = live.journal.is_dropped();
        let towers = live.collection.latest(usize::MAX).into_iter();
        let dropouts = live.journal.latest_dropouts(usize::MAX).into_iter();
        Towers {
            towers: towers
                .map(|tower| CollectedTower {
                    carrier: carrier(&tower.plmn),
                    is_today: today
                        .iter()
                        .any(|(plmn, site)| *site == tower.site && *plmn == tower.plmn),
                    plmn: tower.plmn,
                    site: tower.site,
                    visits: tower.visits,
                    first_seen: tower.first_seen,
                })
                .collect(),
            dropouts: dropouts
                .enumerate()
                .map(|(i, dropout)| LiveDropout {
                    at: dropout.at,
                    secs: dropout.secs,
                    is_ongoing: is_dropped && i == 0,
                    last: dropout.last.map(|(plmn, site, rsrp)| LastTower {
                        carrier: carrier(&plmn),
                        plmn,
                        site,
                        rsrp,
                    }),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayhunter::measurements::{Measurement, Reading, Signal};

    #[test]
    fn test_live_and_towers() {
        let now = Instant::now();
        let mut live = LiveData::default();
        let empty = serde_json::to_value(Live::new(&live, now)).unwrap();
        assert!(empty["tower"].is_null() && empty["place"].is_null());
        assert_eq!(empty["score"]["level"], "calm");

        live.recording_started(Some("a".to_string()), now);
        let cell = Reading::Cell {
            plmn: "311-480".to_string(),
            tac: 7,
            cell: (1234 << 8) + 2,
            pci: 9,
            earfcn: 5230,
        };
        let signal = Reading::Serving(Signal {
            pci: 9,
            earfcn: 5230,
            rsrp: -91.0,
            rsrq: -10.0,
            rssi: -60.0,
        });
        for reading in [cell, signal] {
            live.add_measurement(Measurement { ts_ms: 0, reading }, now);
        }

        let json = serde_json::to_value(Live::new(&live, now)).unwrap();
        assert_eq!(json["tower"]["carrier"], "Verizon");
        assert_eq!(json["tower"]["site"], 1234);
        assert_eq!(json["tower"]["band"], 13);
        assert_eq!(json["signal"][0]["rsrp"], -91.0);
        assert_eq!(json["today"]["new_towers"], 1);

        let json = serde_json::to_value(Towers::new(&live)).unwrap();
        assert_eq!(json["towers"][0]["site"], 1234);
        assert_eq!(json["towers"][0]["is_today"], true);
        assert_eq!(json["dropouts"], serde_json::json!([]));
    }
}
