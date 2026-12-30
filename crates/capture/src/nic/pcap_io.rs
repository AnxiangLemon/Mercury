use chrono::{DateTime, TimeZone, Utc};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

pub struct PcapExportPacket<'a> {
    pub link_type: u16,
    pub timestamp: DateTime<Utc>,
    pub orig_len: usize,
    pub data: &'a [u8],
}

pub struct PcapStreamWriter {
    writer: BufWriter<File>,
    count: usize,
}

impl PcapStreamWriter {
    pub fn create(path: &Path, link_type: u16) -> Result<Self, String> {
        let file = File::create(path).map_err(|e| format!("创建 pcap 文件失败: {e}"))?;
        let mut writer = BufWriter::new(file);
        // PCAP 2.4 little-endian microsecond global header (24 bytes)
        let mut hdr = [0u8; 24];
        hdr[0..4].copy_from_slice(&0xa1b2_c3d4u32.to_le_bytes());
        hdr[4..6].copy_from_slice(&2u16.to_le_bytes());
        hdr[6..8].copy_from_slice(&4u16.to_le_bytes());
        hdr[16..20].copy_from_slice(&65535u32.to_le_bytes());
        hdr[20..24].copy_from_slice(&(link_type as u32).to_le_bytes());
        writer
            .write_all(&hdr)
            .map_err(|e| format!("写入 pcap 头失败: {e}"))?;
        Ok(Self { writer, count: 0 })
    }

    pub fn write_packet(&mut self, pkt: PcapExportPacket<'_>) -> Result<(), String> {
        let secs = pkt.timestamp.timestamp().max(0) as u32;
        let usecs = pkt.timestamp.timestamp_subsec_micros();
        let incl_len = pkt.data.len() as u32;
        let orig_len = pkt.orig_len.max(pkt.data.len()) as u32;
        let mut rec = [0u8; 16];
        rec[0..4].copy_from_slice(&secs.to_le_bytes());
        rec[4..8].copy_from_slice(&usecs.to_le_bytes());
        rec[8..12].copy_from_slice(&incl_len.to_le_bytes());
        rec[12..16].copy_from_slice(&orig_len.to_le_bytes());
        self.writer
            .write_all(&rec)
            .map_err(|e| format!("写入 pcap 记录头失败: {e}"))?;
        self.writer
            .write_all(pkt.data)
            .map_err(|e| format!("写入 pcap 数据失败: {e}"))?;
        self.count += 1;
        Ok(())
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn finish(mut self) -> Result<usize, String> {
        self.writer
            .flush()
            .map_err(|e| format!("刷盘 pcap 文件失败: {e}"))?;
        Ok(self.count)
    }
}

pub fn majority_link_type(types: &[u16]) -> u16 {
    let mut counts = std::collections::HashMap::<u16, usize>::new();
    for &t in types {
        *counts.entry(t).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(t, _)| t)
        .unwrap_or(1)
}

pub struct PcapReadStats {
    pub total_frames: usize,
}

/// Read all packets from a PCAP 2.4 or PCAPNG 1.0 file, invoking `on_packet` for each frame.
pub fn read_pcap_packets<F, P>(
    path: &Path,
    mut on_packet: F,
    mut on_progress: P,
) -> Result<PcapReadStats, String>
where
    F: FnMut(&[u8], DateTime<Utc>, usize, u16),
    P: FnMut(usize, f64),
{
    let file = File::open(path).map_err(|e| format!("打开 pcap 文件失败: {e}"))?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(1).max(1);
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut magic = [0u8; 4];
    reader
        .read_exact(&mut magic)
        .map_err(|e| format!("读取文件魔数失败: {e}"))?;

    if magic == [0x0a, 0x0d, 0x0d, 0x0a] {
        read_pcapng(
            &mut reader,
            magic,
            file_len,
            &mut on_packet,
            &mut on_progress,
        )
    } else {
        read_pcap_classic(
            &mut reader,
            magic,
            file_len,
            &mut on_packet,
            &mut on_progress,
        )
    }
}

fn read_pcap_classic<R: Read>(
    reader: &mut R,
    magic: [u8; 4],
    file_len: u64,
    on_packet: &mut impl FnMut(&[u8], DateTime<Utc>, usize, u16),
    on_progress: &mut impl FnMut(usize, f64),
) -> Result<PcapReadStats, String> {
    let (be, nano) = match magic {
        [0xd4, 0xc3, 0xb2, 0xa1] => (false, false),
        [0xa1, 0xb2, 0xc3, 0xd4] => (true, false),
        [0x4d, 0x3c, 0xb2, 0xa1] => (false, true),
        [0xa1, 0xb2, 0x3c, 0x4d] => (true, true),
        _ => return Err("不是有效的 PCAP / PCAPNG 文件".into()),
    };
    let mut rest = [0u8; 20];
    reader
        .read_exact(&mut rest)
        .map_err(|e| format!("读取 PCAP 头失败: {e}"))?;
    let link_type = read_u32(&rest[16..20], be) as u16;

    let mut read_bytes = 24u64;
    let mut total_frames = 0usize;
    let mut hdr = [0u8; 16];
    let mut buf = Vec::with_capacity(65536);

    loop {
        match reader.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("读取 PCAP 记录头失败: {e}")),
        }
        let ts_sec = read_u32(&hdr[0..4], be) as i64;
        let ts_sub = read_u32(&hdr[4..8], be);
        let incl_len = read_u32(&hdr[8..12], be) as usize;
        let orig_len = read_u32(&hdr[12..16], be) as usize;
        if incl_len > 16 << 20 {
            return Err(format!("PCAP 记录长度异常: {incl_len}"));
        }
        buf.resize(incl_len, 0);
        if reader.read_exact(&mut buf).is_err() {
            break;
        }
        read_bytes += 16 + incl_len as u64;
        total_frames += 1;
        let nsec = if nano {
            ts_sub
        } else {
            ts_sub.saturating_mul(1000)
        }
        .min(999_999_999);
        let ts = Utc
            .timestamp_opt(ts_sec, nsec)
            .single()
            .unwrap_or_else(Utc::now);
        on_packet(&buf, ts, orig_len, link_type);
        if total_frames.is_multiple_of(500) {
            on_progress(
                total_frames,
                (read_bytes as f64 / file_len as f64 * 100.0).min(99.0),
            );
        }
    }

    Ok(PcapReadStats { total_frames })
}

fn read_pcapng<R: Read>(
    reader: &mut R,
    first_type: [u8; 4],
    file_len: u64,
    on_packet: &mut impl FnMut(&[u8], DateTime<Utc>, usize, u16),
    on_progress: &mut impl FnMut(usize, f64),
) -> Result<PcapReadStats, String> {
    let mut be = false;
    let mut iface_links: Vec<(u16, u64)> = Vec::new(); // (link_type, ts_resol_per_sec)
    let mut total_frames = 0usize;
    let mut read_bytes = 0u64;
    let mut first = Some(first_type);

    loop {
        let btype_bytes = match first.take() {
            Some(b) => b,
            None => {
                let mut b = [0u8; 4];
                match reader.read_exact(&mut b) {
                    Ok(()) => b,
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    Err(e) => return Err(format!("读取 PCAPNG 块头失败: {e}")),
                }
            }
        };
        let mut blen_bytes = [0u8; 4];
        if reader.read_exact(&mut blen_bytes).is_err() {
            break;
        }

        // Section Header Block (0x0A0D0D0A) determines endianness via byte-order magic
        if btype_bytes == [0x0a, 0x0d, 0x0d, 0x0a] {
            let mut bom = [0u8; 4];
            reader
                .read_exact(&mut bom)
                .map_err(|e| format!("读取 PCAPNG SHB 失败: {e}"))?;
            be = bom == [0x1a, 0x2b, 0x3c, 0x4d];
            let block_len = read_u32(&blen_bytes, be) as usize;
            if block_len < 16 {
                return Err("PCAPNG SHB 长度无效".into());
            }
            let mut skip = vec![0u8; block_len - 12];
            reader
                .read_exact(&mut skip)
                .map_err(|e| format!("读取 PCAPNG SHB 剩余内容失败: {e}"))?;
            read_bytes += block_len as u64;
            iface_links.clear();
            continue;
        }

        let block_type = read_u32(&btype_bytes, be);
        let block_len = read_u32(&blen_bytes, be) as usize;
        if !(12..=(32 << 20)).contains(&block_len) {
            break;
        }
        let body_len = block_len - 12;
        let mut body = vec![0u8; body_len];
        if reader.read_exact(&mut body).is_err() {
            break;
        }
        let mut trailer = [0u8; 4];
        if reader.read_exact(&mut trailer).is_err() {
            break;
        }
        read_bytes += block_len as u64;

        match block_type {
            // Interface Description Block
            0x0000_0001 if body.len() >= 8 => {
                let link_type = read_u16(&body[0..2], be);
                let ts_unit = parse_idb_tsresol(&body[8..], be).unwrap_or(1_000_000);
                iface_links.push((link_type, ts_unit));
            }
            // Enhanced Packet Block
            0x0000_0006 if body.len() >= 20 => {
                let iface_id = read_u32(&body[0..4], be) as usize;
                let ts_high = read_u32(&body[4..8], be) as u64;
                let ts_low = read_u32(&body[8..12], be) as u64;
                let cap_len = read_u32(&body[12..16], be) as usize;
                let orig_len = read_u32(&body[16..20], be) as usize;
                if 20 + cap_len <= body.len() {
                    let (link_type, unit) =
                        iface_links.get(iface_id).copied().unwrap_or((1, 1_000_000));
                    let ticks = (ts_high << 32) | ts_low;
                    let secs = (ticks / unit) as i64;
                    let rem = ticks % unit;
                    let nsec = ((rem as u128 * 1_000_000_000) / (unit as u128)) as u32;
                    let ts = Utc
                        .timestamp_opt(secs, nsec.min(999_999_999))
                        .single()
                        .unwrap_or_else(Utc::now);
                    total_frames += 1;
                    on_packet(&body[20..20 + cap_len], ts, orig_len, link_type);
                    if total_frames.is_multiple_of(500) {
                        on_progress(
                            total_frames,
                            (read_bytes as f64 / file_len as f64 * 100.0).min(99.0),
                        );
                    }
                }
            }
            // Simple Packet Block
            0x0000_0003 if body.len() >= 4 => {
                let orig_len = read_u32(&body[0..4], be) as usize;
                let data = &body[4..];
                let cap_len = orig_len.min(data.len());
                let link_type = iface_links.first().map(|x| x.0).unwrap_or(1);
                total_frames += 1;
                on_packet(&data[..cap_len], Utc::now(), orig_len, link_type);
            }
            _ => {}
        }
    }

    Ok(PcapReadStats { total_frames })
}

fn parse_idb_tsresol(opts: &[u8], be: bool) -> Option<u64> {
    let mut pos = 0usize;
    while pos + 4 <= opts.len() {
        let code = read_u16(&opts[pos..pos + 2], be);
        let len = read_u16(&opts[pos + 2..pos + 4], be) as usize;
        pos += 4;
        if code == 0 {
            break;
        }
        if code == 9 && len >= 1 && pos < opts.len() {
            let v = opts[pos];
            if (v & 0x80) == 0 {
                return 10u64.checked_pow(v as u32);
            } else {
                return 1u64.checked_shl((v & 0x7f) as u32);
            }
        }
        let padded = (len + 3) & !3;
        pos = pos.saturating_add(padded);
    }
    None
}

fn read_u16(b: &[u8], be: bool) -> u16 {
    if be {
        u16::from_be_bytes([b[0], b[1]])
    } else {
        u16::from_le_bytes([b[0], b[1]])
    }
}

fn read_u32(b: &[u8], be: bool) -> u32 {
    if be {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    } else {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }
}
