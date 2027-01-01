//! The VPN tunnel: WireGuard in a thread of its own, as encryption would keep
//! the rest of the daemon waiting

use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use super::datagram::TUNNEL_OVERHEAD;
use super::wireguard::{Identity, Server};

/// A server, and who we are to it
#[derive(Clone, PartialEq)]
pub struct Hop {
    pub identity: Identity,
    pub server: Server,
}

/// The way to the internet
#[derive(Clone, PartialEq)]
pub struct Route {
    /// For a double VPN. It only sees the exit, and the exit only sees it.
    pub first: Option<Hop>,
    pub exit: Hop,
}

impl Route {
    /// How long packets may be
    pub fn mtu(&self) -> u16 {
        let exit = self.exit.identity.mtu;
        let first = self.first.as_ref().map(|first| first.identity.mtu);
        first.map_or(exit, |mtu| exit.min(mtu.saturating_sub(TUNNEL_OVERHEAD)))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TunnelStatus {
    pub connected_since: Option<Instant>,
    /// Why the last attempt failed
    pub error: Option<String>,
    pub down_bytes: u64,
    pub up_bytes: u64,
}

struct Shared {
    should_stop: AtomicBool,
    /// Counted up with each change
    target: Mutex<(u32, Route)>,
    status: Mutex<TunnelStatus>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Dropping it ends the tunnel.
pub struct Tunnel(Arc<Shared>);

impl Tunnel {
    /// `device` is a TUN device, which goes away with the tunnel.
    pub fn start(device: File, route: Route) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            should_stop: AtomicBool::new(false),
            target: Mutex::new((0, route)),
            status: Mutex::default(),
        });
        #[cfg(feature = "vpn")]
        {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("vpn".to_string())
                .stack_size(256 << 10)
                .spawn(move || engine::run(device, &shared))?;
        }
        #[cfg(not(feature = "vpn"))]
        drop(device);
        Ok(Tunnel(shared))
    }

    pub fn status(&self) -> TunnelStatus {
        lock(&self.0.status).clone()
    }

    pub fn is_target(&self, route: &Route) -> bool {
        lock(&self.0.target).1 == *route
    }

    /// Switches over without letting anything around the tunnel.
    pub fn set_target(&self, route: Route) {
        let mut target = lock(&self.0.target);
        *target = (target.0.wrapping_add(1), route);
        *lock(&self.0.status) = TunnelStatus::default();
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.0.should_stop.store(true, Ordering::Relaxed);
    }
}

/// Creates the network interface `name`, which exists until the file is closed.
#[cfg(all(feature = "vpn", target_os = "linux"))]
pub fn open_device(name: &str) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    const TUNSETIFF: u32 = 0x4004_54ca;
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open("/dev/net/tun")?;
    // SAFETY: all zeros is a valid ifreq, and the kernel only reads and writes
    // within it.
    let result = unsafe {
        let mut request: libc::ifreq = std::mem::zeroed();
        let room = request.ifr_name.len() - 1;
        for (to, from) in request.ifr_name.iter_mut().take(room).zip(name.bytes()) {
            *to = from as _;
        }
        request.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as _;
        libc::ioctl(file.as_raw_fd(), TUNSETIFF as _, &mut request)
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

#[cfg(not(all(feature = "vpn", target_os = "linux")))]
pub fn open_device(_name: &str) -> io::Result<File> {
    Err(io::Error::other("this version was built without the VPN"))
}

#[cfg(feature = "vpn")]
mod engine {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
    use std::os::fd::{AsRawFd, RawFd};
    use std::time::Duration;

    use boringtun::noise::{Tunn, TunnResult};
    use boringtun::x25519::{PublicKey, StaticSecret};
    use log::{info, warn};

    use super::*;
    use crate::network::datagram;
    use crate::network::wireguard::decode_key;

    /// Keeps the way back open through the provider's NAT
    const KEEPALIVE_SECS: u16 = 25;
    const TICK: Duration = Duration::from_millis(250);
    const ANSWER_WITHIN: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 15 });
    /// Keys are renewed at this age, which also shows that the server's there
    const RENEW_AFTER: Duration = Duration::from_secs(120);
    const GIVE_UP_AFTER: Duration = Duration::from_secs(165);
    /// Without an answer to what was sent
    const SILENCE: Duration = Duration::from_secs(30);
    const RETRY_AFTER: Duration = Duration::from_secs(3);
    const MAX_PACKET: usize = 2048;
    /// So that neither direction nor the timers have to wait for long
    const AT_ONCE: usize = 64;

    enum End {
        Stopped,
        Changed,
        Lost(String),
    }

    /// How a session reaches its server
    enum Link {
        Direct(UdpSocket),
        /// In packets of another session
        Through {
            session: Box<Session>,
            ours: SocketAddrV4,
            server: SocketAddrV4,
            sent: u16,
            buffer: Box<[u8; MAX_PACKET]>,
        },
    }

    impl Link {
        /// A full queue or a network that's gone shows by the silence.
        fn send(&mut self, content: &[u8]) {
            match self {
                Link::Direct(socket) => {
                    let _ = socket.send(content);
                }
                Link::Through {
                    session,
                    ours,
                    server,
                    sent,
                    buffer,
                } => {
                    *sent = sent.wrapping_add(1);
                    if let Some(packet) =
                        datagram::wrap(*ours, *server, *sent, content, &mut buffer[..])
                    {
                        session.send(packet);
                    }
                }
            }
        }

        /// Returns None once nothing's left, and 0 for what isn't for us.
        fn receive(&mut self, out: &mut [u8]) -> Option<usize> {
            match self {
                Link::Direct(socket) => socket.recv(out).ok(),
                Link::Through {
                    session,
                    ours,
                    server,
                    buffer,
                    ..
                } => {
                    let length = session.receive(&mut buffer[..])?;
                    let content = datagram::unwrap(*server, *ours, &buffer[..length]);
                    let content = content.filter(|content| content.len() <= out.len());
                    Some(content.map_or(0, |content| {
                        out[..content.len()].copy_from_slice(content);
                        content.len()
                    }))
                }
            }
        }

        fn socket(&self) -> RawFd {
            match self {
                Link::Direct(socket) => socket.as_raw_fd(),
                Link::Through { session, .. } => session.link.socket(),
            }
        }
    }

    /// The connection to one server
    struct Session {
        link: Link,
        tunnel: Tunn,
        packet: Box<[u8; MAX_PACKET]>,
        out: Box<[u8; MAX_PACKET + 64]>,
        started: Instant,
        heard_at: Instant,
        renewed_at: Instant,
        /// The first packet since the server was last heard
        unanswered_since: Option<Instant>,
        is_connected: bool,
    }

    impl Session {
        fn start(link: Link, number: u32, hop: &Hop) -> Result<Self, String> {
            let (Some(private), Some(public)) = (
                decode_key(&hop.identity.private_key),
                decode_key(&hop.server.public_key),
            ) else {
                return Err("The keys in the config file are wrong.".to_string());
            };
            let tunnel = Tunn::new(
                StaticSecret::from(private),
                PublicKey::from(public),
                hop.identity.preshared_key.as_deref().and_then(decode_key),
                Some(KEEPALIVE_SECS),
                number & 0xff_ffff,
                None,
            );
            let now = Instant::now();
            let mut session = Session {
                link,
                tunnel,
                packet: Box::new([0; MAX_PACKET]),
                out: Box::new([0; MAX_PACKET + 64]),
                started: now,
                heard_at: now,
                renewed_at: now,
                unanswered_since: None,
                is_connected: false,
            };
            session.shake_hands(true);
            Ok(session)
        }

        fn shake_hands(&mut self, is_first: bool) {
            let result = self
                .tunnel
                .format_handshake_initiation(&mut self.out[..], is_first);
            if let TunnResult::WriteToNetwork(packet) = result {
                self.link.send(packet);
            }
        }

        /// Until it's connected, the packet waits.
        fn send(&mut self, packet: &[u8]) {
            self.unanswered_since.get_or_insert_with(Instant::now);
            let result = self.tunnel.encapsulate(packet, &mut self.out[..]);
            if let TunnResult::WriteToNetwork(packet) = result {
                self.link.send(packet);
            }
        }

        /// Returns None once nothing's left, and 0 for what has no content.
        fn receive(&mut self, content: &mut [u8]) -> Option<usize> {
            let length = self.link.receive(&mut self.packet[..])?;
            if length == 0 {
                return Some(0);
            }
            let packet = &self.packet[..length];
            let mut result = self.tunnel.decapsulate(None, packet, &mut self.out[..]);
            // the first one may be followed by what had to wait for it
            while let TunnResult::WriteToNetwork(packet) = result {
                self.link.send(packet);
                self.heard_at = Instant::now();
                result = self.tunnel.decapsulate(None, &[], &mut self.out[..]);
            }
            let length = match result {
                TunnResult::WriteToTunnelV4(packet, _) if packet.len() <= content.len() => {
                    content[..packet.len()].copy_from_slice(packet);
                    packet.len()
                }
                TunnResult::Done => 0,
                // anybody can send nonsense
                _ => return Some(0),
            };
            self.heard_at = Instant::now();
            self.unanswered_since = None;
            Some(length)
        }

        /// Keeps it going, or tells why it ended.
        fn tick(&mut self, now: Instant) -> Result<(), String> {
            if let Link::Through { session, .. } = &mut self.link {
                session.tick(now).map_err(|e| format!("First stop: {e}"))?;
            }
            let stopped = || Err("The server stopped answering.".to_string());
            match self.tunnel.update_timers(&mut self.out[..]) {
                TunnResult::Err(_) => return stopped(),
                TunnResult::WriteToNetwork(packet) => self.link.send(packet),
                _ => {}
            }
            let age = self.tunnel.time_since_last_handshake();
            if age.is_some_and(|age| age >= RENEW_AFTER)
                && now.duration_since(self.renewed_at) >= Duration::from_secs(5)
            {
                self.renewed_at = now;
                self.shake_hands(false);
            }
            match age {
                None if self.is_connected || now.duration_since(self.started) >= ANSWER_WITHIN => {
                    return Err("The server doesn't answer.".to_string());
                }
                Some(age) if age >= GIVE_UP_AFTER => return stopped(),
                _ => {}
            }
            let is_silent = |at: Instant| now.duration_since(at) >= SILENCE;
            if self.is_connected
                && self.unanswered_since.is_some_and(is_silent)
                && is_silent(self.heard_at)
            {
                return stopped();
            }
            self.is_connected = age.is_some();
            Ok(())
        }
    }

    pub(super) fn run(mut device: File, shared: &Shared) {
        let mut last_error = String::new();
        while !shared.should_stop.load(Ordering::Relaxed) {
            let (number, route) = lock(&shared.target).clone();
            let end = connect(&route, number).map_or_else(End::Lost, |session| {
                drive(&mut device, session, shared, number, &route)
            });
            let error = match end {
                End::Stopped => break,
                End::Changed => continue,
                End::Lost(error) => error,
            };
            // it may be the same one for hours
            if error != last_error {
                warn!("the VPN isn't connected: {error}");
                last_error.clone_from(&error);
            }
            let is_current = |shared: &Shared| lock(&shared.target).0 == number;
            if is_current(shared) {
                let mut status = lock(&shared.status);
                status.connected_since = None;
                status.error = Some(error);
            }
            let started = Instant::now();
            while started.elapsed() < RETRY_AFTER
                && is_current(shared)
                && !shared.should_stop.load(Ordering::Relaxed)
            {
                std::thread::sleep(TICK);
                // nothing in there is worth sending later
                let mut packet = [0; MAX_PACKET];
                for _ in 0..AT_ONCE {
                    if device.read(&mut packet).is_err() {
                        break;
                    }
                }
            }
        }
        info!("the VPN is off");
    }

    fn look_up(server: &Server) -> Result<SocketAddrV4, String> {
        let found = crate::network::dot::look_up_own_blocking(&server.host);
        if let Some(ip) = found.first() {
            return Ok(SocketAddrV4::new(*ip, server.port));
        }
        let addresses = (server.host.as_str(), server.port).to_socket_addrs().ok();
        addresses
            .and_then(|mut all| {
                all.find_map(|address| match address {
                    SocketAddr::V4(address) => Some(address),
                    SocketAddr::V6(_) => None,
                })
            })
            .ok_or("Couldn't look up the server. Is there internet?".to_string())
    }

    fn connect(route: &Route, number: u32) -> Result<Session, String> {
        let open = |address: SocketAddrV4| {
            let socket = UdpSocket::bind("0.0.0.0:0")?;
            socket.connect(address)?;
            socket.set_nonblocking(true)?;
            io::Result::Ok(socket)
        };
        let direct = |hop: &Hop| {
            let socket = open(look_up(&hop.server)?)
                .map_err(|e| format!("Couldn't reach the server: {e}"))?;
            Session::start(Link::Direct(socket), number, hop)
        };
        let Some(first) = &route.first else {
            return direct(&route.exit);
        };
        let server = look_up(&route.exit.server)?;
        let session = direct(first).map_err(|e| format!("First stop: {e}"))?;
        // nobody else uses ports on the address that the first server gave us
        let port = 20_000 + (number % 20_000) as u16;
        let link = Link::Through {
            session: Box::new(session),
            ours: SocketAddrV4::new(first.identity.address, port),
            server,
            sent: 0,
            buffer: Box::new([0; MAX_PACKET]),
        };
        Session::start(link, number.wrapping_add(1), &route.exit)
    }

    /// Waits until there's something to read, but not for long.
    fn wait(device: &File, socket: RawFd) {
        let mut files = [device.as_raw_fd(), socket].map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        // SAFETY: the array is valid, and both files stay open meanwhile.
        let ready = unsafe { libc::poll(files.as_mut_ptr(), 2, TICK.as_millis() as _) };
        if ready < 0 || files.iter().any(|f| f.revents & !libc::POLLIN != 0) {
            // errors come back right away, which must not keep the CPU busy
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn drive(
        device: &mut File,
        mut session: Session,
        shared: &Shared,
        number: u32,
        route: &Route,
    ) -> End {
        let mut packet = [0; MAX_PACKET];
        let mut ticked_at = Instant::now();
        let mut is_connected = false;
        let (mut down, mut up) = (0, 0);
        loop {
            wait(device, session.link.socket());
            for _ in 0..AT_ONCE {
                let Some(length) = session.receive(&mut packet) else {
                    break;
                };
                if length > 0 {
                    down += length as u64;
                    let _ = device.write(&packet[..length]);
                }
            }
            for _ in 0..AT_ONCE {
                let Ok(length @ 1..) = device.read(&mut packet) else {
                    break;
                };
                // the kernel also sends IPv6 to find neighbors
                if packet[0] >> 4 != 4 {
                    continue;
                }
                up += length as u64;
                session.send(&packet[..length]);
            }

            let now = Instant::now();
            if now.duration_since(ticked_at) < TICK {
                continue;
            }
            ticked_at = now;
            if shared.should_stop.load(Ordering::Relaxed) {
                return End::Stopped;
            }
            if let Err(error) = session.tick(now) {
                return End::Lost(error);
            }
            let target = lock(&shared.target);
            if target.0 != number {
                return End::Changed;
            }
            let mut status = lock(&shared.status);
            if session.is_connected && !is_connected {
                match &route.first {
                    Some(first) => info!(
                        "the VPN is connected to {} through {}",
                        route.exit.server.host, first.server.host
                    ),
                    None => info!("the VPN is connected to {}", route.exit.server.host),
                }
                is_connected = true;
                status.connected_since = Some(now);
                status.error = None;
            }
            status.down_bytes += std::mem::take(&mut down);
            status.up_bytes += std::mem::take(&mut up);
        }
    }

    #[cfg(test)]
    mod tests {
        use std::net::Ipv4Addr;
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixDatagram;
        use std::sync::atomic::AtomicU32;

        use super::*;

        const CLIENT: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
        const SERVER: [u8; 32] = [7; 32];

        fn encode(key: &[u8; 32]) -> String {
            let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut text = String::new();
            for three in key.chunks(3) {
                let mut all = [0; 4];
                all[1..1 + three.len()].copy_from_slice(three);
                let bits = u32::from_be_bytes(all);
                for i in 0..=three.len() {
                    text.push(letters[(bits >> (18 - 6 * i)) as usize & 63] as char);
                }
            }
            text + "="
        }

        /// The smallest valid IPv4 packet with something in it
        fn ipv4(content: u8) -> Vec<u8> {
            let mut packet = vec![0; 21];
            packet[0] = 0x45;
            packet[3] = 21;
            packet[20] = content;
            packet
        }

        /// A server that sends back what it gets, with one more in it
        fn run_server(socket: UdpSocket, stop: Arc<AtomicBool>) {
            let client = PublicKey::from(&StaticSecret::from(decode_key(CLIENT).unwrap()));
            let mut tunnel = Tunn::new(StaticSecret::from(SERVER), client, None, None, 1, None);
            let (mut packet, mut out) = ([0; MAX_PACKET], [0; MAX_PACKET]);
            socket.set_read_timeout(Some(TICK)).unwrap();
            while !stop.load(Ordering::Relaxed) {
                let Ok((length, from)) = socket.recv_from(&mut packet) else {
                    continue;
                };
                match tunnel.decapsulate(None, &packet[..length], &mut out) {
                    TunnResult::WriteToNetwork(answer) => {
                        socket.send_to(answer, from).unwrap();
                    }
                    TunnResult::WriteToTunnelV4(inner, _) => {
                        let mut inner = inner.to_vec();
                        inner[20] += 1;
                        if let TunnResult::WriteToNetwork(p) = tunnel.encapsulate(&inner, &mut out)
                        {
                            socket.send_to(p, from).unwrap();
                        }
                    }
                    _ => {}
                }
            }
        }

        /// A server that lets packets out, and the number of those
        fn run_relay(stop: Arc<AtomicBool>) -> (Server, Arc<AtomicU32>) {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            socket
                .set_read_timeout(Some(Duration::from_millis(5)))
                .unwrap();
            let outside = UdpSocket::bind("127.0.0.1:0").unwrap();
            outside
                .set_read_timeout(Some(Duration::from_millis(5)))
                .unwrap();
            let public = PublicKey::from(&StaticSecret::from(SERVER));
            let server = Server {
                host: "127.0.0.1".to_string(),
                port: socket.local_addr().unwrap().port(),
                public_key: encode(public.as_bytes()),
                name: None,
            };
            let count = Arc::new(AtomicU32::new(0));
            let passed = count.clone();
            std::thread::spawn(move || {
                let client = PublicKey::from(&StaticSecret::from(decode_key(CLIENT).unwrap()));
                let mut tunnel = Tunn::new(StaticSecret::from(SERVER), client, None, None, 2, None);
                let (mut packet, mut out) = ([0; MAX_PACKET], [0; MAX_PACKET]);
                let mut client_at = None;
                let mut inner_at = None;
                while !stop.load(Ordering::Relaxed) {
                    if let Ok((length, from)) = socket.recv_from(&mut packet) {
                        client_at = Some(from);
                        match tunnel.decapsulate(None, &packet[..length], &mut out) {
                            TunnResult::WriteToNetwork(answer) => {
                                socket.send_to(answer, from).unwrap();
                            }
                            TunnResult::WriteToTunnelV4(inner, _) => {
                                let port = |i| u16::from_be_bytes([inner[i], inner[i + 1]]);
                                let address = |i: usize| {
                                    Ipv4Addr::new(
                                        inner[i],
                                        inner[i + 1],
                                        inner[i + 2],
                                        inner[i + 3],
                                    )
                                };
                                let from = SocketAddrV4::new(address(12), port(20));
                                let to = SocketAddrV4::new(address(16), port(22));
                                assert_eq!(*from.ip(), Ipv4Addr::new(10, 14, 0, 2));
                                let content = datagram::unwrap(from, to, inner).unwrap();
                                outside.send_to(content, to).unwrap();
                                passed.fetch_add(1, Ordering::Relaxed);
                                inner_at = Some(from);
                            }
                            _ => {}
                        }
                    }
                    if let Ok((length, SocketAddr::V4(from))) = outside.recv_from(&mut packet) {
                        let mut inner = [0; MAX_PACKET];
                        let to = inner_at.unwrap();
                        let inner = datagram::wrap(from, to, 1, &packet[..length], &mut inner);
                        if let TunnResult::WriteToNetwork(p) =
                            tunnel.encapsulate(inner.unwrap(), &mut out)
                        {
                            socket.send_to(p, client_at.unwrap()).unwrap();
                        }
                    }
                }
            });
            (server, count)
        }

        #[test]
        fn test_carries_packets_and_switches_servers() {
            let stop = Arc::new(AtomicBool::new(false));
            let public = PublicKey::from(&StaticSecret::from(SERVER));
            let server = || {
                let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
                let port = socket.local_addr().unwrap().port();
                let stop = stop.clone();
                std::thread::spawn(move || run_server(socket, stop));
                Server {
                    host: "127.0.0.1".to_string(),
                    port,
                    public_key: encode(public.as_bytes()),
                    name: None,
                }
            };
            let identity = Identity {
                private_key: CLIENT.to_string(),
                preshared_key: None,
                address: Ipv4Addr::new(10, 14, 0, 2),
                dns: vec![],
                mtu: 1360,
            };
            let (device, ours) = UnixDatagram::pair().unwrap();
            device.set_nonblocking(true).unwrap();
            ours.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let device = File::from(OwnedFd::from(device));
            let first = server();
            let hop = |server: &Server| Hop {
                identity: identity.clone(),
                server: server.clone(),
            };
            let single = |server: &Server| Route {
                first: None,
                exit: hop(server),
            };
            let tunnel = Tunnel::start(device, single(&first)).unwrap();
            let check = |content: u8| {
                let started = Instant::now();
                while tunnel.status().connected_since.is_none() {
                    assert!(started.elapsed() < Duration::from_secs(10), "not connected");
                    std::thread::sleep(Duration::from_millis(20));
                }
                ours.send(&ipv4(content)).unwrap();
                let mut answer = [0; 100];
                let length = ours.recv(&mut answer).unwrap();
                assert_eq!(answer[..length], ipv4(content + 1));
            };
            check(1);
            assert!(tunnel.is_target(&single(&first)));
            let second = server();
            tunnel.set_target(single(&second));
            assert_eq!(tunnel.status().connected_since, None);
            check(5);
            std::thread::sleep(TICK * 2);
            assert_eq!(tunnel.status().up_bytes, 21);

            // the first one passes on what's for the second
            let (relay, passed) = run_relay(stop.clone());
            let double = Route {
                first: Some(hop(&relay)),
                exit: hop(&second),
            };
            assert_eq!(double.mtu(), 1300);
            tunnel.set_target(double);
            check(9);
            assert!(passed.load(Ordering::Relaxed) >= 2);
            std::thread::sleep(TICK * 2);
            assert_eq!(tunnel.status().up_bytes, 21);

            // and says which one is missing
            let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
            let gone = Server {
                port: silent.local_addr().unwrap().port(),
                ..relay
            };
            let started = Instant::now();
            tunnel.set_target(Route {
                first: Some(hop(&gone)),
                exit: hop(&second),
            });
            let error = loop {
                if let Some(error) = tunnel.status().error {
                    break error;
                }
                assert!(started.elapsed() < ANSWER_WITHIN * 2);
                std::thread::sleep(TICK);
            };
            assert!(error.starts_with("First stop: "), "{error}");
            stop.store(true, Ordering::Relaxed);
        }
    }
}
