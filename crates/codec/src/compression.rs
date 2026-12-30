use flate2::{
    Compression,
    read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder},
    write::ZlibEncoder,
};
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};

const MAX_DECOMPRESSED: usize = 32 << 20;
pub(crate) const MAX_OUTPUT: usize = 64 << 20;

pub fn compress(input: &[u8]) -> Result<String, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(input).map_err(|e| e.to_string())?;
    encoder.finish().map(hex::encode).map_err(|e| e.to_string())
}

pub fn inspect(input: &[u8]) -> Result<Value, String> {
    let (output, detected) = decompress(input)?;
    let original = input.len();
    let decompressed = output.len();
    let ratio = if decompressed == 0 {
        0.0
    } else {
        original as f64 / decompressed as f64 * 100.0
    };
    let mut result = json!({
        "detected": detected, "original": original, "decompressed": decompressed,
        "ratio": ratio,
        "summary": format!("检测到：{detected} · 原始 {original} → 解压后 {decompressed} · 压缩率 {ratio:.1}%")
    });
    result["hex"] = hex::encode(output).into();
    Ok(result)
}

fn limited(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut decoded = Vec::new();
    append_limited(reader, &mut decoded)?;
    Ok(decoded)
}

fn append_limited(reader: impl Read, decoded: &mut Vec<u8>) -> Result<(), String> {
    // Probe one byte past the cap, accounting for earlier frames in the same stream.
    reader
        .take((MAX_DECOMPRESSED + 1 - decoded.len()) as u64)
        .read_to_end(decoded)
        .map_err(|e| e.to_string())?;
    if decoded.len() > MAX_DECOMPRESSED {
        return Err("解压结果超过 32 MiB 上限".into());
    }
    Ok(())
}

fn read_zip(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(input)).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if !entry.is_dir() {
            return limited(entry);
        }
    }
    Err("ZIP 内无文件".into())
}

fn read_zstd(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = zstd::stream::read::Decoder::new(input).map_err(|e| e.to_string())?;
    decoder.window_log_max(25).map_err(|e| e.to_string())?;
    limited(decoder)
}

fn read_lz4(input: &[u8]) -> Result<Vec<u8>, String> {
    // FrameDecoder accepts EOF in place of a block header. Require the end
    // marker so a truncated file cannot be reported as a successful decode.
    struct Frame<'a>(&'a [u8]);
    impl Read for Frame<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() && !bytes.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "LZ4 数据不完整",
                ));
            }
            self.0.read(bytes)
        }
    }
    let mut decoder = lz4_flex::frame::FrameDecoder::new(Frame(input));
    let mut decoded = Vec::new();
    while !decoder.get_ref().0.is_empty() {
        append_limited(&mut decoder, &mut decoded)?;
    }
    Ok(decoded)
}

pub fn decompress(input: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    let (name, result) = match *input {
        [] => return Err("空输入数据".into()),
        [0x1f, 0x8b, ..] => ("Gzip", limited(MultiGzDecoder::new(input))),
        [a, b, ..]
            if a & 15 == 8 && a >> 4 <= 7 && u16::from_be_bytes([a, b]).is_multiple_of(31) =>
        {
            ("Zlib", limited(ZlibDecoder::new(input)))
        }
        [0x50, 0x4b, 3 | 5 | 7, 4 | 6 | 8, ..] => ("ZIP", read_zip(input)),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => ("Zstandard", read_zstd(input)),
        [0x04, 0x22, 0x4d, 0x18, ..] => ("LZ4", read_lz4(input)),
        _ => ("启发式：Deflate", limited(DeflateDecoder::new(input))),
    };
    result
        .map(|out| (out, name))
        .map_err(|e| format!("{name} 解压失败：{e}"))
}

/// Extract uncompressed payloads, validating the entire sequence of frames.
pub fn split_grpc_frames(mut data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    if data.is_empty() {
        return Err("gRPC 数据为空".into());
    }
    let mut frames = Vec::new();
    let mut total = 0;
    while !data.is_empty() {
        let [flag, a, b, c, d, ref rest @ ..] = *data else {
            return Err("gRPC 帧头长度不足".into());
        };
        if flag > 1 {
            return Err(format!("无效的 gRPC 压缩标志：{flag}"));
        }
        let n = u32::from_be_bytes([a, b, c, d]) as usize;
        let (message, next) = rest
            .split_at_checked(n)
            .ok_or_else(|| format!("gRPC 帧长度 {n} 超出剩余数据 {}", rest.len()))?;
        if frames.len() >= 1_000_000 || (flag == 0 && n > MAX_OUTPUT - total) {
            return Err("gRPC 消息总量超过上限".into());
        }
        let bytes = if flag == 1 && n != 0 {
            decompress(message)?.0
        } else {
            message.to_vec()
        };
        total += bytes.len();
        if total > MAX_OUTPUT {
            return Err("gRPC 消息总量超过上限".into());
        }
        frames.push(bytes);
        data = next;
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::{DeflateEncoder, GzEncoder};

    #[test]
    fn detects_supported_streams() {
        for data in [b"".as_slice(), "中文\0".as_bytes()] {
            let mut gz = GzEncoder::new(Vec::new(), Compression::default());
            gz.write_all(data).unwrap();
            let mut raw = DeflateEncoder::new(Vec::new(), Compression::default());
            raw.write_all(data).unwrap();
            let mut lz4 = lz4_flex::frame::FrameEncoder::new(Vec::new());
            lz4.write_all(data).unwrap();
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            zip.add_directory("folder", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.start_file("folder/data.bin", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
            for (algo, bytes) in [
                ("Zlib", hex::decode(compress(data).unwrap()).unwrap()),
                ("Gzip", gz.finish().unwrap()),
                ("启发式：Deflate", raw.finish().unwrap()),
                ("Zstandard", zstd::encode_all(data, 1).unwrap()),
                ("LZ4", lz4.finish().unwrap()),
                ("ZIP", zip.finish().unwrap().into_inner()),
            ] {
                let (out, name) = decompress(&bytes).unwrap();
                assert_eq!(name, algo);
                assert_eq!(out, data);
            }
        }
    }

    #[test]
    fn concatenated_frames_decode_in_order_without_ignoring_damaged_tail() {
        let mut gzip = Vec::new();
        let mut zstd = Vec::new();
        let mut lz4 = Vec::new();
        for data in [b"one".as_slice(), b"", b"two"] {
            let mut gz = GzEncoder::new(Vec::new(), Compression::default());
            gz.write_all(data).unwrap();
            gzip.extend(gz.finish().unwrap());
            zstd.extend(zstd::encode_all(data, 1).unwrap());
            let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
            encoder.write_all(data).unwrap();
            lz4.extend(encoder.finish().unwrap());
        }
        for bytes in [gzip, zstd, lz4] {
            assert_eq!(decompress(&bytes).unwrap().0, b"onetwo");
            assert!(decompress(&bytes[..bytes.len() - 1]).is_err());
        }
    }

    #[test]
    fn incomplete_deflate_and_zlib_are_not_successful_streams() {
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        deflate.write_all(b"payload").unwrap();
        for data in [
            deflate.finish().unwrap(),
            hex::decode(compress(b"payload").unwrap()).unwrap(),
        ] {
            for len in 1..data.len() {
                assert!(
                    decompress(&data[..len]).is_err(),
                    "accepted truncated {len}/{} bytes",
                    data.len()
                );
            }
        }
    }

    #[test]
    fn corrupt_and_oversized_streams() {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(b"payload").unwrap();
        let bytes = gz.finish().unwrap();
        assert!(decompress(&bytes[..bytes.len() - 3]).is_err());
        let mut lz4 = lz4_flex::frame::FrameEncoder::new(Vec::new());
        lz4.write_all(b"payload").unwrap();
        let bytes = lz4.finish().unwrap();
        for trim in 1..=4 {
            assert!(decompress(&bytes[..bytes.len() - trim]).is_err());
        }
        assert!(decompress(&[0x12, 0x34, 0x56, 0x78]).is_err());
        assert_eq!(
            limited(std::io::repeat(0).take(MAX_DECOMPRESSED as u64))
                .unwrap()
                .len(),
            MAX_DECOMPRESSED
        );
        assert!(limited(std::io::repeat(0)).is_err());
    }

    #[test]
    fn grpc_compressed_and_plain() {
        let mut msg = vec![0, 0, 0, 0, 1, 7, 1];
        let compressed = hex::decode(compress(&[9, 10]).unwrap()).unwrap();
        msg.extend((compressed.len() as u32).to_be_bytes());
        msg.extend_from_slice(&compressed);
        assert_eq!(split_grpc_frames(&msg).unwrap(), [vec![7], vec![9, 10]]);
        for bad in [vec![], vec![0], vec![0, 0, 0, 0, 1], vec![2, 0, 0, 0, 0]] {
            assert!(split_grpc_frames(&bad).is_err());
        }
    }
}
