use crate::redir::sni::ClientHelloInfo;
use rustls::server::Acceptor;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

const PREFIX_LIMIT: usize = 64 * 1024;
const PREFIX_TIMEOUT: Duration = Duration::from_secs(12);
const METHODS: &[&[u8]] = &[
    b"GET ",
    b"POST ",
    b"PUT ",
    b"DELETE ",
    b"HEAD ",
    b"OPTIONS ",
    b"PATCH ",
    b"CONNECT ",
    b"TRACE ",
];

pub(super) fn looks_like_http_method(buf: &[u8]) -> bool {
    METHODS.iter().any(|method| buf.starts_with(method))
}

/// Keep every byte read, including any data beyond the first handshake message.
/// The deadline covers the entire prefix, not an individual read.
pub(super) async fn read_prefix<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<(Vec<u8>, Option<ClientHelloInfo>), String> {
    read_bounded(stream, PREFIX_LIMIT, PREFIX_TIMEOUT).await
}

async fn read_bounded<S: AsyncRead + Unpin>(
    stream: &mut S,
    limit: usize,
    deadline: Duration,
) -> Result<(Vec<u8>, Option<ClientHelloInfo>), String> {
    tokio::time::timeout(deadline, async {
        let mut bytes = Vec::with_capacity(limit.min(4096));
        let mut input = stream.take(limit as u64);
        let mut acceptor = None;
        let mut consumed = 0;
        loop {
            if bytes.len() == limit {
                return Err(format!("协议前缀超过 {limit} 字节限制"));
            }
            let n = input
                .read_buf(&mut bytes)
                .await
                .map_err(|e| format!("读取协议前缀失败: {e}"))?;
            if n == 0 {
                return Err("读取协议前缀时连接提前结束".to_owned());
            }
            if bytes == [0x16] {
                continue;
            }
            if !bytes.starts_with(&[0x16, 0x03]) {
                if METHODS
                    .iter()
                    .any(|m| bytes.len() < m.len() && m.starts_with(&bytes))
                {
                    continue;
                }
                return Ok((bytes, None));
            }

            // Acceptor distinguishes an incomplete handshake from a complete ClientHello
            // without SNI or ALPN, including messages split over multiple TLS records.
            let parser = acceptor.get_or_insert_with(Acceptor::default);
            while consumed < bytes.len() {
                let read = parser
                    .read_tls(&mut &bytes[consumed..])
                    .map_err(|e| format!("读取 TLS 记录失败: {e}"))?;
                if read == 0 {
                    return Err("TLS 解析器未消费输入".to_owned());
                }
                consumed += read;
                if let Some(accepted) = parser
                    .accept()
                    .map_err(|(e, _)| format!("无效的 TLS ClientHello: {e}"))?
                {
                    let hello = accepted.client_hello();
                    let info = ClientHelloInfo {
                        sni: hello.server_name().map(str::to_owned),
                        alpn: hello
                            .alpn()
                            .into_iter()
                            .flatten()
                            .map(<[u8]>::to_vec)
                            .collect(),
                    };
                    return Ok((bytes, Some(info)));
                }
            }
        }
    })
    .await
    .map_err(|_| "读取协议前缀超时".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::upstream::upstream_tls_config;
    use rustls::pki_types::ServerName;
    use tokio::io::AsyncWriteExt;

    fn hello_bytes() -> Vec<u8> {
        make_hello("origin.test", upstream_tls_config(true))
    }

    fn make_hello(name: &'static str, cfg: std::sync::Arc<rustls::ClientConfig>) -> Vec<u8> {
        let mut client =
            rustls::ClientConnection::new(cfg, ServerName::try_from(name).unwrap()).unwrap();
        let mut record = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut record).unwrap();
        }
        record
    }

    #[tokio::test]
    async fn complete_hello_without_sni_or_alpn_keeps_following_bytes() {
        let mut cfg = (*upstream_tls_config(false)).clone();
        cfg.alpn_protocols.clear();
        let mut wire = make_hello("127.0.0.1", cfg.into());
        wire.extend_from_slice(&[0x14, 0x03, 0x03, 0, 1, 1]);
        let (prefix, hello) = read_prefix(&mut wire.as_slice()).await.unwrap();
        assert_eq!(prefix, wire);
        let hello = hello.unwrap();
        assert!(hello.sni.is_none() && hello.alpn.is_empty());
    }

    #[tokio::test]
    async fn preserves_fragmented_client_hello_and_record_boundaries() {
        let record = hello_bytes();
        assert_eq!(
            usize::from(u16::from_be_bytes([record[3], record[4]])),
            record.len() - 5
        );
        let mut split = Vec::new();
        for part in record[5..].chunks(37) {
            split.extend_from_slice(&record[..3]);
            split.extend_from_slice(&(part.len() as u16).to_be_bytes());
            split.extend_from_slice(part);
        }
        for wire in [record, split] {
            let (mut writer, mut reader) = tokio::io::duplex(1);
            let (sent, parsed) = tokio::join!(writer.write_all(&wire), async move {
                read_prefix(&mut reader).await
            });
            sent.unwrap();
            let (bytes, info) = parsed.unwrap();
            assert_eq!(bytes, wire);
            let info = info.unwrap();
            assert_eq!(info.sni.as_deref(), Some("origin.test"));
            assert_eq!(info.alpn, vec![b"h2".to_vec(), b"http/1.1".to_vec()]);
        }
    }

    #[tokio::test]
    async fn http_and_other_input_do_not_wait_for_a_tls_record() {
        for wire in [b"CONNECT ".as_slice(), b"GET ", b"\x01", b"\x16\x02"] {
            let (mut writer, mut reader) = tokio::io::duplex(1);
            let (sent, parsed) = tokio::join!(writer.write_all(wire), async move {
                read_prefix(&mut reader).await
            });
            sent.unwrap();
            let (bytes, info) = parsed.unwrap();
            assert!(info.is_none());
            assert_eq!(bytes, wire);
            assert_eq!(looks_like_http_method(&bytes), wire[0].is_ascii_uppercase());
        }
    }

    #[tokio::test]
    async fn incomplete_prefix_has_separate_eof_budget_and_timeout_errors() {
        let record = hello_bytes();
        let err = read_prefix(&mut &[0x16, 0x03, 0x03, 0, 4, 2, 0, 0, 0][..])
            .await
            .unwrap_err();
        assert!(err.contains("无效的 TLS ClientHello"));
        let err = read_prefix(&mut &record[..12]).await.unwrap_err();
        assert!(err.contains("提前结束"));
        let err = read_bounded(&mut record.as_slice(), 12, PREFIX_TIMEOUT)
            .await
            .unwrap_err();
        assert!(err.contains("限制"));
        let (mut writer, mut reader) = tokio::io::duplex(1);
        writer.write_all(&[0x16]).await.unwrap();
        let err = read_bounded(&mut reader, PREFIX_LIMIT, Duration::from_millis(10))
            .await
            .unwrap_err();
        assert!(err.contains("超时"));
    }
}
