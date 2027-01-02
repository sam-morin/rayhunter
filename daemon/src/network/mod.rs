//! The VPN and the firewall for devices on the hotspot, and a Wi-Fi for guests
//!
//! Nothing on the device changes until one of them is used.

pub mod api;
mod datagram;
pub mod devices;
pub mod dns;
pub mod dot;
pub mod firewall;
pub mod guest;
pub mod hotspot;
pub mod system;
pub mod tunnel;
pub mod wireguard;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as SyncMutex};
use std::time::{Duration, Instant};

use log::{error, info, warn};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::{Mutex, RwLock, mpsc, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use wifi_station::{WifiState, WifiStatus};

use dns::{Policy, Servers, SharedPolicy, Upstream};
use dot::{DnsChange, DnsInfo, DnsState};
use firewall::{DNS_PORT, Firewall, Plan, TUNNEL};
use guest::{GuestChange, GuestInfo, GuestWifiInfo, Guests, Standing};
use hotspot::{Credentials, HotspotChange, HotspotInfo, HotspotState};
use system::System;
use tunnel::{Hop, Route, Tunnel, TunnelStatus};
use wireguard::{Identity, Server};

/// A firewall change is undone after this, unless the user keeps it
const UNDO_AFTER: Duration = Duration::from_secs(60);
/// Where guests are if neither the hotspot nor a joined network tells
const GUEST_CHANNEL: u8 = 6;
/// The same for the hotspot's name, as every device has to join again
const UNDO_HOTSPOT_AFTER: Duration = Duration::from_secs(5 * 60);
/// Until the guest Wi-Fi tries again to start
const RETRY_GUEST_AFTER: Duration = Duration::from_secs(30);
/// How long guests wait for the device to join a Wi-Fi network first. If it
/// joins after them, no data gets through for a while.
const JOIN_WITHIN: Duration = Duration::from_secs(60);
const SETTLE_FOR: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_secs(1);
/// The device's own software may replace rules, such as when it connects
const CHECK_EVERY: Duration = Duration::from_secs(5);
const CHECK_CHANNEL_EVERY: Duration = Duration::from_secs(30);
/// Devices on the hotspot have to join again each time
const MOVE_HOTSPOT_AFTER: Duration = Duration::from_secs(10 * 60);
const DEVICES_FOR: Duration = Duration::from_secs(3);
const LOCATIONS_FOR: Duration = Duration::from_secs(60 * 60);
const LOCATIONS_URL: &str = "https://api.surfshark.com/v4/server/clusters/generic";
/// All of Surfshark's servers accept the key from a config file for one
const SURFSHARK: &str = ".surfshark.com";
const MAX_FAVORITES: usize = 12;
const MAX_PROFILES: usize = 20;
/// Routing table, and the priority of the rule that leads to it
const TABLE: &str = "777";
const PRIORITY: &str = "1000";
const FALLBACK_DNS: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);

/// A config file
#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    identity: Identity,
    server: Server,
}

impl Profile {
    /// Whether the file also works with the provider's other servers
    fn works_everywhere(&self) -> bool {
        self.server.host.ends_with(SURFSHARK) && self.identity.preshared_key.is_none()
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Vpn {
    /// Never empty
    profiles: Vec<Profile>,
    server: Server,
    favorites: Vec<Server>,
    is_on: bool,
    kill_switch: bool,
    /// Whether to go through two servers, if the first one is chosen
    #[serde(default)]
    is_double: bool,
    /// Never the same as `server`
    #[serde(default)]
    first_stop: Option<Server>,
}

impl Vpn {
    /// The file that works with all of the provider's servers
    fn everywhere(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.works_everywhere())
    }

    fn can_pick_location(&self) -> bool {
        self.everywhere().is_some()
    }

    /// Who to be for a server
    fn profile_for(&self, server: &Server) -> Option<&Profile> {
        let mut profiles = self.profiles.iter();
        let own = profiles.find(|p| p.server.host == server.host);
        own.or_else(|| {
            self.everywhere()
                .filter(|_| server.host.ends_with(SURFSHARK))
        })
    }

    fn hop(&self, server: &Server) -> Option<Hop> {
        let profile = self.profile_for(server)?;
        Some(Hop {
            identity: profile.identity.clone(),
            server: server.clone(),
        })
    }

    fn route(&self) -> Result<Route, String> {
        let hop = |server| self.hop(server).ok_or("the config file is gone");
        // without the first stop it must not quietly go on with one
        let first = match &self.first_stop {
            _ if !self.is_double => None,
            Some(server) => Some(hop(server)?),
            None => return Err("choose the first stop of the double VPN".to_string()),
        };
        let exit = hop(&self.server)?;
        Ok(Route { first, exit })
    }

    /// Switches the exit. If it was the first stop, they trade places.
    fn set_server(&mut self, server: Server) {
        let old = std::mem::replace(&mut self.server, server);
        if self.is_first_stop(&self.server.host) {
            self.first_stop = Some(old);
        }
    }

    fn set_first_stop(&mut self, server: Server) {
        if server.host == self.server.host {
            match self.first_stop.take() {
                Some(old) => self.server = old,
                // nothing to trade with
                None => return,
            }
        }
        self.first_stop = Some(server);
    }

    fn is_first_stop(&self, host: &str) -> bool {
        self.first_stop.as_ref().is_some_and(|s| s.host == host)
    }

    /// Forgets what doesn't work anymore. Returns false if nothing is left.
    fn tidy_up(&mut self) -> bool {
        let Some(first) = self.profiles.first().map(|p| p.server.clone()) else {
            return false;
        };
        let favorites = std::mem::take(&mut self.favorites);
        self.favorites = favorites
            .into_iter()
            .filter(|server| self.profile_for(server).is_some())
            .collect();
        if self.profile_for(&self.server).is_none() {
            self.server = first;
        }
        let first_stop = self.first_stop.take();
        self.first_stop = first_stop
            .filter(|server| server.host != self.server.host && self.profile_for(server).is_some());
        self.is_double &= self.first_stop.is_some();
        true
    }
}

/// A place to go out to the internet
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Location {
    /// The name of the server
    pub host: String,
    pub name: String,
    pub country: String,
    /// How busy it is, in percent
    pub load: u8,
    #[serde(skip)]
    pub public_key: String,
}

/// What the provider tells about a location
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cluster {
    connection_name: String,
    country: String,
    location: String,
    #[serde(default)]
    load: f32,
    pub_key: Option<String>,
}

fn parse_locations(json: &[u8]) -> Result<Vec<Location>, serde_json::Error> {
    let clusters: Vec<Cluster> = serde_json::from_slice(json)?;
    let mut locations: Vec<_> = clusters
        .into_iter()
        .filter_map(|cluster| {
            let public_key = cluster.pub_key?;
            let is_valid = wireguard::decode_key(&public_key).is_some()
                && wireguard::is_host(&cluster.connection_name)
                && cluster.connection_name.ends_with(SURFSHARK);
            is_valid.then(|| Location {
                host: cluster.connection_name,
                name: cluster.location.chars().take(40).collect(),
                country: cluster.country.chars().take(40).collect(),
                load: cluster.load.clamp(0.0, 100.0) as u8,
                public_key,
            })
        })
        .collect();
    locations.sort_by(|a, b| (&a.country, &a.name).cmp(&(&b.country, &b.name)));
    Ok(locations)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum VpnState {
    #[default]
    Off,
    Connecting,
    Connected,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Favorite {
    pub host: String,
    pub name: String,
}

impl From<&Server> for Favorite {
    fn from(server: &Server) -> Self {
        Favorite {
            host: server.host.clone(),
            name: server.name.clone().unwrap_or_else(|| server.host.clone()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct VpnInfo {
    pub is_on: bool,
    /// Whether the internet stops while the VPN is down
    pub kill_switch: bool,
    /// Whether it goes through two servers
    pub is_double: bool,
    /// The first one of these, even while it's off
    pub first_stop: Option<Favorite>,
    pub state: VpnState,
    pub error: Option<String>,
    /// None until there's a config file
    pub server: Option<Favorite>,
    /// All config files
    pub files: Vec<Favorite>,
    /// Whether one of them works with the provider's other locations
    pub can_pick_location: bool,
    /// Those that the device's screen offers
    pub favorites: Vec<Favorite>,
    pub connected_secs: Option<u64>,
    pub down_bytes: u64,
    pub up_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct NetworkInfo {
    pub vpn: VpnInfo,
    pub dns: DnsInfo,
    pub hotspot: HotspotInfo,
    pub guest: GuestWifiInfo,
    pub devices: Vec<devices::Device>,
    pub firewall: Firewall,
    /// How long until the last change undoes itself, unless it's kept
    pub undo_secs: Option<u64>,
}

/// What to change about the VPN
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct VpnChange {
    pub is_on: Option<bool>,
    pub kill_switch: Option<bool>,
    pub is_double: Option<bool>,
    /// The server to go through first, for a double VPN
    pub first_stop: Option<String>,
    /// The server to switch to
    pub location: Option<String>,
    /// All servers that the device's screen is to offer
    pub favorites: Option<Vec<String>>,
}

struct Applied {
    plan: Plan,
    tunnels: u32,
    /// Ends our DNS server
    dns: Option<CancellationToken>,
}

struct Inner {
    system: System,
    vpn: Option<Vpn>,
    firewall: Firewall,
    /// What to go back to, and when
    pending: Option<(Firewall, Instant)>,
    tunnel: Option<Tunnel>,
    /// How many there were, as each one needs its route
    tunnels: u32,
    /// Whether the last attempt to apply everything failed, and why
    problem: Option<String>,
    applied: Option<Applied>,
    /// Whether leftovers from before were looked at
    is_clean: bool,
    checked_at: Option<Instant>,
    policy: SharedPolicy,
    dns: dot::Settings,
    /// Exists while encrypted DNS is on
    encrypted_dns: Option<Arc<dot::Client>>,
    devices: Option<(Instant, Vec<devices::Device>)>,
    locations: Option<(Instant, Vec<Location>)>,
    /// Whether we turned on forwarding, or the fast path off
    set_forwarding: bool,
    removed_fast_path: bool,
    guests: Guests,
    /// The guest Wi-Fi doesn't start before this
    guests_wait_until: Option<Instant>,
    /// Tells the welcome page whether guests can see it
    guests_up: watch::Sender<bool>,
    hotspot: hotspot::Settings,
    hotspot_name: String,
    is_hotspot_hidden: bool,
    is_hotspot_running: bool,
    /// The old settings, and when they were replaced
    old_hotspot: Option<(hotspot::Old, Instant)>,
    /// Whether its Wi-Fi must start again with other settings
    restart_hotspot: bool,
    /// Whether we changed it, which the device's own software doesn't know
    watch_hotspot: bool,
    channel_checked_at: Option<Instant>,
    /// When the hotspot last went to another channel, or tried to
    moved_hotspot_at: Option<Instant>,
}

/// From the buttons of the device
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Toggle,
    ToggleDouble,
    Location(String),
    ToggleGuests,
    NewGuestCode,
    ToggleHotspot,
}

/// For the device's screen
#[derive(Clone, Default)]
pub struct Screen {
    pub vpn: VpnInfo,
    pub guest: GuestInfo,
    pub is_hotspot_on: bool,
}

pub struct NetworkControl {
    inner: Mutex<Inner>,
    /// The latest state, for the device's screen
    screen: SyncMutex<Screen>,
    requests: mpsc::UnboundedSender<Request>,
    vpn_path: PathBuf,
    firewall_path: PathBuf,
    guest_path: PathBuf,
    dns_path: PathBuf,
    hotspot_path: PathBuf,
    /// Exists while a change of the hotspot can be undone
    old_hotspot_path: PathBuf,
}

fn load<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let json = std::fs::read(path).ok()?;
    match serde_json::from_slice(&json) {
        Ok(value) => Some(value),
        // the error could quote a key
        Err(_) => {
            error!("{path:?} is broken, going on without it");
            None
        }
    }
}

/// Only root can read it, and it's never half written.
fn save(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let json = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    save_bytes(path, &json).map_err(|e| format!("couldn't save it: {e}"))
}

fn save_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let temporary = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::File::options();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(temporary, path)
}

impl Inner {
    /// Whether the hotspot only gets out through the tunnel
    fn uses_vpn(&self, status: &TunnelStatus) -> bool {
        self.vpn
            .as_ref()
            .is_some_and(|vpn| vpn.is_on && (vpn.kill_switch || status.connected_since.is_some()))
    }

    fn status(&self) -> TunnelStatus {
        self.tunnel.as_ref().map(Tunnel::status).unwrap_or_default()
    }

    /// Brings the device in line with what the user wants.
    async fn apply(&mut self) {
        let result = self.try_apply().await;
        if let Err(e) = &result
            && self.problem.as_ref() != Some(e)
        {
            error!("couldn't set up the network: {e}");
        }
        self.problem = result.err();
        self.apply_guests().await;
    }

    async fn try_apply(&mut self) -> Result<(), String> {
        let is_on = self.vpn.as_ref().is_some_and(|vpn| vpn.is_on);
        if !is_on {
            self.tunnel = None;
        }
        let has_guests = self.guests.settings.is_on;
        let is_encrypted = self.encrypted_dns.is_some();
        if !is_on && self.firewall.is_empty() && !has_guests && !is_encrypted {
            return self.clean_up().await;
        }
        let has_kill_switch = self.vpn.as_ref().is_some_and(|vpn| vpn.kill_switch);
        let is_closed = self.applied.as_ref().is_some_and(|a| a.plan.uses_vpn);
        // before the tunnel opens another way, and even if the rest fails
        if is_on && has_kill_switch && !is_closed {
            self.system.close_way_out().await?;
        }
        let hotspot_ip = match &self.applied {
            Some(applied) if !self.is_check_due() => applied.plan.hotspot_ip,
            _ => self.system.hotspot_ip().await?,
        };
        if !self.removed_fast_path || self.is_check_due() {
            self.removed_fast_path |= self.system.stop_fast_path().await?;
        }
        if let Some(vpn) = self.vpn.as_ref().filter(|vpn| vpn.is_on) {
            let route = vpn.route()?;
            match &self.tunnel {
                Some(tunnel) if tunnel.is_target(&route) => {}
                Some(tunnel) if self.system.has_tunnel_address(&route).await => {
                    self.system.set_tunnel_mtu(&route).await?;
                    tunnel.set_target(route);
                }
                _ => {
                    self.tunnel = None;
                    let device = self.system.open_tunnel(&route).await?;
                    let tunnel = Tunnel::start(device, route)
                        .map_err(|e| format!("couldn't start the VPN: {e}"))?;
                    self.tunnel = Some(tunnel);
                    self.tunnels += 1;
                }
            }
        }
        let status = self.status();
        let uses_vpn = self.uses_vpn(&status);
        self.set_dns_policy(uses_vpn, &status);
        let plan = Plan {
            firewall: self.firewall.clone(),
            hotspot_ip,
            uses_vpn,
            answers_dns: uses_vpn || is_encrypted || !self.firewall.sites.is_empty(),
            knows_direction: self.system.knows_direction().await,
            guests: has_guests.then(|| self.guests.online()),
        };
        let is_through = uses_vpn && status.connected_since.is_some();
        if (is_through || (has_guests && !uses_vpn))
            && (self.is_check_due() || !self.set_forwarding)
        {
            self.set_forwarding |= self.system.start_forwarding().await;
        }
        let applied = self.applied.as_ref();
        let is_same = applied.is_some_and(|a| a.plan == plan && a.tunnels == self.tunnels);
        if is_same && (!self.is_check_due() || self.system.is_intact(uses_vpn).await) {
            if self.is_check_due() {
                self.checked_at = Some(Instant::now());
            }
            return Ok(());
        }

        let old = self.applied.take();
        let old_dns = old.and_then(|old| {
            let is_reusable = old.plan.hotspot_ip == hotspot_ip && plan.answers_dns;
            match old.dns {
                Some(stop) if !is_reusable => {
                    stop.cancel();
                    None
                }
                dns => dns,
            }
        });
        let dns = match old_dns {
            Some(stop) => Some(stop),
            None if plan.answers_dns => {
                let stop = CancellationToken::new();
                let address = SocketAddr::from((self.system.dns_address(hotspot_ip), DNS_PORT));
                // the port may still be in use for a moment
                let mut result = Ok(address);
                for _ in 0..10 {
                    result = dns::serve(address, self.policy.clone(), stop.clone()).await;
                    if result.is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                result.map_err(|e| format!("couldn't answer DNS: {e}"))?;
                Some(stop)
            }
            None => None,
        };
        let result = async {
            self.system.restore(&plan).await?;
            if uses_vpn {
                self.system.close_way_out().await?;
                self.system.open_way_through_tunnel().await?;
            } else {
                self.system.reopen_way_out().await;
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            if let Some(stop) = dns {
                stop.cancel();
            }
            return Err(e);
        }
        self.applied = Some(Applied {
            plan,
            tunnels: self.tunnels,
            dns,
        });
        self.is_clean = false;
        self.checked_at = Some(Instant::now());
        Ok(())
    }

    /// Starts or stops the guest Wi-Fi. Problems with it change nothing else.
    async fn apply_guests(&mut self) {
        let is_ready = self
            .applied
            .as_ref()
            .is_some_and(|a| a.plan.guests.is_some());
        let age = self.guests.checked_at.map(|at| at.elapsed());
        if !self.guests.settings.is_on || !is_ready {
            self.stop_guests().await;
            return;
        }
        if self.guests_wait_until.is_some_and(|at| Instant::now() < at) {
            return;
        }
        let wait = match self.guests.error {
            Some(_) => RETRY_GUEST_AFTER,
            None => CHECK_EVERY,
        };
        if age.is_some_and(|age| age < wait) {
            return;
        }
        let wanted = if self.hotspot.is_on {
            self.system.hotspot_channel().await
        } else {
            let joined = self.system.joined_channel().await;
            joined.or(self.guests.channel).or(Some(GUEST_CHANNEL))
        };
        if let Some(channel) = self.guests.channel {
            // it has to follow the hotspot
            let is_fine = wanted.is_none_or(|wanted| wanted == channel)
                && self.system.guest_channel().await == Some(channel);
            if is_fine {
                self.guests.checked_at = Some(Instant::now());
                return;
            }
            info!("starting the guest Wi-Fi again");
        }
        self.guests.is_clean = false;
        self.stop_guests().await;
        // while the hotspot starts, there's no channel
        if let Some(channel) = wanted {
            match self.start_guests(channel).await {
                Ok(()) => {
                    info!("the guest Wi-Fi is on, on channel {channel}");
                    self.guests.channel = Some(channel);
                    self.guests.error = None;
                    self.guests_up.send_replace(true);
                }
                Err(e) => {
                    if self.guests.error.as_ref() != Some(&e) {
                        warn!("couldn't start the guest Wi-Fi: {e}");
                    }
                    self.stop_guests().await;
                    self.guests.error = Some(e);
                }
            }
        }
        self.guests.checked_at = Some(Instant::now());
    }

    async fn start_guests(&mut self, channel: u8) -> Result<(), String> {
        self.guests.is_clean = false;
        let settings = self.guests.settings.clone();
        self.system.start_guest(&settings, channel).await?;
        let stop = CancellationToken::new();
        let address = self.system.guest_dns_address();
        dns::serve(address, self.policy.clone(), stop.clone())
            .await
            .map_err(|e| format!("couldn't answer guests' DNS: {e}"))?;
        self.guests.dns = Some(stop);
        Ok(())
    }

    async fn stop_guests(&mut self) {
        if self.guests.channel.take().is_some() {
            self.guests_up.send_replace(false);
        }
        if let Some(stop) = self.guests.dns.take() {
            stop.cancel();
        }
        self.guests.devices.clear();
        if !self.guests.is_clean {
            self.system.stop_guest().await;
            self.guests.is_clean = true;
        }
    }

    /// Changes the hotspot only now, as the answer to the web page would
    /// otherwise get lost.
    async fn apply_hotspot(&mut self) {
        if !self.hotspot.is_on {
            self.restart_hotspot = false;
            // the device's own software starts it, at least with the device
            if self.system.is_hotspot_running().await {
                info!("turning the hotspot off");
                self.system.stop_hotspot().await;
                self.guests.checked_at = None;
            }
            return;
        }
        let is_hidden = self.hotspot.is_hidden;
        if (self.watch_hotspot || is_hidden.is_some())
            && self.is_check_due()
            && self.system.is_hotspot_outdated(is_hidden).await
        {
            info!("the device went back to the old settings of the hotspot");
            self.restart_hotspot = true;
        }
        if !std::mem::take(&mut self.restart_hotspot) {
            return;
        }
        info!("starting the hotspot with its new settings");
        if !self.system.is_hotspot_running().await {
            // guests may be on another channel than it
            self.stop_guests().await;
        }
        if let Err(e) = self.system.restart_hotspot(is_hidden).await {
            error!("couldn't start the hotspot: {e}");
            self.restart_hotspot = true;
        }
        // its channel may have changed
        self.guests.checked_at = None;
    }

    /// Puts the hotspot on the channel of the network that the device joined.
    /// There's only one radio, which otherwise hops between the two all the
    /// time. That makes both slow.
    async fn follow_joined_channel(&mut self) {
        let is_recent = |at: Option<Instant>, time| at.is_some_and(|at| at.elapsed() < time);
        if is_recent(self.channel_checked_at, CHECK_CHANNEL_EVERY)
            || is_recent(self.moved_hotspot_at, MOVE_HOTSPOT_AFTER)
        {
            return;
        }
        self.channel_checked_at = Some(Instant::now());
        let Some(wanted) = self.system.joined_channel().await else {
            return;
        };
        // while the hotspot starts, there's no channel
        let Some(now) = self.system.hotspot_channel().await else {
            return;
        };
        if now == wanted {
            return;
        }
        info!("moving the hotspot from channel {now} to {wanted}, like the Wi-Fi network");
        // they use the same radio
        self.stop_guests().await;
        if let Err(e) = self.system.move_hotspot(wanted).await {
            warn!("couldn't move the hotspot: {e}");
        }
        self.moved_hotspot_at = Some(Instant::now());
        self.guests.checked_at = None;
    }

    async fn read_hotspot(&mut self) {
        if let Some(now) = self.system.hotspot_credentials().await {
            self.hotspot_name = now.name;
        }
        self.is_hotspot_hidden = self.is_hidden().await;
        self.is_hotspot_running = self.system.is_hotspot_running().await;
    }

    async fn is_hidden(&self) -> bool {
        match self.hotspot.is_hidden {
            Some(is_hidden) => is_hidden,
            None => self.system.is_hotspot_hidden().await,
        }
    }

    fn hotspot_info(&self) -> HotspotInfo {
        let left = |at: &Instant| UNDO_HOTSPOT_AFTER.saturating_sub(at.elapsed());
        HotspotInfo {
            is_on: self.hotspot.is_on,
            state: match self.hotspot.is_on {
                false => HotspotState::Off,
                true if self.restart_hotspot => HotspotState::Starting,
                true if self.is_hotspot_running => HotspotState::On,
                true => HotspotState::Stopped,
            },
            name: self.hotspot_name.clone(),
            is_hidden: self.is_hotspot_hidden,
            undo_secs: self
                .old_hotspot
                .as_ref()
                .map(|(_, at)| left(at).as_secs() + 1),
        }
    }

    async fn read_guests(&mut self) {
        let (leases, neighbors, stations) = self.system.read_guests().await;
        let devices = devices::list(&leases, &neighbors, &stations, std::iter::empty());
        self.guests.devices = self.system.without_itself(devices).await;
    }

    fn is_check_due(&self) -> bool {
        self.checked_at.is_none_or(|at| at.elapsed() >= CHECK_EVERY)
    }

    fn set_dns_policy(&self, uses_vpn: bool, status: &TunnelStatus) {
        let upstream = if !uses_vpn {
            Some(match &self.encrypted_dns {
                Some(client) => {
                    client.probe();
                    Upstream::Encrypted(client.clone())
                }
                // the device's own
                None => Upstream::Plain(Servers {
                    addresses: vec![SocketAddrV4::new(Ipv4Addr::LOCALHOST, 53)],
                    interface: None,
                }),
            })
        } else if status.connected_since.is_some() {
            let vpn = self.vpn.as_ref();
            let profile = vpn.and_then(|vpn| vpn.profile_for(&vpn.server));
            let mut servers = profile.map_or(vec![], |p| p.identity.dns.clone());
            if servers.is_empty() {
                servers.push(FALLBACK_DNS);
            }
            Some(Upstream::Plain(Servers {
                addresses: servers
                    .into_iter()
                    .map(|ip| SocketAddrV4::new(ip, 53))
                    .collect(),
                interface: Some(TUNNEL),
            }))
        } else {
            None
        };
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = Policy {
            sites: self.firewall.sites.clone(),
            upstream,
        };
    }

    async fn clean_up(&mut self) -> Result<(), String> {
        self.tunnel = None;
        if let Some(stop) = self.applied.take().and_then(|applied| applied.dns) {
            stop.cancel();
        }
        if self.is_clean {
            return Ok(());
        }
        self.system.remove_all().await;
        self.system.reopen_way_out().await;
        if std::mem::take(&mut self.set_forwarding) {
            self.system.stop_forwarding().await;
        }
        if std::mem::take(&mut self.removed_fast_path) {
            self.system.restore_fast_path().await;
        }
        self.is_clean = true;
        Ok(())
    }

    /// Starts or stops encrypted DNS, as the settings say.
    fn start_dns(&mut self) {
        let is_on = self.dns.is_encrypted;
        self.encrypted_dns = is_on.then(|| Arc::new(self.system.dns_client(self.dns.provider)));
        if !self.system.is_fake() {
            dot::use_for_own_lookups(self.encrypted_dns.clone());
        }
    }

    fn dns_info(&self) -> DnsInfo {
        let (state, error) = match &self.encrypted_dns {
            _ if self.uses_vpn(&self.status()) => (DnsState::Vpn, None),
            Some(client) => client.state(),
            None => (DnsState::Plain, None),
        };
        DnsInfo {
            is_encrypted: self.dns.is_encrypted,
            provider: self.dns.provider,
            state,
            error,
        }
    }

    fn vpn_info(&self) -> VpnInfo {
        let Some(vpn) = &self.vpn else {
            return VpnInfo::default();
        };
        let status = self.status();
        let error = self.problem.clone().or(status.error);
        VpnInfo {
            is_on: vpn.is_on,
            kill_switch: vpn.kill_switch,
            is_double: vpn.is_double,
            first_stop: vpn.first_stop.as_ref().map(Favorite::from),
            state: match status.connected_since {
                _ if !vpn.is_on => VpnState::Off,
                _ if self.problem.is_some() => VpnState::Failed,
                Some(_) => VpnState::Connected,
                None if error.is_some() => VpnState::Failed,
                None => VpnState::Connecting,
            },
            error: error.filter(|_| vpn.is_on),
            server: Some((&vpn.server).into()),
            files: vpn.profiles.iter().map(|p| (&p.server).into()).collect(),
            can_pick_location: vpn.can_pick_location(),
            favorites: vpn.favorites.iter().map(Favorite::from).collect(),
            connected_secs: status.connected_since.map(|at| at.elapsed().as_secs()),
            down_bytes: status.down_bytes,
            up_bytes: status.up_bytes,
        }
    }

    /// Finds the server of a location, which must be known by now.
    fn find_server(&self, host: &str) -> Result<Server, String> {
        let vpn = self.vpn.as_ref().ok_or("add a config file first")?;
        let mut files = vpn.profiles.iter().map(|p| &p.server);
        if let Some(server) = files.find(|server| server.host == host) {
            return Ok(server.clone());
        }
        if let Some(profile) = vpn.everywhere() {
            let mut known = self.locations.iter().flat_map(|(_, all)| all);
            if let Some(location) = known.find(|location| location.host == host) {
                return Ok(Server {
                    host: location.host.clone(),
                    port: profile.server.port,
                    public_key: location.public_key.clone(),
                    name: Some(location.name.clone()),
                });
            }
        }
        let mut saved = vpn
            .favorites
            .iter()
            .chain([&vpn.server])
            .chain(&vpn.first_stop);
        saved
            .find(|server| server.host == host)
            .cloned()
            .ok_or("this location isn't known".to_string())
    }
}

impl NetworkControl {
    /// `folder` has the settings.
    pub fn new(folder: &Path) -> (Arc<Self>, mpsc::UnboundedReceiver<Request>) {
        Self::with_system(folder, System::default())
    }

    fn with_system(folder: &Path, system: System) -> (Arc<Self>, mpsc::UnboundedReceiver<Request>) {
        let (requests, receiver) = mpsc::unbounded_channel();
        let vpn_path = folder.join("vpn.json");
        let firewall_path = folder.join("firewall.json");
        let firewall = load::<Firewall>(&firewall_path).unwrap_or_default();
        let firewall = match firewall.check() {
            Ok(()) => firewall,
            Err(e) => {
                error!("ignoring the saved firewall, as {e}");
                Firewall::default()
            }
        };
        let guest_path = folder.join("guest.json");
        let guests = load::<guest::Settings>(&guest_path).unwrap_or_default();
        let dns_path = folder.join("dns.json");
        let dns = load::<dot::Settings>(&dns_path).unwrap_or_default();
        let old_hotspot_path = folder.join("old-hotspot.json");
        // whoever restarts the device still has to join
        let old_hotspot = load::<hotspot::Old>(&old_hotspot_path).map(|old| (old, Instant::now()));
        let hotspot_path = folder.join("hotspot.json");
        let hotspot = load::<hotspot::Settings>(&hotspot_path).unwrap_or_default();
        let mut inner = Inner {
            system,
            vpn: load(&vpn_path),
            firewall,
            pending: None,
            tunnel: None,
            tunnels: 0,
            problem: None,
            applied: None,
            is_clean: false,
            checked_at: None,
            policy: Default::default(),
            dns,
            encrypted_dns: None,
            devices: None,
            locations: None,
            set_forwarding: false,
            removed_fast_path: false,
            guests: Guests::new(guests),
            guests_wait_until: None,
            guests_up: watch::Sender::new(false),
            hotspot,
            hotspot_name: String::new(),
            is_hotspot_hidden: false,
            is_hotspot_running: false,
            old_hotspot,
            restart_hotspot: false,
            watch_hotspot: false,
            channel_checked_at: None,
            moved_hotspot_at: None,
        };
        inner.start_dns();
        let control = NetworkControl {
            inner: Mutex::new(inner),
            screen: Default::default(),
            requests,
            vpn_path,
            firewall_path,
            guest_path,
            dns_path,
            hotspot_path,
            old_hotspot_path,
        };
        (Arc::new(control), receiver)
    }

    /// Must be called before the first tick, if the device is to join a Wi-Fi
    /// network.
    pub async fn join_wifi_first(&self) {
        self.inner.lock().await.guests_wait_until = Some(Instant::now() + JOIN_WITHIN);
    }

    /// Returns whether guests don't have to wait any longer for that.
    async fn wifi_changed(&self, state: &WifiState) -> bool {
        let wait = match state {
            WifiState::Connected => SETTLE_FOR,
            WifiState::Failed => Duration::ZERO,
            // it also says that it's disabled before it starts
            _ => return false,
        };
        let mut inner = self.inner.lock().await;
        let until = Instant::now() + wait;
        inner.guests_wait_until = inner.guests_wait_until.map(|at| at.min(until));
        // before guests start
        inner.channel_checked_at = None;
        true
    }

    pub async fn tick(&self) {
        let mut inner = self.inner.lock().await;
        if let Some((old, _)) = inner.pending.take_if(|(_, at)| at.elapsed() >= UNDO_AFTER) {
            info!("undoing the last firewall change, as nobody kept it");
            inner.firewall = old;
        }
        let is_over = |(_, at): &(_, Instant)| at.elapsed() >= UNDO_HOTSPOT_AFTER;
        if inner.old_hotspot.as_ref().is_some_and(is_over) {
            info!("undoing the change of the hotspot, as nobody kept it");
            if let Err(e) = self.restore_hotspot(&mut inner).await {
                warn!("couldn't undo the change of the hotspot: {e}");
            }
        }
        inner.apply_hotspot().await;
        inner.follow_joined_channel().await;
        inner.apply().await;
        if inner.guests.channel.is_some() {
            inner.read_guests().await;
        }
        self.update_screen(&inner);
    }

    fn update_screen(&self, inner: &Inner) {
        *self.screen.lock().unwrap_or_else(|e| e.into_inner()) = Screen {
            vpn: inner.vpn_info(),
            guest: inner.guests.screen(),
            is_hotspot_on: inner.hotspot.is_on,
        };
    }

    pub fn screen(&self) -> Screen {
        self.screen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// For the buttons, which can't wait.
    pub fn request(&self, request: Request) {
        let _ = self.requests.send(request);
    }

    async fn handle(&self, request: Request) {
        let guest_change = match request {
            Request::ToggleGuests => GuestChange {
                is_on: Some(!self.screen().guest.is_on),
                ..Default::default()
            },
            Request::NewGuestCode => GuestChange {
                code: Some(Some(guest::random_code())),
                ..Default::default()
            },
            Request::ToggleHotspot => {
                let change = HotspotChange {
                    is_on: Some(!self.screen().is_hotspot_on),
                    ..Default::default()
                };
                if let Err(e) = self.change_hotspot(change).await {
                    warn!("couldn't change the hotspot: {e}");
                }
                return;
            }
            request => return self.handle_vpn(request).await,
        };
        if let Err(e) = self.change_guests(guest_change).await {
            warn!("couldn't change the guest Wi-Fi: {e}");
        }
    }

    async fn handle_vpn(&self, request: Request) {
        let change = match request {
            Request::Toggle => VpnChange {
                is_on: Some(!self.screen().vpn.is_on),
                ..Default::default()
            },
            Request::ToggleDouble => VpnChange {
                is_double: Some(!self.screen().vpn.is_double),
                ..Default::default()
            },
            Request::Location(host) => VpnChange {
                is_on: Some(true),
                location: Some(host),
                ..Default::default()
            },
            Request::ToggleGuests | Request::NewGuestCode | Request::ToggleHotspot => return,
        };
        if let Err(e) = self.change_vpn(change).await {
            warn!("couldn't change the VPN: {e}");
        }
    }

    pub async fn info(&self) -> NetworkInfo {
        let mut inner = self.inner.lock().await;
        self.describe(&mut inner).await
    }

    async fn describe(&self, inner: &mut Inner) -> NetworkInfo {
        let is_old = |(at, _): &(Instant, _)| at.elapsed() >= DEVICES_FOR;
        if inner.devices.as_ref().is_none_or(is_old) {
            let (leases, neighbors, stations) = inner.system.read_devices().await;
            let others = inner.firewall.access.keys();
            let devices = devices::list(&leases, &neighbors, &stations, others);
            let devices = inner.system.without_itself(devices).await;
            inner.devices = Some((Instant::now(), devices));
            inner.read_hotspot().await;
            if inner.guests.channel.is_some() {
                inner.read_guests().await;
            }
        }
        let left = |at: &Instant| UNDO_AFTER.saturating_sub(at.elapsed());
        NetworkInfo {
            vpn: inner.vpn_info(),
            dns: inner.dns_info(),
            hotspot: inner.hotspot_info(),
            guest: inner.guests.info(),
            devices: inner
                .devices
                .clone()
                .map(|(_, all)| all)
                .unwrap_or_default(),
            firewall: inner.firewall.clone(),
            undo_secs: inner.pending.as_ref().map(|(_, at)| left(at).as_secs() + 1),
        }
    }

    pub async fn change_dns(&self, change: DnsChange) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        let old = inner.dns.clone();
        let new = dot::Settings {
            is_encrypted: change.is_encrypted.unwrap_or(old.is_encrypted),
            provider: change.provider.unwrap_or(old.provider),
        };
        if new != old {
            save(&self.dns_path, &new)?;
            info!(
                "encrypted DNS: {}, through {:?}",
                new.is_encrypted, new.provider
            );
            inner.dns = new;
            inner.start_dns();
        }
        Ok(self.finish(&mut inner).await)
    }

    /// Adds a config file and switches to it. One for the same server is
    /// replaced.
    pub async fn add_vpn_config(
        &self,
        text: &str,
        name: Option<&str>,
    ) -> Result<NetworkInfo, String> {
        let (identity, mut server) = wireguard::parse(text)?;
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        if let Some(name) = name {
            server.name = Some(name.chars().take(40).collect());
        }
        let mut inner = self.inner.lock().await;
        let mut vpn = inner.vpn.clone().unwrap_or_else(|| Vpn {
            profiles: vec![],
            server: server.clone(),
            favorites: vec![],
            is_on: false,
            kill_switch: true,
            is_double: false,
            first_stop: None,
        });
        vpn.profiles.retain(|p| p.server.host != server.host);
        if vpn.profiles.len() >= MAX_PROFILES {
            return Err(format!("there's only room for {MAX_PROFILES} files"));
        }
        vpn.profiles.push(Profile {
            identity,
            server: server.clone(),
        });
        vpn.set_server(server.clone());
        // a new file for the same server may have another key
        if vpn.is_first_stop(&server.host) {
            vpn.first_stop = Some(server);
        }
        save(&self.vpn_path, &vpn)?;
        info!("added a VPN config file for {}", vpn.server.host);
        inner.vpn = Some(vpn);
        Ok(self.finish(&mut inner).await)
    }

    /// Removes the config file of a server, and with the last one the VPN.
    pub async fn remove_vpn_config(&self, host: &str) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        let mut vpn = inner.vpn.clone().ok_or("there's no config file")?;
        vpn.profiles.retain(|p| p.server.host != host);
        if vpn.tidy_up() {
            save(&self.vpn_path, &vpn)?;
            inner.vpn = Some(vpn);
        } else {
            std::fs::remove_file(&self.vpn_path).map_err(|e| format!("couldn't delete it: {e}"))?;
            inner.vpn = None;
        }
        Ok(self.finish(&mut inner).await)
    }

    pub async fn change_vpn(&self, change: VpnChange) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        let server = match &change.location {
            Some(host) => Some(inner.find_server(host)?),
            None => None,
        };
        let first_stop = match &change.first_stop {
            Some(host) => Some(inner.find_server(host)?),
            None => None,
        };
        let favorites = match &change.favorites {
            Some(hosts) if hosts.len() > MAX_FAVORITES => {
                return Err(format!("the screen only has room for {MAX_FAVORITES}"));
            }
            Some(hosts) => {
                let servers = hosts.iter().map(|host| inner.find_server(host));
                Some(servers.collect::<Result<Vec<_>, _>>()?)
            }
            None => None,
        };
        let mut vpn = inner.vpn.clone().ok_or("add a config file first")?;
        if let Some(server) = server {
            info!("switching the VPN to {}", server.host);
            vpn.set_server(server);
        }
        if let Some(server) = first_stop {
            info!("the VPN goes through {} first", server.host);
            if server.host == vpn.server.host && vpn.first_stop.is_none() {
                return Err("choose two different locations".to_string());
            }
            vpn.set_first_stop(server);
        }
        vpn.is_double = change.is_double.unwrap_or(vpn.is_double);
        if vpn.is_double && vpn.first_stop.is_none() {
            return Err("choose the first stop".to_string());
        }
        vpn.favorites = favorites.unwrap_or(vpn.favorites);
        vpn.is_on = change.is_on.unwrap_or(vpn.is_on);
        vpn.kill_switch = change.kill_switch.unwrap_or(vpn.kill_switch);
        save(&self.vpn_path, &vpn)?;
        inner.vpn = Some(vpn);
        Ok(self.finish(&mut inner).await)
    }

    pub async fn set_firewall(&self, mut firewall: Firewall) -> Result<NetworkInfo, String> {
        firewall.check()?;
        firewall.access = std::mem::take(&mut firewall.access)
            .into_iter()
            .map(|(mac, access)| (mac.to_ascii_lowercase(), access))
            .collect();
        let mut inner = self.inner.lock().await;
        let old = std::mem::replace(&mut inner.firewall, firewall);
        inner.apply().await;
        if let Some(problem) = inner.problem.clone() {
            inner.firewall = old;
            inner.apply().await;
            return Err(problem);
        }
        // several changes in a row are undone together
        let oldest = inner.pending.take().map_or(old, |(oldest, _)| oldest);
        inner.pending = Some((oldest, Instant::now()));
        Ok(self.finish(&mut inner).await)
    }

    /// Only from now on does the last change survive a restart.
    pub async fn keep_firewall(&self) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        if inner.pending.is_some() {
            save(&self.firewall_path, &inner.firewall)?;
            inner.pending = None;
        }
        Ok(self.describe(&mut inner).await)
    }

    pub async fn undo_firewall(&self) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        if let Some((old, _)) = inner.pending.take() {
            inner.firewall = old;
        }
        Ok(self.finish(&mut inner).await)
    }

    pub async fn change_hotspot(&self, change: HotspotChange) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        if change.name.is_some() || change.password.is_some() || change.is_hidden.is_some() {
            self.set_up_hotspot(&mut inner, &change).await?;
        }
        if let Some(is_on) = change.is_on {
            let new = hotspot::Settings {
                is_on,
                ..inner.hotspot.clone()
            };
            save(&self.hotspot_path, &new)?;
            inner.hotspot = new;
            inner.restart_hotspot |= is_on && !inner.system.is_hotspot_running().await;
        }
        inner.devices = None;
        self.update_screen(&inner);
        Ok(self.describe(&mut inner).await)
    }

    /// Changes its name, password, or whether the name is hidden.
    async fn set_up_hotspot(
        &self,
        inner: &mut Inner,
        change: &HotspotChange,
    ) -> Result<(), String> {
        if let Some(name) = &change.name {
            hotspot::check_name(name)?;
        }
        if let Some(password) = &change.password {
            hotspot::check_password(password)?;
        }
        let old = inner.system.hotspot_credentials().await;
        let old = old.ok_or("this device's Wi-Fi settings can't be read")?;
        let was_hidden = inner.is_hidden().await;
        let is_hidden = change.is_hidden.unwrap_or(was_hidden);
        let new = Credentials {
            name: change.name.clone().unwrap_or_else(|| old.name.clone()),
            password: (change.password.clone()).unwrap_or_else(|| old.password.clone()),
        };
        if new == old && is_hidden == was_hidden {
            return Err("that's the same as before".to_string());
        }
        if hotspot::check_password(&old.password).is_err() {
            return Err("this only works while the hotspot has a password".to_string());
        }
        // nobody could join and keep it while it's off
        if inner.hotspot.is_on || inner.old_hotspot.is_some() {
            let old = hotspot::Old {
                credentials: old,
                is_hidden: Some(was_hidden),
            };
            // several changes in a row are undone together
            let oldest = inner.old_hotspot.take().map_or(old, |(oldest, _)| oldest);
            // in case the device restarts before anybody keeps it
            save(&self.old_hotspot_path, &oldest)?;
            inner.old_hotspot = Some((oldest, Instant::now()));
        }
        if let Err(e) = self.save_hotspot(inner, &new, is_hidden).await {
            inner.old_hotspot = None;
            let _ = std::fs::remove_file(&self.old_hotspot_path);
            return Err(e);
        }
        info!("the hotspot gets new settings");
        Ok(())
    }

    async fn save_hotspot(
        &self,
        inner: &mut Inner,
        credentials: &Credentials,
        is_hidden: bool,
    ) -> Result<(), String> {
        let settings = hotspot::Settings {
            is_hidden: Some(is_hidden),
            ..inner.hotspot.clone()
        };
        inner.system.save_hotspot(credentials).await?;
        save(&self.hotspot_path, &settings)?;
        inner.hotspot = settings;
        inner.restart_hotspot = true;
        inner.watch_hotspot = true;
        Ok(())
    }

    pub async fn keep_hotspot(&self) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        if inner.old_hotspot.take().is_some() {
            std::fs::remove_file(&self.old_hotspot_path)
                .map_err(|e| format!("couldn't keep it: {e}"))?;
        }
        Ok(self.describe(&mut inner).await)
    }

    pub async fn undo_hotspot(&self) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        self.restore_hotspot(&mut inner).await?;
        inner.devices = None;
        Ok(self.describe(&mut inner).await)
    }

    async fn restore_hotspot(&self, inner: &mut Inner) -> Result<(), String> {
        let Some((old, _)) = inner.old_hotspot.clone() else {
            return Ok(());
        };
        let is_hidden = match old.is_hidden {
            Some(is_hidden) => is_hidden,
            None => inner.is_hidden().await,
        };
        self.save_hotspot(inner, &old.credentials, is_hidden)
            .await?;
        inner.old_hotspot = None;
        let _ = std::fs::remove_file(&self.old_hotspot_path);
        Ok(())
    }

    pub async fn change_guests(&self, change: GuestChange) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        let old = inner.guests.settings.clone();
        let new = change.apply_to(&old);
        new.check()?;
        save(&self.guest_path, &new)?;
        if old.is_on != new.is_on {
            info!(
                "the guest Wi-Fi is to be {}",
                if new.is_on { "on" } else { "off" }
            );
        }
        if !new.is_on {
            inner.guests.forget_all();
        }
        if (&old.name, &old.password) != (&new.name, &new.password) {
            inner.stop_guests().await;
        }
        inner.guests.settings = new;
        inner.guests.error = None;
        if inner.guests.channel.is_none() {
            inner.guests.checked_at = None;
        }
        Ok(self.finish(&mut inner).await)
    }

    /// Sends a guest back to the welcome page.
    pub async fn remove_guest(&self, mac: &str) -> Result<NetworkInfo, String> {
        let mut inner = self.inner.lock().await;
        if !inner.guests.forget(&mac.to_ascii_lowercase()) {
            return Err("there's no such guest".to_string());
        }
        Ok(self.finish(&mut inner).await)
    }

    /// What guests see first, or once they're online
    async fn preview_welcome(&self, is_online: bool) -> String {
        let settings = self.inner.lock().await.guests.settings.clone();
        let standing = if is_online {
            let limit = settings.limit_mins;
            Standing::Online(limit.map(|mins| Duration::from_secs(mins as u64 * 60)))
        } else {
            Standing::New { wrong_code: false }
        };
        guest::page(&settings, standing)
    }

    /// Who has an address on the guest Wi-Fi
    async fn guest_mac(&self, ip: Ipv4Addr) -> Option<String> {
        let mut inner = self.inner.lock().await;
        inner.read_guests().await;
        let ip = Some(ip.to_string());
        let mut devices = inner.guests.devices.iter();
        devices
            .find(|device| device.is_online && device.ip == ip)
            .map(|device| device.mac.clone())
    }

    async fn guest_standing(&self, mac: &str) -> (guest::Settings, Standing) {
        let guests = &self.inner.lock().await.guests;
        (guests.settings.clone(), guests.standing(mac))
    }

    async fn welcome_guest(&self, mac: &str) -> Standing {
        let mut inner = self.inner.lock().await;
        inner.guests.welcome(mac);
        inner.apply().await;
        inner.guests.standing(mac)
    }

    async fn finish(&self, inner: &mut Inner) -> NetworkInfo {
        inner.devices = None;
        inner.apply().await;
        self.update_screen(inner);
        self.describe(inner).await
    }

    /// Asks the provider for its locations, but only if the user has one that
    /// works with the others.
    pub async fn locations(&self) -> Result<Vec<Location>, String> {
        {
            let inner = self.inner.lock().await;
            if !inner.vpn.as_ref().is_some_and(Vpn::can_pick_location) {
                return Ok(vec![]);
            }
            if let Some((at, locations)) = &inner.locations
                && at.elapsed() < LOCATIONS_FOR
            {
                return Ok(locations.clone());
            }
        }
        let load = async {
            let client = crate::http_client::client()?;
            let response = client.get(LOCATIONS_URL).send().await?;
            response.error_for_status()?.bytes().await
        };
        let json = load
            .await
            .map_err(|e| format!("couldn't get the locations: {e}"))?;
        let locations =
            parse_locations(&json).map_err(|e| format!("couldn't read the locations: {e}"))?;
        let mut inner = self.inner.lock().await;
        inner.locations = Some((Instant::now(), locations.clone()));
        Ok(locations)
    }

    async fn shut_down(&self) {
        let mut inner = self.inner.lock().await;
        if let Some((old, _)) = inner.pending.take() {
            inner.firewall = old;
        }
        inner.stop_guests().await;
        let stays_closed = inner
            .vpn
            .as_ref()
            .is_some_and(|vpn| vpn.is_on && vpn.kill_switch);
        // a kill switch that opens for a restart would be none
        if !stays_closed && let Err(e) = inner.clean_up().await {
            warn!("couldn't clean up the network: {e}");
        }
        inner.tunnel = None;
        // the next run, after a change of the settings, answers it again
        if let Some(stop) = inner.applied.take().and_then(|applied| applied.dns) {
            stop.cancel();
        }
    }
}

pub fn run_network_worker(
    task_tracker: &TaskTracker,
    control: Arc<NetworkControl>,
    mut requests: mpsc::UnboundedReceiver<Request>,
    wifi: Arc<RwLock<WifiStatus>>,
    shutdown_token: CancellationToken,
) {
    let (guests, token) = (control.clone(), shutdown_token.clone());
    task_tracker.spawn(async move {
        let is_up = guests.inner.lock().await.guests_up.subscribe();
        guest::run_portal(guests, is_up, token).await;
    });
    task_tracker.spawn(async move {
        let mut has_joined = false;
        loop {
            tokio::select! {
                _ = shutdown_token.cancelled() => break,
                Some(request) = requests.recv() => control.handle(request).await,
                _ = tokio::time::sleep(TICK) => {
                    if !has_joined {
                        let state = wifi.read().await.state;
                        has_joined = control.wifi_changed(&state).await;
                    }
                    control.tick().await;
                }
            }
        }
        control.shut_down().await;
    });
}

#[cfg(test)]
mod tests;
