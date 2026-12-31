use std::net::IpAddr;

use anyhow::{Context, Result, bail};
use log::{info, warn};
use tokio::process::Command;

use crate::STA_IFACE;
use crate::client::WifiClient;

pub(crate) async fn run_ip(args: &[&str]) {
    let out = Command::new("ip").args(args).output().await;
    match out {
        Ok(o) if !o.status.success() => {
            warn!(
                "ip {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&o.stderr).trim()
            );
        }
        Err(e) => warn!("ip {} exec error: {e}", args.join(" ")),
        _ => {}
    }
}

/// Parse the gateway and device from an `ip route show default` line.
pub(crate) fn parse_default_route(line: &str) -> Option<(String, String)> {
    let mut parts = line.split_whitespace();
    let mut gw = None;
    let mut dev = None;
    while let Some(word) = parts.next() {
        match word {
            "via" => gw = parts.next().map(|s| s.to_string()),
            "dev" => dev = parts.next().map(|s| s.to_string()),
            _ => {}
        }
    }
    Some((gw?, dev?))
}

/// Demote cellular default route to metric 1000 so WiFi takes priority.
pub(crate) async fn demote_cellular_default() {
    let out = Command::new("ip")
        .args(["route", "show", "default"])
        .output()
        .await;
    let Ok(o) = out else { return };
    let stdout = String::from_utf8_lossy(&o.stdout);
    for line in stdout.lines() {
        if let Some((gw, dev)) = parse_default_route(line) {
            if dev == STA_IFACE {
                continue;
            }
            let _ = Command::new("ip")
                .args(["route", "del", "default", "via", &gw, "dev", &dev])
                .output()
                .await;
            let _ = Command::new("ip")
                .args([
                    "route", "add", "default", "via", &gw, "dev", &dev, "metric", "1000",
                ])
                .output()
                .await;
        }
    }
}

pub(crate) async fn restore_cellular_default() {
    let out = Command::new("ip")
        .args(["route", "show", "default"])
        .output()
        .await;
    let Ok(o) = out else { return };
    let stdout = String::from_utf8_lossy(&o.stdout);
    for line in stdout.lines() {
        if line.contains("metric 1000")
            && let Some((gw, dev)) = parse_default_route(line)
        {
            let _ = Command::new("ip")
                .args([
                    "route", "del", "default", "via", &gw, "dev", &dev, "metric", "1000",
                ])
                .output()
                .await;
            let _ = Command::new("ip")
                .args(["route", "add", "default", "via", &gw, "dev", &dev])
                .output()
                .await;
        }
    }
}

/// Kernel's "is this address mine?" table, by number as busybox may lack the names
const LOCAL_TABLE: &str = "255";
const PREF_LOCAL_DEFAULT: &str = "0";
const PREF_STA_SELF: &str = "20";
const PREF_STA: &str = "30";
const PREF_LOCAL_MOVED: &str = "100";

async fn has_rule(pref: &str) -> bool {
    let out = Command::new("ip").args(["rule", "show"]).output().await;
    out.is_ok_and(|o| rules_include(&String::from_utf8_lossy(&o.stdout), pref))
}

fn rules_include(rules: &str, pref: &str) -> bool {
    rules
        .lines()
        .any(|line| line.split(':').next().map(str::trim) == Some(pref))
}

/// Whether one of the device's own interfaces has this address.
pub(crate) fn has_address(ip_addr_output: &str, ip: &str) -> bool {
    let prefix = format!("inet {ip}/");
    ip_addr_output
        .lines()
        .any(|line| line.trim().starts_with(&prefix))
}

/// The gateway has the same address as our hotspot, so by default the kernel
/// takes packets to and from it for our own. Look up the station's traffic in
/// its routing table before the table of local addresses.
async fn prefer_station_over_local(ip: &str, table: &str) {
    run_ip(&[
        "rule",
        "add",
        "pref",
        PREF_STA_SELF,
        "from",
        ip,
        "to",
        ip,
        "table",
        LOCAL_TABLE,
    ])
    .await;
    run_ip(&["rule", "add", "pref", PREF_STA, "from", ip, "table", table]).await;
    if !has_rule(PREF_LOCAL_MOVED).await {
        run_ip(&[
            "rule",
            "add",
            "pref",
            PREF_LOCAL_MOVED,
            "table",
            LOCAL_TABLE,
        ])
        .await;
    }
    // never leave the device without a rule for its own addresses
    if has_rule(PREF_LOCAL_MOVED).await && has_rule(PREF_LOCAL_DEFAULT).await {
        run_ip(&["rule", "del", "pref", PREF_LOCAL_DEFAULT]).await;
    }
}

/// Undoes [prefer_station_over_local].
async fn restore_local_rule() {
    if has_rule(PREF_LOCAL_MOVED).await {
        if !has_rule(PREF_LOCAL_DEFAULT).await {
            run_ip(&[
                "rule",
                "add",
                "pref",
                PREF_LOCAL_DEFAULT,
                "table",
                LOCAL_TABLE,
            ])
            .await;
        }
        if has_rule(PREF_LOCAL_DEFAULT).await {
            run_ip(&["rule", "del", "pref", PREF_LOCAL_MOVED]).await;
        }
    }
    if has_rule(PREF_STA_SELF).await {
        run_ip(&["rule", "del", "pref", PREF_STA_SELF]).await;
    }
}

pub(crate) async fn read_lease_field(lease_path: &str, field: &str) -> Option<String> {
    let content = tokio::fs::read_to_string(lease_path).await.ok()?;
    let prefix = format!("{field}=");
    content.lines().find_map(|line| {
        line.strip_prefix(&prefix)
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string())
    })
}

impl WifiClient {
    pub(crate) async fn setup_routing(&mut self) -> Result<()> {
        if self.saved_resolv.is_none() {
            self.saved_resolv = tokio::fs::read_to_string("/etc/resolv.conf").await.ok();
        }

        let ip = self
            .get_interface_ip()
            .await
            .context("failed to get IP after DHCP")?;
        let subnet = self
            .get_interface_subnet()
            .await
            .context("failed to get subnet after DHCP")?;
        let gateway = self
            .get_interface_gateway()
            .await
            .context("failed to get gateway after DHCP")?;

        self.cleanup_routing().await;
        self.gateway = Some(gateway.clone());

        demote_cellular_default().await;
        let out = Command::new("ip")
            .args([
                "route",
                "replace",
                "default",
                "via",
                &gateway,
                "dev",
                &self.iface,
                "metric",
                "10",
            ])
            .output()
            .await;
        if let Ok(o) = &out
            && !o.status.success()
        {
            warn!(
                "failed to add WiFi default route: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            );
        }

        let table = self.rt_table.to_string();
        run_ip(&["rule", "add", "from", &ip, "table", &table]).await;
        run_ip(&[
            "route",
            "add",
            &subnet,
            "dev",
            &self.iface,
            "src",
            &ip,
            "table",
            &table,
        ])
        .await;
        run_ip(&[
            "route",
            "add",
            "default",
            "via",
            &gateway,
            "dev",
            &self.iface,
            "table",
            &table,
        ])
        .await;

        let gw_host = format!("{gateway}/32");
        run_ip(&["route", "replace", &gw_host, "dev", &self.iface]).await;
        run_ip(&[
            "route",
            "replace",
            &gw_host,
            "dev",
            &self.iface,
            "table",
            &table,
        ])
        .await;

        let own = Command::new("ip").args(["addr", "show"]).output().await;
        if own.is_ok_and(|o| has_address(&String::from_utf8_lossy(&o.stdout), &gateway)) {
            info!("the gateway {gateway} has the same address as our hotspot, adjusting rules");
            prefer_station_over_local(&ip, &table).await;
        }

        let arp_path = format!("/proc/sys/net/ipv4/conf/{}/arp_filter", self.iface);
        let _ = tokio::fs::write(&arp_path, "1").await;

        let mut dns: Vec<String> = Vec::new();
        if let Some(dhcp_dns) = read_lease_field(&self.dhcp_lease_path, "dns").await {
            dns.extend(
                dhcp_dns
                    .split_whitespace()
                    .filter(|s| s.parse::<IpAddr>().is_ok())
                    .map(|s| s.to_string()),
            );
        }
        if dns.is_empty() {
            dns.extend(
                self.dns_servers
                    .iter()
                    .filter(|s| s.parse::<IpAddr>().is_ok())
                    .cloned(),
            );
        }
        let resolv = dns
            .iter()
            .map(|s| format!("nameserver {s}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        if let Err(e) = tokio::fs::write("/etc/resolv.conf", &resolv).await {
            warn!("/etc/resolv.conf not writable ({e}), bind-mounting from /tmp");
            tokio::fs::write("/tmp/resolv.conf", &resolv).await?;
            let status = Command::new("mount")
                .args(["-o", "bind", "/tmp/resolv.conf", "/etc/resolv.conf"])
                .status()
                .await;
            if !matches!(status, Ok(s) if s.success()) {
                warn!("bind mount failed, DNS may not work via /etc/resolv.conf");
            }
        }
        Ok(())
    }

    pub(crate) async fn get_interface_ip(&self) -> Result<String> {
        let out = Command::new("ip")
            .args(["addr", "show", &self.iface])
            .output()
            .await?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|line| {
                let trimmed = line.trim();
                trimmed
                    .strip_prefix("inet ")?
                    .split('/')
                    .next()
                    .map(|s| s.to_string())
            })
            .context("no inet address on interface")
    }

    async fn get_interface_subnet(&self) -> Result<String> {
        let out = Command::new("ip")
            .args(["route", "show", "dev", &self.iface])
            .output()
            .await?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|line| {
                if line.contains("proto kernel") {
                    line.split_whitespace().next().map(|s| s.to_string())
                } else {
                    None
                }
            })
            .context("no kernel route for interface")
    }

    async fn get_interface_gateway(&self) -> Result<String> {
        let out = Command::new("ip")
            .args(["route", "show", "dev", &self.iface, "default"])
            .output()
            .await?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if let Some(gw) = stdout.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            while let Some(word) = parts.next() {
                if word == "via" {
                    return parts.next().map(|s| s.to_string());
                }
            }
            None
        }) {
            return Ok(gw);
        }

        if let Some(gw) = read_lease_field(&self.dhcp_lease_path, "gateway").await {
            info!("using DHCP-provided gateway {gw} from lease file");
            return Ok(gw);
        }

        if let Some(gw) = &self.gateway {
            return Ok(gw.clone());
        }

        bail!("no default gateway for interface")
    }

    /// Whether the station has an address but its routing table is incomplete or
    /// meant for another address.
    pub(crate) async fn routes_lost(&self) -> bool {
        let Ok(ip) = self.get_interface_ip().await else {
            return false;
        };
        let table = self.rt_table.to_string();
        let routes = Command::new("ip")
            .args(["route", "show", "table", &table])
            .output()
            .await;
        let rules = Command::new("ip").args(["rule", "show"]).output().await;
        let (Ok(routes), Ok(rules)) = (routes, rules) else {
            return false;
        };
        let rule = format!("from {ip} ");
        !String::from_utf8_lossy(&routes.stdout).contains("default")
            || !String::from_utf8_lossy(&rules.stdout).contains(&rule)
    }

    pub(crate) async fn cleanup_routing(&self) {
        let table = self.rt_table.to_string();
        loop {
            let out = Command::new("ip")
                .args(["rule", "del", "table", &table])
                .output()
                .await;
            match out {
                Ok(o) if o.status.success() => continue,
                _ => break,
            }
        }
        restore_local_rule().await;
        let _ = Command::new("ip")
            .args(["route", "flush", "table", &table])
            .output()
            .await;
        let _ = Command::new("ip")
            .args(["route", "del", "default", "dev", &self.iface])
            .output()
            .await;
        let _ = tokio::fs::remove_file(&self.dhcp_lease_path).await;
    }

    pub(crate) async fn allow_inbound(&self) {
        let _ = Command::new("iptables")
            .args(["-D", "INPUT", "-i", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
        let _ = Command::new("iptables")
            .args(["-D", "FORWARD", "-i", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
        let _ = Command::new("iptables")
            .args(["-D", "FORWARD", "-o", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
        let _ = Command::new("iptables")
            .args(["-I", "INPUT", "-i", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
        let _ = Command::new("iptables")
            .args(["-I", "FORWARD", "-i", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
        let _ = Command::new("iptables")
            .args(["-I", "FORWARD", "-o", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
    }

    pub(crate) async fn remove_inbound(&self) {
        let _ = Command::new("iptables")
            .args(["-D", "INPUT", "-i", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
        let _ = Command::new("iptables")
            .args(["-D", "FORWARD", "-i", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
        let _ = Command::new("iptables")
            .args(["-D", "FORWARD", "-o", &self.iface, "-j", "ACCEPT"])
            .output()
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WifiConfig;

    #[test]
    fn test_has_address() {
        let out = "4: bridge0: <UP>\n    inet 192.168.1.1/24 scope global bridge0\n";
        assert!(has_address(out, "192.168.1.1"));
        assert!(!has_address(out, "192.168.1.10"));
        assert!(!has_address(out, "192.168.1"));
    }

    #[test]
    fn test_rules_include() {
        let rules = "0:\tfrom all lookup local\n32766:\tfrom all lookup main\n";
        assert!(rules_include(rules, "0"));
        assert!(!rules_include(rules, "100"));
        assert!(!rules_include(rules, "3276"));
    }

    async fn sh(cmd: &str) -> bool {
        let out = Command::new("sh").args(["-c", cmd]).output().await.unwrap();
        out.status.success()
    }

    async fn rules() -> String {
        let out = Command::new("ip").args(["rule"]).output().await.unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    /// Changes the system's routes: run it only through tests/routing.sh.
    #[tokio::test]
    #[ignore]
    async fn test_shared_gateway_address() {
        let lease = "/tmp/lease".to_string();
        let config = WifiConfig {
            dhcp_lease_path: Some(lease.clone()),
            ..Default::default()
        };
        let mut client = WifiClient::new(vec!["9.9.9.9".into()], &config);
        let hook = crate::UDHCPC_HOOK_SCRIPT.replacen("{}", &lease, 1);
        std::fs::write("/tmp/hook.sh", hook).unwrap();
        let dhcp = |ip: &str, event: &str| {
            format!(
                "interface=wlan1 ip={ip} mask=24 router=192.168.1.1 dns= sh /tmp/hook.sh {event}"
            )
        };
        let before = rules().await;
        let router = "ping -c1 -W1 -I 192.168.1.196 192.168.1.1";

        assert!(sh(&dhcp("192.168.1.196", "bound")).await);
        client.setup_routing().await.unwrap();
        assert!(!client.routes_lost().await);
        // answered by the router and not by ourselves
        assert!(
            sh(&format!(
                "{router} && arp -n | grep 192.168.1.1 | grep -qi 02:00:00:00:00:01"
            ))
            .await
        );
        assert!(sh("ip netns exec router ping -c1 -W1 192.168.1.196").await);
        assert!(sh("ip netns exec mac ping -c1 -W1 192.168.1.196").await);
        assert!(sh("ip netns exec phone ping -c1 -W1 192.168.1.1").await);
        assert!(sh("ping -c1 -W1 127.0.0.1").await);
        assert!(!client.gateway_lost().await && client.gateway_answers);

        // a renewal keeps the routes, and doing it all again changes nothing
        assert!(sh(&dhcp("192.168.1.196", "renew")).await);
        assert!(!client.routes_lost().await);
        let rules_now = rules().await;
        client.setup_routing().await.unwrap();
        assert_eq!(rules().await, rules_now);

        // routes that vanish are noticed and restored
        assert!(sh("ip addr flush dev wlan1; ip addr add 192.168.1.196/24 dev wlan1").await);
        assert!(client.routes_lost().await);
        client.setup_routing().await.unwrap();
        assert!(!client.routes_lost().await && sh(router).await);

        // so is a new address
        assert!(sh(&dhcp("192.168.1.197", "renew")).await);
        assert!(client.routes_lost().await);
        client.setup_routing().await.unwrap();
        assert!(!client.routes_lost().await);
        assert!(sh("ip netns exec router ping -c1 -W1 192.168.1.197").await);

        // the router goes away
        assert!(sh("ip -n router link set wlan1 down").await);
        for i in 1..=crate::client::GATEWAY_LOSS_THRESHOLD {
            assert_eq!(
                client.gateway_lost().await,
                i == crate::client::GATEWAY_LOSS_THRESHOLD
            );
        }

        client.cleanup_routing().await;
        assert_eq!(rules().await, before);
        assert!(sh("ip netns exec phone ping -c1 -W1 192.168.1.1").await);
    }
}
