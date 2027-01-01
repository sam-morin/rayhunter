//! Looks up names over TLS (RFC 7858), so that nobody on the way can read them

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as SyncMutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use log::{info, warn};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

const PORT: u16 = 853;
/// The device is slow, and so may be its network
const CONNECT_WITHIN: Duration = Duration::from_secs(5);
/// A connection that's silent for longer than this is likely dead, such as
/// after a switch from Wi-Fi to the SIM card.
const ANSWER_WITHIN: Duration = Duration::from_millis(2500);
/// Until it tries again after it couldn't connect. Those that wait would
/// otherwise all try one after the other.
const REST_FOR: Duration = Duration::from_secs(2);
/// How often to see whether it works again while nobody asks
const PROBE_EVERY: Duration = Duration::from_secs(10);
const MAX_WAITING: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Provider {
    #[default]
    Quad9,
    Cloudflare,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Provider::Quad9 => "Quad9",
            Provider::Cloudflare => "Cloudflare",
        }
    }

    /// The name that its certificate must have
    fn host(self) -> &'static str {
        match self {
            Provider::Quad9 => "dns.quad9.net",
            Provider::Cloudflare => "one.one.one.one",
        }
    }

    fn addresses(self) -> Vec<SocketAddrV4> {
        let ips: &[[u8; 4]] = match self {
            Provider::Quad9 => &[[9, 9, 9, 9], [149, 112, 112, 112]],
            Provider::Cloudflare => &[[1, 1, 1, 1], [1, 0, 0, 1]],
        };
        let ips = ips.iter().map(|ip| Ipv4Addr::from(*ip));
        ips.map(|ip| SocketAddrV4::new(ip, PORT)).collect()
    }
}

/// What the user can change
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub is_encrypted: bool,
    pub provider: Provider,
}

/// What to change about it
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct DnsChange {
    pub is_encrypted: Option<bool>,
    pub provider: Option<Provider>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum DnsState {
    /// Anybody on the way can read them
    Plain,
    /// They go through the VPN
    Vpn,
    Connecting,
    Encrypted,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct DnsInfo {
    /// Whether names are looked up over TLS while the VPN is off
    pub is_encrypted: bool,
    pub provider: Provider,
    pub state: DnsState,
    pub error: Option<String>,
}

type Waiting = HashMap<u16, oneshot::Sender<Vec<u8>>>;

/// Answers can come in any order, so each query gets its own number.
struct Connection {
    queries: mpsc::Sender<Vec<u8>>,
    waiting: Arc<SyncMutex<Waiting>>,
    is_open: Arc<AtomicBool>,
    next: u16,
    answered_at: Arc<SyncMutex<Instant>>,
}

impl Connection {
    fn start(stream: impl AsyncRead + AsyncWrite + Send + 'static) -> Self {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let (queries, mut outgoing) = mpsc::channel::<Vec<u8>>(MAX_WAITING);
        let waiting = Arc::new(SyncMutex::new(Waiting::new()));
        let is_open = Arc::new(AtomicBool::new(true));
        let answered_at = Arc::new(SyncMutex::new(Instant::now()));
        let (waiting2, is_open2, answered_at2) =
            (waiting.clone(), is_open.clone(), answered_at.clone());
        tokio::spawn(async move {
            let read = async {
                while let Ok(length) = reader.read_u16().await {
                    let mut answer = vec![0; length as usize];
                    if length < 12 || reader.read_exact(&mut answer).await.is_err() {
                        break;
                    }
                    *lock(&answered_at2) = Instant::now();
                    let id = u16::from_be_bytes([answer[0], answer[1]]);
                    if let Some(sender) = lock(&waiting2).remove(&id) {
                        let _ = sender.send(answer);
                    }
                }
            };
            // ends once the connection is dropped
            let write = async {
                while let Some(query) = outgoing.recv().await {
                    if writer.write_all(&query).await.is_err() || writer.flush().await.is_err() {
                        break;
                    }
                }
            };
            tokio::select! {
                _ = read => {}
                _ = write => {}
            }
            is_open2.store(false, Ordering::Relaxed);
            // tells those who wait that nothing will come
            lock(&waiting2).clear();
        });
        Connection {
            queries,
            waiting,
            is_open,
            next: 0,
            answered_at,
        }
    }

    fn is_open(&self) -> bool {
        self.is_open.load(Ordering::Relaxed)
    }

    fn send(&mut self, query: &[u8]) -> Option<Pending> {
        let (sender, answer) = oneshot::channel();
        {
            let mut waiting = lock(&self.waiting);
            // those who gave up
            waiting.retain(|_, sender| !sender.is_closed());
            if waiting.len() >= MAX_WAITING {
                return None;
            }
            while waiting.contains_key(&self.next) {
                self.next = self.next.wrapping_add(1);
            }
            waiting.insert(self.next, sender);
        }
        let mut message = (query.len() as u16).to_be_bytes().to_vec();
        message.extend(self.next.to_be_bytes());
        message.extend(&query[2..]);
        self.next = self.next.wrapping_add(1);
        self.queries.try_send(message).ok()?;
        Some(Pending {
            answer,
            is_open: self.is_open.clone(),
            answered_at: self.answered_at.clone(),
            sent_at: Instant::now(),
        })
    }
}

struct Pending {
    answer: oneshot::Receiver<Vec<u8>>,
    is_open: Arc<AtomicBool>,
    answered_at: Arc<SyncMutex<Instant>>,
    sent_at: Instant,
}

impl Pending {
    async fn wait(self) -> Option<Vec<u8>> {
        let answer = timeout(ANSWER_WITHIN, self.answer).await;
        if let Ok(Ok(answer)) = answer {
            return Some(answer);
        }
        // one slow answer among others is no reason to start over
        if *lock(&self.answered_at) < self.sent_at {
            self.is_open.store(false, Ordering::Relaxed);
        }
        None
    }
}

fn lock<T>(mutex: &SyncMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn tls_config() -> Arc<ClientConfig> {
    // shared, as it remembers sessions, which makes connecting again cheaper
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"dot".to_vec()];
        Arc::new(config)
    });
    config.clone()
}

#[derive(Default)]
struct Status {
    /// Whether it worked the last time, if there was one
    works: Option<bool>,
    failed_at: Option<Instant>,
    probed_at: Option<Instant>,
}

pub struct Client {
    provider: Provider,
    addresses: Vec<SocketAddrV4>,
    connection: Mutex<Option<Connection>>,
    status: SyncMutex<Status>,
}

impl Client {
    pub fn new(provider: Provider) -> Self {
        Self::with_addresses(provider, provider.addresses())
    }

    pub fn with_addresses(provider: Provider, addresses: Vec<SocketAddrV4>) -> Self {
        Client {
            provider,
            addresses,
            connection: Mutex::new(None),
            status: Default::default(),
        }
    }

    async fn connect(&self) -> Result<Connection, String> {
        let name = ServerName::try_from(self.provider.host()).map_err(|e| e.to_string())?;
        let mut problem = "it has no address".to_string();
        for address in &self.addresses {
            let open = async {
                let stream = TcpStream::connect(address).await?;
                stream.set_nodelay(true)?;
                let connector = TlsConnector::from(tls_config());
                connector.connect(name.clone(), stream).await
            };
            match timeout(CONNECT_WITHIN, open).await {
                Ok(Ok(stream)) => return Ok(Connection::start(stream)),
                Ok(Err(e)) => problem = e.to_string(),
                Err(_) => problem = "it doesn't answer".to_string(),
            }
        }
        Err(problem)
    }

    fn set_works(&self, works: bool, problem: &str) {
        let mut status = lock(&self.status);
        let name = self.provider.name();
        if status.works != Some(works) {
            if works {
                info!("looking up names over TLS, through {name}");
            } else {
                warn!("couldn't look up names through {name}: {problem}");
            }
        }
        status.works = Some(works);
        status.failed_at = (!works).then(Instant::now);
    }

    async fn send(&self, query: &[u8]) -> Option<Pending> {
        let mut connection = self.connection.lock().await;
        if !connection.as_ref().is_some_and(Connection::is_open) {
            *connection = None;
            let failed_at = lock(&self.status).failed_at;
            if failed_at.is_some_and(|at| at.elapsed() < REST_FOR) {
                return None;
            }
            match self.connect().await {
                Ok(new) => *connection = Some(new),
                Err(e) => {
                    self.set_works(false, &e);
                    return None;
                }
            }
        }
        connection.as_mut()?.send(query)
    }

    /// Returns the answer as it came, with the number of the query.
    pub async fn ask(&self, query: &[u8]) -> Option<Vec<u8>> {
        if query.len() < 12 {
            return None;
        }
        // the server may have closed the old connection just now
        for _ in 0..2 {
            if let Some(mut answer) = self.send(query).await?.wait().await {
                answer[..2].copy_from_slice(&query[..2]);
                self.set_works(true, "");
                return Some(answer);
            }
        }
        self.set_works(false, "it doesn't answer");
        None
    }

    /// The IPv4 addresses of a name
    async fn look_up(&self, name: &str) -> Vec<Ipv4Addr> {
        let Some(query) = query(name) else {
            return vec![];
        };
        let answer = self.ask(&query).await;
        answer.map_or(vec![], |answer| addresses(&answer))
    }

    /// Sees whether it works, unless that's known.
    pub fn probe(self: &Arc<Self>) {
        {
            let mut status = lock(&self.status);
            let is_recent = status
                .probed_at
                .is_some_and(|at| at.elapsed() < PROBE_EVERY);
            if status.works == Some(true) || is_recent {
                return;
            }
            status.probed_at = Some(Instant::now());
        }
        let client = self.clone();
        tokio::spawn(async move {
            client.look_up(client.provider.host()).await;
        });
    }

    pub fn state(&self) -> (DnsState, Option<String>) {
        match lock(&self.status).works {
            None => (DnsState::Connecting, None),
            Some(true) => (DnsState::Encrypted, None),
            Some(false) => (
                DnsState::Failed,
                Some(
                    "Sites won't load. There may be no internet, or this network blocks \
                     encrypted DNS."
                        .to_string(),
                ),
            ),
        }
    }
}

/// Asks for the IPv4 addresses of a name.
fn query(name: &str) -> Option<Vec<u8>> {
    let mut query = vec![0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.trim_end_matches('.').split('.') {
        if !(1..=63).contains(&label.len()) || !label.is_ascii() {
            return None;
        }
        query.push(label.len() as u8);
        query.extend(label.bytes());
    }
    query.extend([0, 0, 1, 0, 1]);
    (query.len() <= 12 + 255 + 4).then_some(query)
}

/// Where the next field after a name starts
fn skip_name(message: &[u8], mut at: usize) -> Option<usize> {
    loop {
        match *message.get(at)? {
            0 => return Some(at + 1),
            // the rest of the name is elsewhere
            length if length >= 0xc0 => return Some(at + 2),
            length if length > 63 => return None,
            length => at += 1 + length as usize,
        }
    }
}

fn addresses(answer: &[u8]) -> Vec<Ipv4Addr> {
    let mut found = vec![];
    let mut read = || {
        let number = |at: usize| Some(u16::from_be_bytes([*answer.get(at)?, *answer.get(at + 1)?]));
        let mut at = 12;
        for _ in 0..number(4)? {
            at = skip_name(answer, at)? + 4;
        }
        for _ in 0..number(6)? {
            at = skip_name(answer, at)?;
            let (kind, class, length) = (number(at)?, number(at + 2)?, number(at + 8)? as usize);
            at += 10;
            let data = answer.get(at..at + length)?;
            if let (1, 1, &[a, b, c, d]) = (kind, class, data) {
                found.push(Ipv4Addr::new(a, b, c, d));
            }
            at += length;
        }
        Some(())
    };
    // what came before something broken is still fine
    let _ = read();
    found
}

/// For the device's own lookups, such as of the VPN's server
static OWN: SyncMutex<Option<(Arc<Client>, Handle)>> = SyncMutex::new(None);

/// Must be called within the runtime.
pub fn use_for_own_lookups(client: Option<Arc<Client>>) {
    *lock(&OWN) = client.map(|client| (client, Handle::current()));
}

/// Empty if it isn't on or doesn't work. The caller then asks the usual way, as
/// the VPN could otherwise not start where a network blocks encrypted DNS.
async fn look_up_own(name: &str) -> Vec<Ipv4Addr> {
    let own = lock(&OWN).as_ref().map(|(client, _)| client.clone());
    match own {
        Some(client) => client.look_up(name).await,
        None => vec![],
    }
}

/// The same, for threads outside the runtime
#[cfg_attr(not(feature = "vpn"), allow(dead_code))]
pub fn look_up_own_blocking(name: &str) -> Vec<Ipv4Addr> {
    let Some((client, runtime)) = lock(&OWN).clone() else {
        return vec![];
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    let name = name.to_string();
    runtime.spawn(async move {
        let _ = sender.send(client.look_up(&name).await);
    });
    let longest = CONNECT_WITHIN * 2 + ANSWER_WITHIN * 2;
    receiver.recv_timeout(longest).unwrap_or_default()
}

/// Lets the HTTP client do the same.
pub struct OwnResolver;

impl Resolve for OwnResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = look_up_own(name.as_str()).await;
            if !found.is_empty() {
                let found = found.into_iter().map(|ip| SocketAddr::from((ip, 0)));
                return Ok(Box::new(found) as Addrs);
            }
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            Ok(Box::new(found.collect::<Vec<_>>().into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers with the address 192.0.2.<the query's second label byte>.
    fn answer_to(query: &[u8]) -> Vec<u8> {
        let mut answer = query.to_vec();
        answer[2] |= 0x80;
        answer[7] = 2;
        // an alias first, then the address
        answer.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 2, 0xc0, 12]);
        answer.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 192, 0, 2, query[13]]);
        answer
    }

    async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Vec<u8> {
        let mut query = vec![0; stream.read_u16().await.unwrap() as usize];
        stream.read_exact(&mut query).await.unwrap();
        query
    }

    async fn write(stream: &mut (impl AsyncWrite + Unpin), message: &[u8]) {
        stream.write_u16(message.len() as u16).await.unwrap();
        stream.write_all(message).await.unwrap();
    }

    #[test]
    fn test_messages() {
        let query = query("example.com.").unwrap();
        let answer = answer_to(&query);
        assert_eq!(addresses(&answer), [Ipv4Addr::new(192, 0, 2, b'e')]);
        for length in 0..answer.len() {
            assert!(addresses(&answer[..length]).is_empty());
        }
        assert_eq!(super::query("a..b"), None);
        assert_eq!(super::query(&"a".repeat(64)), None);
        assert_eq!(super::query(&"abc.".repeat(70)), None);
    }

    #[tokio::test]
    async fn test_answers_in_any_order() {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let mut connection = Connection::start(ours);
        // both have the same number, as they come from two devices
        let a = connection.send(&query("a.example").unwrap()).unwrap();
        let b = connection.send(&query("b.example").unwrap()).unwrap();
        let (first, second) = (read(&mut theirs).await, read(&mut theirs).await);
        assert_ne!(first[..2], second[..2]);
        write(&mut theirs, &answer_to(&second)).await;
        write(&mut theirs, &answer_to(&first)).await;
        let (a, b) = (a.wait().await.unwrap(), b.wait().await.unwrap());
        assert_eq!(addresses(&a), [Ipv4Addr::new(192, 0, 2, b'a')]);
        assert_eq!(addresses(&b), [Ipv4Addr::new(192, 0, 2, b'b')]);

        // whoever waits learns at once that it was closed
        let c = connection.send(&query("c.example").unwrap()).unwrap();
        let before = Instant::now();
        drop(theirs);
        assert_eq!(c.wait().await, None);
        assert!(before.elapsed() < ANSWER_WITHIN && !connection.is_open());
    }

    #[tokio::test]
    async fn test_silence_ends_a_connection() {
        let (ours, _theirs) = tokio::io::duplex(4096);
        let mut connection = Connection::start(ours);
        let query = query("a.example").unwrap();
        assert_eq!(connection.send(&query).unwrap().wait().await, None);
        assert!(!connection.is_open());
    }

    #[tokio::test]
    async fn test_never_trusts_or_falls_back() {
        crate::crypto_provider::install_default();
        // something that answers, but not with TLS
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.write_all(&[0; 64]).await;
            }
        });
        let client = Client::with_addresses(Provider::Quad9, vec![address]);
        assert_eq!(client.state().0, DnsState::Connecting);
        assert!(client.look_up("example.com").await.is_empty());
        let (state, error) = client.state();
        assert!(state == DnsState::Failed && error.is_some());
    }

    /// Needs internet: `cargo test real_providers -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn test_real_providers() {
        crate::crypto_provider::install_default();
        for provider in [Provider::Quad9, Provider::Cloudflare] {
            for address in provider.addresses() {
                let client = Client::with_addresses(provider, vec![address]);
                let at = Instant::now();
                let found = client.look_up("example.com").await;
                let first = at.elapsed();
                let at = Instant::now();
                client.look_up("example.org").await;
                println!("{address}: {found:?} {first:?}, then {:?}", at.elapsed());
                assert!(!found.is_empty());
            }
            // the certificate must fit
            let wrong = match provider {
                Provider::Quad9 => Provider::Cloudflare,
                Provider::Cloudflare => Provider::Quad9,
            };
            let client = Client::with_addresses(wrong, provider.addresses());
            assert!(client.look_up("example.com").await.is_empty());
        }
    }
}
