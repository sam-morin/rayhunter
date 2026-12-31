//! Learns which towers are normal at a place. The phone's location, the Wi-Fi
//! networks nearby or the one that the device is connected to tell the place.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use log::warn;
use serde::{Deserialize, Serialize};

/// How long to watch a place before saying what's unusual there
pub const LEARN_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// A network with more towers than this moves around, such as a phone's hotspot
const MAX_TOWERS: usize = 40;
const MAX_PLACES: usize = 30;
const MAX_NETWORKS: usize = 40;
/// Longer times without a reading don't count
const LONGEST_STEP: Duration = Duration::from_secs(10);
/// How far apart two locations can be at the same place
const SAME_PLACE_M: f64 = 300.0;
/// How long a phone's location counts
pub const LOCATION_FOR: Duration = Duration::from_secs(10 * 60);
/// How long the networks of the last scan count
const NEARBY_FOR: Duration = Duration::from_secs(12 * 60);
/// How far apart scans must be to tell that the device stays somewhere
const STAYED_FOR: Duration = Duration::from_secs(4 * 60);
/// Networks with these names are everywhere
const COMMON_NETWORKS: [&str; 8] = [
    "xfinity",
    "cablewifi",
    "spectrum",
    "optimum",
    "attwifi",
    "at&t wi-fi",
    "eduroam",
    "verizon wi-fi",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// Its Wi-Fi network, the strongest one if the device wasn't connected
    #[serde(alias = "ssid")]
    pub name: String,
    pub watched_ms: u64,
    /// Network and site
    pub towers: Vec<(String, u32)>,
    /// Wi-Fi networks nearby
    #[serde(default)]
    pub networks: Vec<String>,
    /// Latitude and longitude
    #[serde(default)]
    pub spot: Option<(f64, f64)>,
}

impl Place {
    pub fn is_learned(&self) -> bool {
        self.watched_ms >= LEARN_FOR.as_millis() as u64
    }

    pub fn is_moving(&self) -> bool {
        self.towers.len() > MAX_TOWERS
    }

    fn learn_networks(&mut self, networks: &[String]) {
        for network in networks {
            if self.networks.len() < MAX_NETWORKS && !self.networks.contains(network) {
                self.networks.push(network.clone());
            }
        }
    }
}

/// Whether two lists of nearby networks can be from the same place
fn is_similar(a: &[String], b: &[String]) -> bool {
    let shared = a.iter().filter(|network| b.contains(network)).count();
    shared >= 2 && shared * 2 >= a.len().min(b.len())
}

fn is_common(network: &str) -> bool {
    let network = network.to_lowercase();
    COMMON_NETWORKS.iter().any(|name| network.starts_with(name))
}

fn distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    const M_PER_DEGREE: f64 = 111_195.0;
    let east = (b.1 - a.1 + 540.0).rem_euclid(360.0) - 180.0;
    let east = east * a.0.to_radians().cos();
    (b.0 - a.0).hypot(east) * M_PER_DEGREE
}

#[derive(Default)]
pub struct Places {
    path: Option<PathBuf>,
    /// Latest visit last
    places: Vec<Place>,
    /// Whether the device is at the last one of `places`
    is_here: bool,
    /// The network that the device is connected to
    connected: Option<String>,
    /// Networks of the last scan, strongest first
    nearby: Option<(Instant, Vec<String>)>,
    /// Since when scans have been similar
    similar_since: Option<Instant>,
    location: Option<(Instant, (f64, f64))>,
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

    /// Where the device is, if that's known
    pub fn current(&self) -> Option<&Place> {
        self.places.last().filter(|_| self.is_here)
    }

    pub fn connected(&mut self, network: Option<String>) {
        self.connected = network;
    }

    /// Reports the networks of a scan, strongest first.
    pub fn scanned(&mut self, networks: Vec<String>, now: Instant) {
        let networks: Vec<String> = networks.into_iter().filter(|n| !is_common(n)).collect();
        let is_same = self.nearby.as_ref().is_some_and(|(at, before)| {
            now.duration_since(*at) <= NEARBY_FOR && is_similar(before, &networks)
        });
        if !is_same {
            self.similar_since = Some(now);
        }
        self.nearby = Some((now, networks));
    }

    pub fn located(&mut self, latitude: f64, longitude: f64, now: Instant) {
        self.location = Some((now, (latitude, longitude)));
    }

    /// How long ago the phone sent its location
    pub fn location_age(&self, now: Instant) -> Option<Duration> {
        self.location.map(|(at, _)| now.duration_since(at))
    }

    /// Finds the place that the device is at, and makes it the last one.
    fn find(&mut self, now: Instant) {
        self.is_here = false;
        let spot = self
            .location
            .filter(|(at, _)| now.duration_since(*at) <= LOCATION_FOR)
            .map(|(_, spot)| spot);
        let nearby = self
            .nearby
            .as_ref()
            .filter(|(at, _)| now.duration_since(*at) <= NEARBY_FOR)
            .map_or(vec![], |(_, networks)| networks.clone());
        let has_stayed = self
            .similar_since
            .is_some_and(|at| now.duration_since(at) >= STAYED_FOR);

        let fits = |place: &Place| match (spot, place.spot) {
            (Some(a), Some(b)) => distance_m(a, b) <= SAME_PLACE_M,
            _ => false,
        };
        let is_elsewhere = |place: &Place| spot.is_some() && place.spot.is_some() && !fits(place);
        let is_connected = |place: &Place| self.connected.as_ref() == Some(&place.name);
        // the last visit is the most likely one if several places fit
        let position = |test: &dyn Fn(&Place) -> bool| self.places.iter().rposition(test);
        let index = position(&|place| !place.is_moving() && fits(place))
            .or_else(|| {
                position(&|place| {
                    !place.is_moving()
                        && !is_elsewhere(place)
                        && is_similar(&place.networks, &nearby)
                })
            })
            .or_else(|| position(&|place| is_connected(place) && !is_elsewhere(place)));
        let place = match index {
            Some(index) => {
                // most readings are at the same place as the one before
                if index + 1 == self.places.len() {
                    self.is_here = true;
                    let place = &mut self.places[index];
                    if !place.is_moving() && has_stayed && is_similar(&place.networks, &nearby) {
                        place.learn_networks(&nearby);
                    }
                    if !place.is_moving() && place.networks.is_empty() {
                        place.learn_networks(&nearby);
                    }
                    if place.spot.is_none() && !place.is_moving() {
                        place.spot = spot;
                    }
                    return;
                }
                self.places.remove(index)
            }
            None => {
                // a phone's hotspot isn't a new place wherever it goes
                let is_new = !self.places.iter().any(&is_connected);
                let name = match (&self.connected, nearby.first()) {
                    (Some(network), _) if is_new || has_stayed => network.clone(),
                    // passing by isn't a visit
                    (None, Some(network)) if has_stayed => network.clone(),
                    _ => return,
                };
                Place {
                    name,
                    spot,
                    networks: if has_stayed { nearby } else { vec![] },
                    ..Default::default()
                }
            }
        };
        if self.places.len() >= MAX_PLACES {
            self.places.remove(0);
        }
        self.places.push(place);
        self.is_here = true;
        self.last_reading = None;
    }

    /// Call this for each reading of the tower in use. Returns true once for each
    /// tower that's unusual here.
    pub fn using(&mut self, plmn: &str, site: u32, now: Instant) -> bool {
        self.find(now);
        let last_reading = self.last_reading.replace(now);
        let Some(place) = self.places.last_mut().filter(|_| self.is_here) else {
            return false;
        };
        self.changed = true;
        if let Some(step) = last_reading.map(|at| now.duration_since(at))
            && step <= LONGEST_STEP
        {
            place.watched_ms += step.as_millis() as u64;
        }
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

    fn using(places: &mut Places, ssid: &str, site: u32, now: Instant) -> bool {
        places.connected(Some(ssid.to_string()));
        places.using("311480", site, now)
    }

    fn watch(places: &mut Places, ssid: &str, from: Instant, hours: u64) -> Instant {
        let mut now = from;
        for _ in 0..hours * 360 {
            now += Duration::from_secs(10);
            assert!(!using(places, ssid, 1, now));
        }
        now
    }

    fn names(networks: &[&str]) -> Vec<String> {
        networks.iter().map(|name| name.to_string()).collect()
    }

    fn here(places: &Places) -> Option<&str> {
        places.current().map(|place| place.name.as_str())
    }

    #[test]
    fn test_unusual_only_after_learning() {
        let mut places = Places::default();
        let now = watch(&mut places, "home", Instant::now(), 23);
        assert!(!using(&mut places, "home", 2, now));
        let now = watch(&mut places, "home", now, 2);
        assert!(places.current().unwrap().is_learned());
        assert!(!using(&mut places, "home", 2, now));
        assert!(using(&mut places, "home", 3, now));
        // only once
        assert!(!using(&mut places, "home", 3, now));
        // another place has to be learned first
        assert!(!using(&mut places, "work", 4, now));
        assert!(using(&mut places, "home", 4, now));
    }

    #[test]
    fn test_time_away_does_not_count() {
        let mut places = Places::default();
        let start = Instant::now();
        using(&mut places, "home", 1, start);
        using(&mut places, "home", 1, start + LEARN_FOR * 2);
        assert_eq!(places.current().unwrap().watched_ms, 0);
    }

    #[test]
    fn test_moving_network_is_never_unusual() {
        let mut places = Places::default();
        let now = watch(&mut places, "phone", Instant::now(), 1);
        for site in 0..60 {
            assert!(!using(&mut places, "phone", site, now));
        }
        let now = watch(&mut places, "phone", now, 25);
        assert!(!using(&mut places, "phone", 1000, now));
    }

    #[test]
    fn test_nearby_networks_tell_the_place() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let mut places = Places::default();
        let work = names(&["desk", "lobby", "cafe"]);
        // passing by isn't a visit, and neither are networks that are everywhere
        places.scanned(work.clone(), at(0));
        places.using("311480", 1, at(1));
        assert_eq!(here(&places), None);
        places.scanned(names(&["xfinitywifi", "eduroam", "bus"]), at(2));
        places.scanned(names(&["xfinitywifi", "eduroam", "tram"]), at(8));
        places.using("311480", 1, at(8));
        assert_eq!(here(&places), None);

        places.scanned(work, at(10));
        places.scanned(names(&["lobby", "desk", "printer"]), at(15));
        places.using("311480", 1, at(15));
        assert_eq!(here(&places), Some("lobby"));
        places.using("311480", 1, at(16));
        // not here anymore once the last scan is old
        places.using("311480", 1, at(40));
        assert_eq!(here(&places), None);
        // coming back is recognized right away, also on a phone's hotspot
        places.connected(Some("phone".to_string()));
        places.scanned(names(&["phone", "desk", "lobby"]), at(100));
        places.using("311480", 1, at(100));
        assert_eq!(here(&places), Some("lobby"));
        assert_eq!(places.places.len(), 1);
    }

    #[test]
    fn test_location_tells_the_place() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let mut places = Places::default();
        places.located(40.0, -75.0, at(0));
        using(&mut places, "home", 1, at(0));
        places.connected(None);
        // about 110 m away
        places.located(40.001, -75.0, at(5));
        places.using("311480", 1, at(5));
        assert_eq!(here(&places), Some("home"));
        // a network with the same name somewhere else is another place
        places.located(41.0, -75.0, at(60));
        using(&mut places, "home", 1, at(60));
        assert_eq!(here(&places), None);
        // unless the device only passes by
        for minute in [60, 65] {
            places.scanned(names(&["home", "neighbor"]), at(minute));
        }
        using(&mut places, "home", 1, at(65));
        assert_eq!(places.places.len(), 2);
        assert_eq!(places.current().unwrap().spot, Some((41.0, -75.0)));
        // old locations don't count
        places.connected(None);
        places.using("311480", 1, at(90));
        assert_eq!(here(&places), None);
        assert!((distance_m((0.0, 179.999), (0.0, -179.999)) - 222.4).abs() < 1.0);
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
        assert_eq!(Places::load(path.clone()).places, places.places);
        // what earlier versions saved
        let old = r#"[{"ssid":"home","watched_ms":5,"towers":[["311480",1]]}]"#;
        std::fs::write(&path, old).unwrap();
        let mut places = Places::load(path);
        using(&mut places, "home", 1, Instant::now());
        assert_eq!(places.places.len(), 1);
        assert_eq!(places.current().unwrap().watched_ms, 5);
    }
}
