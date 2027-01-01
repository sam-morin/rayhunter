//! Looks at each connection to a tower as one story. Many things that fake
//! towers do also happen with real ones, so they only count together: a tower
//! that doesn't belong here, that asks who the device is, never proves that it
//! knows the SIM, and then gets rid of the device.
//!
//! Like the score, the points are judgement calls. This comes on top of the
//! warnings of the analyzers and doesn't change them.

use std::collections::HashMap;
use std::path::PathBuf;

use log::warn;
use rayhunter::analysis::analyzer::{Event, EventType};
use rayhunter::diag::Message;
use rayhunter::diag::diaglog::LogBody;
use serde::{Deserialize, Serialize};

use crate::display::pages::Tower;
use crate::display::traffic::{Kind, TrafficMessage};

/// PCI and EARFCN, which together tell nearby cells apart
pub type CellKey = (u16, u32);

/// Points at which a connection is reported
const REPORT_AT: u32 = 60;
const HIGH_AT: u32 = 80;
/// Messages to the carrier are logged a bit after the radio messages that carry
/// them, so a connection is only judged after this
const SETTLED_MS: i64 = 2_000;
/// Without a message for this long, the tower is gone
const VANISHED_MS: i64 = 20_000;
/// How long a connection waits for what the signal tells about the tower
const REMEMBER_MS: i64 = 2 * 60 * 1000;
/// How long a tower stays out of place after it was noticed
const STANDS_OUT_MS: i64 = 60 * 60 * 1000;
/// The same tower again within this time isn't a new encounter
const SAME_MS: i64 = 30 * 60 * 1000;
const MAX_SAVED: usize = 50;
const MAX_STEPS: usize = 40;
const MAX_CONTACTS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Clue {
    /// Not normal at a place that the device knows well
    UnusualTower,
    /// Hardly known, and suddenly much stronger than the last tower
    SignalJump,
    /// Asked for the number of the SIM
    AskedForSim,
    /// Asked for the number of the device
    AskedForDevice,
    /// Asked who the device is, but never showed that it knows the SIM
    NeverProved,
    /// The SIM says that the tower's proof is wrong
    FalseProof,
    /// Wanted to go on without encryption
    NoEncryption,
    SentTo2g,
    SentAway,
    Vanished,
}

impl Clue {
    fn points(self) -> u32 {
        match self {
            Clue::UnusualTower => 25,
            Clue::SignalJump => 15,
            Clue::AskedForSim => 25,
            Clue::AskedForDevice => 15,
            Clue::NeverProved => 20,
            Clue::FalseProof => 35,
            Clue::NoEncryption => 35,
            Clue::SentTo2g => 35,
            // common, above all if the SIM has no plan
            Clue::SentAway => 10,
            Clue::Vanished => 10,
        }
    }

    /// What the tower did, or none if it's about the tower itself
    fn action(self) -> Option<&'static str> {
        match self {
            Clue::UnusualTower | Clue::SignalJump => None,
            Clue::AskedForSim => Some("asked for your ID"),
            Clue::AskedForDevice => Some("asked for your device's ID"),
            Clue::NeverProved => Some("never proved itself"),
            Clue::FalseProof => Some("gave a false proof"),
            Clue::NoEncryption => Some("turned encryption off"),
            Clue::SentTo2g => Some("sent you to 2G"),
            Clue::SentAway => Some("sent you away"),
            Clue::Vanished => Some("vanished"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct EncounterClue {
    pub clue: Clue,
    pub points: u32,
}

/// A connection to a tower that looks like a fake one
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Encounter {
    /// When it started, in Unix milliseconds by the modem's clock
    pub ts_ms: i64,
    pub severity: EventType,
    /// 0 to 100
    pub points: u32,
    /// Such as "Unusual tower asked for your ID, never proved itself, then
    /// sent you away"
    pub title: String,
    pub clues: Vec<EncounterClue>,
    /// None if the tower never said who it is
    pub plmn: Option<String>,
    pub cell: Option<u32>,
    pub place: Option<String>,
    /// Latitude and longitude, if a phone sent them
    pub location: Option<(f64, f64)>,
    /// Name of the recording that has it
    pub recording: Option<String>,
    /// How often this happened with the same tower in a row
    pub times: u32,
    /// The latest time
    pub last_ts_ms: i64,
    /// Everything that was said, without private data
    pub messages: Vec<TrafficMessage>,
}

/// Where the device is
#[derive(Clone, Default)]
pub struct Whereabouts {
    pub place: Option<String>,
    pub location: Option<(f64, f64)>,
    pub recording: Option<String>,
}

/// One radio connection
struct Contact {
    key: CellKey,
    tower: Option<(String, u32)>,
    started_ms: i64,
    last_ms: i64,
    is_over: bool,
    is_reported: bool,
    asked: Option<Clue>,
    has_proved: bool,
    gave_false_proof: bool,
    had_no_encryption: bool,
    was_sent_to_2g: bool,
    /// Whether the tower ended it, rather than being gone
    was_ended: bool,
    messages: Vec<TrafficMessage>,
}

impl Contact {
    fn add(&mut self, message: TrafficMessage) {
        self.last_ms = message.ts_ms;
        let fact = |key: &str| {
            let fact = message.facts.iter().find(|fact| fact.key == key);
            fact.map_or("", |fact| fact.value.as_ref())
        };
        match message.name.as_deref().unwrap_or_default() {
            // a question after the proof comes from the real network
            "EMMIdentityRequest" if !self.has_proved => {
                let clue = match fact("id_type") {
                    "IMSI" => Some(Clue::AskedForSim),
                    "IMEI" | "IMEISV" => Some(Clue::AskedForDevice),
                    _ => None,
                };
                // the number of the SIM is worse
                if self.asked != Some(Clue::AskedForSim) {
                    self.asked = clue.or(self.asked);
                }
            }
            // the SIM only answers if the network knows its secret
            "EMMAuthenticationResponse" => self.has_proved = true,
            // without encryption, this takes no secret
            "EMMSecurityModeComplete" => self.has_proved |= !self.had_no_encryption,
            "EMMAuthenticationFailure" if fact("emm_cause") == "MACFailure" => {
                self.gave_false_proof = true;
            }
            "EMMSecurityModeCommand" if fact("nas_ciphering").contains("EEA0") => {
                self.had_no_encryption = true;
            }
            "SecurityModeCommand" if fact("ciphering") == "0" => self.had_no_encryption = true,
            "RrcConnectionRelease" => {
                self.was_ended = true;
                self.is_over = true;
                self.was_sent_to_2g |= fact("redirect") == "Geran";
            }
            "RrcConnectionReject"
            | "EMMAttachReject"
            | "EMMTrackingAreaUpdateReject"
            | "EMMServiceReject" => self.was_ended = true,
            _ => {}
        }
        // the envelopes only repeat what's inside
        let is_envelope = message
            .name
            .as_ref()
            .is_some_and(|name| name.ends_with("InformationTransfer"));
        if !is_envelope && self.messages.len() < MAX_STEPS {
            self.messages.push(message);
        }
    }

    fn clues(&self, stands_out: impl Fn(Clue) -> bool) -> Vec<EncounterClue> {
        let mut clues = vec![];
        clues.extend(
            [Clue::UnusualTower, Clue::SignalJump]
                .into_iter()
                .filter(|clue| stands_out(*clue)),
        );
        if let Some(asked) = self.asked.filter(|_| !self.has_proved) {
            clues.extend([asked, Clue::NeverProved]);
        }
        if self.gave_false_proof {
            clues.push(Clue::FalseProof);
        }
        if self.had_no_encryption {
            clues.push(Clue::NoEncryption);
        }
        if self.was_sent_to_2g {
            clues.push(Clue::SentTo2g);
        } else if !self.has_proved {
            clues.push(if self.was_ended {
                Clue::SentAway
            } else {
                Clue::Vanished
            });
        }
        clues
            .into_iter()
            .map(|clue| EncounterClue {
                clue,
                points: clue.points(),
            })
            .collect()
    }
}

/// Puts the clues into one sentence, or only the first `most` things
fn sentence(clues: &[EncounterClue], most: usize) -> String {
    let has = |clue| clues.iter().any(|c| c.clue == clue);
    let who = if has(Clue::UnusualTower) {
        "Unusual tower"
    } else if has(Clue::SignalJump) {
        "Sudden strong tower"
    } else {
        "Tower"
    };
    let actions: Vec<&str> = clues.iter().filter_map(|c| c.clue.action()).collect();
    let mut text = who.to_string();
    for (i, action) in actions.iter().take(most).enumerate() {
        text += match i {
            0 => " ",
            _ if i + 1 == actions.len() => ", then ",
            _ => ", ",
        };
        text += action;
    }
    text
}

#[derive(Default)]
pub struct Encounters {
    path: Option<PathBuf>,
    /// Oldest first
    saved: Vec<Encounter>,
    /// Latest last
    contacts: Vec<Contact>,
    /// Network and site of towers that are out of place, and since when
    standing_out: Vec<(i64, (String, u32), Clue)>,
    /// Not reported yet
    found: Vec<Event>,
    changed: bool,
}

/// The cell that a radio message is from or for
pub fn cell_key(message: &Message) -> Option<CellKey> {
    match message {
        Message::Log {
            body: LogBody::LteRrcOtaMessage { packet, .. },
            ..
        } => Some((packet.get_phy_cell_id(), packet.get_earfcn())),
        _ => None,
    }
}

impl Encounters {
    pub fn load(path: PathBuf) -> Self {
        let saved = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("starting without encounters, as {path:?} is broken: {e}");
                vec![]
            }),
            Err(_) => vec![],
        };
        Encounters {
            path: Some(path),
            saved,
            ..Default::default()
        }
    }

    /// Latest first
    pub fn latest(&self) -> Vec<Encounter> {
        self.saved.iter().rev().cloned().collect()
    }

    /// What was found since the last call, as warnings
    pub fn take_found(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.found)
    }

    /// Notes that a tower is out of place.
    pub fn stands_out(&mut self, plmn: &str, site: u32, clue: Clue, ts_ms: i64) {
        self.standing_out.retain(|(at, tower, other)| {
            (ts_ms - at).abs() <= STANDS_OUT_MS
                && !(tower.0 == plmn && tower.1 == site && *other == clue)
        });
        self.standing_out
            .push((ts_ms, (plmn.to_string(), site), clue));
    }

    /// Adds a message between the device and a tower. Broadcasts don't matter.
    pub fn add(&mut self, key: Option<CellKey>, message: TrafficMessage) {
        if !matches!(message.kind, Kind::Radio | Kind::Network) {
            return;
        }
        let is_request = matches!(
            message.name.as_deref(),
            Some("RrcConnectionRequest" | "RrcConnectionReestablishmentRequest")
        );
        if let Some(key) = key
            && (is_request || self.contacts.last().is_none_or(|last| last.key != key))
        {
            if let Some(last) = self.contacts.last_mut() {
                last.is_over = true;
            }
            if self.contacts.len() >= MAX_CONTACTS {
                self.contacts.remove(0);
            }
            self.contacts.push(Contact {
                key,
                tower: None,
                started_ms: message.ts_ms,
                last_ms: message.ts_ms,
                is_over: false,
                is_reported: false,
                asked: None,
                has_proved: false,
                gave_false_proof: false,
                had_no_encryption: false,
                was_sent_to_2g: false,
                was_ended: false,
                messages: vec![],
            });
        }
        // what the device wants to say is logged before it connects to say it
        if message.name.as_deref() == Some("RandomAccess") {
            return;
        }
        if let Some(contact) = self.contacts.last_mut() {
            contact.add(message);
        }
    }

    /// Judges the connections that are over. Call this regularly.
    pub fn judge(
        &mut self,
        ts_ms: i64,
        towers: &HashMap<CellKey, Tower>,
        whereabouts: impl Fn() -> Whereabouts,
    ) {
        for contact in &mut self.contacts {
            if contact.tower.is_none() {
                let tower = towers.get(&contact.key);
                contact.tower = tower.map(|tower| (tower.plmn.clone(), tower.cell));
            }
            let quiet_ms = ts_ms - contact.last_ms;
            contact.is_over |= quiet_ms > VANISHED_MS;
            if !contact.is_over || contact.is_reported || quiet_ms < SETTLED_MS {
                continue;
            }
            let clues = contact.clues(|clue| {
                self.standing_out.iter().any(|(at, (plmn, site), other)| {
                    *other == clue
                        && (contact.started_ms - at).abs() <= STANDS_OUT_MS
                        && contact
                            .tower
                            .as_ref()
                            .is_some_and(|(p, cell)| p == plmn && cell >> 8 == *site)
                })
            });
            let points = clues.iter().map(|clue| clue.points).sum::<u32>().min(100);
            if points < REPORT_AT {
                continue;
            }
            contact.is_reported = true;
            self.changed = true;
            let (plmn, cell) = contact.tower.clone().unzip();
            if let Some(last) = self.saved.last_mut()
                && (&last.plmn, last.cell) == (&plmn, cell)
                && (contact.started_ms - last.last_ts_ms).abs() <= SAME_MS
                && points <= last.points
            {
                last.times += 1;
                last.last_ts_ms = contact.started_ms;
                continue;
            }
            let severity = if points >= HIGH_AT {
                EventType::High
            } else {
                EventType::Medium
            };
            // the device's screen has little room
            self.found.push(Event {
                event_type: severity,
                message: sentence(&clues, 2),
            });
            let Whereabouts {
                place,
                location,
                recording,
            } = whereabouts();
            if self.saved.len() >= MAX_SAVED {
                self.saved.remove(0);
            }
            self.saved.push(Encounter {
                ts_ms: contact.started_ms,
                severity,
                points,
                title: sentence(&clues, usize::MAX),
                clues,
                plmn,
                cell,
                place,
                location,
                recording,
                times: 1,
                last_ts_ms: contact.started_ms,
                messages: contact.messages.clone(),
            });
        }
        self.contacts
            .retain(|contact| !contact.is_over || ts_ms - contact.last_ms <= REMEMBER_MS);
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
    use crate::display::traffic::Fact;

    const KEY: CellKey = (7, 5230);
    const SITE: u32 = 1234;

    struct Test {
        encounters: Encounters,
        towers: HashMap<CellKey, Tower>,
        ts_ms: i64,
    }

    impl Test {
        fn new(signs: &[Clue]) -> Self {
            let tower = |cell| Tower {
                plmn: "311480".to_string(),
                tac: 1,
                cell,
                earfcn: KEY.1,
            };
            let towers = HashMap::from([(KEY, tower(SITE << 8)), ((8, 5230), tower(99 << 8))]);
            let mut encounters = Encounters::default();
            for clue in signs {
                encounters.stands_out("311480", SITE, *clue, 0);
            }
            Test {
                encounters,
                towers,
                ts_ms: 1000,
            }
        }

        fn say(&mut self, key: Option<CellKey>, names: &[&str]) {
            for text in names {
                let (name, fact) = text.split_once(' ').unwrap_or((text, ""));
                let fact = fact.split_once('=').map(|(key, value)| Fact {
                    key: key.to_string().into(),
                    value: value.to_string(),
                });
                self.ts_ms += 100;
                let message = TrafficMessage {
                    id: 0,
                    ts_ms: self.ts_ms,
                    uplink: false,
                    kind: if name.starts_with("EMM") {
                        Kind::Network
                    } else {
                        Kind::Radio
                    },
                    name: Some(name.to_string()),
                    facts: fact.into_iter().collect(),
                    size: 1,
                    is_private: false,
                    warning: None,
                };
                let key = key.filter(|_| message.kind == Kind::Radio);
                self.encounters.add(key, message);
                self.judge();
            }
        }

        fn judge(&mut self) {
            self.encounters
                .judge(self.ts_ms, &self.towers, Whereabouts::default);
        }

        /// Says it, waits and returns what was found.
        fn after(&mut self, names: &[&str]) -> Vec<String> {
            self.say(Some(KEY), names);
            self.ts_ms += SETTLED_MS;
            self.judge();
            let found = self.encounters.take_found();
            found.into_iter().map(|event| event.message).collect()
        }
    }

    const CATCHER: [&str; 5] = [
        "RrcConnectionRequest",
        "EMMAttachRequest",
        "EMMIdentityRequest id_type=IMSI",
        "RrcConnectionRelease release_cause=1",
        // logged after the connection ended
        "EMMAttachReject emm_cause=PLMNNotAllowed",
    ];

    #[test]
    fn test_imsi_catcher() {
        let mut test = Test::new(&[Clue::UnusualTower]);
        assert_eq!(
            test.after(&CATCHER),
            ["Unusual tower asked for your ID, never proved itself"]
        );
        let encounter = &test.encounters.latest()[0];
        assert_eq!(
            encounter.title,
            "Unusual tower asked for your ID, never proved itself, then sent you away"
        );
        assert_eq!(
            (encounter.points, encounter.severity),
            (80, EventType::High)
        );
        assert_eq!(encounter.cell, Some(SITE << 8));
        assert_eq!(encounter.messages.len(), CATCHER.len());

        // it goes on, but that's not news
        assert!(test.after(&CATCHER).is_empty());
        assert_eq!(test.encounters.latest()[0].times, 2);
        test.ts_ms += SAME_MS * 2;
        // it's no longer out of place by then
        test.encounters
            .stands_out("311480", SITE, Clue::SignalJump, test.ts_ms);
        assert_eq!(test.after(&CATCHER).len(), 1);
        assert_eq!(test.encounters.latest().len(), 2);
    }

    #[test]
    fn test_one_thing_alone_is_fine() {
        // a real tower of another carrier does all of this
        assert!(Test::new(&[]).after(&CATCHER).is_empty());
        // the tower is out of place, but all else is normal
        let signs = [Clue::UnusualTower, Clue::SignalJump];
        for ending in [
            "EMMAttachReject emm_cause=ESMFailure",
            "RrcConnectionReject",
        ] {
            let mut test = Test::new(&signs);
            assert!(test.after(&["RrcConnectionRequest", ending]).is_empty());
            test.ts_ms += VANISHED_MS;
            test.judge();
            assert!(test.encounters.take_found().is_empty());
        }
    }

    #[test]
    fn test_proof_clears_the_question() {
        let mut test = Test::new(&[Clue::UnusualTower, Clue::SignalJump]);
        let found = test.after(&[
            "RrcConnectionRequest",
            "EMMIdentityRequest id_type=IMSI",
            "EMMAuthenticationRequest",
            "EMMAuthenticationResponse",
            "RrcConnectionRelease release_cause=1",
        ]);
        assert!(found.is_empty(), "{found:?}");
        // the proof to one connection says nothing about the next
        assert_eq!(test.after(&CATCHER).len(), 1);
    }

    #[test]
    fn test_other_attacks() {
        for (signs, said, expected) in [
            (
                &[][..],
                &[
                    "EMMIdentityRequest id_type=IMSI",
                    "RrcConnectionRelease redirect=Geran",
                ][..],
                "Tower asked for your ID, never proved itself",
            ),
            (
                &[Clue::UnusualTower],
                &["RrcConnectionRelease redirect=Geran"],
                "Unusual tower sent you to 2G",
            ),
            (
                &[Clue::UnusualTower],
                &["EMMAuthenticationFailure emm_cause=MACFailure"],
                "Unusual tower gave a false proof, then vanished",
            ),
            (
                &[Clue::SignalJump],
                &[
                    "EMMIdentityRequest id_type=IMSI",
                    "EMMSecurityModeCommand nas_ciphering=EPSEncryptionAlgorithmEEA0Null",
                ],
                "Sudden strong tower asked for your ID, never proved itself",
            ),
        ] {
            let mut test = Test::new(signs);
            test.say(Some(KEY), &["RrcConnectionRequest"]);
            test.say(Some(KEY), said);
            test.ts_ms += VANISHED_MS;
            assert_eq!(test.after(&[]), [expected]);
        }
    }

    #[test]
    fn test_clues_of_different_towers_stay_apart() {
        let mut test = Test::new(&[Clue::UnusualTower]);
        // the unusual tower only lets the device connect, another one asks
        test.say(Some(KEY), &["RrcConnectionRequest", "RrcConnectionRelease"]);
        test.say(Some((8, 5230)), &CATCHER);
        test.ts_ms += VANISHED_MS;
        assert!(test.after(&[]).is_empty());
    }

    #[test]
    fn test_tower_is_noticed_late() {
        let mut test = Test::new(&[]);
        assert!(test.after(&CATCHER).is_empty());
        // the signal is only measured now
        test.encounters
            .stands_out("311480", SITE, Clue::UnusualTower, test.ts_ms);
        assert_eq!(test.after(&[]).len(), 1);
    }

    #[test]
    fn test_saving() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("encounters.json");
        let mut test = Test::new(&[Clue::UnusualTower]);
        test.encounters.path = Some(path.clone());
        assert!(test.encounters.unsaved().is_none());
        test.after(&CATCHER);
        let (path, json) = test.encounters.unsaved().unwrap();
        std::fs::write(&path, json).unwrap();
        let loaded = Encounters::load(path);
        assert_eq!(loaded.latest(), test.encounters.latest());
    }
}
