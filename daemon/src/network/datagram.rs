//! UDP in IPv4 packets, to send one tunnel through another
#![cfg_attr(not(feature = "vpn"), allow(dead_code))]

use std::net::SocketAddrV4;

const IP: usize = 20;
const UDP: usize = 8;
/// What a tunnel in a tunnel takes away from each packet: both headers, and
/// WireGuard's own 32 bytes
pub const TUNNEL_OVERHEAD: u16 = (IP + UDP) as u16 + 32;

/// The sum that IP and UDP protect their content with
fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u32;
    for part in parts {
        // only the last part may have an odd length
        for two in part.chunks(2) {
            sum += u16::from_be_bytes([two[0], two.get(1).copied().unwrap_or(0)]) as u32;
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Writes the packet to `out`. Returns None if it doesn't fit.
pub fn wrap<'a>(
    from: SocketAddrV4,
    to: SocketAddrV4,
    id: u16,
    content: &[u8],
    out: &'a mut [u8],
) -> Option<&'a [u8]> {
    let length = IP + UDP + content.len();
    let packet = out.get_mut(..length)?;
    let total = u16::try_from(length).ok()?.to_be_bytes();
    let udp_length = ((UDP + content.len()) as u16).to_be_bytes();
    packet[..IP + UDP].fill(0);
    packet[0] = 0x45;
    packet[2..4].copy_from_slice(&total);
    packet[4..6].copy_from_slice(&id.to_be_bytes());
    packet[8] = 64;
    packet[9] = 17;
    packet[12..16].copy_from_slice(&from.ip().octets());
    packet[16..20].copy_from_slice(&to.ip().octets());
    let sum = checksum(&[&packet[..IP]]);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());

    packet[20..22].copy_from_slice(&from.port().to_be_bytes());
    packet[22..24].copy_from_slice(&to.port().to_be_bytes());
    packet[24..26].copy_from_slice(&udp_length);
    packet[IP + UDP..].copy_from_slice(content);
    let sum = checksum(&[&packet[12..20], &[0, 17], &udp_length, &packet[IP..]]);
    // 0 would mean that there's none
    let sum = if sum == 0 { 0xffff } else { sum };
    packet[26..28].copy_from_slice(&sum.to_be_bytes());
    Some(packet)
}

/// Returns the content, if it's a whole packet with these addresses. WireGuard
/// notices damage by itself.
pub fn unwrap(from: SocketAddrV4, to: SocketAddrV4, packet: &[u8]) -> Option<&[u8]> {
    let header = (*packet.first()? & 15) as usize * 4;
    let total = u16::from_be_bytes([*packet.get(2)?, *packet.get(3)?]) as usize;
    if packet[0] >> 4 != 4 || header < IP || total < header + UDP {
        return None;
    }
    let (ip, udp) = packet.get(..total)?.split_at(header);
    let is_fragment = u16::from_be_bytes([ip[6], ip[7]]) & 0x3fff != 0;
    let port = |i: usize| u16::from_be_bytes([udp[i], udp[i + 1]]);
    let is_ours = ip[9] == 17
        && ip[12..16] == from.ip().octets()
        && ip[16..20] == to.ip().octets()
        && port(0) == from.port()
        && port(2) == to.port();
    if is_fragment || !is_ours {
        return None;
    }
    udp.get(UDP..port(4) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrap() {
        let from: SocketAddrV4 = "10.2.0.2:20001".parse().unwrap();
        let to: SocketAddrV4 = "192.0.2.1:51820".parse().unwrap();
        let mut out = [0xaa; 100];
        for content in [&b"hello"[..], b"", b"even"] {
            let packet = wrap(from, to, 7, content, &mut out).unwrap().to_vec();
            assert_eq!(packet.len(), 28 + content.len());
            // both sums are right if everything with them adds up to nothing
            assert_eq!(checksum(&[&packet[..20]]), 0);
            let length = &packet[24..26];
            assert_eq!(
                checksum(&[&packet[12..20], &[0, 17], length, &packet[20..]]),
                0
            );
            assert_eq!(unwrap(from, to, &packet), Some(content));
            assert_eq!(unwrap(to, from, &packet), None);
            for end in 0..packet.len() {
                assert_eq!(unwrap(from, to, &packet[..end]), None);
            }
            let mut fragment = packet.clone();
            fragment[6] = 0x20;
            assert_eq!(unwrap(from, to, &fragment), None);
            let mut wrong_length = packet.clone();
            wrong_length[25] = 200;
            assert_eq!(unwrap(from, to, &wrong_length), None);
        }
        assert_eq!(wrap(from, to, 7, &[0; 73], &mut out), None);
    }

    #[test]
    fn test_known_checksum() {
        // the example that's often used for IP headers
        let header = [
            0x45, 0, 0, 0x73, 0, 0, 0x40, 0, 0x40, 0x11, 0, 0, 0xc0, 0xa8, 0, 1, 0xc0, 0xa8, 0,
            0xc7,
        ];
        assert_eq!(checksum(&[&header]), 0xb861);
    }
}
