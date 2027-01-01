//! The VPN tunnel: WireGuard in a thread of its own, as encryption would keep
//! the rest of the daemon waiting

use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use super::wireguard::{Identity, Server};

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
    target: Mutex<(u32, Identity, Server)>,
    status: Mutex<TunnelStatus>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Dropping it ends the tunnel.
pub struct Tunnel(Arc<Shared>);

impl Tunnel {
    /// `device` is a TUN device, which goes away with the tunnel.
    pub fn start(device: File, identity: Identity, server: Server) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            should_stop: AtomicBool::new(false),
            target: Mutex::new((0, identity, server)),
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

    pub fn is_target(&self, identity: &Identity, server: &Server) -> bool {
        let target = lock(&self.0.target);
        target.1 == *identity && target.2 == *server
    }

    /// Switches over without letting anything around the tunnel.
    pub fn set_target(&self, identity: Identity, server: Server) {
        let mut target = lock(&self.0.target);
        *target = (target.0.wrapping_add(1), identity, server);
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
    use std::net::{ToSocketAddrs, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::time::Duration;

    use boringtun::noise::{Tunn, TunnResult};
    use boringtun::x25519::{PublicKey, StaticSecret};
    use log::{info, warn};

    use super::*;
    use crate::network::wireguard::decode_key;

    /// Keeps the way back open through the provider's NAT
    const KEEPALIVE_SECS: u16 = 25;
    const TICK: Duration = Duration::from_millis(250);
    const ANSWER_WITHIN: Duration = Duration::from_secs(15);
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

    pub(super) fn run(mut device: File, shared: &Shared) {
        let mut last_error = String::new();
        while !shared.should_stop.load(Ordering::Relaxed) {
            let (number, identity, server) = lock(&shared.target).clone();
            let end = connect(&server).map_or_else(End::Lost, |socket| {
                drive(&mut device, &socket, shared, number, &identity, &server)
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

    fn connect(server: &Server) -> Result<UdpSocket, String> {
        let address = (server.host.as_str(), server.port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut all| all.find(|address| address.is_ipv4()))
            .ok_or("Couldn't look up the server. Is there internet?")?;
        let connect = || {
            let socket = UdpSocket::bind("0.0.0.0:0")?;
            socket.connect(address)?;
            socket.set_nonblocking(true)?;
            io::Result::Ok(socket)
        };
        connect().map_err(|e| format!("Couldn't reach the server: {e}"))
    }

    /// Waits until there's something to read, but not for long.
    fn wait(device: &File, socket: &UdpSocket) {
        let mut files = [device.as_raw_fd(), socket.as_raw_fd()].map(|fd| libc::pollfd {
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
        socket: &UdpSocket,
        shared: &Shared,
        number: u32,
        identity: &Identity,
        server: &Server,
    ) -> End {
        let (Some(private), Some(public)) = (
            decode_key(&identity.private_key),
            decode_key(&server.public_key),
        ) else {
            return End::Lost("The keys in the config file are wrong.".to_string());
        };
        let mut tunnel = Tunn::new(
            StaticSecret::from(private),
            PublicKey::from(public),
            identity.preshared_key.as_deref().and_then(decode_key),
            Some(KEEPALIVE_SECS),
            number & 0xff_ffff,
            None,
        );
        let mut packet = [0; MAX_PACKET];
        let mut out = [0; MAX_PACKET + 64];
        let started = Instant::now();
        let mut ticked_at = started;
        let mut heard_at = started;
        let mut renewed_at = started;
        // the first packet since the server was last heard
        let mut unanswered_since: Option<Instant> = None;
        let mut is_connected = false;
        let (mut down, mut up) = (0, 0);

        // a full queue or a network that's gone shows by the silence
        let send = |result: TunnResult| {
            if let TunnResult::WriteToNetwork(packet) = result {
                let _ = socket.send(packet);
            }
        };
        send(tunnel.format_handshake_initiation(&mut out, true));
        loop {
            wait(device, socket);
            for _ in 0..AT_ONCE {
                let Ok(length) = socket.recv(&mut packet) else {
                    break;
                };
                let mut result = tunnel.decapsulate(None, &packet[..length], &mut out);
                // the first one may be followed by what had to wait for it
                while let TunnResult::WriteToNetwork(packet) = result {
                    let _ = socket.send(packet);
                    heard_at = Instant::now();
                    result = tunnel.decapsulate(None, &[], &mut out);
                }
                match result {
                    TunnResult::WriteToTunnelV4(packet, _) => {
                        down += packet.len() as u64;
                        let _ = device.write(packet);
                        heard_at = Instant::now();
                    }
                    TunnResult::Done => heard_at = Instant::now(),
                    // anybody can send nonsense
                    _ => continue,
                }
                unanswered_since = None;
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
                unanswered_since.get_or_insert_with(Instant::now);
                send(tunnel.encapsulate(&packet[..length], &mut out));
            }

            let now = Instant::now();
            if now.duration_since(ticked_at) < TICK {
                continue;
            }
            ticked_at = now;
            if shared.should_stop.load(Ordering::Relaxed) {
                return End::Stopped;
            }
            let result = tunnel.update_timers(&mut out);
            if let TunnResult::Err(_) = result {
                return End::Lost("The server stopped answering.".to_string());
            }
            send(result);
            let age = tunnel.time_since_last_handshake();
            if age.is_some_and(|age| age >= RENEW_AFTER)
                && now.duration_since(renewed_at) >= Duration::from_secs(5)
            {
                renewed_at = now;
                send(tunnel.format_handshake_initiation(&mut out, false));
            }
            match age {
                None if is_connected || started.elapsed() >= ANSWER_WITHIN => {
                    return End::Lost("The server doesn't answer.".to_string());
                }
                Some(age) if age >= GIVE_UP_AFTER => {
                    return End::Lost("The server stopped answering.".to_string());
                }
                _ => {}
            }
            let is_silent = unanswered_since.is_some_and(|at| now.duration_since(at) >= SILENCE)
                && now.duration_since(heard_at) >= SILENCE;
            if is_connected && is_silent {
                return End::Lost("The server stopped answering.".to_string());
            }

            let target = lock(&shared.target);
            if target.0 != number {
                return End::Changed;
            }
            let mut status = lock(&shared.status);
            if age.is_some() && !is_connected {
                info!("the VPN is connected to {}", server.host);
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
            let tunnel = Tunnel::start(device, identity.clone(), first.clone()).unwrap();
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
            assert!(tunnel.is_target(&identity, &first));
            tunnel.set_target(identity.clone(), server());
            assert_eq!(tunnel.status().connected_since, None);
            check(5);
            std::thread::sleep(TICK * 2);
            assert_eq!(tunnel.status().up_bytes, 21);
            stop.store(true, Ordering::Relaxed);
        }
    }
}
