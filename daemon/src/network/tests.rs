use std::collections::HashSet;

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
            "rule show" => {
                let is_there = state.present.contains("rule");
                let rule = "1000:\tfrom all iif bridge0 lookup 777 \n";
                return Ok(if is_there { rule } else { "" }.to_string());
            }
            _ if args.starts_with("rule add") => {
                state.present.insert("rule".to_string());
            }
            _ if args.starts_with("rule del") => {
                let was_there = state.present.remove("rule");
                return was_there.then(String::new).ok_or("not there".to_string());
            }
            _ => {}
        }
        if program == "rmmod" {
            state.fast_path = false;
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
            _ => String::new(),
        }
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
        log.iter()
            .all(|line| line.contains(" -F ") || line.contains(" -X ") || line.contains("flush")),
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
    let v6 = &log[position("ip6tables-restore")];
    assert!(v6.contains("-A RH_PRE -j DROP\n"));
    // no DNS around the tunnel
    let policy = control.inner.lock().await.policy.clone();
    assert_eq!(policy.lock().unwrap().upstream, None);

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
