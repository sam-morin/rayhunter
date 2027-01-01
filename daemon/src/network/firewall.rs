//! What the user blocks, and the iptables rules for it
//!
//! Everything is in chains of our own in the `mangle` and `nat` tables, which
//! come before the device's own rules and leave those alone. Nothing from the
//! user gets into a rule without being parsed first.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use super::guest::{GUEST, GUEST_IP, PORTAL_PORT};

pub const HOTSPOT: &str = "bridge0";
pub const TUNNEL: &str = "rhvpn0";
pub const DNS_PORT: u16 = 5354;

/// Table, the device's chain and ours, which it calls first
pub const JUMPS_V4: [(&str, &str, &str); 6] = [
    ("filter", "INPUT", "RH_IN"),
    ("filter", "FORWARD", "RH_GUEST"),
    ("mangle", "PREROUTING", "RH_PRE"),
    ("mangle", "FORWARD", "RH_FWD"),
    ("nat", "PREROUTING", "RH_DNS"),
    ("nat", "POSTROUTING", "RH_NAT"),
];
pub const JUMPS_V6: [(&str, &str, &str); 1] = [("mangle", "PREROUTING", "RH_PRE")];

/// Such as the home network that the device joined
const NOT_THE_INTERNET: [&str; 8] = [
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "224.0.0.0/3",
];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Access {
    Full,
    NoInternet,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Action {
    Block,
    Allow,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Protocol {
    Any,
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Rule {
    pub is_on: bool,
    pub action: Action,
    /// MAC address, or none for every device
    pub device: Option<String>,
    /// IPv4 address or range, or none for anywhere
    pub address: Option<String>,
    pub protocol: Protocol,
    /// Such as `443` or `8000-8100`, or none for all
    pub port: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Firewall {
    /// By MAC address, only devices without full access
    pub access: BTreeMap<String, Access>,
    /// The first one that fits counts
    pub rules: Vec<Rule>,
    /// Blocked with everything below them
    pub sites: Vec<String>,
    /// Whether others on a Wi-Fi network that the device joined can't reach it
    pub hide_on_wifi: bool,
}

pub fn parse_mac(text: &str) -> Option<String> {
    let parts: Vec<_> = text.split(':').collect();
    let is_valid = parts.len() == 6
        && parts
            .iter()
            .all(|part| part.len() == 2 && part.bytes().all(|c| c.is_ascii_hexdigit()));
    is_valid.then(|| text.to_ascii_lowercase())
}

fn parse_address(text: &str) -> Option<String> {
    let (ip, prefix) = text.split_once('/').unwrap_or((text, "32"));
    let ip: Ipv4Addr = ip.parse().ok()?;
    let prefix: u8 = prefix.parse().ok().filter(|prefix| *prefix <= 32)?;
    Some(format!("{ip}/{prefix}"))
}

/// Returns it as iptables wants it.
fn parse_port(text: &str) -> Option<String> {
    let (first, last) = text.split_once('-').unwrap_or((text, text));
    let (first, last): (u16, u16) = (first.parse().ok()?, last.parse().ok()?);
    (0 < first && first <= last).then(|| format!("{first}:{last}"))
}

pub fn is_site(text: &str) -> bool {
    text.len() < 254
        && text.contains('.')
        && text.split('.').all(|label| {
            (1..64).contains(&label.len())
                && label
                    .bytes()
                    .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        })
}

impl Rule {
    fn check(&self) -> Result<(), String> {
        let fits = |text: &Option<String>, parse: fn(&str) -> Option<String>| {
            text.as_deref().is_none_or(|text| parse(text).is_some())
        };
        if !fits(&self.device, parse_mac) {
            return Err("the device of a rule is wrong".to_string());
        }
        if !fits(&self.address, parse_address) {
            return Err("the address of a rule is wrong".to_string());
        }
        if !fits(&self.port, parse_port) {
            return Err("the port of a rule is wrong".to_string());
        }
        if self.port.is_some() && self.protocol == Protocol::Any {
            return Err("a rule with a port needs TCP or UDP".to_string());
        }
        let is_for_all = self.device.is_none() && self.address.is_none() && self.port.is_none();
        if self.action == Action::Block && is_for_all && self.protocol == Protocol::Any {
            return Err("a rule can't block everything for everyone".to_string());
        }
        Ok(())
    }

    /// Returns nothing for IPv6 if there's an IPv4 address to match.
    fn to_iptables(&self, is_v6: bool) -> Option<String> {
        if !self.is_on || (is_v6 && self.address.is_some()) {
            return None;
        }
        let mut line = "-A RH_RULES".to_string();
        if let Some(mac) = self.device.as_deref().and_then(parse_mac) {
            line += &format!(" -m mac --mac-source {mac}");
        }
        if let Some(address) = self.address.as_deref().and_then(parse_address) {
            line += &format!(" -d {address}");
        }
        let protocol = match self.protocol {
            Protocol::Any => None,
            Protocol::Tcp => Some("tcp"),
            Protocol::Udp => Some("udp"),
        };
        if let Some(protocol) = protocol {
            line += &format!(" -p {protocol} -m {protocol}");
            if let Some(port) = self.port.as_deref().and_then(parse_port) {
                line += &format!(" --dport {port}");
            }
        }
        line += match self.action {
            Action::Block => " -j DROP",
            Action::Allow => " -j ACCEPT",
        };
        Some(line)
    }
}

impl Firewall {
    pub fn check(&self) -> Result<(), String> {
        if self.access.len() > 64 || self.rules.len() > 64 || self.sites.len() > 500 {
            return Err("that's more than the device can handle".to_string());
        }
        if !self.access.keys().all(|mac| parse_mac(mac).is_some()) {
            return Err("the address of a device is wrong".to_string());
        }
        if let Some(site) = self.sites.iter().find(|site| !is_site(site)) {
            return Err(format!("{site:?} isn't a website"));
        }
        self.rules.iter().try_for_each(Rule::check)
    }

    pub fn is_empty(&self) -> bool {
        self.access.values().all(|access| *access == Access::Full)
            && !self.rules.iter().any(|rule| rule.is_on)
            && self.sites.is_empty()
            && !self.hide_on_wifi
    }
}

/// Everything that the rules depend on
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub firewall: Firewall,
    /// The device's own address on the hotspot
    pub hotspot_ip: Ipv4Addr,
    /// Whether everything from the hotspot goes into the tunnel
    pub uses_vpn: bool,
    /// Whether we answer the hotspot's DNS queries
    pub answers_dns: bool,
    /// Whether the kernel can tell who started a connection
    pub knows_direction: bool,
    /// The guests who may use the internet, by MAC address, if there's a Wi-Fi
    /// for guests
    pub guests: Option<BTreeSet<String>>,
}

impl Plan {
    fn hide(&self, script: &mut String, is_v6: bool) {
        if !self.firewall.hide_on_wifi {
            return;
        }
        let wifi = wifi_station::STA_IFACE;
        if !is_v6 {
            // the address that we got ourselves
            let _ = writeln!(
                script,
                "-A RH_PRE -i {wifi} -p udp -m udp --dport 68 -j RETURN"
            );
        }
        // without others, IPv6 couldn't find its neighbors
        for protocol in if is_v6 { &["tcp", "udp"][..] } else { &["all"] } {
            let start = format!("-A RH_PRE -i {wifi} -p {protocol}");
            let _ = writeln!(script, "{start} -m state --state NEW,INVALID -j DROP");
            if self.knows_direction {
                // also cuts connections that are open already
                let _ = writeln!(script, "{start} -m conntrack --ctdir ORIGINAL -j DROP");
            }
        }
    }

    /// What guests may reach. Everything else of theirs is dropped.
    fn guest_filter(&self) -> String {
        let mut s = String::from("*filter\n:RH_IN - [0:0]\n:RH_GUEST - [0:0]\n");
        let Some(guests) = &self.guests else {
            return s + "COMMIT\n";
        };
        let mut add = |line: &str| {
            s.push_str(line);
            s.push('\n');
        };
        add(&format!("-A RH_IN ! -i {GUEST} -j RETURN"));
        add("-A RH_IN -p udp -m udp --dport 67 -j ACCEPT");
        for (protocol, port) in [("udp", DNS_PORT), ("tcp", DNS_PORT), ("tcp", PORTAL_PORT)] {
            add(&format!(
                "-A RH_IN -d {GUEST_IP}/32 -p {protocol} -m {protocol} --dport {port} -j ACCEPT"
            ));
        }
        add("-A RH_IN -j DROP");
        add(&format!(
            "-A RH_GUEST -o {GUEST} -m state --state RELATED,ESTABLISHED -j ACCEPT"
        ));
        add(&format!("-A RH_GUEST -o {GUEST} -j DROP"));
        add(&format!("-A RH_GUEST ! -i {GUEST} -j RETURN"));
        for private in NOT_THE_INTERNET {
            add(&format!("-A RH_GUEST -d {private} -j DROP"));
        }
        for mac in guests {
            add(&format!(
                "-A RH_GUEST -s {GUEST_IP}/24 -m mac --mac-source {mac} -j ACCEPT"
            ));
        }
        add("-A RH_GUEST -j DROP\nCOMMIT");
        s
    }

    /// Answers guests' DNS queries, and leads them to the welcome page.
    fn guest_nat(&self) -> String {
        let Some(guests) = &self.guests else {
            return String::new();
        };
        let mut s = String::new();
        for protocol in ["udp", "tcp"] {
            s += &format!(
                "-A RH_DNS -i {GUEST} -p {protocol} -m {protocol} --dport 53 \
                 -j REDIRECT --to-ports {DNS_PORT}\n"
            );
        }
        let web = format!("-A RH_DNS -i {GUEST} -p tcp -m tcp --dport 80");
        let to_portal = format!("-j REDIRECT --to-ports {PORTAL_PORT}\n");
        s += &format!("{web} -d {GUEST_IP}/32 {to_portal}");
        for mac in guests {
            s += &format!("{web} -m mac --mac-source {mac} -j RETURN\n");
        }
        s += &format!("{web} {to_portal}");
        s + &format!("-A RH_NAT -s {GUEST_IP}/24 ! -o {GUEST} -j MASQUERADE\n")
    }

    /// For `iptables-restore --noflush`, which empties the chains that it lists
    pub fn script_v4(&self) -> String {
        let ip = self.hotspot_ip;
        let mut s = self.guest_filter();
        s += "*mangle\n:RH_PRE - [0:0]\n:RH_RULES - [0:0]\n:RH_FWD - [0:0]\n";
        self.hide(&mut s, false);
        let mut add = |line: &str| {
            s.push_str(line);
            s.push('\n');
        };
        // nobody in the VPN has any business here
        add(&format!(
            "-A RH_PRE -i {TUNNEL} -m state --state NEW,INVALID -j DROP"
        ));
        add(&format!("-A RH_PRE ! -i {HOTSPOT} -j RETURN"));
        for (mac, access) in &self.firewall.access {
            if *access == Access::Blocked {
                add(&format!("-A RH_PRE -m mac --mac-source {mac} -j DROP"));
            }
        }
        // getting an address, and finding each other
        add("-A RH_PRE -d 255.255.255.255/32 -j RETURN");
        add("-A RH_PRE -d 224.0.0.0/4 -j RETURN");
        for (mac, access) in &self.firewall.access {
            if *access == Access::NoInternet {
                let start = format!("-A RH_PRE -m mac --mac-source {mac}");
                // answers could carry data out
                add(&format!("{start} -p udp -m udp --dport 53 -j DROP"));
                add(&format!("{start} -p tcp -m tcp --dport 53 -j DROP"));
                add(&format!("{start} ! -d {ip}/32 -j DROP"));
            }
        }
        for protocol in ["udp", "tcp"] {
            add(&format!(
                "-A RH_PRE -d {ip}/32 -p {protocol} -m {protocol} --dport 53 -j RH_RULES"
            ));
        }
        // no rule can lock somebody out of the web page
        add(&format!("-A RH_PRE -d {ip}/32 -j RETURN"));
        add("-A RH_PRE -j RH_RULES");
        for rule in &self.firewall.rules {
            if let Some(line) = rule.to_iptables(false) {
                add(&line);
            }
        }
        let wifi = wifi_station::STA_IFACE;
        add(&format!(
            "-A RH_FWD -i {wifi} -m state --state NEW,INVALID -j DROP"
        ));
        for direction in ["-i", "-o"] {
            add(&format!(
                "-A RH_FWD {direction} {TUNNEL} -p tcp -m tcp --tcp-flags SYN,RST SYN \
                 -j TCPMSS --clamp-mss-to-pmtu"
            ));
        }
        for inside in [HOTSPOT, GUEST] {
            add(&format!("-A RH_FWD -i {inside} -j RETURN"));
        }
        add(&format!("-A RH_FWD -o {TUNNEL} -j DROP"));
        add("COMMIT\n*nat\n:RH_DNS - [0:0]\n:RH_NAT - [0:0]");
        if self.answers_dns {
            for protocol in ["udp", "tcp"] {
                add(&format!(
                    "-A RH_DNS -i {HOTSPOT} -p {protocol} -m {protocol} --dport 53 \
                     -j REDIRECT --to-ports {DNS_PORT}"
                ));
            }
        }
        add(&format!("-A RH_NAT -o {TUNNEL} -j MASQUERADE"));
        s += &self.guest_nat();
        s + "COMMIT\n"
    }

    pub fn script_v6(&self) -> String {
        const LOCAL: [&str; 2] = ["fe80::/10", "ff00::/8"];
        let mut s = String::from("*mangle\n:RH_PRE - [0:0]\n:RH_RULES - [0:0]\n");
        self.hide(&mut s, true);
        let mut add = |line: &str| {
            s.push_str(line);
            s.push('\n');
        };
        // nothing of what guests may do needs it
        add(&format!("-A RH_PRE -i {GUEST} -j DROP"));
        add(&format!("-A RH_PRE ! -i {HOTSPOT} -j RETURN"));
        for (mac, access) in &self.firewall.access {
            if *access == Access::Blocked {
                add(&format!("-A RH_PRE -m mac --mac-source {mac} -j DROP"));
            }
        }
        let has_no_internet = self.firewall.access.iter();
        let has_no_internet = has_no_internet.filter(|(_, access)| **access == Access::NoInternet);
        let without_dns: Vec<_> = has_no_internet
            .clone()
            .map(|(mac, _)| format!(" -m mac --mac-source {mac}"))
            .chain(self.answers_dns.then(String::new))
            .collect();
        for who in without_dns {
            // devices then ask over IPv4
            add(&format!("-A RH_PRE{who} -p udp -m udp --dport 53 -j DROP"));
            add(&format!("-A RH_PRE{who} -p tcp -m tcp --dport 53 -j DROP"));
        }
        for address in LOCAL {
            add(&format!("-A RH_PRE -d {address} -j RETURN"));
        }
        for (mac, _) in has_no_internet {
            add(&format!("-A RH_PRE -m mac --mac-source {mac} -j DROP"));
        }
        if self.uses_vpn {
            // the tunnel only has IPv4
            add("-A RH_PRE -j DROP");
        }
        add("-A RH_PRE -j RH_RULES");
        for rule in &self.firewall.rules {
            if let Some(line) = rule.to_iptables(true) {
                add(&line);
            }
        }
        add("COMMIT");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: &str = "aa:bb:cc:dd:ee:0f";

    fn rule() -> Rule {
        Rule {
            is_on: true,
            action: Action::Block,
            device: Some(MAC.to_string()),
            address: Some("203.0.113.7".to_string()),
            protocol: Protocol::Tcp,
            port: Some("8000-8100".to_string()),
        }
    }

    fn plan(firewall: Firewall) -> Plan {
        firewall.check().unwrap();
        Plan {
            firewall,
            hotspot_ip: Ipv4Addr::new(192, 168, 1, 1),
            uses_vpn: false,
            answers_dns: false,
            knows_direction: true,
            guests: None,
        }
    }

    fn position(script: &str, line: &str) -> usize {
        let found = script.lines().position(|l| l == line);
        found.unwrap_or_else(|| panic!("{line:?} isn't in\n{script}"))
    }

    #[test]
    fn test_rules() {
        let mut rules = vec![rule(), rule(), rule()];
        rules[0].action = Action::Allow;
        rules[2].is_on = false;
        let plan = plan(Firewall {
            rules,
            ..Default::default()
        });
        let script = plan.script_v4();
        let end = "-m mac --mac-source aa:bb:cc:dd:ee:0f -d 203.0.113.7/32 -p tcp -m tcp \
                   --dport 8000:8100 -j";
        let allow = position(&script, &format!("-A RH_RULES {end} ACCEPT"));
        assert_eq!(
            position(&script, &format!("-A RH_RULES {end} DROP")),
            allow + 1
        );
        assert_eq!(script.matches("203.0.113.7").count(), 2);
        // the web page stays within reach
        let page = position(&script, "-A RH_PRE -d 192.168.1.1/32 -j RETURN");
        assert!(page < position(&script, "-A RH_PRE -j RH_RULES"));
        assert!(!plan.script_v6().contains("-A RH_RULES"));
    }

    #[test]
    fn test_access() {
        let other = "aa:bb:cc:dd:ee:10".to_string();
        let access = [
            (MAC.to_string(), Access::Blocked),
            (other, Access::NoInternet),
        ];
        let plan = plan(Firewall {
            access: access.into(),
            ..Default::default()
        });
        let script = plan.script_v4();
        let blocked = format!("-A RH_PRE -m mac --mac-source {MAC} -j DROP");
        let dhcp = position(&script, "-A RH_PRE -d 255.255.255.255/32 -j RETURN");
        assert!(position(&script, &blocked) < dhcp);
        let offline = "-A RH_PRE -m mac --mac-source aa:bb:cc:dd:ee:10 ! -d 192.168.1.1/32 -j DROP";
        assert!(dhcp < position(&script, offline));
        let v6 = plan.script_v6();
        position(&v6, &blocked);
        position(
            &v6,
            "-A RH_PRE -m mac --mac-source aa:bb:cc:dd:ee:10 -j DROP",
        );
    }

    #[test]
    fn test_vpn_leaves_no_way_around() {
        let mut plan = plan(Firewall::default());
        assert!(!plan.script_v6().contains("-A RH_PRE -j DROP"));
        assert!(!plan.script_v4().contains("REDIRECT"));
        plan.uses_vpn = true;
        plan.answers_dns = true;
        let v6 = plan.script_v6();
        assert!(position(&v6, "-A RH_PRE -j DROP") < position(&v6, "-A RH_PRE -j RH_RULES"));
        assert_eq!(
            plan.script_v4().matches("REDIRECT --to-ports 5354").count(),
            2
        );
    }

    #[test]
    fn test_guests() {
        let mut plan = plan(Firewall::default());
        assert!(!plan.script_v4().contains("-A RH_GUEST"));
        plan.guests = Some([MAC.to_string()].into());
        let script = plan.script_v4();
        let own = position(&script, "-A RH_GUEST -d 192.168.0.0/16 -j DROP");
        let guest = format!("-A RH_GUEST -s 192.168.77.1/24 -m mac --mac-source {MAC} -j ACCEPT");
        let guest = position(&script, &guest);
        assert!(own < guest && guest < position(&script, "-A RH_GUEST -j DROP"));
        // the web page isn't among what they reach
        assert!(!script.contains("--dport 8080"));
        let skip = "-A RH_DNS -i rhguest0 -p tcp -m tcp --dport 80";
        let online = position(
            &script,
            &format!("{skip} -m mac --mac-source {MAC} -j RETURN"),
        );
        let portal = format!("{skip} -j REDIRECT --to-ports {PORTAL_PORT}");
        assert!(online < position(&script, &portal));
        position(&plan.script_v6(), "-A RH_PRE -i rhguest0 -j DROP");
        // each table ends
        assert_eq!(script.matches("COMMIT\n").count(), 3);
        // the tunnel takes both, but nobody else
        let tunnel = position(&script, "-A RH_FWD -o rhvpn0 -j DROP");
        assert!(position(&script, "-A RH_FWD -i rhguest0 -j RETURN") < tunnel);
    }

    #[test]
    fn test_hiding() {
        let mut plan = plan(Firewall {
            hide_on_wifi: true,
            ..Default::default()
        });
        assert!(!plan.firewall.is_empty());
        assert!(plan.script_v4().contains("--ctdir ORIGINAL"));
        plan.knows_direction = false;
        let script = plan.script_v4();
        assert!(!script.contains("ctdir"));
        position(
            &script,
            "-A RH_PRE -i wlan1 -p all -m state --state NEW,INVALID -j DROP",
        );
    }

    #[test]
    fn test_nothing_odd_gets_into_a_rule() {
        let bad: [fn(&mut Rule); 6] = [
            |r| r.device = Some("aa:bb:cc:dd:ee:ff -j ACCEPT".to_string()),
            |r| r.address = Some("1.2.3.4\n-F".to_string()),
            |r| r.address = Some("1.2.3.4/33".to_string()),
            |r| r.port = Some("80 -j ACCEPT".to_string()),
            |r| r.port = Some("90-80".to_string()),
            |r| r.protocol = Protocol::Any,
        ];
        for change in bad {
            let mut rule = rule();
            change(&mut rule);
            assert!(rule.check().is_err(), "{rule:?}");
        }
        let everything = Rule {
            device: None,
            address: None,
            port: None,
            protocol: Protocol::Any,
            ..rule()
        };
        assert!(everything.check().is_err());
        let sites = |site: &str| Firewall {
            sites: vec![site.to_string()],
            ..Default::default()
        };
        assert!(sites("ads.example.com").check().is_ok());
        assert!(sites("Ads.example.com").check().is_err());
        assert!(sites("a b.com").check().is_err());
    }
}
