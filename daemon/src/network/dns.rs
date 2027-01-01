//! Answers the hotspot's DNS queries while websites are blocked or the VPN is
//! on, as queries would otherwise go around both.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use log::warn;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UdpSocket};
use tokio::sync::Semaphore;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::dot;

const ANSWER_WITHIN: Duration = Duration::from_secs(3);
const MAX_AT_ONCE: usize = 64;
const MAX_UDP: usize = 4096;
const MIN_UDP: usize = 512;
const NO_SUCH_NAME: u8 = 3;
const SERVER_FAILURE: u8 = 2;
/// Without these names, browsers and iPhones use this DNS instead of their own
/// encrypted one
const TURNS_OFF_OTHER_DNS: [&str; 3] = [
    "use-application-dns.net",
    "mask.icloud.com",
    "mask-h2.icloud.com",
];

#[derive(Clone)]
pub struct Servers {
    pub addresses: Vec<SocketAddrV4>,
    /// Only to use this network interface
    pub interface: Option<&'static str>,
}

#[derive(Clone)]
pub enum Upstream {
    Plain(Servers),
    Encrypted(Arc<dot::Client>),
}

#[derive(Clone, Default)]
pub struct Policy {
    pub sites: Vec<String>,
    /// None answers nothing, such as while the VPN is down
    pub upstream: Option<Upstream>,
}

pub type SharedPolicy = Arc<Mutex<Policy>>;

/// The name that's asked for, in lower case, and where the question ends
fn question(query: &[u8]) -> Option<(String, usize)> {
    // it must be a query with one question
    if query.len() < 12 || query[2] & 0x80 != 0 || query[4..6] != [0, 1] {
        return None;
    }
    let mut name = String::new();
    let mut at = 12;
    loop {
        let length = *query.get(at)? as usize;
        at += 1;
        if length == 0 {
            break;
        }
        if length > 63 {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        for c in query.get(at..at + length)? {
            name.push(c.to_ascii_lowercase() as char);
        }
        at += length;
    }
    // type and class
    (query.len() >= at + 4).then_some((name, at + 4))
}

fn is_below(name: &str, site: &str) -> bool {
    name.strip_suffix(site)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

fn refusal(query: &[u8], end: usize, code: u8) -> Vec<u8> {
    let mut answer = query[..end].to_vec();
    // an answer, and the recursion that was asked for is available
    answer[2] |= 0x80;
    answer[3] = 0x80 | code;
    answer[6..12].fill(0);
    answer
}

/// How much a UDP answer may have, which the query tells in its last record
fn max_udp(query: &[u8], end: usize) -> usize {
    let has_one_more = query[6..12] == [0, 0, 0, 0, 0, 1];
    match query.get(end..end + 5) {
        Some(&[0, 0, 41, high, low]) if has_one_more => {
            (u16::from_be_bytes([high, low]) as usize).clamp(MIN_UDP, MAX_UDP)
        }
        _ => MIN_UDP,
    }
}

/// Tells that the answer doesn't fit, so that it's asked again over TCP
fn too_long(query: &[u8], end: usize) -> Vec<u8> {
    let mut answer = refusal(query, end, 0);
    answer[2] |= 2;
    answer
}

async fn ask_udp(query: &[u8], server: SocketAddrV4, upstream: &Servers) -> io::Result<Vec<u8>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    #[cfg(target_os = "linux")]
    socket.bind_device(upstream.interface.map(str::as_bytes))?;
    #[cfg(not(target_os = "linux"))]
    let _ = upstream.interface;
    // answers from elsewhere are ignored from now on
    socket.connect(server).await?;
    socket.send(query).await?;
    let mut answer = vec![0; MAX_UDP];
    loop {
        let length = socket.recv(&mut answer).await?;
        if length >= 12 && answer[..2] == query[..2] {
            answer.truncate(length);
            return Ok(answer);
        }
    }
}

async fn read_tcp(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut message = vec![0; stream.read_u16().await? as usize];
    stream.read_exact(&mut message).await?;
    Ok(message)
}

async fn write_tcp(stream: &mut TcpStream, message: &[u8]) -> io::Result<()> {
    let mut all = (message.len() as u16).to_be_bytes().to_vec();
    all.extend(message);
    stream.write_all(&all).await
}

async fn ask_tcp(query: &[u8], server: SocketAddrV4, upstream: &Servers) -> io::Result<Vec<u8>> {
    let socket = TcpSocket::new_v4()?;
    #[cfg(target_os = "linux")]
    socket.bind_device(upstream.interface.map(str::as_bytes))?;
    #[cfg(not(target_os = "linux"))]
    let _ = upstream.interface;
    let mut stream = socket.connect(server.into()).await?;
    write_tcp(&mut stream, query).await?;
    read_tcp(&mut stream).await
}

/// Returns nothing if the query makes no sense.
async fn answer(query: &[u8], policy: &SharedPolicy, is_tcp: bool) -> Option<Vec<u8>> {
    let (name, end) = question(query)?;
    let (is_blocked, upstream) = {
        let policy = policy.lock().unwrap_or_else(|e| e.into_inner());
        let turns_off = TURNS_OFF_OTHER_DNS.iter().copied();
        let mut sites = policy.sites.iter().map(String::as_str).chain(turns_off);
        (
            !policy.sites.is_empty() && sites.any(|site| is_below(&name, site)),
            policy.upstream.clone(),
        )
    };
    if is_blocked {
        return Some(refusal(query, end, NO_SUCH_NAME));
    }
    match upstream {
        Some(Upstream::Plain(servers)) => {
            for server in &servers.addresses {
                let found = if is_tcp {
                    timeout(ANSWER_WITHIN, ask_tcp(query, *server, &servers)).await
                } else {
                    timeout(ANSWER_WITHIN, ask_udp(query, *server, &servers)).await
                };
                if let Ok(Ok(answer)) = found {
                    return Some(answer);
                }
            }
        }
        Some(Upstream::Encrypted(client)) => {
            if let Some(answer) = client.ask(query).await {
                let fits = is_tcp || answer.len() <= max_udp(query, end);
                return Some(if fits { answer } else { too_long(query, end) });
            }
        }
        None => {}
    }
    Some(refusal(query, end, SERVER_FAILURE))
}

/// Starts to answer, until `stop` is cancelled.
pub async fn serve(
    address: SocketAddr,
    policy: SharedPolicy,
    stop: CancellationToken,
) -> io::Result<SocketAddr> {
    let udp = Arc::new(UdpSocket::bind(address).await?);
    let address = udp.local_addr()?;
    let tcp = TcpListener::bind(address).await?;
    let limit = Arc::new(Semaphore::new(MAX_AT_ONCE));
    tokio::spawn(async move {
        let mut query = vec![0; MAX_UDP];
        loop {
            tokio::select! {
                _ = stop.cancelled() => return,
                received = udp.recv_from(&mut query) => {
                    let Ok((length, from)) = received else { continue };
                    // those that don't fit ask again
                    let Ok(permit) = limit.clone().try_acquire_owned() else { continue };
                    let (query, policy, udp) = (query[..length].to_vec(), policy.clone(), udp.clone());
                    tokio::spawn(async move {
                        if let Some(answer) = answer(&query, &policy, false).await {
                            let _ = udp.send_to(&answer, from).await;
                        }
                        drop(permit);
                    });
                }
                accepted = tcp.accept() => {
                    let Ok((mut stream, _)) = accepted else {
                        warn!("couldn't accept a DNS connection");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    let Ok(permit) = limit.clone().try_acquire_owned() else { continue };
                    let policy = policy.clone();
                    tokio::spawn(async move {
                        while let Ok(Ok(query)) = timeout(ANSWER_WITHIN, read_tcp(&mut stream)).await {
                            let Some(answer) = answer(&query, &policy, true).await else { break };
                            if write_tcp(&mut stream, &answer).await.is_err() {
                                break;
                            }
                        }
                        drop(permit);
                    });
                }
            }
        }
    });
    Ok(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(name: &str) -> Vec<u8> {
        let mut query = vec![0xab, 0xcd, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            query.push(label.len() as u8);
            query.extend(label.bytes());
        }
        query.extend([0, 0, 1, 0, 1]);
        query
    }

    #[test]
    fn test_question() {
        let query = query("WWW.Example.com");
        let (name, end) = question(&query).unwrap();
        assert_eq!((name.as_str(), end), ("www.example.com", query.len()));
        for length in 0..query.len() {
            assert_eq!(question(&query[..length]), None);
        }
        let mut pointer = query.clone();
        pointer[12] = 0xc0;
        assert_eq!(question(&pointer), None);
    }

    #[test]
    fn test_max_udp() {
        let mut query = query("example.com");
        let end = query.len();
        assert_eq!(max_udp(&query, end), 512);
        let short = too_long(&query, end);
        assert_eq!(
            (short.len(), short[2] & 0x82, short[3] & 0xf),
            (end, 0x82, 0)
        );
        query[11] = 1;
        query.extend([0, 0, 41, 0x04, 0xd0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(max_udp(&query, end), 1232);
        assert_eq!(too_long(&query, end)[11], 0);
    }

    #[test]
    fn test_is_below() {
        assert!(is_below("example.com", "example.com"));
        assert!(is_below("a.b.example.com", "example.com"));
        assert!(!is_below("badexample.com", "example.com"));
        assert!(!is_below("com", "example.com"));
    }

    #[tokio::test]
    async fn test_blocks_and_forwards() {
        let upstream = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let SocketAddr::V4(server) = upstream.local_addr().unwrap() else {
            unreachable!()
        };
        tokio::spawn(async move {
            let mut buffer = [0; 512];
            while let Ok((length, from)) = upstream.recv_from(&mut buffer).await {
                buffer[2] |= 0x80;
                upstream.send_to(&buffer[..length], from).await.unwrap();
            }
        });
        let policy = SharedPolicy::new(Mutex::new(Policy {
            sites: vec!["example.com".to_string()],
            upstream: Some(Upstream::Plain(Servers {
                addresses: vec![server],
                interface: None,
            })),
        }));
        let stop = CancellationToken::new();
        let address = serve("127.0.0.1:0".parse().unwrap(), policy.clone(), stop.clone())
            .await
            .unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client.connect(address).await.unwrap();
        let ask = async |name: &str| {
            client.send(&query(name)).await.unwrap();
            let mut answer = [0; 512];
            let length = client.recv(&mut answer).await.unwrap();
            assert_eq!(&answer[..2], [0xab, 0xcd]);
            assert_eq!(length, query(name).len());
            assert_eq!(answer[2] & 0x80, 0x80);
            answer[3] & 0xf
        };
        assert_eq!(ask("example.org").await, 0);
        assert_eq!(ask("ads.Example.com").await, NO_SUCH_NAME);
        assert_eq!(ask("mask.icloud.com").await, NO_SUCH_NAME);
        policy.lock().unwrap().upstream = None;
        assert_eq!(ask("example.org").await, SERVER_FAILURE);

        let mut stream = TcpStream::connect(address).await.unwrap();
        write_tcp(&mut stream, &query("example.com")).await.unwrap();
        assert_eq!(read_tcp(&mut stream).await.unwrap()[3] & 0xf, NO_SUCH_NAME);
        stop.cancel();
    }
}
