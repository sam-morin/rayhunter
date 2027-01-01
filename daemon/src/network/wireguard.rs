//! WireGuard config files, as VPN providers hand them out

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

const DEFAULT_PORT: u16 = 51820;
/// Fits into the 1428 bytes that some mobile networks allow
const DEFAULT_MTU: u16 = 1360;

/// A server to connect to
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Server {
    /// Name or address
    pub host: String,
    pub port: u16,
    /// Base64
    pub public_key: String,
    /// Such as "New York", if that's known
    pub name: Option<String>,
}

/// Who we are to the provider. There's no `Debug`, as the keys are secret.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    pub private_key: String,
    pub preshared_key: Option<String>,
    pub address: Ipv4Addr,
    pub dns: Vec<Ipv4Addr>,
    pub mtu: u16,
}

/// Decodes a key of 32 bytes.
pub fn decode_key(text: &str) -> Option<[u8; 32]> {
    let text = text.strip_suffix('=').filter(|text| text.len() == 43)?;
    let mut key = Vec::with_capacity(33);
    let (mut bits, mut count) = (0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            key.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    key.try_into().ok()
}

pub fn is_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() < 254
        && !host.starts_with(['-', '.'])
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.')
}

/// Reads the file, or tells what's wrong with it. IPv6 is ignored, as the
/// tunnel only carries IPv4.
pub fn parse(text: &str) -> Result<(Identity, Server), String> {
    let mut section = String::new();
    let (mut private_key, mut preshared_key, mut public_key) = (None, None, None);
    let (mut address, mut endpoint, mut dns, mut mtu) = (None, None, vec![], DEFAULT_MTU);
    let (mut peers, mut name) = (0, None);
    for line in text.lines() {
        let (line, comment) = line.split_once('#').unwrap_or((line, ""));
        let (line, comment) = (line.trim(), comment.trim());
        // Proton VPN puts the name of the server there
        let is_name = section == "[peer]" && line.is_empty() && !comment.is_empty();
        if is_name && !comment.contains('=') && name.is_none() {
            name = Some(comment.chars().take(40).collect::<String>());
        }
        if line.starts_with('[') {
            section = line.to_ascii_lowercase();
            peers += (section == "[peer]") as usize;
            continue;
        }
        let Some((field, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let key = || {
            decode_key(value)
                .map(|_| value.to_string())
                .ok_or(format!("{} isn't a valid key", field.trim()))
        };
        match (section.as_str(), field.trim().to_ascii_lowercase().as_str()) {
            ("[interface]", "privatekey") => private_key = Some(key()?),
            ("[interface]", "address") => {
                let mut all = value.split(',');
                address = address
                    .or(all
                        .find_map(|part| part.trim().split('/').next()?.parse::<Ipv4Addr>().ok()));
            }
            ("[interface]", "dns") => {
                dns.extend(
                    value
                        .split(',')
                        .filter_map(|part| part.trim().parse::<Ipv4Addr>().ok()),
                );
            }
            ("[interface]", "mtu") => {
                let given: u16 = value.parse().map_err(|_| "the MTU isn't a number")?;
                mtu = given.clamp(1280, DEFAULT_MTU);
            }
            ("[peer]", "publickey") => public_key = Some(key()?),
            ("[peer]", "presharedkey") => preshared_key = Some(key()?),
            ("[peer]", "endpoint") => endpoint = Some(value.to_string()),
            _ => {}
        }
    }
    if peers != 1 {
        return Err("the file must have one server".to_string());
    }
    let endpoint = endpoint.ok_or("the server's address is missing")?;
    let (host, port) = match endpoint.rsplit_once(':') {
        Some((host, port)) => (
            host.to_string(),
            port.parse().map_err(|_| "the server's port is wrong")?,
        ),
        None => (endpoint, DEFAULT_PORT),
    };
    if !is_host(&host) || port == 0 {
        return Err("the server's address is wrong".to_string());
    }
    dns.truncate(3);
    let identity = Identity {
        private_key: private_key.ok_or("the private key is missing")?,
        preshared_key,
        address: address.ok_or("your IPv4 address in the VPN is missing")?,
        dns,
        mtu,
    };
    let server = Server {
        host,
        port,
        public_key: public_key.ok_or("the server's public key is missing")?,
        name,
    };
    Ok((identity, server))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    fn file() -> String {
        format!(
            "[Interface]\r\nAddress = fd00::2/64, 10.14.0.2/16\r\nPrivateKey = {KEY}\r\n\
             DNS = 162.252.172.57, 149.154.159.92\r\n\r\n[Peer]\r\nPublicKey={KEY}\r\n\
             AllowedIPs = 0.0.0.0/0\r\nEndpoint = us-nyc.prod.surfshark.com:51820 # home\r\n"
        )
    }

    #[test]
    fn test_parse() {
        let (identity, server) = parse(&file()).unwrap();
        assert_eq!(identity.address, Ipv4Addr::new(10, 14, 0, 2));
        assert_eq!(identity.dns.len(), 2);
        assert_eq!(identity.mtu, DEFAULT_MTU);
        assert_eq!(server.host, "us-nyc.prod.surfshark.com");
        assert_eq!(server.port, 51820);
        assert!(parse("client\nremote example.com 1194").is_err());
        assert!(parse(&file().replace("PrivateKey", "Key")).is_err());
        assert!(parse(&file().replace("us-nyc", "a;reboot;")).is_err());
        assert!(parse(&file().replace(KEY, "short=")).is_err());
    }

    #[test]
    fn test_proton() {
        let file = format!(
            "[Interface]\n# Key for orbic\n# NAT-PMP (Port Forwarding) = off\n\
             PrivateKey = {KEY}\nAddress = 10.2.0.2/32, 2a07:b944::2:2/128\n\
             DNS = 10.2.0.1, 2a07:b944::2:1\n\n[Peer]\n# US-NY#123\nPublicKey = {KEY}\n\
             AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = 203.0.113.7:51820\n"
        );
        let (identity, server) = parse(&file).unwrap();
        assert_eq!(server.name.as_deref(), Some("US-NY#123"));
        assert_eq!(server.host, "203.0.113.7");
        assert_eq!(identity.address, Ipv4Addr::new(10, 2, 0, 2));
        assert_eq!(identity.dns, [Ipv4Addr::new(10, 2, 0, 1)]);
    }

    #[test]
    fn test_decode_key() {
        let key: Vec<u8> = (0..32).collect();
        assert_eq!(decode_key(KEY).unwrap().to_vec(), key);
        assert_eq!(decode_key(&KEY.replace('A', "*")), None);
        assert_eq!(decode_key(""), None);
    }
}
