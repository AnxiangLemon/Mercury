#[derive(Debug, Clone, Default)]
pub struct ClientHelloInfo {
    pub sni: Option<String>,
    pub alpn: Vec<Vec<u8>>,
}

/// Extract SNI hostname and offered ALPN protocols from a raw TLS ClientHello record.
pub fn extract_tls_client_hello(data: &[u8]) -> Option<ClientHelloInfo> {
    // TLS record header: type(1)=0x16, version(2)=0x03xx, length(2)
    if data.len() < 5 || data[0] != 0x16 || data[1] != 0x03 {
        return None;
    }
    let rec_len = u16::from_be_bytes([data[3], data[4]]) as usize;
    let payload = data.get(5..5 + rec_len.min(data.len() - 5))?;

    // Handshake header: type(1)=0x01 (ClientHello), length(3)
    if payload.len() < 4 || payload[0] != 0x01 {
        return None;
    }
    let mut pos = 4usize;
    // client_version(2) + random(32)
    pos += 34;
    if pos >= payload.len() {
        return None;
    }
    // session_id
    let sid_len = *payload.get(pos)? as usize;
    pos += 1 + sid_len;
    // cipher_suites
    let cs_len = u16::from_be_bytes([*payload.get(pos)?, *payload.get(pos + 1)?]) as usize;
    pos += 2 + cs_len;
    // compression_methods
    let cm_len = *payload.get(pos)? as usize;
    pos += 1 + cm_len;
    if pos + 2 > payload.len() {
        return Some(ClientHelloInfo::default());
    }
    let ext_total = u16::from_be_bytes([payload[pos], payload[pos + 1]]) as usize;
    pos += 2;
    let ext_end = (pos + ext_total).min(payload.len());

    let mut info = ClientHelloInfo::default();

    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([payload[pos], payload[pos + 1]]);
        let ext_len = u16::from_be_bytes([payload[pos + 2], payload[pos + 3]]) as usize;
        pos += 4;
        if pos + ext_len > ext_end {
            break;
        }
        let ext = &payload[pos..pos + ext_len];
        match ext_type {
            0x0000 => {
                // server_name extension
                if ext.len() >= 5 {
                    let list_len = u16::from_be_bytes([ext[0], ext[1]]) as usize;
                    let mut epos = 2usize;
                    let list_end = (2 + list_len).min(ext.len());
                    while epos + 3 <= list_end {
                        let name_type = ext[epos];
                        let name_len = u16::from_be_bytes([ext[epos + 1], ext[epos + 2]]) as usize;
                        epos += 3;
                        if epos + name_len > list_end {
                            break;
                        }
                        if name_type == 0x00
                            && info.sni.is_none()
                            && let Ok(s) = std::str::from_utf8(&ext[epos..epos + name_len])
                        {
                            let trimmed = s.trim();
                            if !trimmed.is_empty() {
                                info.sni = Some(trimmed.to_owned());
                            }
                        }
                        epos += name_len;
                    }
                }
            }
            0x0010 if ext.len() >= 3 => {
                // ALPN extension
                let list_len = u16::from_be_bytes([ext[0], ext[1]]) as usize;
                let mut apos = 2usize;
                let list_end = (2 + list_len).min(ext.len());
                while apos < list_end {
                    let proto_len = ext[apos] as usize;
                    apos += 1;
                    if proto_len == 0 || apos + proto_len > list_end {
                        break;
                    }
                    info.alpn.push(ext[apos..apos + proto_len].to_vec());
                    apos += proto_len;
                }
            }
            _ => {}
        }
        pos += ext_len;
    }
    Some(info)
}

/// Extract SNI hostname from a raw TLS ClientHello record.
pub fn extract_tls_sni(data: &[u8]) -> Option<String> {
    extract_tls_client_hello(data).and_then(|i| i.sni)
}

/// Extract the `Host` header value from a plain HTTP/1.x request head.
pub fn extract_http_host(data: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(&data[..data.len().min(4096)]).ok()?;
    for line in text.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("host")
        {
            let h = v.trim();
            if !h.is_empty() {
                return Some(h.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tls_sni_and_alpn_from_client_hello() {
        let host = b"api.example.com";
        let mut sni_ext = Vec::new();
        let entry_len = (1 + 2 + host.len()) as u16;
        sni_ext.extend_from_slice(&entry_len.to_be_bytes());
        sni_ext.push(0); // host_name
        sni_ext.extend_from_slice(&(host.len() as u16).to_be_bytes());
        sni_ext.extend_from_slice(host);

        let alpn_list = b"\x02h2\x08http/1.1";
        let mut alpn_ext = Vec::new();
        alpn_ext.extend_from_slice(&(alpn_list.len() as u16).to_be_bytes());
        alpn_ext.extend_from_slice(alpn_list);

        let mut exts = Vec::new();
        exts.extend_from_slice(&0u16.to_be_bytes());
        exts.extend_from_slice(&(sni_ext.len() as u16).to_be_bytes());
        exts.extend_from_slice(&sni_ext);
        exts.extend_from_slice(&0x0010u16.to_be_bytes());
        exts.extend_from_slice(&(alpn_ext.len() as u16).to_be_bytes());
        exts.extend_from_slice(&alpn_ext);

        let mut ch = Vec::new();
        ch.extend_from_slice(&[0x03, 0x03]); // TLS 1.2
        ch.extend_from_slice(&[0u8; 32]); // random
        ch.push(0); // session_id len
        ch.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]); // cipher suites
        ch.extend_from_slice(&[0x01, 0x00]); // compression
        ch.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        ch.extend_from_slice(&exts);

        let mut hs = vec![0x01, 0x00];
        hs.extend_from_slice(&(ch.len() as u16).to_be_bytes());
        hs.extend_from_slice(&ch);

        let mut rec = vec![0x16, 0x03, 0x01];
        rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
        rec.extend_from_slice(&hs);

        let info = extract_tls_client_hello(&rec).unwrap();
        assert_eq!(info.sni.as_deref(), Some("api.example.com"));
        assert_eq!(info.alpn, vec![b"h2".to_vec(), b"http/1.1".to_vec()]);
    }

    #[test]
    fn parses_http_host_header() {
        let raw = b"GET /hello HTTP/1.1\r\nHost: example.org:8080\r\nUser-Agent: test\r\n\r\n";
        assert_eq!(extract_http_host(raw).as_deref(), Some("example.org:8080"));
    }
}
