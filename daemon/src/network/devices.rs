//! Who's on the hotspot

use std::collections::BTreeMap;

use serde::Serialize;

use super::firewall::parse_mac;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Device {
    pub mac: String,
    pub name: Option<String>,
    pub ip: Option<String>,
    pub is_online: bool,
}

/// `leases` is dnsmasq's file, `neighbors` comes from `ip neigh`, `stations`
/// from `iw station dump`, and `others` are to be listed in any case.
pub fn list<'a>(
    leases: &str,
    neighbors: &str,
    stations: &str,
    others: impl Iterator<Item = &'a String>,
) -> Vec<Device> {
    let mut devices: BTreeMap<String, Device> = BTreeMap::new();
    let mut update = |mac: &str, change: &dyn Fn(&mut Device)| {
        if let Some(mac) = parse_mac(mac) {
            change(devices.entry(mac.clone()).or_insert_with(|| Device {
                mac,
                ..Default::default()
            }));
        }
    };
    for mac in others {
        update(mac, &|_| {});
    }
    for line in leases.lines() {
        // expiry, MAC, IP, name or *, client ID
        let parts: Vec<_> = line.split_whitespace().collect();
        if let [_, mac, ip, name, ..] = parts[..] {
            update(mac, &|device| {
                device.ip = Some(ip.to_string());
                device.name = (name != "*").then(|| name.chars().take(40).collect());
            });
        }
    }
    for line in neighbors.lines() {
        let parts: Vec<_> = line.split_whitespace().collect();
        let mac = parts.iter().skip_while(|part| **part != "lladdr").nth(1);
        let (Some(ip), Some(mac), Some(state)) = (parts.first(), mac, parts.last()) else {
            continue;
        };
        // others are only remembered
        if !ip.contains(':') && matches!(*state, "REACHABLE" | "DELAY" | "PROBE") {
            update(mac, &|device| {
                device.ip = Some(ip.to_string());
                device.is_online = true;
            });
        }
    }
    for line in stations.lines() {
        if let Some(rest) = line.strip_prefix("Station ") {
            let mac = rest.split_whitespace().next().unwrap_or_default();
            update(mac, &|device| device.is_online = true);
        }
    }
    devices.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_list() {
        let leases = "1767225600 AA:bb:cc:dd:ee:01 192.168.1.20 MacBook 01:aa\n\
                      1767225600 aa:bb:cc:dd:ee:02 192.168.1.21 * *\nbroken\n";
        let neighbors = "192.168.1.21 dev bridge0 lladdr aa:bb:cc:dd:ee:02 STALE\n\
                         192.168.1.30 dev bridge0 lladdr aa:bb:cc:dd:ee:03 REACHABLE\n\
                         192.168.1.31 dev bridge0  FAILED\n";
        let stations = "Station aa:bb:cc:dd:ee:01 (on wlan0)\n\tinactive time:\t10 ms\n";
        let others = ["aa:bb:cc:dd:ee:04".to_string()];
        let devices = list(leases, neighbors, stations, others.iter());
        let seen: Vec<_> = devices
            .iter()
            .map(|d| (&d.mac[15..], d.name.as_deref(), d.ip.is_some(), d.is_online))
            .collect();
        assert_eq!(
            seen,
            [
                ("01", Some("MacBook"), true, true),
                ("02", None, true, false),
                ("03", None, true, true),
                ("04", None, false, false),
            ]
        );
    }
}
