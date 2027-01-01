//! The latest messages between the device and towers, for the web page. They're
//! the same ones as in the PCAP. To save work, they're only decoded once somebody
//! looks at them.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rayhunter::analysis::analyzer::{Event, EventType};
use rayhunter::analysis::information_element::{InformationElement, InformationElementError};
use rayhunter::diag::Message;
use rayhunter::gsmtap::{GsmtapMessage, GsmtapType, LteRrcSubtype, parser};
use serde::{Deserialize, Serialize};

const MAX_MESSAGES: usize = 300;

/// These have, or can have, a number that tells who somebody is, or something
/// else that is private.
const PRIVATE: &[&str] = &[
    "Paging",
    "RrcConnectionRequest",
    "RrcConnectionReestablishmentRequest",
    "RrcConnectionSetupComplete",
    "UlInformationTransfer",
    "DlInformationTransfer",
    "RrcConnectionReconfiguration",
    "EMMAttachRequest",
    "EMMAttachAccept",
    "EMMDetachRequestMO",
    "EMMTrackingAreaUpdateRequest",
    "EMMTrackingAreaUpdateAccept",
    "EMMGUTIReallocCommand",
    "EMMIdentityResponse",
    "EMMSecurityModeComplete",
    "EMMExtServiceRequest",
    // can have the login for the carrier's data network
    "InformationResponse",
    // text messages
    "EMMDLNASTransport",
    "EMMULNASTransport",
    // location requests and answers
    "EMMDLGenericNASTransport",
    "EMMULGenericNASTransport",
    "UeInformationResponse_r9",
    // data, and the address for it
    "EMMCPServiceRequest",
    "DataTransport",
    "ActDefaultEPSBearerCtxtRequest",
];

#[derive(Clone)]
struct Captured {
    id: u64,
    ts_ms: i64,
    message: Arc<GsmtapMessage>,
    warning: Option<Event>,
}

pub struct Traffic {
    /// Changes when the daemon restarts, as IDs start over then
    session: u64,
    last_id: u64,
    /// Oldest first
    messages: VecDeque<Captured>,
}

impl Default for Traffic {
    fn default() -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Traffic {
            session: now.map_or(0, |time| time.as_micros() as u64),
            last_id: 0,
            messages: VecDeque::new(),
        }
    }
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct TrafficList {
    /// Changes when the daemon restarts, as IDs start over then
    pub session: u64,
    /// Oldest first
    pub messages: Vec<TrafficMessage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Kind {
    /// What towers tell everybody
    Broadcast,
    /// Towers calling for phones
    Paging,
    /// RRC: the radio connection to the tower
    Radio,
    /// NAS: what the device and the carrier's network tell each other
    Network,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct TrafficMessage {
    pub id: u64,
    /// Unix time in milliseconds by the modem's clock, same as in the pcap
    pub ts_ms: i64,
    /// Whether the device sent it
    pub uplink: bool,
    pub kind: Kind,
    /// Such as "RrcConnectionRequest", or none if it couldn't be decoded
    pub name: Option<String>,
    /// The most interesting values in it
    pub facts: Vec<Fact>,
    /// In bytes
    pub size: usize,
    /// Whether it can have a number that tells who somebody is, or something else
    /// that is private
    pub is_private: bool,
    pub warning: Option<TrafficWarning>,
}

/// Something worth knowing in a message
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Fact {
    /// Such as "release_cause"
    pub key: Cow<'static, str>,
    /// As in the specification, such as "1" or "PLMNNotAllowed"
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct TrafficWarning {
    pub severity: EventType,
    pub message: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct TrafficDetails {
    /// All fields, as Rust's debug format writes them, or why it can't be decoded
    pub decoded: String,
    /// Two digits for each byte
    pub hex: String,
}

/// The messages of a diag container that the PCAP has too, by their index
pub fn pcap_message(message: &Message) -> Option<(i64, GsmtapMessage)> {
    let (timestamp, message) = parser::parse(message.clone()).ok()??;
    Some((timestamp.to_datetime().timestamp_millis(), message))
}

/// Whether it's between this device and a tower, and not for everybody
pub fn is_personal(message: &GsmtapMessage) -> bool {
    !matches!(
        message.header.gsmtap_type,
        GsmtapType::LteRrc(LteRrcSubtype::BcchBch | LteRrcSubtype::BcchDlSch | LteRrcSubtype::PCCH)
    )
}

impl Traffic {
    pub fn add(&mut self, ts_ms: i64, message: GsmtapMessage, warning: Option<Event>) {
        if self.messages.len() >= MAX_MESSAGES {
            self.messages.pop_front();
        }
        self.last_id += 1;
        self.messages.push_back(Captured {
            id: self.last_id,
            ts_ms,
            message: Arc::new(message),
            warning,
        });
    }

    /// Returns a function that decodes those after `id`, which takes a while.
    pub fn after(&self, id: u64) -> impl FnOnce() -> TrafficList + Send + use<> {
        let session = self.session;
        let messages = self.messages.iter().filter(|message| message.id > id);
        let messages: Vec<Captured> = messages.cloned().collect();
        move || TrafficList {
            session,
            messages: messages.iter().map(describe).collect(),
        }
    }

    pub fn details(&self, id: u64) -> Option<impl FnOnce() -> TrafficDetails + Send + use<>> {
        let captured = self.messages.iter().find(|message| message.id == id)?;
        let message = captured.message.clone();
        Some(move || TrafficDetails {
            decoded: decode(&message).unwrap_or_else(|err| err.to_string()),
            hex: message.payload.iter().map(|b| format!("{b:02x}")).collect(),
        })
    }
}

fn decode(message: &GsmtapMessage) -> Result<String, InformationElementError> {
    match InformationElement::try_from(message)? {
        InformationElement::LTE(element) => Ok(format!("{element:?}")),
        other => Ok(format!("{other:?}")),
    }
}

/// The word at the start of `text`, such as a name or a number
fn word(text: &str) -> &str {
    let end = text.find(|c: char| !c.is_alphanumeric() && c != '_');
    &text[..end.unwrap_or(text.len())]
}

/// What the message is called in the specification. `decoded` is such as
/// "UlCcch(UL_CCCH_Message { message: C1(RrcConnectionRequest(..." or
/// "NAS(EMMMessage(EMMAttachReject(...".
fn name(decoded: &str) -> Option<&str> {
    let (_, rest) = if let Some(nas) = decoded.strip_prefix("NAS(") {
        nas.split_once('(')?
    } else if decoded.starts_with("BcchBch(") {
        return Some("MasterInformationBlock");
    } else {
        decoded.split_once("message: C1(")?
    };
    Some(word(rest)).filter(|name| !name.is_empty())
}

/// The first value of a field, without the types around it, such as "1" in
/// "release_cause: ReleaseCause(1)"
fn value<'a>(decoded: &'a str, field: &str) -> Option<&'a str> {
    let at = decoded.find(&format!("{field}: "))? + field.len() + 2;
    let mut rest = &decoded[at..];
    loop {
        let name = word(rest);
        match rest[name.len()..].strip_prefix('(') {
            Some(inside) if !inside.starts_with(['[', ')', '(']) => rest = inside,
            _ => return Some(name).filter(|name| !matches!(*name, "" | "None")),
        }
    }
}

/// The value in Type4LV and similar wrappers of NAS messages
fn nas_value<'a>(decoded: &'a str, field: &str) -> Option<&'a str> {
    let at = decoded.find(&format!("{field}: "))?;
    value(&decoded[at..], "inner")
}

/// The digits or bits in a list such as "[Digit(3), Digit(1)]" or "[0, 1]"
fn list(text: &str) -> Option<String> {
    let inside = text.split_once('[')?.1.split_once(']')?.0;
    let items = inside.split(", ").map(|item| {
        let item = item.rsplit('(').next().unwrap_or(item);
        item.trim_end_matches(')')
    });
    Some(items.collect())
}

fn bits(decoded: &str, field: &str) -> Option<u32> {
    let text = &decoded[decoded.find(&format!("{field}: "))?..];
    u32::from_str_radix(&list(&text[text.find("} [")?..])?, 2).ok()
}

fn facts(name: &str, decoded: &str) -> Vec<Fact> {
    let mut facts = vec![];
    let mut add = |key: &'static str, value: Option<String>| {
        facts.extend(value.map(|value| Fact {
            key: key.into(),
            value,
        }));
    };
    let plain = |field| value(decoded, field).map(str::to_string);
    let nas = |field| nas_value(decoded, field).map(str::to_string);
    match name {
        "SystemInformationBlockType1" => {
            let digits = |field: &str| list(&decoded[decoded.find(&format!("{field}: "))?..]);
            add(
                "plmn",
                digits("mcc").zip(digits("mnc")).map(|(a, b)| a + &b),
            );
            add(
                "cell",
                bits(decoded, "cell_identity").map(|c| c.to_string()),
            );
            let area = bits(decoded, "tracking_area_code");
            add("tac", area.map(|a| a.to_string()));
        }
        "SystemInformation" => {
            // such as "Sib3(" or "Sib12_v920("
            let blocks = decoded.match_indices("Sib").filter_map(|(at, _)| {
                let word = word(&decoded[at + 3..]);
                let number = word.split('_').next()?;
                let is_block = decoded[at + 3 + word.len()..].starts_with('(');
                (is_block && number.parse::<u32>().is_ok()).then(|| number.to_string())
            });
            add("sibs", Some(blocks.collect::<Vec<_>>().join(", ")));
        }
        "Paging" => {
            let count = decoded.matches("ue_identity: ").count();
            add("paged", Some(count.to_string()));
            let by_imsi = decoded.matches("ue_identity: Imsi(").count();
            add("paged_by_imsi", (by_imsi > 0).then(|| by_imsi.to_string()));
        }
        "RrcConnectionRequest" => add("establishment_cause", plain("establishment_cause")),
        "RrcConnectionRelease" => {
            add("release_cause", plain("release_cause"));
            let redirect = decoded.split_once("redirected_carrier_info: Some(");
            add("redirect", redirect.map(|(_, to)| word(to).to_string()));
        }
        "SecurityModeCommand" => {
            add("ciphering", plain("ciphering_algorithm"));
            add("integrity", plain("integrity_prot_algorithm"));
        }
        "EMMSecurityModeCommand" => {
            add("nas_ciphering", plain("ciph_algo"));
            add("nas_integrity", plain("integ_algo"));
        }
        "EMMIdentityRequest" => add("id_type", nas("id_type")),
        name if name.starts_with("EMM") => add("emm_cause", nas("emm_cause")),
        _ => add("esm_cause", nas("esm_cause")),
    }
    facts
}

fn describe(captured: &Captured) -> TrafficMessage {
    TrafficMessage {
        id: captured.id,
        warning: captured.warning.as_ref().map(|event| TrafficWarning {
            severity: event.event_type,
            message: event.message.clone(),
        }),
        ..summary(captured.ts_ms, &captured.message)
    }
}

/// What a message says, without an ID or warning
pub fn summary(ts_ms: i64, message: &GsmtapMessage) -> TrafficMessage {
    let decoded = decode(message);
    let name = match (&decoded, message.header.gsmtap_type) {
        (_, GsmtapType::LteMacFramed) => Some("RandomAccess"),
        (Ok(decoded), _) => name(decoded),
        (Err(err), _) if err.is_expected(message) => Some("EncryptedNas"),
        _ => None,
    };
    let kind = match message.header.gsmtap_type {
        GsmtapType::LteRrc(LteRrcSubtype::BcchBch | LteRrcSubtype::BcchDlSch) => Kind::Broadcast,
        GsmtapType::LteRrc(LteRrcSubtype::PCCH) => Kind::Paging,
        GsmtapType::LteRrc(_) | GsmtapType::LteMacFramed => Kind::Radio,
        GsmtapType::LteNas(_) => Kind::Network,
        _ => Kind::Other,
    };
    // the header only tells for NAS messages
    let is_up = matches!(
        message.header.gsmtap_type,
        GsmtapType::LteRrc(LteRrcSubtype::UlCcch | LteRrcSubtype::UlDcch)
    );
    TrafficMessage {
        id: 0,
        ts_ms,
        uplink: is_up || message.header.uplink,
        kind,
        facts: match (name, &decoded) {
            (Some(name), Ok(decoded)) => facts(name, decoded),
            _ => vec![],
        },
        size: message.payload.len(),
        is_private: match name {
            Some(name) => PRIVATE.contains(&name),
            None => kind != Kind::Broadcast,
        },
        name: name.map(str::to_string),
        warning: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayhunter::gsmtap::{GsmtapHeader, LteNasSubtype};

    fn message(gsmtap_type: GsmtapType, payload: &[u8]) -> GsmtapMessage {
        GsmtapMessage {
            header: GsmtapHeader::new(gsmtap_type),
            payload: payload.to_vec(),
        }
    }

    fn described(gsmtap_type: GsmtapType, payload: &[u8]) -> TrafficMessage {
        let mut traffic = Traffic::default();
        traffic.add(5, message(gsmtap_type, payload), None);
        traffic.after(0)().messages.remove(0)
    }

    fn fact(key: &'static str, value: &str) -> Fact {
        Fact {
            key: key.into(),
            value: value.to_string(),
        }
    }

    #[test]
    fn test_describe() {
        let nas = GsmtapType::LteNas(LteNasSubtype::Plain);
        let request = described(nas, &[0x07, 0x55, 0x01]);
        assert_eq!(request.name.as_deref(), Some("EMMIdentityRequest"));
        assert_eq!(request.facts, [fact("id_type", "IMSI")]);
        assert_eq!((request.kind, request.is_private), (Kind::Network, false));

        let reject = described(nas, &[0x07, 0x44, 0x0b]);
        assert_eq!(reject.name.as_deref(), Some("EMMAttachReject"));
        assert_eq!(reject.facts, [fact("emm_cause", "PLMNNotAllowed")]);

        // random identity, mo-Signalling
        let ul_ccch = GsmtapType::LteRrc(LteRrcSubtype::UlCcch);
        let request = described(ul_ccch, &[0x50, 0, 0, 0, 0, 0x06]);
        assert_eq!(request.name.as_deref(), Some("RrcConnectionRequest"));
        assert_eq!(request.facts, [fact("establishment_cause", "3")]);
        assert!(request.uplink && request.is_private);

        // what can't be decoded could have anything in it
        let encrypted = described(nas, &[0x27, 1, 2, 3, 4, 5, 0xaa]);
        assert_eq!(encrypted.name.as_deref(), Some("EncryptedNas"));
        let broken = described(ul_ccch, &[]);
        assert!(broken.name.is_none() && broken.is_private);
    }

    #[test]
    fn test_lists() {
        let text = "cell: Cell(BitVec<u8, Msb0> { addr: 0x1, bits: 4 } [1, 0, 1, 1]), \
                    mcc: Some(MCC([Digit(3), Digit(1), Digit(0)])), cause: Cause(1), none: None";
        assert_eq!(bits(text, "cell"), Some(0b1011));
        assert_eq!(
            list(&text[text.find("mcc").unwrap()..]),
            Some("310".to_string())
        );
        assert_eq!(value(text, "cause"), Some("1"));
        assert_eq!(value(text, "none"), None);
        assert_eq!(value(text, "missing"), None);
    }

    #[test]
    fn test_only_keeps_the_latest() {
        let mut traffic = Traffic::default();
        for _ in 0..MAX_MESSAGES + 5 {
            let empty = message(GsmtapType::LteMacFramed, &[1]);
            traffic.add(0, empty, None);
        }
        assert_eq!(traffic.after(0)().messages.len(), MAX_MESSAGES);
        assert!(traffic.details(5).is_none());
        let last = MAX_MESSAGES as u64 + 5;
        assert_eq!(traffic.after(last - 1)().messages[0].id, last);
        assert!(traffic.after(last)().messages.is_empty());
        assert_eq!(traffic.details(last).unwrap()().hex, "01");
    }
}
