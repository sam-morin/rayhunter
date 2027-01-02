//! The name and password of the hotspot
//!
//! The device's own software keeps them in an XML file, from which it writes
//! the config of hostapd whenever it starts. Both are changed here, as that
//! software only reads the file when the device starts.

use serde::{Deserialize, Serialize};

const SECTION: (&str, &str) = ("<Basic_0>", "</Basic_0>");
const NAME: &str = "ssid";
const PASSWORD: &str = "psk";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Credentials {
    pub name: String,
    pub password: String,
}

/// What the device's own software doesn't know
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub is_on: bool,
    /// None as long as it's up to the device's own settings
    pub is_hidden: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            is_on: true,
            is_hidden: None,
        }
    }
}

/// What a change replaces, in case nobody keeps it
#[derive(Clone, Serialize, Deserialize)]
pub struct Old {
    #[serde(flatten)]
    pub credentials: Credentials,
    #[serde(default)]
    pub is_hidden: Option<bool>,
}

/// What to change about the hotspot. Everything else stays the same.
#[derive(Clone, Default, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct HotspotChange {
    pub is_on: Option<bool>,
    pub name: Option<String>,
    pub password: Option<String>,
    /// Whether the name isn't broadcast
    pub is_hidden: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HotspotState {
    #[default]
    Off,
    Starting,
    On,
    /// It should be on, but the device's own software stopped it
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct HotspotInfo {
    pub is_on: bool,
    pub state: HotspotState,
    pub name: String,
    pub is_hidden: bool,
    /// How long until the old settings return, unless the new ones are kept
    pub undo_secs: Option<u64>,
}

pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.trim() != name {
        return Err("the name can't be empty, or start or end with a space".to_string());
    }
    if name.len() > 32 || name.chars().any(char::is_control) {
        return Err("the name is too long or has characters that don't work".to_string());
    }
    Ok(())
}

pub fn check_password(password: &str) -> Result<(), String> {
    let is_plain = password.bytes().all(|c| (b' '..=b'~').contains(&c));
    if !(8..=63).contains(&password.len()) || !is_plain {
        return Err("the password needs 8 to 63 plain characters".to_string());
    }
    Ok(())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        let (entity, after) = after.split_once(';')?;
        out.push_str(before);
        out.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = entity.strip_prefix('#')?;
                let code = match number.strip_prefix('x') {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => number.parse(),
                };
                char::from_u32(code.ok()?)?
            }
        });
        rest = after;
    }
    Some(out + rest)
}

/// Where the value of a tag is, for the 2.4 GHz network
fn find(xml: &str, tag: &str) -> Option<(usize, usize)> {
    let start = xml.find(SECTION.0)?;
    let end = start + xml[start..].find(SECTION.1)?;
    let open = format!("<{tag}>");
    let from = start + xml[start..end].find(&open)? + open.len();
    let to = from + xml[from..end].find(&format!("</{tag}>"))?;
    Some((from, to))
}

pub fn read_xml(xml: &str) -> Option<Credentials> {
    let value = |tag| {
        let (from, to) = find(xml, tag)?;
        unescape(&xml[from..to])
    };
    Some(Credentials {
        name: value(NAME)?,
        password: value(PASSWORD)?,
    })
}

/// Returns nothing if the file isn't as expected.
pub fn change_xml(xml: &str, new: &Credentials) -> Option<String> {
    let mut xml = xml.to_string();
    for (tag, value) in [(NAME, &new.name), (PASSWORD, &new.password)] {
        let (from, to) = find(&xml, tag)?;
        xml.replace_range(from..to, &escape(value));
    }
    (read_xml(&xml).as_ref() == Some(new)).then_some(xml)
}

pub fn read_config(config: &str) -> Option<Credentials> {
    let value = |key| config.lines().find_map(|line| line.strip_prefix(key));
    Some(Credentials {
        name: value("ssid=")?.to_string(),
        password: value("wpa_passphrase=")?.to_string(),
    })
}

/// Changes the config of hostapd.
pub fn change_config(config: &str, new: &Credentials) -> Option<String> {
    read_config(config)?;
    let mut out = String::new();
    for line in config.lines() {
        if line.starts_with("ssid=") {
            out += &format!("ssid={}", new.name);
        } else if line.starts_with("wpa_passphrase=") {
            out += &format!("wpa_passphrase={}", new.password);
        } else {
            out += line;
        }
        out.push('\n');
    }
    (read_config(&out).as_ref() == Some(new)).then_some(out)
}

const HIDDEN: &str = "ignore_broadcast_ssid=";

/// Whether hostapd keeps the name to itself
pub fn is_hidden(config: &str) -> bool {
    let value = config.lines().find_map(|line| line.strip_prefix(HIDDEN));
    value.is_some_and(|value| value.trim() != "0")
}

pub fn change_hidden(config: &str, is_hidden: bool) -> String {
    let lines = config.lines().filter(|line| !line.starts_with(HIDDEN));
    let mut out: String = lines.map(|line| format!("{line}\n")).collect();
    out += &format!("{HIDDEN}{}\n", u8::from(is_hidden));
    out
}

/// Changes the channel in the config of hostapd. On 2.4 GHz, a wide channel
/// needs room above it, or else below it.
pub fn change_channel(config: &str, channel: u8) -> Option<String> {
    let (from, to) = match channel {
        1..=7 => ("[HT40-]", "[HT40+]"),
        _ => ("[HT40+]", "[HT40-]"),
    };
    let mut was_there = false;
    let mut out = String::new();
    for line in config.lines() {
        if line.starts_with("channel=") {
            was_there = true;
            out += &format!("channel={channel}");
        } else if line.starts_with("ht_capab=") {
            out += &line.replace(from, to);
        } else {
            out += line;
        }
        out.push('\n');
    }
    was_there.then_some(out)
}

/// The channel of the Wi-Fi network that the device joined, from `iw dev … link`.
/// Returns nothing for 5 GHz, where the hotspot can't follow.
pub fn joined_channel(link: &str) -> Option<u8> {
    let value = |line: &str| line.trim().strip_prefix("freq:").map(str::to_string);
    let freq = link.lines().find_map(value)?;
    let freq: u32 = freq.trim().split('.').next()?.parse().ok()?;
    let is_usable = (2412..=2462).contains(&freq) && (freq - 2407).is_multiple_of(5);
    is_usable.then(|| ((freq - 2407) / 5) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = "<?xml version=\"1.0\"?>\n<wlan><Basic_0><state>1</state>\
        <ssid>Old &amp; gold</ssid><psk>old-password</psk></Basic_0>\
        <Basic_1><ssid>Five</ssid><psk>five-password</psk></Basic_1>\
        <STA><ap_ssid>x</ap_ssid></STA></wlan>\n";

    #[test]
    fn test_xml() {
        assert_eq!(read_xml(XML).unwrap().name, "Old & gold");
        let new = Credentials {
            name: "A <b> \"c\" \u{1f433}".to_string(),
            password: "p&ss;w<rd>'".to_string(),
        };
        let changed = change_xml(XML, &new).unwrap();
        assert!(read_xml(&changed).unwrap() == new);
        // nothing else changes
        let old = read_xml(XML).unwrap();
        assert_eq!(change_xml(&changed, &old).unwrap(), XML);
        assert!(change_xml("<wlan></wlan>", &new).is_none());
        assert_eq!(unescape("&#233;&#xe9;").unwrap(), "\u{e9}\u{e9}");
        assert_eq!(unescape("a & b"), None);
    }

    #[test]
    fn test_config() {
        let config =
            "interface=wlan0\nssid=Old\nignore_broadcast_ssid=0\nwpa_passphrase=12345678\n";
        let new = Credentials {
            name: "New one".to_string(),
            password: "a=b ssid=c".to_string(),
        };
        let changed = change_config(config, &new).unwrap();
        assert_eq!(
            changed,
            "interface=wlan0\nssid=New one\nignore_broadcast_ssid=0\nwpa_passphrase=a=b ssid=c\n"
        );
        // an open network
        assert!(change_config("ssid=Old\n", &new).is_none());
    }

    #[test]
    fn test_hidden() {
        let config = "ssid=a\nignore_broadcast_ssid=0\nchannel=6\n";
        assert!(!is_hidden(config) && !is_hidden("ssid=a\n"));
        let hidden = change_hidden(config, true);
        assert_eq!(hidden, "ssid=a\nchannel=6\nignore_broadcast_ssid=1\n");
        assert!(is_hidden(&hidden));
        assert!(!is_hidden(&change_hidden(&hidden, false)));
    }

    #[test]
    fn test_old_settings() {
        // from before the name could be hidden
        let old: Old = serde_json::from_str(r#"{"name":"a","password":"b"}"#).unwrap();
        assert!(old.credentials.name == "a" && old.is_hidden.is_none());
    }

    #[test]
    fn test_channels() {
        let config = "channel=0\nchanlist=1-11\nht_capab=[HT40+][SHORT-GI-20]\n";
        assert_eq!(
            change_channel(config, 6).unwrap(),
            "channel=6\nchanlist=1-11\nht_capab=[HT40+][SHORT-GI-20]\n"
        );
        let high = change_channel(config, 11).unwrap();
        assert_eq!(
            high,
            "channel=11\nchanlist=1-11\nht_capab=[HT40-][SHORT-GI-20]\n"
        );
        assert!(change_channel(&high, 1).unwrap().contains("[HT40+]"));
        assert_eq!(change_channel("ssid=a\n", 6), None);

        let link = |freq: &str| format!("Connected to x (on wlan1)\n\tSSID: a\n\tfreq: {freq}\n");
        assert_eq!(joined_channel(&link("2437")), Some(6));
        assert_eq!(joined_channel(&link("2412.0")), Some(1));
        for other in ["2467", "5180", "2440", "x"] {
            assert_eq!(joined_channel(&link(other)), None);
        }
        assert_eq!(joined_channel("Not connected.\n"), None);
    }

    #[test]
    fn test_checks() {
        assert!(check_name("Guest Wi-Fi").is_ok());
        let long = "a".repeat(33);
        for name in ["", " a", "a\nbridge=x", long.as_str()] {
            assert!(check_name(name).is_err(), "{name:?}");
        }
        assert!(check_password("12345678").is_ok());
        let long = "a".repeat(64);
        for password in ["1234567", "12345678\n", "p\u{e4}ssword", long.as_str()] {
            assert!(check_password(password).is_err(), "{password:?}");
        }
    }
}
