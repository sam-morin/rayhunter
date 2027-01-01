//! Everything that changes or asks the device's own network

use std::fs::File;
use std::net::Ipv4Addr;
use std::process::Stdio;
use std::time::Duration;

use log::{info, warn};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::firewall::{HOTSPOT, JUMPS_V4, JUMPS_V6, Plan, TUNNEL};
use super::tunnel::Route;
use super::{PRIORITY, TABLE};

const LEASES_PATH: &str = "/data/dnsmasq.leases";
const FORWARDING_PATH: &str = "/proc/sys/net/ipv4/ip_forward";
/// Moves packets of known connections past all rules, and past the tunnel
const FAST_PATH: &str = "shortcut_fe_cm";
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct System {
    /// Instead of running anything
    #[cfg(test)]
    pub fake: Option<super::tests::Fake>,
}

impl System {
    async fn run(&self, program: &str, args: &str) -> Result<String, String> {
        self.run_with(program, args, "").await
    }

    /// `args` are separated by spaces. Returns what it printed.
    async fn run_with(&self, program: &str, args: &str, input: &str) -> Result<String, String> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.run(program, args, input);
        }
        let run = async {
            let mut child = Command::new(program)
                .args(args.split_whitespace())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                // it may have stopped reading, and then tells why
                let _ = stdin.write_all(input.as_bytes()).await;
            }
            child.wait_with_output().await
        };
        let output = tokio::time::timeout(PATIENCE, run)
            .await
            .map_err(|_| format!("{program} takes too long"))?
            .map_err(|e| format!("couldn't run {program}: {e}"))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let error = String::from_utf8_lossy(&output.stderr);
        let error = error.lines().next().unwrap_or_default();
        Err(format!("{program} failed: {error}"))
    }

    async fn read(&self, path: &str) -> String {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.read(path);
        }
        tokio::fs::read_to_string(path).await.unwrap_or_default()
    }

    async fn set_forwarding(&self, value: &str) -> bool {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.run("forwarding", value, "").is_ok();
        }
        tokio::fs::write(FORWARDING_PATH, value)
            .await
            .inspect_err(|e| warn!("couldn't change the forwarding: {e}"))
            .is_ok()
    }

    pub async fn hotspot_ip(&self) -> Result<Ipv4Addr, String> {
        let args = format!("-4 -o addr show dev {HOTSPOT}");
        let output = self.run("ip", &args).await?;
        let mut parts = output.split_whitespace().skip_while(|part| *part != "inet");
        parts
            .nth(1)
            .and_then(|address| address.split('/').next()?.parse().ok())
            .ok_or("the hotspot has no address".to_string())
    }

    /// Where to answer DNS
    pub fn dns_address(&self, hotspot_ip: Ipv4Addr) -> Ipv4Addr {
        #[cfg(test)]
        if self.fake.is_some() {
            return Ipv4Addr::LOCALHOST;
        }
        hotspot_ip
    }

    pub async fn knows_direction(&self) -> bool {
        let matches = self.read("/proc/net/ip_tables_matches").await;
        matches.lines().any(|name| name == "conntrack")
    }

    /// Tries again, as old versions of iptables get in each other's way.
    async fn restore_script(&self, program: &str, script: &str) -> Result<(), String> {
        let mut result = Ok(String::new());
        for _ in 0..3 {
            result = self.run_with(program, "--noflush", script).await;
            if result.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        result.map(|_| ())
    }

    async fn is_called(&self, program: &str, jump: &(&str, &str, &str)) -> bool {
        let (table, from, to) = jump;
        let args = format!("-t {table} -C {from} -j {to}");
        self.run(program, &args).await.is_ok()
    }

    pub async fn restore(&self, plan: &Plan) -> Result<(), String> {
        self.restore_script("iptables-restore", &plan.script_v4())
            .await?;
        self.restore_script("ip6tables-restore", &plan.script_v6())
            .await?;
        for (program, jumps) in [("iptables", &JUMPS_V4[..]), ("ip6tables", &JUMPS_V6[..])] {
            for jump in jumps {
                if !self.is_called(program, jump).await {
                    let (table, from, to) = jump;
                    let args = format!("-t {table} -I {from} 1 -j {to}");
                    self.run(program, &args).await?;
                }
            }
        }
        Ok(())
    }

    /// Whether nobody else removed our rules
    pub async fn is_intact(&self, uses_vpn: bool) -> bool {
        for (program, jumps) in [("iptables", &JUMPS_V4[..]), ("ip6tables", &JUMPS_V6[..])] {
            for jump in jumps {
                if !self.is_called(program, jump).await {
                    info!("the device replaced our firewall rules, adding them again");
                    return false;
                }
            }
        }
        !uses_vpn || self.is_way_out_closed().await
    }

    pub async fn remove_all(&self) {
        for (program, jumps) in [("iptables", &JUMPS_V4[..]), ("ip6tables", &JUMPS_V6[..])] {
            for (table, from, to) in jumps {
                // most often it isn't there
                let args = format!("-t {table} -D {from} -j {to}");
                while self.run(program, &args).await.is_ok() {}
            }
            let others = [("mangle", "", "RH_RULES")];
            for (table, _, chain) in jumps.iter().chain(&others) {
                let _ = self.run(program, &format!("-t {table} -F {chain}")).await;
            }
            for (table, _, chain) in jumps.iter().chain(&others) {
                let _ = self.run(program, &format!("-t {table} -X {chain}")).await;
            }
        }
    }

    async fn is_way_out_closed(&self) -> bool {
        let rules = self.run("ip", "rule show").await.unwrap_or_default();
        let (from, to) = (format!("iif {HOTSPOT} "), format!("lookup {TABLE}"));
        rules.lines().any(|l| l.contains(&from) && l.contains(&to))
    }

    /// From now on, packets from the hotspot only get out through the tunnel.
    pub async fn close_way_out(&self) -> Result<(), String> {
        let refuse = format!("route replace unreachable default metric 9000 table {TABLE}");
        self.run("ip", &refuse).await?;
        if !self.is_way_out_closed().await {
            let rule = format!("rule add iif {HOTSPOT} table {TABLE} priority {PRIORITY}");
            self.run("ip", &rule).await?;
        }
        Ok(())
    }

    pub async fn open_way_through_tunnel(&self) -> Result<(), String> {
        let route = format!("route replace default dev {TUNNEL} metric 10 table {TABLE}");
        self.run("ip", &route).await.map(|_| ())
    }

    pub async fn reopen_way_out(&self) {
        let rule = format!("rule del iif {HOTSPOT} table {TABLE}");
        while self.run("ip", &rule).await.is_ok() {}
        let _ = self.run("ip", &format!("route flush table {TABLE}")).await;
    }

    pub async fn open_tunnel(&self, route: &Route) -> Result<File, String> {
        #[cfg(test)]
        if self.fake.is_some() {
            self.run("tunnel", "open").await?;
            return File::open("/dev/null").map_err(|e| e.to_string());
        }
        let mut device = super::tunnel::open_device(TUNNEL);
        // the last one may need a moment to go away
        for _ in 0..20 {
            match &device {
                Err(e) if e.kind() == std::io::ErrorKind::ResourceBusy => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    device = super::tunnel::open_device(TUNNEL);
                }
                _ => break,
            }
        }
        let device = device.map_err(|e| format!("couldn't create the tunnel: {e}"))?;
        let address = route.exit.identity.address;
        self.run("ip", &format!("addr add {address}/32 dev {TUNNEL}"))
            .await?;
        self.set_tunnel_mtu(route).await?;
        Ok(device)
    }

    pub async fn set_tunnel_mtu(&self, route: &Route) -> Result<(), String> {
        let args = format!("link set dev {TUNNEL} mtu {} up", route.mtu());
        self.run("ip", &args).await.map(|_| ())
    }

    pub async fn has_tunnel_address(&self, route: &Route) -> bool {
        let args = format!("-4 -o addr show dev {TUNNEL}");
        self.run("ip", &args)
            .await
            .is_ok_and(|all| all.contains(&format!(" {}/32 ", route.exit.identity.address)))
    }

    async fn has_fast_path(&self) -> bool {
        let modules = self.read("/proc/modules").await;
        let mut names = modules.lines().filter_map(|l| l.split(' ').next());
        names.any(|name| name == FAST_PATH)
    }

    /// Returns whether it was on.
    pub async fn stop_fast_path(&self) -> Result<bool, String> {
        if !self.has_fast_path().await {
            return Ok(false);
        }
        self.run("rmmod", FAST_PATH).await?;
        if self.has_fast_path().await {
            return Err("the device's fast path doesn't turn off".to_string());
        }
        info!("turned off the device's fast path, which goes around the firewall");
        Ok(true)
    }

    pub async fn restore_fast_path(&self) {
        if let Err(e) = self.run("modprobe", FAST_PATH).await {
            info!("the device's fast path stays off until it restarts: {e}");
        }
    }

    /// Returns whether it was off.
    pub async fn start_forwarding(&self) -> bool {
        self.read(FORWARDING_PATH).await.trim() == "0" && self.set_forwarding("1").await
    }

    pub async fn stop_forwarding(&self) {
        self.set_forwarding("0").await;
    }

    /// The leases, neighbors and Wi-Fi stations
    pub async fn read_devices(&self) -> (String, String, String) {
        let neighbors = format!("neigh show dev {HOTSPOT}");
        (
            self.read(LEASES_PATH).await,
            self.run("ip", &neighbors).await.unwrap_or_default(),
            self.run("iw", "dev wlan0 station dump")
                .await
                .unwrap_or_default(),
        )
    }
}
