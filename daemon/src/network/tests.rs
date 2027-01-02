use std::collections::{HashMap, HashSet};

use super::firewall::{Access, Action, Protocol, Rule};
use super::*;

const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

#[derive(Default)]
struct FakeState {
    log: Vec<String>,
    /// What was added and not removed
    present: HashSet<String>,
    fast_path: bool,
    fails: Option<&'static str>,
    files: HashMap<String, String>,
    /// The Wi-Fi network that the device joined
    link: String,
    /// Where the hotspot doesn't start
    broken_channel: &'static str,
    is_hotspot_off: bool,
}

/// A device that only remembers what it's told
#[derive(Clone, Default)]
pub struct Fake(Arc<SyncMutex<FakeState>>);

impl Fake {
    pub fn run(&self, program: &str, args: &str, input: &str) -> Result<String, String> {
        let mut state = self.0.lock().unwrap();
        let line = format!("{program} {args}");
        if state.fails.is_some_and(|text| line.contains(text)) {
            return Err("it failed".to_string());
        }
        let key = |action: &str| line.replace(action, " ").replace(" 1 -j", " -j");
        if line.contains(" -C ") {
            let is_there = state.present.contains(&key(" -C "));
            return is_there.then(String::new).ok_or("not there".to_string());
        }
        if line.contains(" -D ") {
            let was_there = state.present.remove(&key(" -D "));
            return was_there.then(String::new).ok_or("not there".to_string());
        }
        if line.contains(" -I ") {
            let key = key(" -I ");
            state.present.insert(key);
        }
        match args {
            "-4 -o addr show dev bridge0" => {
                return Ok("8: bridge0    inet 192.168.1.1/24 brd x".to_string());
            }
            "-4 -o addr show dev rhvpn0" => {
                return Ok("9: rhvpn0    inet 10.14.0.2/32 scope global".to_string());
            }
            "route show table 777" => {
                let is_there = state.present.contains("hotspot route");
                let route = "192.168.1.0/24 dev bridge0  scope link \n";
                return Ok(if is_there { route } else { "" }.to_string());
            }
            "route replace 192.168.1.0/24 dev bridge0 table 777" => {
                state.present.insert("hotspot route".to_string());
            }
            "route flush table 777" => {
                state.present.remove("hotspot route");
            }
            "rule show" => {
                let is_there = state.present.contains("rule");
                let rule = "1000:\tfrom all iif bridge0 lookup 777 \n\
                            1000:\tfrom all iif rhguest0 [detached] lookup 777 \n";
                return Ok(if is_there { rule } else { "" }.to_string());
            }
            _ if args.starts_with("rule add") => {
                state.present.insert("rule".to_string());
            }
            _ if args.starts_with("rule del iif rhguest0") => return Err("not there".to_string()),
            _ if args.starts_with("rule del") => {
                let was_there = state.present.remove("rule");
                return was_there.then(String::new).ok_or("not there".to_string());
            }
            _ => {}
        }
        match program {
            "rmmod" => state.fast_path = false,
            "hostapd_cli" => {
                let is_up = match args.contains("wlan0") {
                    true => !state.is_hotspot_off,
                    false => state.files.contains_key("/proc/7/cmdline"),
                };
                let config = state.files.get(WIFI_CONFIG).cloned().unwrap_or_default();
                let channel = config.lines().find_map(|l| l.strip_prefix("channel="));
                let channel = channel.unwrap_or("8");
                return Ok(if is_up && channel != state.broken_channel {
                    format!("state=ENABLED\nchannel={channel}\n")
                } else {
                    "Failed to connect\n".to_string()
                });
            }
            // programs of guests have the number 7 and 8, the hotspot's has 5
            "hostapd" | "dnsmasq" => {
                let (pid, name) = match program {
                    "dnsmasq" => ("8", "/tmp/rhguest-dnsmasq"),
                    _ if args.contains("rhguest") => ("7", "/tmp/rhguest-hostapd"),
                    _ => ("5", "/tmp/hostapd_wlan0"),
                };
                if pid == "5" {
                    state.is_hotspot_off = false;
                }
                let files = &mut state.files;
                files.insert(format!("{name}.pid"), format!("{pid}\n"));
                files.insert(format!("/proc/{pid}/cmdline"), args.to_string());
            }
            "kill" => {
                state.is_hotspot_off |= args == "5";
                state.files.remove(&format!("/proc/{args}/cmdline"));
            }
            "ip" if args == "neigh show dev rhguest0" => {
                return Ok("192.168.77.10 lladdr aa:bb:cc:dd:ee:07 REACHABLE\n".to_string());
            }
            "iw" if args == "dev wlan1 link" => return Ok(state.link.clone()),
            "iw" if args.ends_with("station dump") => {
                return Ok("Station 58:00:00:00:00:01 (on wlan0)\n".to_string());
            }
            _ => {}
        }
        state.log.push(line + input);
        Ok(String::new())
    }

    pub fn read(&self, path: &str) -> String {
        match path {
            "/proc/modules" if self.0.lock().unwrap().fast_path => {
                "shortcut_fe_cm 7316 0 - Live 0xbf02c000 (O)\n".to_string()
            }
            "/proc/sys/net/ipv4/ip_forward" => "1\n".to_string(),
            "/sys/class/net/wlan0/address" => "58:00:00:00:00:01\n".to_string(),
            _ => self.file(path),
        }
    }

    pub fn write(&self, path: &str, text: &str) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        state.files.insert(path.to_string(), text.to_string());
        Ok(())
    }

    fn file(&self, path: &str) -> String {
        let state = self.0.lock().unwrap();
        state.files.get(path).cloned().unwrap_or_default()
    }

    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().log)
    }

    fn has(&self, text: &str) -> bool {
        self.0.lock().unwrap().present.contains(text)
    }
}

/// Each test needs a folder, and only one at a time can answer DNS.
static DNS: Mutex<()> = Mutex::const_new(());

fn control(folder: &Path) -> (Arc<NetworkControl>, Fake) {
    let fake = Fake::default();
    fake.0.lock().unwrap().fast_path = true;
    let system = System {
        fake: Some(fake.clone()),
    };
    (NetworkControl::with_system(folder, system).0, fake)
}

fn config(host: &str) -> String {
    // a name that never resolves
    format!(
        "[Interface]\nAddress = 10.14.0.2/16\nPrivateKey = {KEY}\nDNS = 10.0.0.1\n\
         [Peer]\nPublicKey = {KEY}\nEndpoint = {host}:51820\n"
    )
}

fn block_ssh() -> Firewall {
    Firewall {
        rules: vec![Rule {
            is_on: true,
            action: Action::Block,
            device: None,
            address: None,
            protocol: Protocol::Tcp,
            port: Some("22".to_string()),
        }],
        ..Default::default()
    }
}

#[tokio::test]
async fn test_changes_nothing_until_asked() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    control.tick().await;
    control.tick().await;
    let log = fake.take_log();
    assert!(
        log.iter().all(|line| [" -F ", " -X ", "flush", " del"]
            .iter()
            .any(|t| line.contains(t))),
        "{log:?}"
    );
    assert_eq!(control.info().await.vpn.server, None);
    assert!(control.change_vpn(VpnChange::default()).await.is_err());
    assert!(control.locations().await.unwrap().is_empty());
}

#[tokio::test]
async fn test_firewall_undoes_itself() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    let info = control.set_firewall(block_ssh()).await.unwrap();
    assert!(info.undo_secs.is_some_and(|secs| secs > 50));
    assert!(fake.has("iptables -t mangle PREROUTING -j RH_PRE"));
    assert!(!fake.0.lock().unwrap().fast_path);
    let log = fake.take_log().join("\n");
    assert!(log.contains("--dport 22:22 -j DROP"));

    // a second change, and then nobody answers
    let mut more = block_ssh();
    let mac = "AA:bb:cc:dd:ee:01".to_string();
    more.access.insert(mac, Access::Blocked);
    let info = control.set_firewall(more).await.unwrap();
    assert!(info.firewall.access.contains_key("aa:bb:cc:dd:ee:01"));
    control.inner.lock().await.pending.as_mut().unwrap().1 -= UNDO_AFTER;
    control.tick().await;
    assert!(control.info().await.firewall.is_empty());
    assert!(!fake.has("iptables -t mangle PREROUTING -j RH_PRE"));
    assert!(!folder.path().join("firewall.json").exists());

    control.set_firewall(block_ssh()).await.unwrap();
    assert_eq!(control.keep_firewall().await.unwrap().undo_secs, None);
    let (again, _) = self::control(folder.path());
    assert_eq!(again.info().await.firewall, block_ssh());
}

#[tokio::test]
async fn test_failed_change_goes_back() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    fake.0.lock().unwrap().fails = Some("ip6tables-restore");
    assert!(control.set_firewall(block_ssh()).await.is_err());
    let info = control.info().await;
    assert!(info.firewall.is_empty());
    assert_eq!(info.undo_secs, None);
}

#[tokio::test]
async fn test_rules_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    control.set_firewall(block_ssh()).await.unwrap();
    fake.take_log();
    control.tick().await;
    assert!(fake.take_log().is_empty());
    // the device's own software starts over
    fake.0.lock().unwrap().present.clear();
    control.inner.lock().await.checked_at = None;
    control.tick().await;
    assert!(fake.has("iptables -t mangle PREROUTING -j RH_PRE"));
}

#[tokio::test]
async fn test_kill_switch() {
    let _dns = DNS.lock().await;
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    assert!(control.add_vpn_config("nonsense", None).await.is_err());
    let info = control
        .add_vpn_config(&config("vpn.invalid"), None)
        .await
        .unwrap();
    assert!(!info.vpn.is_on && info.vpn.kill_switch);
    assert!(!info.vpn.can_pick_location);
    fake.take_log();

    let on = |is_on| VpnChange {
        is_on: Some(is_on),
        ..Default::default()
    };
    let info = control.change_vpn(on(true)).await.unwrap();
    assert!(info.vpn.is_on && info.vpn.connected_secs.is_none());
    assert!(fake.has("rule"));
    let log = fake.take_log();
    let position = |text: &str| log.iter().position(|line| line.contains(text)).unwrap();
    // closed before anything else happens
    assert!(position("unreachable default") < position("rmmod"));
    assert!(position("rule add iif bridge0") < position("tunnel open"));
    // phones can keep their addresses, also if the device removes the route
    assert!(fake.has("hotspot route"));
    fake.0.lock().unwrap().present.remove("hotspot route");
    control.inner.lock().await.checked_at = None;
    control.tick().await;
    assert!(fake.has("hotspot route"));
    let v6 = &log[position("ip6tables-restore")];
    assert!(v6.contains("-A RH_PRE -j DROP\n"));
    // no DNS around the tunnel
    let policy = control.inner.lock().await.policy.clone();
    assert!(policy.lock().unwrap().upstream.is_none());

    // without it, the internet goes on until there's a tunnel
    let change = VpnChange {
        kill_switch: Some(false),
        ..Default::default()
    };
    control.change_vpn(change).await.unwrap();
    assert!(!fake.has("rule"));
    assert!(
        policy.lock().unwrap().upstream.is_some() || control.inner.lock().await.applied.is_some()
    );
    let change = VpnChange {
        kill_switch: Some(true),
        ..Default::default()
    };
    control.change_vpn(change).await.unwrap();
    assert!(fake.has("rule"));

    // another address needs another tunnel, and that one a route
    fake.take_log();
    let proton = config("vpn2.invalid").replace("10.14.0.2", "10.2.0.2");
    control.add_vpn_config(&proton, None).await.unwrap();
    let log = fake.take_log().join("\n");
    let opened = log.find("tunnel open").unwrap();
    assert!(log[opened..].contains("route replace default dev rhvpn0"));
    assert!(!log.contains("rule del"));
    control.remove_vpn_config("vpn2.invalid").await.unwrap();

    // stays closed for a restart, but not once it's off
    control.shut_down().await;
    assert!(fake.has("rule"));
    tokio::time::sleep(Duration::from_millis(50)).await;
    std::net::UdpSocket::bind(("127.0.0.1", DNS_PORT)).unwrap();
    control.change_vpn(on(false)).await.unwrap();
    assert!(!fake.has("rule"));
    assert!(!fake.has("iptables -t nat PREROUTING -j RH_DNS"));

    use std::os::unix::fs::PermissionsExt;
    let path = folder.path().join("vpn.json");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let json = serde_json::to_string(&control.info().await).unwrap();
    assert!(!json.contains(KEY));
    control.remove_vpn_config("vpn.invalid").await.unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn test_locations() {
    let _dns = DNS.lock().await;
    let folder = tempfile::tempdir().unwrap();
    let (control, _) = control(folder.path());
    let (first, second) = ("us-nyc.prod.surfshark.com", "de-ber.prod.surfshark.com");
    let info = control.add_vpn_config(&config(first), None).await.unwrap();
    assert!(info.vpn.can_pick_location);
    let cluster = |host: &str, country: &str, key: &str| {
        format!(
            r#"{{"connectionName":"{host}","country":"{country}","location":"City","load":31,"pubKey":"{key}","tags":[]}}"#
        )
    };
    let other_key = KEY.replace("AAEC", "BAEC");
    let json = format!(
        "[{},{},{},{}]",
        cluster(first, "United States", KEY),
        cluster(second, "Germany", &other_key),
        cluster("evil.example.com", "Nowhere", KEY),
        cluster("x.surfshark.com", "Nowhere", "short"),
    );
    let locations = parse_locations(json.as_bytes()).unwrap();
    let hosts: Vec<_> = locations.iter().map(|l| l.host.as_str()).collect();
    assert_eq!(hosts, [second, first]);
    control.inner.lock().await.locations = Some((Instant::now(), locations));

    let change = VpnChange {
        favorites: Some(vec![second.to_string()]),
        location: Some(second.to_string()),
        ..Default::default()
    };
    let info = control.change_vpn(change).await.unwrap();
    assert_eq!(info.vpn.favorites.len(), 1);
    assert_eq!(info.vpn.server.unwrap().name, "City");
    // after a restart, favorites work without the list
    let (again, _) = self::control(folder.path());
    let vpn = again.inner.lock().await.vpn.clone().unwrap();
    assert_eq!(vpn.server.public_key, other_key);
    let locate = |host: &str| VpnChange {
        location: Some(host.to_string()),
        ..Default::default()
    };
    again.change_vpn(locate(first)).await.unwrap();
    again.change_vpn(locate(second)).await.unwrap();
    assert!(again.change_vpn(locate("xx.surfshark.com")).await.is_err());
}

#[tokio::test]
async fn test_several_files() {
    let folder = tempfile::tempdir().unwrap();
    let (control, _) = control(folder.path());
    let surfshark = "us-nyc.prod.surfshark.com";
    for (host, name) in [
        ("192.0.2.1", "US-NY#1"),
        (surfshark, ""),
        ("192.0.2.2", "CH#2"),
    ] {
        let file = config(host).replace(
            "10.14.0.2",
            if name.is_empty() {
                "10.14.0.2"
            } else {
                "10.2.0.2"
            },
        );
        control.add_vpn_config(&file, Some(name)).await.unwrap();
    }
    let info = control.info().await.vpn;
    let names: Vec<_> = info.files.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(names, ["US-NY#1", surfshark, "CH#2"]);
    assert_eq!(info.server.unwrap().name, "CH#2");
    assert!(info.can_pick_location);

    // each server gets the identity that it knows
    let vpn = control.inner.lock().await.vpn.clone().unwrap();
    let address = |host: &str| {
        let server = Server {
            host: host.to_string(),
            ..vpn.server.clone()
        };
        vpn.profile_for(&server)
            .map(|p| p.identity.address.octets()[1])
    };
    assert_eq!(address("192.0.2.1"), Some(2));
    assert_eq!(address("de-ber.prod.surfshark.com"), Some(14));
    assert_eq!(address("192.0.2.9"), None);

    let change = VpnChange {
        favorites: Some(vec![surfshark.to_string()]),
        location: Some(surfshark.to_string()),
        ..Default::default()
    };
    control.change_vpn(change).await.unwrap();
    let info = control.remove_vpn_config(surfshark).await.unwrap().vpn;
    assert_eq!(info.server.unwrap().name, "US-NY#1");
    assert!(info.favorites.is_empty() && !info.can_pick_location);
    control.remove_vpn_config("192.0.2.1").await.unwrap();
    let info = control.remove_vpn_config("192.0.2.2").await.unwrap().vpn;
    assert_eq!(info.server, None);
}

#[tokio::test]
async fn test_double_vpn() {
    let _dns = DNS.lock().await;
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    for host in ["a.invalid", "b.invalid"] {
        control.add_vpn_config(&config(host), None).await.unwrap();
    }
    let double = |is_double| VpnChange {
        is_double: Some(is_double),
        is_on: Some(true),
        ..Default::default()
    };
    let first = |host: &str| VpnChange {
        first_stop: Some(host.to_string()),
        ..Default::default()
    };
    // it needs two different ones
    assert!(control.change_vpn(double(true)).await.is_err());
    assert!(control.change_vpn(first("b.invalid")).await.is_err());
    assert!(!control.info().await.vpn.is_double);
    control.change_vpn(first("a.invalid")).await.unwrap();
    fake.take_log();
    control.change_vpn(double(true)).await.unwrap();
    assert!(fake.take_log().join("\n").contains("tunnel open"));

    let hosts = |vpn: VpnInfo| [vpn.first_stop.unwrap().host, vpn.server.unwrap().host];
    assert_eq!(hosts(control.info().await.vpn), ["a.invalid", "b.invalid"]);
    // choosing one for the other's place swaps them
    let change = VpnChange {
        location: Some("a.invalid".to_string()),
        ..Default::default()
    };
    let info = control.change_vpn(change).await.unwrap();
    assert_eq!(hosts(info.vpn), ["b.invalid", "a.invalid"]);
    let info = control.change_vpn(first("a.invalid")).await.unwrap();
    assert_eq!(hosts(info.vpn), ["a.invalid", "b.invalid"]);

    // the same tunnel gets longer packets without the second server
    fake.take_log();
    control.change_vpn(double(false)).await.unwrap();
    let log = fake.take_log().join("\n");
    assert!(log.contains("link set dev rhvpn0 mtu 1360 up"), "{log}");
    assert!(!log.contains("tunnel open"));
    control.change_vpn(double(true)).await.unwrap();
    assert!(fake.take_log().join("\n").contains("mtu 1300 up"));

    let info = control.remove_vpn_config("a.invalid").await.unwrap();
    assert!(!info.vpn.is_double && info.vpn.first_stop.is_none());
    control.remove_vpn_config("b.invalid").await.unwrap();
}

#[test]
fn test_reads_settings_from_before_double_vpn() {
    let server = format!(r#"{{"host":"a.b","port":1,"public_key":"{KEY}","name":null}}"#);
    let json = format!(
        r#"{{"profiles":[],"server":{server},"favorites":[],"is_on":true,"kill_switch":true}}"#
    );
    let vpn: Vpn = serde_json::from_str(&json).unwrap();
    assert!(!vpn.is_double && vpn.first_stop.is_none());
}

const WIFI_XML: &str = "/usrdata/data/usr/wlan/wlan_conf_6174.xml";
const WIFI_CONFIG: &str = "/tmp/hostapd_wlan0.conf";

fn give_hotspot(fake: &Fake) {
    let xml = "<wlan><Basic_0><ssid>Old</ssid><psk>old-password</psk></Basic_0></wlan>";
    fake.write(WIFI_XML, xml).unwrap();
    let config = "interface=wlan0\nssid=Old\nwpa_passphrase=old-password\n";
    fake.write(WIFI_CONFIG, config).unwrap();
    fake.write("/tmp/hostapd_wlan0.pid", "5\n").unwrap();
    let command = "hostapd -B x -P /tmp/hostapd_wlan0.pid";
    fake.write("/proc/5/cmdline", command).unwrap();
}

#[tokio::test]
async fn test_hotspot_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    give_hotspot(&fake);
    let change = |name: &str, password: Option<&str>| HotspotChange {
        name: Some(name.to_string()),
        password: password.map(str::to_string),
        ..Default::default()
    };
    assert_eq!(control.info().await.hotspot.name, "Old");
    for (name, password) in [
        ("Old", None),
        ("", None),
        ("a\nb", None),
        ("New", Some("short")),
    ] {
        let result = control.change_hotspot(change(name, password)).await;
        assert!(result.is_err(), "{name:?}");
    }
    fake.take_log();
    let info = control.change_hotspot(change("New", None)).await.unwrap();
    assert_eq!(info.hotspot.name, "New");
    assert!(info.hotspot.undo_secs.is_some_and(|secs| secs > 290));
    assert!(
        !serde_json::to_string(&info)
            .unwrap()
            .contains("old-password")
    );
    // the web page gets its answer first
    assert!(!fake.take_log().join("\n").contains("hostapd -B"));
    control.tick().await;
    let log = fake.take_log().join("\n");
    assert!(log.find("kill 5").unwrap() < log.find("hostapd -B").unwrap());
    assert!(
        fake.file(WIFI_CONFIG)
            .contains("ssid=New\nwpa_passphrase=old-password")
    );

    // nobody kept the second change either
    let second = change("Newer", Some("new-password"));
    control.change_hotspot(second).await.unwrap();
    control.tick().await;
    assert!(
        fake.file(WIFI_CONFIG)
            .contains("ssid=Newer\nwpa_passphrase=new-password")
    );
    control.inner.lock().await.old_hotspot.as_mut().unwrap().1 -= UNDO_HOTSPOT_AFTER;
    control.tick().await;
    assert!(
        fake.file(WIFI_CONFIG)
            .contains("ssid=Old\nwpa_passphrase=old-password")
    );
    assert!(
        fake.file(WIFI_XML)
            .contains("<ssid>Old</ssid><psk>old-password</psk>")
    );
    assert!(!folder.path().join("old-hotspot.json").exists());

    // it can still be undone after a restart, unless it was kept
    control.change_hotspot(change("New", None)).await.unwrap();
    let (again, other) = self::control(folder.path());
    give_hotspot(&other);
    assert!(again.info().await.hotspot.undo_secs.is_some());
    control.keep_hotspot().await.unwrap();
    let (again, _) = self::control(folder.path());
    assert_eq!(again.info().await.hotspot.undo_secs, None);
    control.tick().await;
    // the device's own software brings the old one back
    let old = fake.file(WIFI_CONFIG).replace("ssid=New", "ssid=Old");
    fake.write(WIFI_CONFIG, &old).unwrap();
    control.inner.lock().await.checked_at = None;
    control.tick().await;
    assert!(fake.file(WIFI_CONFIG).contains("ssid=New"));
}

#[tokio::test]
async fn test_hidden_hotspot() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    give_hotspot(&fake);
    let hide = |is_hidden| HotspotChange {
        is_hidden: Some(is_hidden),
        ..Default::default()
    };
    let is_hidden = || fake.file(WIFI_CONFIG).contains("ignore_broadcast_ssid=1");
    assert!(control.change_hotspot(hide(false)).await.is_err());
    let info = control.change_hotspot(hide(true)).await.unwrap().hotspot;
    assert!(info.is_hidden && info.undo_secs.is_some());
    assert_eq!(info.state, HotspotState::Starting);
    control.tick().await;
    assert!(is_hidden());
    assert!(fake.file(WIFI_CONFIG).contains("ssid=Old\n"));

    // nobody kept it
    control.inner.lock().await.old_hotspot.as_mut().unwrap().1 -= UNDO_HOTSPOT_AFTER;
    control.tick().await;
    assert!(!is_hidden());

    // after a restart, the device's own software starts a visible one
    control.change_hotspot(hide(true)).await.unwrap();
    control.keep_hotspot().await.unwrap();
    let (again, fake) = self::control(folder.path());
    give_hotspot(&fake);
    again.tick().await;
    assert!(fake.file(WIFI_CONFIG).contains("ignore_broadcast_ssid=1"));
    assert!(again.info().await.hotspot.is_hidden);
}

#[tokio::test]
async fn test_hotspot_turns_off() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    give_hotspot(&fake);
    let turn = |is_on| HotspotChange {
        is_on: Some(is_on),
        ..Default::default()
    };
    let touches_wifi = || {
        let log = fake.take_log();
        log.iter()
            .any(|l| l.starts_with("kill") || l.starts_with("hostapd"))
    };
    control.tick().await;
    assert_eq!(control.info().await.hotspot.state, HotspotState::On);
    fake.take_log();
    let info = control.change_hotspot(turn(false)).await.unwrap().hotspot;
    assert!(!info.is_on && info.state == HotspotState::Off);
    assert!(!control.screen().is_hotspot_on);
    // the web page gets its answer first
    assert!(!touches_wifi());
    control.tick().await;
    assert!(fake.take_log().contains(&"kill 5".to_string()));
    control.tick().await;
    assert!(!touches_wifi());

    // guests don't need it
    let guests = GuestChange {
        is_on: Some(true),
        ..Default::default()
    };
    control.change_guests(guests).await.unwrap();
    control.tick().await;
    assert_eq!(control.inner.lock().await.guests.channel, Some(6));
    assert!(!fake.take_log().join("\n").contains("hostapd_wlan0"));

    // a change meanwhile waits until it's on, and needs nobody to keep it
    let change = HotspotChange {
        name: Some("New".to_string()),
        ..Default::default()
    };
    let info = control.change_hotspot(change).await.unwrap().hotspot;
    assert!(info.name == "New" && info.undo_secs.is_none());
    control.tick().await;
    assert!(!fake.take_log().join("\n").contains("hostapd_wlan0"));

    // it stays off after a restart, until the buttons turn it on
    let (again, fake) = self::control(folder.path());
    give_hotspot(&fake);
    again.tick().await;
    assert!(fake.take_log().contains(&"kill 5".to_string()));
    again.handle(Request::ToggleHotspot).await;
    assert_eq!(again.info().await.hotspot.state, HotspotState::Starting);
    again.tick().await;
    assert!(fake.take_log().join("\n").contains("hostapd -B"));
    again.inner.lock().await.devices = None;
    assert_eq!(again.info().await.hotspot.state, HotspotState::On);

    // the device's own software stops it when nobody uses it
    fake.run("kill", "5", "").unwrap();
    again.inner.lock().await.devices = None;
    assert_eq!(again.info().await.hotspot.state, HotspotState::Stopped);
    again.change_hotspot(turn(true)).await.unwrap();
    again.tick().await;
    assert!(fake.take_log().join("\n").contains("hostapd -B"));
}

#[tokio::test]
async fn test_hotspot_follows_the_channel() {
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    give_hotspot(&fake);
    let config = fake.file(WIFI_CONFIG) + "channel=4\nht_capab=[HT40+]\n";
    fake.write(WIFI_CONFIG, &config).unwrap();
    let join = |freq: u32| {
        fake.0.lock().unwrap().link = format!("Connected to x (on wlan1)\n\tfreq: {freq}\n");
    };
    let moves = || {
        let log = fake.take_log();
        log.iter().filter(|l| l.starts_with("hostapd -B")).count()
    };
    let wait = async || {
        let mut inner = control.inner.lock().await;
        inner.channel_checked_at = None;
        inner.moved_hotspot_at = None;
    };
    // no network, or one on 5 GHz
    control.tick().await;
    wait().await;
    join(5180);
    control.tick().await;
    assert_eq!(moves(), 0);

    wait().await;
    join(2462);
    control.tick().await;
    assert_eq!(moves(), 1);
    let moved = fake.file(WIFI_CONFIG);
    assert!(moved.contains("channel=11\nht_capab=[HT40-]\n"));
    assert!(moved.contains("ssid=Old\nwpa_passphrase=old-password\n"));
    wait().await;
    control.tick().await;
    assert_eq!(moves(), 0);

    // not again so soon
    join(2437);
    control.inner.lock().await.moved_hotspot_at = Some(Instant::now());
    control.inner.lock().await.channel_checked_at = None;
    control.tick().await;
    assert_eq!(moves(), 0);

    // it goes back if the hotspot doesn't start
    fake.0.lock().unwrap().broken_channel = "6";
    wait().await;
    control.tick().await;
    assert_eq!(moves(), 2);
    assert_eq!(fake.file(WIFI_CONFIG), moved);
}

#[tokio::test]
async fn test_guests() {
    let _dns = DNS.lock().await;
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    give_hotspot(&fake);
    let info = control.info().await;
    assert!(!info.guest.is_on && info.guest.guests.is_empty());
    // the device itself doesn't count
    assert!(info.devices.is_empty());
    fake.take_log();

    let change = |json: &str| serde_json::from_str::<GuestChange>(json).unwrap();
    let on = change(r#"{"is_on":true,"name":"Visitors","code":"1234","limit_mins":60}"#);
    let info = control.change_guests(on).await.unwrap();
    assert_eq!(info.guest.state, guest::GuestState::On);
    let log = fake.take_log();
    let position = |text: &str| log.iter().position(|line| line.contains(text)).unwrap();
    // nobody can join before the firewall is ready
    assert!(position("-A RH_GUEST -j DROP") < position("interface add rhguest0"));
    assert!(position("addr add 192.168.77.1/24 dev rhguest0") < position("hostapd -B"));
    // nobody could join if it had another MAC address than the driver gave it
    assert!(!log.iter().any(|line| line.contains("rhguest0 address")));
    assert!(fake.file("/tmp/rhguest-hostapd.conf").contains("channel=8"));
    assert!(*control.inner.lock().await.guests_up.borrow());

    const MAC: &str = "aa:bb:cc:dd:ee:07";
    let mac = control.guest_mac(Ipv4Addr::new(192, 168, 77, 10)).await;
    assert_eq!(mac.as_deref(), Some(MAC));
    assert_eq!(
        control.guest_mac(Ipv4Addr::new(192, 168, 77, 11)).await,
        None
    );
    let allow = format!("--mac-source {MAC} -j ACCEPT");
    assert!(!log.join("\n").contains(&allow));
    assert!(matches!(
        control.welcome_guest(MAC).await,
        Standing::Online(Some(_))
    ));
    assert!(fake.take_log().join("\n").contains(&allow));
    let guest = control.info().await.guest.guests.remove(0);
    assert!(guest.is_welcomed && guest.left_secs.is_some_and(|secs| secs > 3500));
    let info = control.remove_guest(MAC).await.unwrap();
    assert!(!info.guest.guests[0].is_welcomed);
    let log = fake.take_log().join("\n");
    assert!(log.contains("*filter") && !log.contains(&allow));

    // it waits for the device to join a network, but not forever
    control.join_wifi_first().await;
    control.inner.lock().await.stop_guests().await;
    control.inner.lock().await.guests.checked_at = None;
    control.tick().await;
    assert_eq!(control.screen().guest.state, guest::GuestState::Starting);
    assert!(!control.wifi_changed(&WifiState::Recovering).await);
    assert!(control.wifi_changed(&WifiState::Connected).await);
    control.tick().await;
    assert_eq!(control.screen().guest.state, guest::GuestState::Starting);
    assert!(control.wifi_changed(&WifiState::Failed).await);
    control.tick().await;
    assert_eq!(control.screen().guest.state, guest::GuestState::On);
    fake.take_log();

    // somebody ends all Wi-Fi programs
    fake.0.lock().unwrap().files.remove("/proc/7/cmdline");
    control.inner.lock().await.guests.checked_at = None;
    control.tick().await;
    assert!(fake.take_log().join("\n").contains("hostapd -B -P"));
    assert_eq!(control.screen().guest.guests, 1);

    let info = control
        .change_guests(change(r#"{"is_on":false}"#))
        .await
        .unwrap();
    assert_eq!(info.guest.state, guest::GuestState::Off);
    assert!(fake.take_log().join("\n").contains("dev rhguest0 del"));
    assert!(!*control.inner.lock().await.guests_up.borrow());
    assert!(!fake.has("iptables -t filter FORWARD -j RH_GUEST"));
    let (again, _) = self::control(folder.path());
    assert_eq!(again.info().await.guest.name, "Visitors");
}

#[tokio::test]
async fn test_guest_wifi_that_fails() {
    let _dns = DNS.lock().await;
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    give_hotspot(&fake);
    fake.0.lock().unwrap().fails = Some("rhguest-hostapd.conf");
    let on = GuestChange {
        is_on: Some(true),
        ..Default::default()
    };
    let info = control.change_guests(on).await.unwrap();
    assert_eq!(info.guest.state, guest::GuestState::Failed);
    assert!(info.guest.error.is_some());
    // it cleans up, and the rest goes on
    let log = fake.take_log().join("\n");
    assert!(log.contains("dev rhguest0 del"));
    assert_eq!(control.inner.lock().await.problem, None);
    // it doesn't try all the time
    control.tick().await;
    assert!(!fake.take_log().join("\n").contains("interface add"));
}

#[tokio::test]
async fn test_encrypted_dns() {
    crate::crypto_provider::install_default();
    let _dns = DNS.lock().await;
    let folder = tempfile::tempdir().unwrap();
    let (control, fake) = control(folder.path());
    let info = control.info().await;
    assert!(!info.dns.is_encrypted && info.dns.state == DnsState::Plain);
    fake.take_log();

    let change = |json: &str| serde_json::from_str::<DnsChange>(json).unwrap();
    let info = control
        .change_dns(change(r#"{"is_encrypted":true}"#))
        .await
        .unwrap();
    assert_eq!(info.dns.provider, dot::Provider::Quad9);
    assert_ne!(info.dns.state, DnsState::Plain);
    let log = fake.take_log().join("\n");
    assert!(log.contains("-A RH_DNS -i bridge0 -p udp -m udp --dport 53 -j REDIRECT"));
    let uses_tls = async || {
        let policy = control.inner.lock().await.policy.lock().unwrap().clone();
        matches!(policy.upstream, Some(Upstream::Encrypted(_)))
    };
    assert!(uses_tls().await);
    // nobody listens, and it doesn't quietly go on without TLS
    for _ in 0..100 {
        if control.info().await.dns.state == DnsState::Failed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    control.tick().await;
    assert_eq!(control.info().await.dns.state, DnsState::Failed);
    assert!(uses_tls().await);

    let info = control
        .change_dns(change(r#"{"provider":"cloudflare"}"#))
        .await
        .unwrap();
    assert!(info.dns.is_encrypted && info.dns.provider == dot::Provider::Cloudflare);
    let (again, _) = self::control(folder.path());
    assert!(again.info().await.dns.is_encrypted);

    let info = control
        .change_dns(change(r#"{"is_encrypted":false}"#))
        .await
        .unwrap();
    assert_eq!(info.dns.state, DnsState::Plain);
    assert!(!fake.has("iptables -t nat PREROUTING -j RH_DNS"));
}
