//! Offline container statistics. Only fixed record headers and clock options
//! are inspected. Seek over packet data, comments, addresses and other options.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom},
    path::Path,
};

const MAX_BYTES: u64 = 1 << 30;
// The sum of two million u32 original lengths is still exact in JavaScript.
const MAX_PACKETS: u64 = 2_000_000;
const MAX_INTERFACES: usize = 4096;
const MAX_BINS: i64 = 96;
const NS_PER_SECOND: i128 = 1_000_000_000;
const NS_PER_MS: i128 = 1_000_000;
const SECTION: [u8; 4] = [0x0a, 0x0d, 0x0d, 0x0a];
type Result<T> = std::result::Result<T, String>;

pub fn load(path: &Path) -> Result<Value> {
    let file = File::open(path).map_err(|e| format!("无法打开文件：{e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("请选择普通文件".into());
    }
    let result = analyze(path, &file, meta.len())?;
    if file.metadata().map_err(|e| e.to_string())?.len() != meta.len() {
        return Err("读取期间文件大小发生变化，请在保存结束后重试".into());
    }
    Ok(result)
}

/// Synthetic PCAP 2.4, with no stored addresses or content. Exercise the
/// actual reader so the example and a selected file share all calculations.
pub fn sample() -> Result<Value> {
    let mut bytes = Vec::new();
    for field in [0xa1b2_c3d4u32, 0x0004_0002, 0, 0, 1024, 1] {
        bytes.extend(field.to_le_bytes());
    }
    for (i, original) in [
        64u32, 144, 96, 64, 280, 512, 128, 172, 336, 776, 1280, 1500, 980, 160, 80, 64, 128, 96,
        64, 84, 256, 672, 930, 1400, 880, 768, 192, 120, 72, 64,
    ]
    .into_iter()
    .enumerate()
    {
        let at_ms: u32 = [
            0, 55, 180, 350, 500, 543, 610, 826, 920, 953, 970, 987, 998, 1088, 1290, 1728, 1990,
            2190, 2338, 2486, 2590, 2718, 2720, 2722, 2760, 2811, 2980, 3140, 3510, 3712,
        ][i];
        let saved = original.min(1024);
        for field in [
            1_767_225_600 + at_ms / 1000,
            (at_ms % 1000) * 1000,
            saved,
            original,
        ] {
            bytes.extend(field.to_le_bytes());
        }
        bytes.resize(bytes.len() + saved as usize, 0);
    }
    analyze(
        Path::new("Mercury 示例.pcap"),
        Cursor::new(&bytes),
        bytes.len() as u64,
    )
}

fn analyze(path: &Path, file: impl Read + Seek, size: u64) -> Result<Value> {
    if size > MAX_BYTES {
        return Err("单个 PCAP / PCAPNG 文件不能超过 1 GiB".into());
    }
    let mut input = Input {
        file,
        pos: 0,
        reads: 0,
    };
    let mut stats = Stats::default();
    let magic = input.read::<4>(0, size)?;
    let format = match magic {
        SECTION => {
            pcapng(&mut input, size, &mut stats)?;
            "PCAPNG"
        }
        _ => {
            pcap(&mut input, size, magic, &mut stats)?;
            "PCAP"
        }
    };
    Ok(stats.summary(path, format))
}

struct Input<R> {
    file: R,
    pos: u64,
    reads: u32,
}

impl<R: Read + Seek> Input<R> {
    // An explicit boundary prevents a short header from consuming the
    // trailer or the next record. No allocation is based on a declared length.
    fn read<const N: usize>(&mut self, at: u64, end: u64) -> Result<[u8; N]> {
        if at + N as u64 > end {
            return Err(format!("文件或记录头不完整（偏移 {at}）"));
        }
        self.reads += 1;
        if self.reads > 8_000_000 {
            return Err("文件中的块或选项过多".into());
        }
        if self.pos != at {
            self.file
                .seek(SeekFrom::Start(at))
                .map_err(|e| e.to_string())?;
        }
        let mut bytes = [0; N];
        self.file
            .read_exact(&mut bytes)
            .map_err(|e| format!("读取失败（偏移 {at}）：{e}"))?;
        self.pos = at + N as u64;
        Ok(bytes)
    }
}

#[derive(Clone, Copy)]
enum Order {
    Little,
    Big,
}

impl Order {
    // Called only on slices of the fixed-size headers read above.
    fn u16(self, b: &[u8]) -> u16 {
        let raw = [b[0], b[1]];
        match self {
            Self::Little => u16::from_le_bytes(raw),
            Self::Big => u16::from_be_bytes(raw),
        }
    }

    fn u32(self, b: &[u8]) -> u32 {
        let raw = [b[0], b[1], b[2], b[3]];
        match self {
            Self::Little => u32::from_le_bytes(raw),
            Self::Big => u32::from_be_bytes(raw),
        }
    }

    fn i64(self, b: [u8; 8]) -> i64 {
        match self {
            Self::Little => i64::from_le_bytes(b),
            Self::Big => i64::from_be_bytes(b),
        }
    }
}

#[derive(Default, Copy, Clone)]
struct Counts {
    packets: u64,
    bytes: u64,
}

impl Counts {
    fn add(&mut self, other: Self) {
        self.packets += other.packets;
        self.bytes += other.bytes;
    }
}

#[derive(Default)]
struct Stats {
    total: Counts,
    captured: u64,
    truncated: u64,
    untimed: u64,
    links: BTreeMap<&'static str, Counts>,
    range: Option<(i128, i128)>,
    width_ms: i64,
    bins: BTreeMap<i64, Counts>,
}

impl Stats {
    fn packet(
        &mut self,
        interface: &Interface,
        time: Option<i128>,
        saved: u32,
        original: u32,
    ) -> Result<()> {
        if self.total.packets >= MAX_PACKETS {
            return Err("单个文件最多支持 200 万个数据包".into());
        }
        if saved > original || (interface.snap != 0 && saved > interface.snap) {
            return Err("记录的留存长度大于原始长度或接口截取上限".into());
        }
        let count = Counts {
            packets: 1,
            bytes: u64::from(original),
        };
        self.total.add(count);
        self.captured += u64::from(saved);
        self.truncated += u64::from(saved < original);
        self.links.entry(interface.kind()).or_default().add(count);
        let Some(ns) = time else {
            self.untimed += 1;
            return Ok(());
        };
        if ns.abs() > 8_640_000_000_000_000 * NS_PER_MS {
            return Err("记录时间超出可显示范围".into());
        }
        let (first, last) = self.range.get_or_insert((ns, ns));
        *first = ns.min(*first);
        *last = ns.max(*last);

        // Power-of-two buckets aligned to the epoch can be merged exactly
        // even when packets arrive out of order or cross a section boundary.
        self.width_ms = self.width_ms.max(1);
        let low = first.div_euclid(NS_PER_MS) as i64;
        let high = last.div_euclid(NS_PER_MS) as i64;
        while high.div_euclid(self.width_ms) - low.div_euclid(self.width_ms) >= MAX_BINS {
            self.width_ms *= 2;
            for (k, v) in std::mem::take(&mut self.bins) {
                self.bins.entry(k.div_euclid(2)).or_default().add(v);
            }
        }
        let key = (ns.div_euclid(NS_PER_MS) as i64).div_euclid(self.width_ms);
        self.bins.entry(key).or_default().add(count);
        Ok(())
    }

    fn summary(&self, path: &Path, format: &str) -> Value {
        let links: Vec<_> = self
            .links
            .iter()
            .map(|(kind, v)| json!({"type":kind, "packets":v.packets, "bytes":v.bytes}))
            .collect();
        let mut bins = Vec::new();
        if let (Some(&first), Some(&last)) = (self.bins.keys().next(), self.bins.keys().next_back())
        {
            for key in first..=last {
                let v = self.bins.get(&key).copied().unwrap_or_default();
                bins.push(json!({
                    "startMs": key * self.width_ms,
                    "endMs": (key + 1) * self.width_ms,
                    "packets": v.packets,
                    "bytes": v.bytes,
                }));
            }
        }
        json!({
            "name": path.file_name().unwrap_or_default().to_string_lossy(),
            "format": format,
            "packets": self.total.packets,
            "bytes": self.total.bytes,
            "capturedBytes": self.captured,
            "truncated": self.truncated,
            "untimed": self.untimed,
            "firstMs": self.range.map(|(t,_)| t as f64 / NS_PER_MS as f64),
            "lastMs": self.range.map(|(_,t)| t as f64 / NS_PER_MS as f64),
            "links": links,
            "bins": bins,
        })
    }
}

struct Interface {
    link: u16,
    snap: u32,
    per_second: u128,
    offset: i64,
}

impl Interface {
    fn kind(&self) -> &'static str {
        match self.link {
            0 | 108 => "Loopback",
            1 => "Ethernet",
            9 => "PPP",
            101 | 228 | 229 => "RAW IP",
            105 | 127 => "Wi-Fi",
            113 | 276 => "Linux SLL",
            _ => "Other",
        }
    }

    fn time_ns(&self, ticks: u64) -> i128 {
        let ns = u128::from(ticks) * NS_PER_SECOND as u128 / self.per_second;
        i128::from(self.offset) * NS_PER_SECOND + ns as i128
    }
}

fn pcap(
    input: &mut Input<impl Read + Seek>,
    size: u64,
    magic: [u8; 4],
    stats: &mut Stats,
) -> Result<()> {
    let (order, scale) = match magic {
        [0xd4, 0xc3, 0xb2, 0xa1] => (Order::Little, 1_000_000),
        [0xa1, 0xb2, 0xc3, 0xd4] => (Order::Big, 1_000_000),
        [0x4d, 0x3c, 0xb2, 0xa1] => (Order::Little, 1_000_000_000),
        [0xa1, 0xb2, 0x3c, 0x4d] => (Order::Big, 1_000_000_000),
        _ => return Err("无法识别文件，请选择未压缩的 PCAP 或 PCAPNG".into()),
    };
    let header = input.read::<20>(4, size)?;
    if order.u16(&header) != 2 || order.u16(&header[2..]) != 4 {
        return Err("仅支持 PCAP 2.4 格式".into());
    }
    let iface = Interface {
        link: order.u32(&header[16..]) as u16,
        snap: order.u32(&header[12..]),
        per_second: scale,
        offset: 0,
    };
    let mut start = 24;
    while start < size {
        let h = input.read::<16>(start, size)?;
        let seconds = order.u32(&h);
        let fraction = order.u32(&h[4..]);
        if u128::from(fraction) >= scale {
            return Err(format!("PCAP 时间戳无效（偏移 {start}）"));
        }
        let time = i128::from(seconds) * NS_PER_SECOND + iface.time_ns(u64::from(fraction));
        let saved = order.u32(&h[8..]);
        start += 16 + u64::from(saved);
        if start > size {
            return Err("PCAP 记录未写完整".into());
        }
        stats.packet(&iface, Some(time), saved, order.u32(&h[12..]))?;
    }
    Ok(())
}

fn aligned(n: u32) -> u64 {
    (u64::from(n) + 3) & !3
}

fn read_interface(
    input: &mut Input<impl Read + Seek>,
    order: Order,
    start: u64,
    end: u64,
) -> Result<Interface> {
    let header = input.read::<8>(start, end)?;
    let mut iface = Interface {
        link: order.u16(&header),
        snap: order.u32(&header[4..]),
        per_second: 1_000_000,
        offset: 0,
    };
    let mut pos = start + 8;
    while pos < end {
        let opt = input.read::<4>(pos, end)?;
        let code = order.u16(&opt);
        let size = order.u16(&opt[2..]);
        pos += 4;
        let next = pos + aligned(size.into());
        if next > end {
            return Err("PCAPNG 接口选项未写完整".into());
        }
        match (code, size) {
            (0, 0) => break,
            (9, 1) => {
                let [res] = input.read::<1>(pos, end)?;
                // Resolutions finer than a nanosecond are rounded down.
                iface.per_second = if res & 0x80 == 0 {
                    10u128.saturating_pow(u32::from(res))
                } else {
                    1u128 << (res & 0x7f)
                };
            }
            (14, 8) => iface.offset = order.i64(input.read(pos, end)?),
            (0 | 9 | 14, _) => return Err("PCAPNG 接口选项长度无效".into()),
            _ => {}
        }
        pos = next;
    }
    Ok(iface)
}

fn pcapng(input: &mut Input<impl Read + Seek>, size: u64, stats: &mut Stats) -> Result<()> {
    let mut order = Order::Little;
    let mut section_end = None;
    let mut interfaces = Vec::new();
    let mut pos = 0;
    while pos < size {
        let header = input.read::<8>(pos, size)?;
        let is_section = header[..4] == SECTION;
        if is_section {
            if section_end.is_some_and(|end| pos != end) {
                return Err("PCAPNG 分节长度与下一节位置不符".into());
            }
            order = match input.read::<4>(pos + 8, size)? {
                [0x1a, 0x2b, 0x3c, 0x4d] => Order::Big,
                [0x4d, 0x3c, 0x2b, 0x1a] => Order::Little,
                _ => return Err("PCAPNG 字节序标记无效".into()),
            };
        }
        let kind = order.u32(&header);
        let length = order.u32(&header[4..]);
        let next = pos + u64::from(length);
        if length < 12 || !length.is_multiple_of(4) || next > size {
            return Err(format!("PCAPNG 块长度无效或文件被截断（偏移 {pos}）"));
        }
        let start = pos + 8;
        let end = next - 4;
        if is_section {
            let version = input.read::<4>(start + 4, end)?;
            if order.u16(&version) != 1 || order.u16(&version[2..]) != 0 {
                return Err("仅支持 PCAPNG 1.0 格式".into());
            }
            let length = order.i64(input.read(start + 8, end)?);
            section_end = match length {
                -1 => None,
                n if n >= 0 && n % 4 == 0 && n as u64 <= size - next => Some(next + n as u64),
                _ => return Err("PCAPNG 声明的分节长度无效".into()),
            };
            interfaces.clear();
        } else {
            if section_end.is_some_and(|limit| next > limit) {
                return Err("PCAPNG 块超出分节范围".into());
            }
            match kind {
                1 => {
                    if interfaces.len() >= MAX_INTERFACES {
                        return Err("每节最多支持 4096 个接口".into());
                    }
                    interfaces.push(read_interface(input, order, start, end)?);
                }
                2 | 6 => {
                    // The obsolete packet block uses a u16 ID and a u16 drop count.
                    let h = input.read::<20>(start, end)?;
                    let id = if kind == 2 {
                        u32::from(order.u16(&h))
                    } else {
                        order.u32(&h)
                    };
                    let iface = interfaces
                        .get(id as usize)
                        .ok_or("PCAPNG 记录引用了未知接口")?;
                    let ticks =
                        (u64::from(order.u32(&h[4..])) << 32) | u64::from(order.u32(&h[8..]));
                    let saved = order.u32(&h[12..]);
                    if start + 20 + aligned(saved) > end {
                        return Err("PCAPNG 包记录长度超出块范围".into());
                    }
                    stats.packet(
                        iface,
                        Some(iface.time_ns(ticks)),
                        saved,
                        order.u32(&h[16..]),
                    )?;
                }
                3 => {
                    let iface = interfaces.first().ok_or("PCAPNG 简单包缺少默认接口")?;
                    let original = order.u32(&input.read::<4>(start, end)?);
                    let saved = if iface.snap == 0 {
                        original
                    } else {
                        original.min(iface.snap)
                    };
                    if start + 4 + aligned(saved) != end {
                        return Err("PCAPNG 简单包长度与接口截取长度不符".into());
                    }
                    stats.packet(iface, None, saved, original)?;
                }
                _ => {} // Unrelated block types are opaque.
            }
        }
        if order.u32(&input.read::<4>(end, next)?) != length {
            return Err(format!("PCAPNG 块首尾长度不一致（偏移 {pos}）"));
        }
        pos = next;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(bytes: &[u8]) -> Result<Value> {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("本地统计.pcap");
        std::fs::write(&file, bytes).unwrap();
        load(&file)
    }

    // Explicit fixture words keep the tests independent of the file reader.
    fn hex(s: &str) -> Vec<u8> {
        let digits = s.split_whitespace().collect::<String>();
        assert!(digits.len().is_multiple_of(2));
        (0..digits.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
            .collect()
    }

    fn ng() -> Vec<u8> {
        hex("0a0d0d0a 1c000000 4d3c2b1a 01000000 ffffffffffffffff 1c000000")
    }

    fn interface() -> Vec<u8> {
        hex("01000000 14000000 01000000 03000000 14000000")
    }

    #[test]
    fn built_in_sample_uses_real_statistics() {
        let r = sample().unwrap();
        assert_eq!(r["name"], "Mercury 示例.pcap");
        assert_eq!(r["format"], "PCAP");
        assert_eq!(r["packets"], 30);
        assert_eq!(r["truncated"], 3);
        assert_eq!(
            r["lastMs"].as_f64().unwrap() - r["firstMs"].as_f64().unwrap(),
            3712.0
        );
        assert_eq!(
            r["bytes"].as_u64().unwrap() - r["capturedBytes"].as_u64().unwrap(),
            1108
        );
    }

    #[test]
    fn classic_magic_controls_byte_order_and_fraction_units() {
        for (magic, little, nano) in [
            ("d4c3b2a1", true, false),
            ("a1b2c3d4", false, false),
            ("4d3cb2a1", true, true),
            ("a1b23c4d", false, true),
        ] {
            let mut raw = hex(magic);
            raw.extend(hex(if little { "02000400" } else { "00020004" }));
            let mut word = |n: u32| {
                raw.extend(if little {
                    n.to_le_bytes()
                } else {
                    n.to_be_bytes()
                })
            };
            for n in [0, 0, 64, 1, 10, 1234, 4, 12, 0, 8, 0, 0, 0] {
                word(n);
            }
            let r = parse(&raw).unwrap();
            assert_eq!(r["name"], "本地统计.pcap");
            assert_eq!(r["format"], "PCAP");
            assert_eq!(r["packets"], 2);
            assert_eq!(r["bytes"], 12);
            assert_eq!(r["capturedBytes"], 4);
            assert_eq!(r["truncated"], 1);
            assert_eq!(r["firstMs"].as_f64(), Some(8000.0));
            let expected = if nano { 10000.001234 } else { 10001.234 };
            assert!((r["lastMs"].as_f64().unwrap() - expected).abs() < 1e-8);
            assert_eq!(
                r["links"],
                json!([{"type":"Ethernet", "packets":2, "bytes":12}])
            );
        }
    }

    #[test]
    fn ng_switches_clocks_and_resets_interfaces_when_order_changes() {
        let mut raw = ng();
        // First clock is nanoseconds. Second is 2^-10 seconds, offset -2s.
        raw.extend(hex("
            01000000 20000000 01000000 03000000
            09000100 09000000 00000000 20000000
            01000000 2c000000 71000000 00000000
            09000100 8a000000 0e000800 feffffffffffffff 00000000 2c000000
            06000000 24000000 00000000 01000000 00000000 03000000 08000000 00000000 24000000
            06000000 24000000 01000000 00000000 000a0000 04000000 04000000 00000000 24000000
            03000000 14000000 07000000 00000000 14000000
        "));
        // Big-endian section with known length. Old packet block uses the
        // default microsecond clock and has a nonzero drop count.
        raw.extend(hex("
            0a0d0d0a 0000001c 1a2b3c4d 00010000 0000000000000038 0000001c
            00000001 00000014 00650000 00000000 00000014
            00000002 00000024 00000003 00000000 000f4240 00000002 00000002 00000000 00000024
        "));
        let r = parse(&raw).unwrap();
        assert_eq!(r["format"], "PCAPNG");
        assert_eq!(r["packets"], 4);
        assert_eq!(r["bytes"], 21);
        assert_eq!(r["capturedBytes"], 12);
        assert_eq!(r["truncated"], 2);
        assert_eq!(r["untimed"], 1);
        assert_eq!(r["firstMs"].as_f64(), Some(500.0));
        assert_eq!(r["lastMs"].as_f64(), Some(4294.967296));
        assert_eq!(
            r["links"],
            json!([
                {"type":"Ethernet", "packets":2, "bytes":15},
                {"type":"Linux SLL", "packets":1, "bytes":4},
                {"type":"RAW IP", "packets":1, "bytes":2}
            ])
        );
        let bins = r["bins"].as_array().unwrap();
        assert_eq!(
            bins.iter()
                .map(|b| b["packets"].as_u64().unwrap())
                .sum::<u64>(),
            3
        );
        assert_eq!(
            bins.iter()
                .map(|b| b["bytes"].as_u64().unwrap())
                .sum::<u64>(),
            14
        );
    }

    #[test]
    fn no_time_is_inferred_for_empty_or_simple_records() {
        let mut raw = ng();
        raw.extend(interface());
        raw.extend(hex("000a0000 10000000 00000000 10000000"));
        let empty = parse(&raw).unwrap();
        assert_eq!(empty["packets"], 0);
        assert!(empty["firstMs"].is_null());
        assert_eq!(empty["links"], json!([]));
        raw.extend(hex("03000000 14000000 02000000 00000000 14000000"));
        let r = parse(&raw).unwrap();
        assert_eq!(r["untimed"], 1);
        assert_eq!(r["capturedBytes"], 2);
        assert!(r["firstMs"].is_null() && r["lastMs"].is_null());
        assert_eq!(r["bins"], json!([]));
    }

    #[test]
    fn never_reads_packet_bytes_or_unrelated_options() {
        struct Guard {
            input: Cursor<Vec<u8>>,
            skip: Vec<std::ops::Range<u64>>,
        }
        impl Seek for Guard {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.input.seek(pos)
            }
        }
        impl Read for Guard {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let start = self.input.position();
                let end = start + buf.len() as u64;
                assert!(self.skip.iter().all(|r| end <= r.start || start >= r.end));
                self.input.read(buf)
            }
        }
        let check = |raw: Vec<u8>, skip| {
            let size = raw.len() as u64;
            let guard = Guard {
                input: Cursor::new(raw),
                skip,
            };
            let r = analyze(Path::new("metadata-only"), guard, size).unwrap();
            assert_eq!(r["packets"], 2);
            assert_eq!(r["bytes"], 8);
        };
        check(
            hex("
            d4c3b2a1 02000400 00000000 00000000 04000000 01000000
            00000000 00000000 04000000 04000000 00000000
            01000000 00000000 04000000 04000000 00000000
        "),
            vec![40..44, 60..64],
        );
        let mut raw = ng();
        raw.extend(hex("
            01000000 20000000 01000000 04000000 02000400 00000000 00000000 20000000
            06000000 24000000 00000000 00000000 00000000 04000000 04000000 00000000 24000000
            03000000 14000000 04000000 00000000 14000000
        "));
        check(raw, vec![48..52, 88..92, 108..112]);
    }

    #[test]
    fn shrinking_buckets_keep_time_order_and_counts_across_epoch() {
        let mut stats = Stats::default();
        let iface = Interface {
            link: 1,
            snap: 0,
            per_second: 1,
            offset: 0,
        };
        for i in (-1000..=1000).rev() {
            let t = i128::from(i) * 505 * NS_PER_MS;
            stats.packet(&iface, Some(t), 7, 7).unwrap();
            assert!(stats.bins.len() <= MAX_BINS as usize);
        }
        let r = stats.summary(Path::new("sample"), "PCAPNG");
        let bins = r["bins"].as_array().unwrap();
        assert!((2..=MAX_BINS as usize).contains(&bins.len()));
        assert!(bins.windows(2).all(|b| b[0]["endMs"] == b[1]["startMs"]));
        assert_eq!(
            bins.iter()
                .map(|b| b["packets"].as_u64().unwrap())
                .sum::<u64>(),
            2001
        );
        assert_eq!(
            bins.iter()
                .map(|b| b["bytes"].as_u64().unwrap())
                .sum::<u64>(),
            14007
        );
        stats.total.packets = MAX_PACKETS;
        assert!(stats.packet(&iface, None, 0, 0).is_err());
    }

    #[test]
    fn classic_rejects_partial_files_and_inconsistent_lengths() {
        let err = analyze(Path::new("oversized"), Cursor::new([]), MAX_BYTES + 1).unwrap_err();
        assert!(err.contains("1 GiB"));
        assert!(parse(&[]).is_err());
        assert!(parse(&[0; 24]).is_err());
        let header = hex("d4c3b2a1 02000400 00000000 00000000 04000000 01000000");
        for item in [
            "00000000",
            "00000000 00000000 01000000 01000000",
            "00000000 00000000 04000000 02000000 00000000",
            "00000000 00000000 05000000 05000000 0000000000",
            "00000000 40420f00 00000000 00000000",
            "00000000 00000000 ffffffff ffffffff",
        ] {
            assert!(
                parse(&[header.clone(), hex(item)].concat()).is_err(),
                "{item}"
            );
        }
    }

    #[test]
    fn ng_checks_all_block_and_section_boundaries() {
        let raw = [ng(), interface()].concat();
        for item in [
            "01000000 08000000",                                     // impossible header
            "01000000 14000000 01000000 00000000",                   // truncated
            "01000000 14000000 01000000 00000000 15000000",          // trailer
            "01000000 18000000 01000000 00000000 09000100 18000000", // option
            "06000000 20000000 00000000 00000000 00000000 03000000 03000000 20000000", // missing body
            "06000000 20000000 01000000 00000000 00000000 00000000 00000000 20000000", // missing interface
            "03000000 10000000 05000000 10000000", // missing simple packet body
            "0a0d0d0a 1c000000 4d3c2b1a 01000000 0c00000000000000 1c000000", // claimed extra block
        ] {
            assert!(parse(&[raw.clone(), hex(item)].concat()).is_err(), "{item}");
        }
        let reset = [raw, ng(), hex("03000000 10000000 00000000 10000000")].concat();
        assert!(parse(&reset).is_err());
    }
}
