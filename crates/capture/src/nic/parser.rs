use crate::redir::sni::extract_tls_sni;
use crate::types::PacketData;
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicU64, Ordering};

static PACKET_ID_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct ParsedTransport {
    pub packet: PacketData,
    pub tcp_syn: bool,
    pub tcp_fin: bool,
    pub tcp_rst: bool,
}

/// Locate the IPv4/IPv6 network header offset given a pcap DLT link type (or heuristic when None).
pub fn find_ip_offset(raw: &[u8], link_type: Option<u16>) -> Option<(usize, u8)> {
    if raw.is_empty() {
        return None;
    }
    match link_type {
        // DLT_EN10MB (Ethernet)
        Some(1) => parse_ethernet_ip_offset(raw),
        // DLT_NULL (BSD loopback, 4-byte family header) / DLT_LOOP (108)
        Some(0 | 108) => {
            if raw.len() < 4 {
                return None;
            }
            let ver = raw.get(4).map(|b| b >> 4)?;
            if ver == 4 || ver == 6 {
                Some((4, ver))
            } else {
                None
            }
        }
        // DLT_RAW (101 or 12), DLT_IPV4 (228), DLT_IPV6 (229) — TUN/VPN interfaces!
        Some(101 | 12 | 228 | 229) => {
            let ver = raw[0] >> 4;
            if ver == 4 || ver == 6 {
                Some((0, ver))
            } else {
                None
            }
        }
        // DLT_LINUX_SLL (113, 16-byte header)
        Some(113) => {
            if raw.len() < 16 {
                return None;
            }
            let proto = u16::from_be_bytes([raw[14], raw[15]]);
            match proto {
                0x0800 => Some((16, 4)),
                0x86dd => Some((16, 6)),
                _ => None,
            }
        }
        // DLT_LINUX_SLL2 (276, 20-byte header)
        Some(276) => {
            if raw.len() < 20 {
                return None;
            }
            let proto = u16::from_be_bytes([raw[0], raw[1]]);
            match proto {
                0x0800 => Some((20, 4)),
                0x86dd => Some((20, 6)),
                _ => None,
            }
        }
        _ => {
            // Heuristic fallback
            if let Some(res) = parse_ethernet_ip_offset(raw) {
                return Some(res);
            }
            let v0 = raw[0] >> 4;
            if (v0 == 4 && raw.len() >= 20) || (v0 == 6 && raw.len() >= 40) {
                return Some((0, v0));
            }
            if raw.len() >= 24 {
                let v4 = raw[4] >> 4;
                if v4 == 4 || v4 == 6 {
                    return Some((4, v4));
                }
            }
            None
        }
    }
}

fn parse_ethernet_ip_offset(raw: &[u8]) -> Option<(usize, u8)> {
    if raw.len() < 14 {
        return None;
    }
    let mut off = 12usize;
    let mut eth_type = u16::from_be_bytes([raw[off], raw[off + 1]]);
    off += 2;
    // Strip 802.1Q / QinQ VLAN tags
    while (eth_type == 0x8100 || eth_type == 0x88a8) && raw.len() >= off + 4 {
        eth_type = u16::from_be_bytes([raw[off + 2], raw[off + 3]]);
        off += 4;
    }
    match eth_type {
        0x0800 => Some((off, 4)),
        0x86dd => Some((off, 6)),
        _ => None,
    }
}

/// Parse a raw link-layer frame into `PacketData` (TCP/UDP/ICMP/etc).
pub fn parse_frame_packet(
    raw: &[u8],
    link_type: u16,
    timestamp: DateTime<Utc>,
    orig_len: usize,
) -> Option<ParsedTransport> {
    let (ip_off, ip_ver) = find_ip_offset(raw, Some(link_type))?;

    let (src_ip, dst_ip, next_proto, l4_off, ip_end) = match ip_ver {
        4 => {
            if raw.len() < ip_off + 20 {
                return None;
            }
            let ihl = ((raw[ip_off] & 0x0f) as usize) * 4;
            if ihl < 20 || raw.len() < ip_off + ihl {
                return None;
            }
            let total_len = u16::from_be_bytes([raw[ip_off + 2], raw[ip_off + 3]]) as usize;
            let end = if total_len >= ihl {
                (ip_off + total_len).min(raw.len())
            } else {
                raw.len()
            };
            let proto = raw[ip_off + 9];
            let src = Ipv4Addr::new(
                raw[ip_off + 12],
                raw[ip_off + 13],
                raw[ip_off + 14],
                raw[ip_off + 15],
            )
            .to_string();
            let dst = Ipv4Addr::new(
                raw[ip_off + 16],
                raw[ip_off + 17],
                raw[ip_off + 18],
                raw[ip_off + 19],
            )
            .to_string();
            (src, dst, proto, ip_off + ihl, end)
        }
        6 => {
            if raw.len() < ip_off + 40 {
                return None;
            }
            let payload_len = u16::from_be_bytes([raw[ip_off + 4], raw[ip_off + 5]]) as usize;
            let end = (ip_off + 40 + payload_len).min(raw.len());
            let mut next_hdr = raw[ip_off + 6];
            let mut cur = ip_off + 40;
            // Skip IPv6 extension headers (Hop-by-Hop=0, Routing=43, Fragment=44, DestOpts=60)
            for _ in 0..6 {
                match next_hdr {
                    0 | 43 | 60 => {
                        if cur + 2 > end {
                            break;
                        }
                        next_hdr = raw[cur];
                        let ext_len = (raw[cur + 1] as usize + 1) * 8;
                        cur = cur.saturating_add(ext_len);
                    }
                    44 => {
                        if cur + 8 > end {
                            break;
                        }
                        next_hdr = raw[cur];
                        cur += 8;
                    }
                    _ => break,
                }
            }
            let mut s = [0u8; 16];
            let mut d = [0u8; 16];
            s.copy_from_slice(&raw[ip_off + 8..ip_off + 24]);
            d.copy_from_slice(&raw[ip_off + 24..ip_off + 40]);
            (
                Ipv6Addr::from(s).to_string(),
                Ipv6Addr::from(d).to_string(),
                next_hdr,
                cur,
                end,
            )
        }
        _ => return None,
    };

    let (protocol, src_port, dst_port, payload_off, payload_size, seq, tcp_syn, tcp_fin, tcp_rst) =
        match next_proto {
            // TCP
            6 => {
                if l4_off + 20 > raw.len() {
                    return None;
                }
                let sp = u16::from_be_bytes([raw[l4_off], raw[l4_off + 1]]);
                let dp = u16::from_be_bytes([raw[l4_off + 2], raw[l4_off + 3]]);
                let seq = u32::from_be_bytes([
                    raw[l4_off + 4],
                    raw[l4_off + 5],
                    raw[l4_off + 6],
                    raw[l4_off + 7],
                ]);
                let data_off = ((raw[l4_off + 12] >> 4) as usize) * 4;
                if data_off < 20 || l4_off + data_off > raw.len() {
                    return None;
                }
                let flags = raw[l4_off + 13];
                let syn = (flags & 0x02) != 0;
                let fin = (flags & 0x01) != 0;
                let rst = (flags & 0x04) != 0;
                let p_off = l4_off + data_off;
                let p_size = ip_end.saturating_sub(p_off);
                ("TCP".to_owned(), sp, dp, p_off, p_size, seq, syn, fin, rst)
            }
            // UDP
            17 => {
                if l4_off + 8 > raw.len() {
                    return None;
                }
                let sp = u16::from_be_bytes([raw[l4_off], raw[l4_off + 1]]);
                let dp = u16::from_be_bytes([raw[l4_off + 2], raw[l4_off + 3]]);
                let udp_len = u16::from_be_bytes([raw[l4_off + 4], raw[l4_off + 5]]) as usize;
                let p_off = l4_off + 8;
                let avail = ip_end.saturating_sub(p_off);
                let p_size = if udp_len >= 8 {
                    (udp_len - 8).min(avail)
                } else {
                    avail
                };
                (
                    "UDP".to_owned(),
                    sp,
                    dp,
                    p_off,
                    p_size,
                    0,
                    false,
                    false,
                    false,
                )
            }
            _ => return None,
        };

    let mut headers = BTreeMap::new();
    if payload_size > 0 && payload_off + payload_size <= raw.len() {
        let payload = &raw[payload_off..payload_off + payload_size];
        if let Some(http_summary) = sniff_http_line(payload) {
            headers.insert("http".into(), http_summary);
        } else if let Some(sni) = extract_tls_sni(payload) {
            headers.insert("tls.sni".into(), sni);
        } else if protocol == "UDP" && (src_port == 53 || dst_port == 53) {
            if let Some(qname) = sniff_dns_query(payload) {
                headers.insert("dns".into(), qname);
            }
        } else if protocol == "UDP"
            && (src_port == 443 || dst_port == 443)
            && (payload[0] & 0x80) != 0
        {
            headers.insert("quic".into(), "QUIC Long Header".into());
        }
    }

    let id_seq = PACKET_ID_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let pkt = PacketData {
        id: format!("pkt-{id_seq}"),
        capture_seq: id_seq,
        timestamp,
        src_ip,
        dst_ip,
        src_port,
        dst_port,
        protocol,
        direction: String::new(),
        payload_size,
        length: orig_len.max(raw.len()),
        headers,
        link_type: Some(link_type),
        seq,
        stream_start: false,
        file_offset: 0,
        cap_len: raw.len(),
        payload_off,
        payload: String::new(),
        raw_hex: String::new(),
        frame: raw.to_vec(),
    };

    Some(ParsedTransport {
        packet: pkt,
        tcp_syn,
        tcp_fin,
        tcp_rst,
    })
}

fn sniff_http_line(payload: &[u8]) -> Option<String> {
    const PREFIXES: &[&[u8]] = &[
        b"GET ",
        b"POST ",
        b"PUT ",
        b"DELETE ",
        b"HEAD ",
        b"OPTIONS ",
        b"PATCH ",
        b"HTTP/1.",
    ];
    if !PREFIXES.iter().any(|p| payload.starts_with(p)) {
        return None;
    }
    let sample = &payload[..payload.len().min(256)];
    let end = sample
        .iter()
        .position(|&b| b == b'\r' || b == b'\n')
        .unwrap_or(sample.len());
    let line = std::str::from_utf8(&sample[..end]).ok()?.trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_owned())
    }
}

fn sniff_dns_query(payload: &[u8]) -> Option<String> {
    if payload.len() < 13 {
        return None;
    }
    let qdcount = u16::from_be_bytes([payload[4], payload[5]]);
    if qdcount == 0 {
        return None;
    }
    let mut pos = 12usize;
    let mut labels = Vec::new();
    while pos < payload.len() {
        let len = payload[pos] as usize;
        pos += 1;
        if len == 0 {
            break;
        }
        if len > 63 || pos + len > payload.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&payload[pos..pos + len]).into_owned());
        pos += len;
    }
    if labels.is_empty() {
        None
    } else {
        Some(format!("DNS {}", labels.join(".")))
    }
}
