use regex::bytes::{CaptureLocations, Regex, RegexBuilder};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

const READ_BYTES: usize = 4 << 20;
const WINDOW_BYTES: usize = 64 << 20;
const OVERLAP: usize = WINDOW_BYTES / 2;
const PREVIEW_BYTES: usize = 4096;
pub const PREVIEW_ROWS: usize = 1000;

pub fn warning(total: u64) -> &'static str {
    if total > WINDOW_BYTES as u64 {
        "文件超过 64 MiB，按 32 MiB 重叠分段扫描，超长跨段匹配可能遗漏或不完整。"
    } else {
        ""
    }
}

pub struct Pattern {
    regex: Regex,
    pub global: bool,
    unicode: bool,
}

pub fn compile(pattern: &str, flags: &str) -> Result<Pattern, String> {
    if pattern.is_empty() {
        return Err("请输入正则表达式".into());
    }
    // Old callers omitted u while still treating input as UTF-8. Only the
    // desktop's explicit byte mode opts out of scalar matching.
    let unicode = !flags.contains('b');
    let regex = RegexBuilder::new(pattern)
        .unicode(unicode)
        .case_insensitive(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .dot_matches_new_line(flags.contains('s'))
        .build()
        .map_err(|e| format!("正则无效：{e}"))?;
    Ok(Pattern {
        regex,
        global: flags.contains('g'),
        unicode,
    })
}

pub struct Match<'a> {
    pub offset: u64,
    byte_mode: bool,
    text: &'a [u8],
    buffer: &'a [u8],
    locations: &'a CaptureLocations,
}

impl Match<'_> {
    pub fn text(&self) -> &[u8] {
        self.text
    }
    pub fn groups(&self) -> impl Iterator<Item = &[u8]> {
        (1..self.locations.len()).map(|i| {
            self.locations
                .get(i)
                .map_or(&[][..], |(start, end)| &self.buffer[start..end])
        })
    }
    pub fn preview_size(&self) -> usize {
        let bytes = self.text.len().min(PREVIEW_BYTES)
            + self
                .groups()
                .map(|g| g.len().min(PREVIEW_BYTES) + 8)
                .sum::<usize>();
        if self.byte_mode { bytes * 2 } else { bytes }
    }
    pub fn display<'a>(&self, bytes: &'a [u8]) -> Cow<'a, str> {
        if self.byte_mode && std::str::from_utf8(bytes).is_err() {
            return Cow::Owned(format!("hex:{}", hex::encode(bytes)));
        }
        String::from_utf8_lossy(bytes)
    }
    pub fn preview(&self) -> Value {
        let bytes = self.text();
        json!({
            "index":self.offset,"length":bytes.len(),"match":self.clip(bytes),
            "groups":self.groups().map(|s| self.clip(s)).collect::<Vec<_>>(),
            "truncated":bytes.len()>PREVIEW_BYTES,
        })
    }
    fn clip(&self, bytes: &[u8]) -> String {
        if bytes.len() <= PREVIEW_BYTES {
            return self.display(bytes).into_owned();
        }
        let mut n = PREVIEW_BYTES;
        while !self.byte_mode && n > 0 && bytes[n] & 0xc0 == 0x80 {
            n -= 1;
        }
        format!("{}\n…（匹配内容已截断）", self.display(&bytes[..n]))
    }
}

/// Only split the regex haystack if it exceeds the in-memory window.
/// Reading in smaller blocks keeps cancellation separate from match boundaries.
pub fn scan(
    mut file: impl Read,
    total: u64,
    pattern: &Pattern,
    cancel: &AtomicBool,
    mut emit: impl FnMut(Match<'_>) -> Result<(), String>,
    mut progress: impl FnMut(u64, u64),
) -> Result<u64, String> {
    let mut buf = Vec::with_capacity(total.min(WINDOW_BYTES as u64) as usize);
    let mut base = 0u64;
    let mut cursor = 0;
    let mut count = 0;
    let mut previous_end = None;
    let mut locations = pattern.regex.capture_locations();
    while !cancel.load(Ordering::Relaxed) {
        let retained = buf.len();
        let target = (total - base).min(WINDOW_BYTES as u64) as usize;
        buf.resize(target, 0);
        let mut read = base + retained as u64;
        for block in buf[retained..].chunks_mut(READ_BYTES) {
            if cancel.load(Ordering::Relaxed) {
                return Ok(count);
            }
            file.read_exact(block)
                .map_err(|e| format!("读取文件失败：{e}"))?;
            read += block.len() as u64;
            if read < base + target as u64 {
                progress(read, count);
            }
        }
        let eof = read == total;
        if eof
            && file
                .read(&mut [0])
                .map_err(|e| format!("读取文件失败：{e}"))?
                != 0
        {
            return Err("扫描时文件大小已变化，请重新扫描".into());
        }
        // A match starting inside the trailing overlap needs the next window.
        let safe = if eof { buf.len() } else { buf.len() - OVERLAP };
        while cursor <= buf.len() && !cancel.load(Ordering::Relaxed) {
            let Some(found) = pattern.regex.captures_read_at(&mut locations, &buf, cursor) else {
                break;
            };
            if !eof && found.start() >= safe {
                break;
            }
            let start = base + found.start() as u64;
            if !eof && found.end() == buf.len() {
                return Err("单条跨段匹配超过 32 MiB，无法确认匹配的结束位置".into());
            }
            cursor = found.end();
            if found.is_empty() {
                cursor += 1;
                while pattern.unicode && cursor < buf.len() && buf[cursor] & 0xc0 == 0x80 {
                    cursor += 1;
                }
                if previous_end == Some(start) {
                    continue;
                }
            }
            previous_end = Some(base + found.end() as u64);
            emit(Match {
                offset: start,
                byte_mode: !pattern.unicode,
                text: found.as_bytes(),
                buffer: &buf,
                locations: &locations,
            })?;
            count += 1;
            if !pattern.global {
                progress(base + buf.len() as u64, count);
                return Ok(count);
            }
        }
        progress(base + buf.len() as u64, count);
        if eof {
            break;
        }
        // Retain a full UTF-8 codepoint before the cursor for anchors and word boundaries.
        cursor = cursor.max(safe);
        let drop = cursor.saturating_sub(4);
        buf.drain(..drop);
        cursor -= drop;
        base += drop as u64;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn collect(re: &Pattern, data: &[u8]) -> Vec<Value> {
        let mut rows = Vec::new();
        let count = scan(
            data,
            data.len() as u64,
            re,
            &AtomicBool::new(false),
            |m| {
                rows.push(m.preview());
                Ok(())
            },
            |_, _| {},
        )
        .unwrap();
        assert_eq!(count as usize, rows.len());
        rows
    }

    #[test]
    fn file_unicode_flag_uses_characters_or_bytes_but_keeps_byte_offsets() {
        let text = "中a".as_bytes();
        let chars = collect(&compile(".", "gu").unwrap(), text);
        assert_eq!(chars.len(), 2);
        assert_eq!(chars[0]["length"], 3);
        assert_eq!(chars[1]["index"], 3);
        assert_eq!(collect(&compile(".", "g").unwrap(), text), chars);
        let bytes = collect(&compile(".", "gb").unwrap(), text);
        assert_eq!(bytes.len(), 4);
        assert_eq!(bytes[0]["length"], 1);
        assert_eq!(bytes[0]["match"], "hex:e4");
    }

    #[test]
    fn flags_groups_and_utf8_clipping() {
        let re = compile("^foo.(bar)(baz)?$", "gimsu").unwrap();
        let rows = collect(&re, b"x\nFoo\nbar\ny");
        assert_eq!(
            rows[0],
            json!({"index":2,"length":7,"match":"Foo\nbar","groups":["bar",""],"truncated":false})
        );
        let text = "中".repeat(1700);
        let rows = collect(&compile(".+", "").unwrap(), text.as_bytes());
        assert_eq!(rows[0]["truncated"], true);
        assert!(!rows[0]["match"].as_str().unwrap().contains('�'));
    }

    #[test]
    fn byte_offsets_across_chunk_edges_without_duplicates() {
        let mut data = vec![b'x'; READ_BYTES * 2];
        let offsets = [
            READ_BYTES - (1 << 20) - 2,
            READ_BYTES - 2,
            READ_BYTES + (1 << 20) + 2,
            READ_BYTES * 2 - 4,
        ];
        for offset in offsets {
            data[offset..offset + 4].copy_from_slice(b"ab12");
        }
        let rows = collect(&compile("ab([0-9]+)", "g").unwrap(), &data);
        assert_eq!(rows.len(), offsets.len());
        for (row, offset) in rows.iter().zip(offsets) {
            assert_eq!(row["index"], offset);
            assert_eq!(row["match"], "ab12");
        }
        let rows = collect(&compile(r"\A|\z", "g").unwrap(), &data);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["index"], 0);
        assert_eq!(rows[1]["index"], data.len());
    }

    #[test]
    fn cancellation_is_checked_between_reads() {
        let total = (READ_BYTES * 2) as u64;
        let mut reader = std::io::repeat(b'a').take(total);
        let cancel = AtomicBool::new(false);
        let count = scan(
            &mut reader,
            total,
            &compile("a", "g").unwrap(),
            &cancel,
            |_| panic!("the cancelled matcher should not run"),
            |_, _| cancel.store(true, Ordering::Relaxed),
        )
        .unwrap();
        assert_eq!(count, 0);
        assert_eq!(reader.limit(), READ_BYTES as u64);
    }

    #[test]
    fn handles_empty_matches_without_splitting_unicode() {
        let rows = collect(&compile("a*", "g").unwrap(), "中a".as_bytes());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["index"], 0);
        assert_eq!(rows[1]["index"], 3);
        assert_eq!(rows[1]["match"], "a");
    }
}
