//! Everything that changes or asks the device's own network

use std::fs::File;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use log::{info, warn};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::devices::Device;
use super::dot;
use super::firewall::{DNS_PORT, HOTSPOT, JUMPS_V4, JUMPS_V6, Plan, TUNNEL};
use super::guest::{GUEST, GUEST_IP, Settings, dhcp_config};
use super::hotspot::{self, Credentials};
use super::tunnel::Route;
use super::{PRIORITY, TABLE};

const LEASES_PATH: &str = "/data/dnsmasq.leases";
const FORWARDING_PATH: &str = "/proc/sys/net/ipv4/ip_forward";
/// Moves packets of known connections past all rules, and past the tunnel
const FAST_PATH: &str = "shortcut_fe_cm";
/// Where devices of the user and of guests are
const INSIDE: [&str; 2] = [HOTSPOT, GUEST];
const WIFI: &str = "wlan0";
const WIFI_SETTINGS: &str = "/usrdata/data/usr/wlan/wlan_conf_6174.xml";
const WIFI_CONFIG: &str = "/tmp/hostapd_wlan0.conf";
const WIFI_PID: &str = "/tmp/hostapd_wlan0.pid";
const GUEST_CONFIG: &str = "/tmp/rhguest-hostapd.conf";
const GUEST_PID: &str = "/tmp/rhguest-hostapd.pid";
const GUEST_DHCP_CONFIG: &str = "/tmp/rhguest-dnsmasq.conf";
const GUEST_DHCP_PID: &str = "/tmp/rhguest-dnsmasq.pid";
const GUEST_LEASES: &str = "/tmp/rhguest.leases";
/// Twice a second
const HOTSPOT_TRIES: u32 = if cfg!(test) { 1 } else { 20 };
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct System {
    /// Instead of running anything
    #[cfg(test)]
    pub fake: Option<super::tests::Fake>,
}

/// The subnet in the output of `ip -o addr`
fn subnet(output: &str) -> Option<String> {
    let mut parts = output.split_whitespace().skip_while(|part| *part != "inet");
    let (address, bits) = parts.nth(1)?.split_once('/')?;
    let (address, bits): (Ipv4Addr, u32) = (address.parse().ok()?, bits.parse().ok()?);
    let mask = u32::MAX.checked_shl(32_u32.checked_sub(bits)?).unwrap_or(0);
    Some(format!(
        "{}/{bits}",
        Ipv4Addr::from(u32::from(address) & mask)
    ))
}

#[test]
fn test_subnet() {
    let of = |address: &str| subnet(&format!("8: bridge0    inet {address} brd x"));
    assert_eq!(of("192.168.1.1/24").unwrap(), "192.168.1.0/24");
    assert_eq!(of("10.1.255.3/20").unwrap(), "10.1.240.0/20");
    assert_eq!(of("10.1.2.3/32").unwrap(), "10.1.2.3/32");
    assert_eq!(of("10.1.2.3/33"), None);
    assert_eq!(subnet(""), None);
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
        !uses_vpn || (self.is_way_out_closed().await && self.knows_hotspot_route().await)
    }

    async fn knows_hotspot_route(&self) -> bool {
        let args = format!("route show table {TABLE}");
        let routes = self.run("ip", &args).await.unwrap_or_default();
        let to = format!(" dev {HOTSPOT} ");
        routes.lines().any(|l| format!("{l} ").contains(&to))
    }

    /// The device answers ARP requests of the hotspot's devices for every
    /// address that it would send elsewhere (`proxy_arp`). Without this route,
    /// that's also the address that a phone has just got, which it then takes
    /// for a conflict and gives back, over and over.
    async fn keep_hotspot_inside(&self) -> Result<(), String> {
        let output = self
            .run("ip", &format!("-4 -o addr show dev {HOTSPOT}"))
            .await?;
        let subnet = subnet(&output).ok_or("the hotspot has no address")?;
        let route = format!("route replace {subnet} dev {HOTSPOT} table {TABLE}");
        self.run("ip", &route).await.map(|_| ())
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
        let to = format!("lookup {TABLE}");
        INSIDE.iter().all(|from| {
            let from = format!("iif {from} ");
            rules.lines().any(|l| l.contains(&from) && l.contains(&to))
        })
    }

    /// From now on, packets from the hotspot and from guests only get out
    /// through the tunnel.
    pub async fn close_way_out(&self) -> Result<(), String> {
        let refuse = format!("route replace unreachable default metric 9000 table {TABLE}");
        self.run("ip", &refuse).await?;
        if !self.is_way_out_closed().await {
            for from in INSIDE {
                let rule = format!("iif {from} table {TABLE} priority {PRIORITY}");
                // it may be there already
                let _ = self.run("ip", &format!("rule del {rule}")).await;
                self.run("ip", &format!("rule add {rule}")).await?;
            }
        }
        // the way out is closed, even if this doesn't work
        if let Err(e) = self.keep_hotspot_inside().await {
            warn!("phones may not get an address: {e}");
        }
        Ok(())
    }

    pub async fn open_way_through_tunnel(&self) -> Result<(), String> {
        let route = format!("route replace default dev {TUNNEL} metric 10 table {TABLE}");
        self.run("ip", &route).await.map(|_| ())
    }

    pub async fn reopen_way_out(&self) {
        for from in INSIDE {
            let rule = format!("rule del iif {from} table {TABLE} priority {PRIORITY}");
            while self.run("ip", &rule).await.is_ok() {}
        }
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

    /// This chip lists itself among the Wi-Fi stations.
    pub async fn without_itself(&self, mut devices: Vec<Device>) -> Vec<Device> {
        for interface in [WIFI, GUEST] {
            let path = format!("/sys/class/net/{interface}/address");
            let own = self.read(&path).await;
            devices.retain(|device| device.mac != own.trim());
        }
        devices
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

    /// Only root can read it, and it's never half written.
    async fn write(&self, path: &str, text: &str) -> Result<(), String> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.write(path, text);
        }
        super::save_bytes(Path::new(path), text.as_bytes())
            .map_err(|e| format!("couldn't write {path}: {e}"))
    }

    pub async fn hotspot_credentials(&self) -> Option<Credentials> {
        hotspot::read_xml(&self.read(WIFI_SETTINGS).await)
    }

    /// Changes what the device's own software reads when it starts.
    pub async fn save_hotspot(&self, new: &Credentials) -> Result<(), String> {
        let xml = self.read(WIFI_SETTINGS).await;
        let xml = hotspot::change_xml(&xml, new).ok_or("the Wi-Fi settings look different")?;
        self.write(WIFI_SETTINGS, &xml).await
    }

    /// Whether the hotspot's Wi-Fi was started with other settings
    pub async fn is_hotspot_outdated(&self, is_hidden: Option<bool>) -> bool {
        let config = self.read(WIFI_CONFIG).await;
        let now = hotspot::read_config(&config);
        let wanted = self.hotspot_credentials().await;
        let is_other = is_hidden.is_some_and(|wanted| wanted != hotspot::is_hidden(&config));
        now.is_some() && wanted.is_some() && (now != wanted || is_other)
    }

    pub async fn is_hotspot_hidden(&self) -> bool {
        hotspot::is_hidden(&self.read(WIFI_CONFIG).await)
    }

    pub async fn is_hotspot_running(&self) -> bool {
        let pid = self.read(WIFI_PID).await;
        let Ok(number) = pid.trim().parse::<u32>() else {
            return false;
        };
        let command = self.read(&format!("/proc/{number}/cmdline")).await;
        command.contains(WIFI_PID)
    }

    pub async fn stop_hotspot(&self) {
        self.stop(WIFI_PID).await;
    }

    /// Ends a program, if the file with its process ID is right.
    async fn stop(&self, pid_path: &str) {
        let pid = self.read(pid_path).await.trim().to_string();
        let Ok(number) = pid.parse::<u32>() else {
            return;
        };
        let command = format!("/proc/{number}/cmdline");
        // another program may have got the number since
        if !self.read(&command).await.contains(pid_path) {
            return;
        }
        let _ = self.run("kill", &pid).await;
        for _ in 0..30 {
            if !self.read(&command).await.contains(pid_path) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = self.run("kill", &format!("-9 {pid}")).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    /// Starts the hotspot's Wi-Fi with the saved settings, like the device's
    /// own software does.
    pub async fn restart_hotspot(&self, is_hidden: Option<bool>) -> Result<(), String> {
        let wanted = self.hotspot_credentials().await;
        let wanted = wanted.ok_or("couldn't read the Wi-Fi settings")?;
        let config = self.read(WIFI_CONFIG).await;
        let mut config =
            hotspot::change_config(&config, &wanted).ok_or("the Wi-Fi config looks different")?;
        if let Some(is_hidden) = is_hidden {
            config = hotspot::change_hidden(&config, is_hidden);
        }
        self.start_hotspot(&config).await
    }

    async fn start_hotspot(&self, config: &str) -> Result<(), String> {
        self.write(WIFI_CONFIG, config).await?;
        self.stop(WIFI_PID).await;
        let args = format!("-B {WIFI_CONFIG} -P {WIFI_PID}");
        self.run("hostapd", &args).await.map(|_| ())
    }

    /// The 2.4 GHz channel of the network that the device joined
    pub async fn joined_channel(&self) -> Option<u8> {
        let args = format!("dev {} link", wifi_station::STA_IFACE);
        hotspot::joined_channel(&self.run("iw", &args).await.ok()?)
    }

    /// Starts the hotspot's Wi-Fi on another channel. If that doesn't work, it
    /// goes back to the old one.
    pub async fn move_hotspot(&self, channel: u8) -> Result<(), String> {
        let old = self.read(WIFI_CONFIG).await;
        let new =
            hotspot::change_channel(&old, channel).ok_or("the Wi-Fi config looks different")?;
        let mut result = self.start_hotspot(&new).await;
        if result.is_ok() {
            // it first looks for other networks nearby
            for _ in 0..HOTSPOT_TRIES {
                if self.hotspot_channel().await.is_some() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            result = Err("it doesn't start there".to_string());
        }
        self.start_hotspot(&old).await?;
        result
    }

    /// The channel of a Wi-Fi network of ours, if it's up
    async fn channel(&self, args: &str) -> Option<u8> {
        let status = self.run("hostapd_cli", args).await.ok()?;
        let value = |key| status.lines().find_map(|line| line.strip_prefix(key));
        if value("state=")? != "ENABLED" {
            return None;
        }
        let channel = value("channel=")?.parse().ok()?;
        (1..=11).contains(&channel).then_some(channel)
    }

    pub async fn hotspot_channel(&self) -> Option<u8> {
        self.channel(&format!("-p /tmp -i {WIFI} status")).await
    }

    pub async fn guest_channel(&self) -> Option<u8> {
        let dhcp = self.read(GUEST_DHCP_PID).await;
        let dhcp = format!("/proc/{}/cmdline", dhcp.trim());
        if !self.read(&dhcp).await.contains(GUEST_DHCP_CONFIG) {
            return None;
        }
        self.channel(&format!("-p /tmp/rhguest -i {GUEST} status"))
            .await
    }

    async fn is_home_wifi_on(&self) -> bool {
        let args = format!("dev {} link", wifi_station::STA_IFACE);
        let link = self.run("iw", &args).await;
        link.is_ok_and(|link| link.contains("Connected to"))
    }

    /// The firewall must be ready for it. The chip only allows two channels,
    /// so it has to be that of the hotspot.
    pub async fn start_guest(&self, settings: &Settings, channel: u8) -> Result<(), String> {
        let phy = format!("/sys/class/net/{WIFI}/phy80211/name");
        let phy = self.read(&phy).await.trim().to_string();
        let phy = if phy.is_empty() { "phy0" } else { &phy };
        let add = format!("phy {phy} interface add {GUEST} type __ap");
        self.run("iw", &add).await?;
        // It must keep the MAC address that the driver gave it. The driver goes on
        // using that one on the air, so with another one nobody can join.
        self.run("ip", &format!("addr add {GUEST_IP}/24 dev {GUEST}"))
            .await?;
        self.write(GUEST_CONFIG, &settings.config(channel)).await?;
        let args = format!("-B -P {GUEST_PID} {GUEST_CONFIG}");
        if let Err(e) = self.run("hostapd", &args).await {
            // the device only tells that it failed
            return Err(if self.is_home_wifi_on().await {
                "The Wi-Fi chip only allows two connections at once, and the Wi-Fi network that \
                 the device joined is one of them."
                    .to_string()
            } else {
                e
            });
        }
        self.write(GUEST_DHCP_CONFIG, &dhcp_config()).await?;
        let args = format!(
            "--conf-file={GUEST_DHCP_CONFIG} --dhcp-leasefile={GUEST_LEASES} \
             --pid-file={GUEST_DHCP_PID}"
        );
        self.run("dnsmasq", &args).await.map(|_| ())
    }

    pub async fn stop_guest(&self) {
        self.stop(GUEST_PID).await;
        self.stop(GUEST_DHCP_PID).await;
        // most often it isn't there
        let _ = self.run("iw", &format!("dev {GUEST} del")).await;
        for path in [GUEST_CONFIG, GUEST_PID, GUEST_DHCP_CONFIG, GUEST_DHCP_PID] {
            #[cfg(test)]
            if self.fake.is_some() {
                continue;
            }
            let _ = tokio::fs::remove_file(path).await;
        }
    }

    pub fn is_fake(&self) -> bool {
        #[cfg(test)]
        return self.fake.is_some();
        #[cfg(not(test))]
        false
    }

    pub fn dns_client(&self, provider: dot::Provider) -> dot::Client {
        if self.is_fake() {
            // nobody listens there
            let address = std::net::SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);
            return dot::Client::with_addresses(provider, vec![address]);
        }
        dot::Client::new(provider)
    }

    /// Where to answer guests' DNS queries
    pub fn guest_dns_address(&self) -> SocketAddr {
        #[cfg(test)]
        if self.fake.is_some() {
            // other tests may use the same port for TCP only
            let both = |_| {
                let tcp = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
                let address = tcp.local_addr().ok()?;
                std::net::UdpSocket::bind(address).ok().map(|_| address)
            };
            return (0..50).find_map(both).expect("no free port");
        }
        SocketAddr::from((GUEST_IP, DNS_PORT))
    }

    /// Like `read_devices`, for guests
    pub async fn read_guests(&self) -> (String, String, String) {
        let neighbors = format!("neigh show dev {GUEST}");
        let stations = format!("dev {GUEST} station dump");
        (
            self.read(GUEST_LEASES).await,
            self.run("ip", &neighbors).await.unwrap_or_default(),
            self.run("iw", &stations).await.unwrap_or_default(),
        )
    }
}
