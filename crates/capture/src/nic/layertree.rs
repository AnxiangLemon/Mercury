use crate::nic::parser::find_ip_offset;
use crate::redir::sni::extract_tls_sni;
use crate::types::{LayerField, LayerInfo};
use std::net::{Ipv4Addr, Ipv6Addr};

fn field(base: usize, rel: usize, len: usize, label: &str, value: impl Into<String>) -> LayerField {
    LayerField {
        label: label.to_owned(),
        value: value.into(),
        offset: base + rel,
        length: len,
    }
}

fn format_mac(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Build an exact-offset L2–L7 protocol layer tree for `ProtocolTree.vue` + `HexRangeViewer.vue`.
pub fn build_frame_layers(raw: &[u8], link_type: Option<u16>) -> Vec<LayerInfo> {
    if raw.is_empty() {
        return Vec::new();
    }
    let mut layers = Vec::new();

    // L2 Link Layer
    match link_type {
        Some(1) if raw.len() >= 14 => {
            let dst = format_mac(&raw[0..6]);
            let src = format_mac(&raw[6..12]);
            let eth_type = u16::from_be_bytes([raw[12], raw[13]]);
            layers.push(LayerInfo {
                proto: "Ethernet".into(),
                summary: format!("Ethernet {src} → {dst} type=0x{eth_type:04x}"),
                offset: 0,
                length: 14,
                fields: vec![
                    field(0, 0, 6, "Dst", dst),
                    field(0, 6, 6, "Src", src),
                    field(0, 12, 2, "Type", format!("0x{eth_type:04x}")),
                ],
            });
            // Optional VLAN tag
            if (eth_type == 0x8100 || eth_type == 0x88a8) && raw.len() >= 18 {
                let tci = u16::from_be_bytes([raw[14], raw[15]]);
                let vlan_id = tci & 0x0fff;
                let inner_type = u16::from_be_bytes([raw[16], raw[17]]);
                layers.push(LayerInfo {
                    proto: "802.1Q VLAN".into(),
                    summary: format!("VLAN id={vlan_id} type=0x{inner_type:04x}"),
                    offset: 14,
                    length: 4,
                    fields: vec![
                        field(14, 0, 2, "TCI / VLAN ID", format!("{vlan_id}")),
                        field(14, 2, 2, "EtherType", format!("0x{inner_type:04x}")),
                    ],
                });
            }
        }
        Some(0 | 108) if raw.len() >= 4 => {
            let fam = u32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]);
            layers.push(LayerInfo {
                proto: "Loopback".into(),
                summary: format!("Null/Loopback family={fam}"),
                offset: 0,
                length: 4,
                fields: vec![field(0, 0, 4, "Family", format!("{fam}"))],
            });
        }
        Some(113) if raw.len() >= 16 => {
            let proto = u16::from_be_bytes([raw[14], raw[15]]);
            layers.push(LayerInfo {
                proto: "Linux SLL".into(),
                summary: format!("Linux cooked capture proto=0x{proto:04x}"),
                offset: 0,
                length: 16,
                fields: vec![field(0, 14, 2, "Protocol", format!("0x{proto:04x}"))],
            });
        }
        _ => {}
    }

    let Some((ip_off, ip_ver)) = find_ip_offset(raw, link_type) else {
        return layers;
    };

    // L3 Network Layer
    let (next_proto, l4_off, ip_end) = match ip_ver {
        4 if raw.len() >= ip_off + 20 => {
            let ihl = ((raw[ip_off] & 0x0f) as usize) * 4;
            if ihl < 20 || raw.len() < ip_off + ihl {
                return layers;
            }
            let tos = raw[ip_off + 1];
            let total_len = u16::from_be_bytes([raw[ip_off + 2], raw[ip_off + 3]]);
            let id = u16::from_be_bytes([raw[ip_off + 4], raw[ip_off + 5]]);
            let frag = u16::from_be_bytes([raw[ip_off + 6], raw[ip_off + 7]]);
            let ttl = raw[ip_off + 8];
            let proto = raw[ip_off + 9];
            let cksum = u16::from_be_bytes([raw[ip_off + 10], raw[ip_off + 11]]);
            let src = Ipv4Addr::new(
                raw[ip_off + 12],
                raw[ip_off + 13],
                raw[ip_off + 14],
                raw[ip_off + 15],
            );
            let dst = Ipv4Addr::new(
                raw[ip_off + 16],
                raw[ip_off + 17],
                raw[ip_off + 18],
                raw[ip_off + 19],
            );
            let proto_name = ip_proto_name(proto);
            layers.push(LayerInfo {
                proto: "IPv4".into(),
                summary: format!("IPv4 {src} → {dst} proto={proto_name} ttl={ttl}"),
                offset: ip_off,
                length: ihl,
                fields: vec![
                    field(ip_off, 0, 1, "Version/IHL", format!("4 / {}", ihl / 4)),
                    field(ip_off, 1, 1, "DSCP/ECN", format!("0x{tos:02x}")),
                    field(ip_off, 2, 2, "Total Length", format!("{total_len}")),
                    field(ip_off, 4, 2, "Identification", format!("0x{id:04x}")),
                    field(ip_off, 6, 2, "Flags/Frag", format!("0x{frag:04x}")),
                    field(ip_off, 8, 1, "TTL", format!("{ttl}")),
                    field(ip_off, 9, 1, "Protocol", proto_name),
                    field(ip_off, 10, 2, "Checksum", format!("0x{cksum:04x}")),
                    field(ip_off, 12, 4, "Src", src.to_string()),
                    field(ip_off, 16, 4, "Dst", dst.to_string()),
                ],
            });
            let end = if (total_len as usize) >= ihl {
                (ip_off + total_len as usize).min(raw.len())
            } else {
                raw.len()
            };
            (proto, ip_off + ihl, end)
        }
        6 if raw.len() >= ip_off + 40 => {
            let payload_len = u16::from_be_bytes([raw[ip_off + 4], raw[ip_off + 5]]);
            let next_hdr = raw[ip_off + 6];
            let hop_limit = raw[ip_off + 7];
            let mut s = [0u8; 16];
            let mut d = [0u8; 16];
            s.copy_from_slice(&raw[ip_off + 8..ip_off + 24]);
            d.copy_from_slice(&raw[ip_off + 24..ip_off + 40]);
            let src = Ipv6Addr::from(s);
            let dst = Ipv6Addr::from(d);
            let next_name = ip_proto_name(next_hdr);
            layers.push(LayerInfo {
                proto: "IPv6".into(),
                summary: format!("IPv6 {src} → {dst} next={next_name} hop={hop_limit}"),
                offset: ip_off,
                length: 40,
                fields: vec![
                    field(ip_off, 0, 4, "Version/Traffic/Flow", "v6"),
                    field(ip_off, 4, 2, "Payload Length", format!("{payload_len}")),
                    field(ip_off, 6, 1, "Next Header", next_name),
                    field(ip_off, 7, 1, "Hop Limit", format!("{hop_limit}")),
                    field(ip_off, 8, 16, "Src", src.to_string()),
                    field(ip_off, 24, 16, "Dst", dst.to_string()),
                ],
            });
            let end = (ip_off + 40 + payload_len as usize).min(raw.len());
            (next_hdr, ip_off + 40, end)
        }
        _ => return layers,
    };

    // L4 Transport Layer
    let payload_off = match next_proto {
        6 if raw.len() >= l4_off + 20 => {
            let sp = u16::from_be_bytes([raw[l4_off], raw[l4_off + 1]]);
            let dp = u16::from_be_bytes([raw[l4_off + 2], raw[l4_off + 3]]);
            let seq = u32::from_be_bytes([
                raw[l4_off + 4],
                raw[l4_off + 5],
                raw[l4_off + 6],
                raw[l4_off + 7],
            ]);
            let ack = u32::from_be_bytes([
                raw[l4_off + 8],
                raw[l4_off + 9],
                raw[l4_off + 10],
                raw[l4_off + 11],
            ]);
            let hdr_len = (((raw[l4_off + 12] >> 4) as usize) * 4).max(20);
            let flags = raw[l4_off + 13];
            let win = u16::from_be_bytes([raw[l4_off + 14], raw[l4_off + 15]]);
            let cksum = u16::from_be_bytes([raw[l4_off + 16], raw[l4_off + 17]]);
            let flags_str = format_tcp_flags(flags);
            let actual_len = hdr_len.min(raw.len() - l4_off);
            layers.push(LayerInfo {
                proto: "TCP".into(),
                summary: format!("TCP {sp} → {dp} [{flags_str}] seq={seq} ack={ack} win={win}"),
                offset: l4_off,
                length: actual_len,
                fields: vec![
                    field(l4_off, 0, 2, "Src Port", format!("{sp}")),
                    field(l4_off, 2, 2, "Dst Port", format!("{dp}")),
                    field(l4_off, 4, 4, "Sequence", format!("{seq}")),
                    field(l4_off, 8, 4, "Ack", format!("{ack}")),
                    field(l4_off, 12, 1, "Header Len", format!("{actual_len} bytes")),
                    field(
                        l4_off,
                        13,
                        1,
                        "Flags",
                        format!("0x{flags:02x} ({flags_str})"),
                    ),
                    field(l4_off, 14, 2, "Window", format!("{win}")),
                    field(l4_off, 16, 2, "Checksum", format!("0x{cksum:04x}")),
                ],
            });
            l4_off + actual_len
        }
        17 if raw.len() >= l4_off + 8 => {
            let sp = u16::from_be_bytes([raw[l4_off], raw[l4_off + 1]]);
            let dp = u16::from_be_bytes([raw[l4_off + 2], raw[l4_off + 3]]);
            let ulen = u16::from_be_bytes([raw[l4_off + 4], raw[l4_off + 5]]);
            let cksum = u16::from_be_bytes([raw[l4_off + 6], raw[l4_off + 7]]);
            layers.push(LayerInfo {
                proto: "UDP".into(),
                summary: format!("UDP {sp} → {dp} len={ulen}"),
                offset: l4_off,
                length: 8,
                fields: vec![
                    field(l4_off, 0, 2, "Src Port", format!("{sp}")),
                    field(l4_off, 2, 2, "Dst Port", format!("{dp}")),
                    field(l4_off, 4, 2, "Length", format!("{ulen}")),
                    field(l4_off, 6, 2, "Checksum", format!("0x{cksum:04x}")),
                ],
            });
            l4_off + 8
        }
        _ => l4_off,
    };

    // L7 Application Payload Layer
    if payload_off < ip_end && ip_end <= raw.len() {
        let payload = &raw[payload_off..ip_end];
        if let Some(sni) = extract_tls_sni(payload) {
            let ver = format!("0x{:02x}{:02x}", payload[1], payload[2]);
            layers.push(LayerInfo {
                proto: "TLS".into(),
                summary: format!("TLS ClientHello SNI={sni} ({} B)", payload.len()),
                offset: payload_off,
                length: payload.len(),
                fields: vec![
                    field(payload_off, 0, 1, "Record Type", "Handshake (22)"),
                    field(payload_off, 1, 2, "Version", ver),
                    field(payload_off, 5, payload.len().saturating_sub(5), "SNI", sni),
                ],
            });
        } else if payload.starts_with(b"HTTP/")
            || payload.starts_with(b"GET ")
            || payload.starts_with(b"POST ")
            || payload.starts_with(b"PUT ")
            || payload.starts_with(b"DELETE ")
        {
            let first = payload
                .split(|&b| b == b'\r' || b == b'\n')
                .next()
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .unwrap_or_default();
            layers.push(LayerInfo {
                proto: "HTTP".into(),
                summary: format!("HTTP {first}"),
                offset: payload_off,
                length: payload.len(),
                fields: vec![field(
                    payload_off,
                    0,
                    first.len().min(payload.len()),
                    "Start Line",
                    first,
                )],
            });
        } else {
            layers.push(LayerInfo {
                proto: "Payload".into(),
                summary: format!("Payload ({} bytes)", payload.len()),
                offset: payload_off,
                length: payload.len(),
                fields: Vec::new(),
            });
        }
    }

    layers
}

fn ip_proto_name(p: u8) -> String {
    match p {
        1 => "ICMP".into(),
        6 => "TCP".into(),
        17 => "UDP".into(),
        58 => "ICMPv6".into(),
        other => format!("{other}"),
    }
}

fn format_tcp_flags(flags: u8) -> String {
    let mut parts = Vec::new();
    if (flags & 0x02) != 0 {
        parts.push("SYN");
    }
    if (flags & 0x10) != 0 {
        parts.push("ACK");
    }
    if (flags & 0x08) != 0 {
        parts.push("PSH");
    }
    if (flags & 0x01) != 0 {
        parts.push("FIN");
    }
    if (flags & 0x04) != 0 {
        parts.push("RST");
    }
    if (flags & 0x20) != 0 {
        parts.push("URG");
    }
    if parts.is_empty() {
        "NONE".into()
    } else {
        parts.join(",")
    }
}
