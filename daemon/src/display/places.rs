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
/// For places that the user named, which don't move however many towers they have
const MAX_OWN_TOWERS: usize = 500;
const MAX_OWN_PLACES: usize = 10;
/// How much fits on the device's screen
const MAX_NAME_LEN: usize = 16;
/// Places that are always there to choose
const DEFAULT_PLACES: [&str; 2] = ["Home", "Work"];
/// How far from a chosen place the device is surely elsewhere
const AWAY_M: f64 = 1000.0;
/// Going through the modes must not teach each of them the towers here
const SETTLE_FOR: Duration = Duration::from_secs(10);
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

/// How to tell which towers are normal
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Mode {
    /// Finds out by itself where the device is
    #[default]
    Auto,
    /// Everything is new, so no tower is out of place
    Travel,
    /// The user says that the device is at this place
    Place(String),
}

impl Mode {
    pub fn name(&self) -> &str {
        match self {
            Mode::Auto => "Auto",
            Mode::Travel => "Travel",
            Mode::Place(name) => name,
        }
    }
}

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
    /// Whether the user named it
    #[serde(default)]
    pub is_own: bool,
    /// The place found by itself that this one started with
    #[serde(default)]
    pub origin: Option<String>,
}

impl Place {
    fn own(name: &str) -> Self {
        Place {
            name: name.to_string(),
            is_own: true,
            ..Default::default()
        }
    }

    fn is_empty(&self) -> bool {
        self.watched_ms == 0 && self.towers.is_empty()
    }

    /// Counts the time here. Returns whether the tower is unusual.
    fn using(&mut self, plmn: &str, site: u32, step: Option<Duration>) -> bool {
        if let Some(step) = step
            && step <= LONGEST_STEP
        {
            self.watched_ms += step.as_millis() as u64;
        }
        if self.is_moving() || self.towers.iter().any(|(p, s)| p == plmn && *s == site) {
            return false;
        }
        if self.towers.len() >= MAX_OWN_TOWERS {
            self.towers.remove(0);
        }
        self.towers.push((plmn.to_string(), site));
        self.is_learned() && !self.is_moving()
    }

    pub fn is_learned(&self) -> bool {
        self.watched_ms >= LEARN_FOR.as_millis() as u64
    }

    pub fn is_moving(&self) -> bool {
        !self.is_own && self.towers.len() > MAX_TOWERS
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

pub fn distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    const M_PER_DEGREE: f64 = 111_195.0;
    let east = (b.1 - a.1 + 540.0).rem_euclid(360.0) - 180.0;
    let east = east * a.0.to_radians().cos();
    (b.0 - a.0).hypot(east) * M_PER_DEGREE
}

/// What's saved about the modes
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Modes {
    mode: Mode,
    /// The places that the user named
    places: Vec<Place>,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            mode: Mode::Auto,
            places: DEFAULT_PLACES.map(Place::own).to_vec(),
        }
    }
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
    modes: Modes,
    modes_path: Option<PathBuf>,
    modes_changed: bool,
    mode_since: Option<Instant>,
    /// Whether the device seems to be elsewhere than the chosen place
    is_away: bool,
    /// Where the device was when a place was chosen
    chosen_at: Option<Place>,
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
        let modes_path = path.with_file_name("modes.json");
        let modes = match std::fs::read(&modes_path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("forgetting the modes, as {modes_path:?} is broken: {e}");
                Modes::default()
            }),
            Err(_) => Modes::default(),
        };
        Places {
            path: Some(path),
            places,
            modes,
            modes_path: Some(modes_path),
            ..Default::default()
        }
    }

    /// Where the device is, if that's known
    pub fn current(&self) -> Option<&Place> {
        match &self.modes.mode {
            Mode::Auto => self.places.last().filter(|_| self.is_here),
            Mode::Travel => None,
            Mode::Place(_) => self.chosen().filter(|_| !self.is_away),
        }
    }

    pub fn mode(&self) -> &Mode {
        &self.modes.mode
    }

    /// Whether the device seems to be elsewhere than the mode says
    pub fn is_away(&self) -> bool {
        self.is_away
    }

    /// The places to choose from
    pub fn own_places(&self) -> &[Place] {
        &self.modes.places
    }

    fn chosen(&self) -> Option<&Place> {
        let name = self.modes.mode.name();
        self.modes.places.iter().find(|place| place.name == name)
    }

    /// Changes the mode, and adds the place if it's new.
    pub fn set_mode(&mut self, mut mode: Mode, now: Instant) -> Result<(), &'static str> {
        if let Mode::Place(name) = &mut mode {
            *name = name.trim().to_string();
            let places = &mut self.modes.places;
            // also finds "home"
            let same = places
                .iter()
                .find(|place| place.name.to_lowercase() == name.to_lowercase());
            if let Some(place) = same {
                *name = place.name.clone();
            } else if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
                return Err("a name needs 1 to 16 characters");
            } else if ["auto", "travel"].contains(&name.to_lowercase().as_str()) {
                return Err("there's already a mode with this name");
            } else if places.len() >= MAX_OWN_PLACES {
                return Err("there are too many places, remove one first");
            } else {
                places.push(Place::own(name));
            }
        }
        if mode == self.modes.mode {
            return Ok(());
        }
        if self.modes.mode == Mode::Auto {
            self.chosen_at = self.current().filter(|place| !place.is_moving()).cloned();
        }
        if mode == Mode::Auto {
            self.chosen_at = None;
        }
        self.modes.mode = mode;
        self.mode_since = Some(now);
        self.modes_changed = true;
        self.last_reading = None;
        self.is_here = false;
        self.is_away = false;
        Ok(())
    }

    /// All modes to choose from
    pub fn all_modes(&self) -> Vec<Mode> {
        let places = self.modes.places.iter();
        std::iter::once(Mode::Auto)
            .chain(places.map(|place| Mode::Place(place.name.clone())))
            .chain([Mode::Travel])
            .collect()
    }

    /// Forgets what's normal at a place, and the place itself unless it's always
    /// there to choose. Returns false if there's no such place.
    pub fn forget(&mut self, name: &str, now: Instant) -> bool {
        let places = &mut self.modes.places;
        let Some(index) = places.iter().position(|place| place.name == name) else {
            return false;
        };
        if DEFAULT_PLACES.contains(&name) {
            places[index] = Place::own(name);
        } else {
            places.remove(index);
            if self.modes.mode.name() == name {
                let _ = self.set_mode(Mode::Auto, now);
            }
        }
        // starting over doesn't mean to start with the same again
        self.chosen_at = None;
        self.last_reading = None;
        self.modes_changed = true;
        true
    }

    /// Like `using`, at the place that the user chose
    fn using_chosen(&mut self, plmn: &str, site: u32, now: Instant) -> bool {
        if self
            .mode_since
            .is_some_and(|at| now.duration_since(at) < SETTLE_FOR)
        {
            return false;
        }
        let spot = self.location(now);
        let nearby = self.nearby(now);
        let step = self.last_reading.replace(now);
        let step = step.map(|at| now.duration_since(at));
        let name = self.modes.mode.name().to_string();
        let places = &mut self.modes.places;
        let Some(index) = places.iter().position(|place| place.name == name) else {
            return false;
        };
        // what it learned by itself here counts, but only for one place
        if let Some(start) = self.chosen_at.take()
            && places[index].is_empty()
            && !places
                .iter()
                .any(|p| p.origin.as_ref() == Some(&start.name))
        {
            places[index] = Place {
                name,
                is_own: true,
                origin: Some(start.name.clone()),
                ..start
            };
        }
        let place = &mut places[index];
        let is_similar_here = is_similar(&place.networks, &nearby);
        self.is_away = match (spot, place.spot) {
            (Some(a), Some(b)) => distance_m(a, b) > AWAY_M,
            _ => place.networks.len() >= 2 && nearby.len() >= 2 && !is_similar_here,
        };
        if self.is_away {
            self.last_reading = None;
            return false;
        }
        if place.networks.is_empty() || is_similar_here {
            place.learn_networks(&nearby);
        }
        place.spot = place.spot.or(spot);
        self.modes_changed = true;
        place.using(plmn, site, step)
    }

    /// Networks of the last scan, unless it's been a while
    fn nearby(&self, now: Instant) -> Vec<String> {
        self.nearby
            .as_ref()
            .filter(|(at, _)| now.duration_since(*at) <= NEARBY_FOR)
            .map_or(vec![], |(_, networks)| networks.clone())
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

    /// Where the phone is, unless it's been a while
    pub fn location(&self, now: Instant) -> Option<(f64, f64)> {
        self.location
            .filter(|(at, _)| now.duration_since(*at) <= LOCATION_FOR)
            .map(|(_, spot)| spot)
    }

    /// Finds the place that the device is at, and makes it the last one.
    fn find(&mut self, now: Instant) {
        self.is_here = false;
        let spot = self.location(now);
        let nearby = self.nearby(now);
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
        match self.modes.mode {
            Mode::Auto => self.find(now),
            Mode::Travel => return false,
            Mode::Place(_) => return self.using_chosen(plmn, site, now),
        }
        let last_reading = self.last_reading.replace(now);
        let Some(place) = self.places.last_mut().filter(|_| self.is_here) else {
            return false;
        };
        self.changed = true;
        place.using(plmn, site, last_reading.map(|at| now.duration_since(at)))
    }

    pub fn unsaved_modes(&mut self) -> Option<(PathBuf, Vec<u8>)> {
        let path = self.modes_path.clone()?;
        if !std::mem::take(&mut self.modes_changed) {
            return None;
        }
        Some((path, serde_json::to_vec(&self.modes).ok()?))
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

    fn home() -> Mode {
        Mode::Place("Home".to_string())
    }

    #[test]
    fn test_chosen_place_starts_with_what_was_learned() {
        let mut places = Places::default();
        let now = watch(&mut places, "my wifi", Instant::now(), 20);
        places.set_mode(home(), now).unwrap();
        // it goes on where it was
        let now = watch(&mut places, "my wifi", now + SETTLE_FOR, 5);
        assert_eq!(here(&places), Some("Home"));
        assert!(places.current().unwrap().is_learned());
        assert!(using(&mut places, "my wifi", 2, now));
        // many towers don't make it a place that moves
        for site in 100..200 {
            assert!(using(&mut places, "my wifi", site, now));
        }
        // but only one place starts with it
        places.set_mode(Mode::Auto, now).unwrap();
        using(&mut places, "my wifi", 1, now);
        assert_eq!(here(&places), Some("my wifi"));
        places.set_mode(Mode::Place("Work".into()), now).unwrap();
        using(&mut places, "my wifi", 1, now + SETTLE_FOR);
        assert_eq!(places.current().unwrap().towers.len(), 1);
        assert_eq!(places.current().unwrap().watched_ms, 0);
    }

    #[test]
    fn test_going_through_the_modes() {
        let now = Instant::now();
        let mut places = Places::default();
        places.set_mode(Mode::Place(" Cabin ".into()), now).unwrap();
        let modes = places.all_modes();
        let names: Vec<_> = modes.iter().map(Mode::name).collect();
        assert_eq!(names, ["Auto", "Home", "Work", "Cabin", "Travel"]);
        for mode in modes {
            places.set_mode(mode, now).unwrap();
            using(&mut places, "wifi", 1, now);
        }
        // nothing was learned on the way
        assert!(places.own_places().iter().all(Place::is_empty));
        for name in ["", "travel", "a very long name for a place"] {
            assert!(places.set_mode(Mode::Place(name.into()), now).is_err());
        }
        places.set_mode(Mode::Place("home".into()), now).unwrap();
        assert_eq!(places.mode(), &home());
        assert_eq!(places.own_places().len(), 3);
    }

    #[test]
    fn test_nothing_is_unusual_while_traveling() {
        let mut places = Places::default();
        let now = watch(&mut places, "home", Instant::now(), 25);
        places.set_mode(Mode::Travel, now).unwrap();
        for site in 2..50 {
            assert!(!using(&mut places, "home", site, now + LEARN_FOR));
        }
        assert!(places.current().is_none());
        // and it isn't learned either
        places.set_mode(Mode::Auto, now).unwrap();
        assert!(using(&mut places, "home", 2, now + LEARN_FOR));
    }

    #[test]
    fn test_chosen_place_pauses_elsewhere() {
        let mut places = Places::default();
        let start = Instant::now();
        places.set_mode(home(), start).unwrap();
        places.scanned(names(&["a", "b", "c"]), start);
        let now = watch(&mut places, "x", start + SETTLE_FOR, 25);
        // other networks
        places.scanned(names(&["d", "e", "f"]), now);
        assert!(!using(&mut places, "x", 2, now));
        assert!(places.is_away() && places.current().is_none());
        places.scanned(names(&["c", "b", "g"]), now);
        assert!(using(&mut places, "x", 2, now));
        // the phone's location knows better than the networks
        places.located(40.0, -75.0, now);
        assert!(using(&mut places, "x", 3, now));
        places.located(40.02, -75.0, now);
        assert!(!using(&mut places, "x", 4, now));
        places.located(40.005, -75.0, now);
        assert!(using(&mut places, "x", 4, now));
        assert!(!places.is_away());
    }

    #[test]
    fn test_forgetting() {
        let now = Instant::now();
        let mut places = Places::default();
        places.set_mode(Mode::Place("Cabin".into()), now).unwrap();
        using(&mut places, "x", 1, now + SETTLE_FOR);
        assert!(places.forget("Cabin", now));
        assert!(!places.forget("Cabin", now));
        assert_eq!(places.mode(), &Mode::Auto);
        places.set_mode(home(), now).unwrap();
        using(&mut places, "x", 1, now + SETTLE_FOR);
        assert!(places.forget("Home", now));
        assert_eq!(places.mode(), &home());
        assert!(places.own_places()[0].is_empty());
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
        places
            .set_mode(Mode::Place("Cabin".into()), Instant::now())
            .unwrap();
        let (modes_path, json) = places.unsaved_modes().unwrap();
        std::fs::write(&modes_path, json).unwrap();
        assert_eq!(Places::load(path.clone()).modes, places.modes);
        std::fs::remove_file(&modes_path).unwrap();
        // what earlier versions saved
        let old = r#"[{"ssid":"home","watched_ms":5,"towers":[["311480",1]]}]"#;
        std::fs::write(&path, old).unwrap();
        let mut places = Places::load(path);
        using(&mut places, "home", 1, Instant::now());
        assert_eq!(places.places.len(), 1);
        assert_eq!(places.current().unwrap().watched_ms, 5);
    }
}
