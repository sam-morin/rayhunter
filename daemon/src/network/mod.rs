//! The VPN and the firewall for devices on the hotspot
//!
//! Nothing on the device changes until the VPN is turned on or something is
//! blocked.

pub mod api;
mod datagram;
pub mod devices;
pub mod dns;
pub mod firewall;
pub mod system;
pub mod tunnel;
pub mod wireguard;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as SyncMutex};
use std::time::{Duration, Instant};

use log::{error, info, warn};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use dns::{Policy, SharedPolicy, Upstream};
use firewall::{DNS_PORT, Firewall, Plan, TUNNEL};
use system::System;
use tunnel::{Hop, Route, Tunnel, TunnelStatus};
use wireguard::{Identity, Server};

/// A firewall change is undone after this, unless the user keeps it
const UNDO_AFTER: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(1);
/// The device's own software may replace rules, such as when it connects
const CHECK_EVERY: Duration = Duration::from_secs(5);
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
    devices: Option<(Instant, Vec<devices::Device>)>,
    locations: Option<(Instant, Vec<Location>)>,
    /// Whether we turned on forwarding, or the fast path off
    set_forwarding: bool,
    removed_fast_path: bool,
}

/// From the buttons of the device
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Toggle,
    ToggleDouble,
    Location(String),
}

pub struct NetworkControl {
    inner: Mutex<Inner>,
    /// The latest state, for the device's screen
    screen: SyncMutex<VpnInfo>,
    requests: mpsc::UnboundedSender<Request>,
    vpn_path: PathBuf,
    firewall_path: PathBuf,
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
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let write = || -> std::io::Result<()> {
        let temporary = path.with_extension("tmp");
        let _ = std::fs::remove_file(&temporary);
        let mut options = std::fs::File::options();
        let mut file = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(value)?)?;
        file.sync_all()?;
        std::fs::rename(temporary, path)
    };
    write().map_err(|e| format!("couldn't save it: {e}"))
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
    }

    async fn try_apply(&mut self) -> Result<(), String> {
        let is_on = self.vpn.as_ref().is_some_and(|vpn| vpn.is_on);
        if !is_on {
            self.tunnel = None;
        }
        if !is_on && self.firewall.is_empty() {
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
            answers_dns: uses_vpn || !self.firewall.sites.is_empty(),
            knows_direction: self.system.knows_direction().await,
        };
        if uses_vpn
            && status.connected_since.is_some()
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

    fn is_check_due(&self) -> bool {
        self.checked_at.is_none_or(|at| at.elapsed() >= CHECK_EVERY)
    }

    fn set_dns_policy(&self, uses_vpn: bool, status: &TunnelStatus) {
        let upstream = if !uses_vpn {
            // the device's own
            Some(Upstream {
                servers: vec![SocketAddrV4::new(Ipv4Addr::LOCALHOST, 53)],
                interface: None,
            })
        } else if status.connected_since.is_some() {
            let vpn = self.vpn.as_ref();
            let profile = vpn.and_then(|vpn| vpn.profile_for(&vpn.server));
            let mut servers = profile.map_or(vec![], |p| p.identity.dns.clone());
            if servers.is_empty() {
                servers.push(FALLBACK_DNS);
            }
            Some(Upstream {
                servers: servers
                    .into_iter()
                    .map(|ip| SocketAddrV4::new(ip, 53))
                    .collect(),
                interface: Some(TUNNEL),
            })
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
        let control = NetworkControl {
            inner: Mutex::new(Inner {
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
                devices: None,
                locations: None,
                set_forwarding: false,
                removed_fast_path: false,
            }),
            screen: Default::default(),
            requests,
            vpn_path,
            firewall_path,
        };
        (Arc::new(control), receiver)
    }

    pub async fn tick(&self) {
        let mut inner = self.inner.lock().await;
        if let Some((old, _)) = inner.pending.take_if(|(_, at)| at.elapsed() >= UNDO_AFTER) {
            info!("undoing the last firewall change, as nobody kept it");
            inner.firewall = old;
        }
        inner.apply().await;
        self.update_screen(&inner);
    }

    fn update_screen(&self, inner: &Inner) {
        *self.screen.lock().unwrap_or_else(|e| e.into_inner()) = inner.vpn_info();
    }

    pub fn screen(&self) -> VpnInfo {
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
        let change = match request {
            Request::Toggle => VpnChange {
                is_on: Some(!self.screen().is_on),
                ..Default::default()
            },
            Request::ToggleDouble => VpnChange {
                is_double: Some(!self.screen().is_double),
                ..Default::default()
            },
            Request::Location(host) => VpnChange {
                is_on: Some(true),
                location: Some(host),
                ..Default::default()
            },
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
            inner.devices = Some((Instant::now(), devices));
        }
        let left = |at: &Instant| UNDO_AFTER.saturating_sub(at.elapsed());
        NetworkInfo {
            vpn: inner.vpn_info(),
            devices: inner
                .devices
                .clone()
                .map(|(_, all)| all)
                .unwrap_or_default(),
            firewall: inner.firewall.clone(),
            undo_secs: inner.pending.as_ref().map(|(_, at)| left(at).as_secs() + 1),
        }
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
    shutdown_token: CancellationToken,
) {
    task_tracker.spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_token.cancelled() => break,
                Some(request) = requests.recv() => control.handle(request).await,
                _ = tokio::time::sleep(TICK) => control.tick().await,
            }
        }
        control.shut_down().await;
    });
}

#[cfg(test)]
mod tests;
