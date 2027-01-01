use crate::types::{SSE_TIMELINE_LIMIT, SseStats};

/// Observe the wire without retaining fields, IDs or even a partial line. The
/// browser dispatches a data block on a blank line, never on transport EOF.
#[derive(Default)]
pub(super) struct Observer {
    pub stats: Box<SseStats>,
    first_line: bool,
    after_cr: bool,
    prefix: [u8; 8], // optional UTF-8 BOM + "data:"
    len: usize,
    has_data: bool,
    non_empty: bool,
}

impl Observer {
    pub fn new(stats: Box<SseStats>) -> Self {
        Self {
            stats,
            first_line: true,
            ..Default::default()
        }
    }

    pub fn push(&mut self, chunk: &[u8], ms: u64) {
        if chunk.is_empty() {
            return;
        }
        self.stats.first_byte_ms.get_or_insert(ms);
        self.stats.last_activity_ms = Some(ms);
        if self.stats.encoded {
            return;
        }
        for &byte in chunk {
            if self.after_cr {
                self.after_cr = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if matches!(byte, b'\r' | b'\n') {
                self.finish_line(ms);
                self.after_cr = byte == b'\r';
            } else if self.len < self.prefix.len() {
                self.prefix[self.len] = byte;
                self.len += 1;
            } else if !self.non_empty
                && !byte.is_ascii_whitespace()
                && self.line().starts_with(b"data:")
            {
                self.non_empty = true;
            }
        }
    }

    fn line(&self) -> &[u8] {
        let line = &self.prefix[..self.len];
        if self.first_line {
            line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)
        } else {
            line
        }
    }

    fn finish_line(&mut self, ms: u64) {
        let line = self.line();
        if line.is_empty() {
            if self.has_data {
                self.dispatch(ms);
            }
            self.has_data = false;
            self.non_empty = false;
        } else if line.starts_with(b":") {
            self.stats.heartbeat_count += 1;
            self.stats.last_heartbeat_ms = Some(ms);
        } else if let Some(value) = line.strip_prefix(b"data:") {
            self.non_empty |= value.iter().any(|byte| !byte.is_ascii_whitespace());
            self.has_data = true;
        } else if line == b"data" {
            self.has_data = true;
        }
        self.first_line = false;
        self.len = 0;
    }

    fn dispatch(&mut self, ms: u64) {
        let stats = &mut self.stats;
        stats.event_count += 1;
        stats.first_event_ms.get_or_insert(ms);
        if self.non_empty {
            stats.first_data_ms.get_or_insert(ms);
        }
        if let Some(prev) = stats.last_event_ms.replace(ms) {
            let gap = ms.saturating_sub(prev);
            if stats.max_gap_ms.is_none_or(|old| gap > old) {
                stats.max_gap_ms = Some(gap);
                stats.max_gap_event = Some(stats.event_count);
                stats.max_gap_at_ms = Some(ms);
            }
        }
        if stats.timeline.len() == SSE_TIMELINE_LIMIT {
            stats.timeline.pop_front();
        }
        stats.timeline.push_back(ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_timeline_keeps_only_the_latest_offsets_during_deserialization() {
        let n = SSE_TIMELINE_LIMIT * 3;
        let input = serde_json::json!({"eventCount": n, "timeline": (0..n).collect::<Vec<_>>()});
        let stats: SseStats = serde_json::from_slice(&serde_json::to_vec(&input).unwrap()).unwrap();
        assert_eq!(stats.timeline.len(), SSE_TIMELINE_LIMIT);
        assert_eq!(stats.event_count, n as u64);
        assert_eq!(
            stats.timeline.front(),
            Some(&((n - SSE_TIMELINE_LIMIT) as u64))
        );
        assert_eq!(stats.timeline.back(), Some(&((n - 1) as u64)));
        let old: SseStats = serde_json::from_str("{}").unwrap();
        assert!(old.timeline.is_empty());
    }

    #[test]
    fn split_utf8_crlf_heartbeats_and_multiline_events() {
        let mut observer = Observer::new(Box::default());
        observer.push(b"", 0);
        assert_eq!(observer.stats.first_byte_ms, None);
        for &byte in "\u{feff}: ping\r\n\r\nid: 1\n\nevent: test\r\rdata\r\n\r".as_bytes() {
            observer.push(&[byte], 0);
        }
        assert_eq!(observer.stats.first_byte_ms, Some(0));
        assert_eq!(observer.stats.first_event_ms, Some(0));
        assert_eq!(observer.stats.first_data_ms, None);
        assert_eq!(observer.stats.max_gap_ms, None);
        for &byte in "\ndata:  \t\ndata:      你好\n: ping\n\n".as_bytes() {
            observer.push(&[byte], 15);
        }
        observer.push(b"data: \r\rdata: partial\n", 20);
        let stats = &observer.stats;
        assert_eq!(stats.event_count, 3);
        assert_eq!(stats.heartbeat_count, 2);
        assert_eq!(stats.last_heartbeat_ms, Some(15));
        assert_eq!(stats.first_data_ms, Some(15));
        assert_eq!(stats.max_gap_ms, Some(15));
        assert_eq!(stats.max_gap_event, Some(2));
        assert_eq!(stats.max_gap_at_ms, Some(15));
        assert_eq!(stats.timeline, [0, 15, 20]);
    }

    #[test]
    fn counts_and_longest_gap_survive_timeline_eviction() {
        let mut observer = Observer::new(Box::default());
        observer.push(b"data:\n\ndata:\n\n", 0);
        assert_eq!(observer.stats.max_gap_ms, Some(0));
        for ms in 100..(100 + SSE_TIMELINE_LIMIT as u64) {
            observer.push(b"data: 1\n\n", ms);
        }
        let stats = &observer.stats;
        assert_eq!(stats.event_count, SSE_TIMELINE_LIMIT as u64 + 2);
        assert_eq!(stats.timeline.len(), SSE_TIMELINE_LIMIT);
        assert_eq!(stats.timeline.front(), Some(&100));
        assert_eq!(stats.first_event_ms, Some(0));
        assert_eq!(stats.max_gap_ms, Some(100));
        assert_eq!(stats.max_gap_event, Some(3));
    }

    #[test]
    fn content_encoding_only_measures_transport() {
        let mut observer = Observer::new(Box::new(SseStats {
            encoded: true,
            ..Default::default()
        }));
        observer.push(b"data: embedded text\n\n", 0);
        assert_eq!(observer.stats.first_byte_ms, Some(0));
        assert_eq!(observer.stats.first_event_ms, None);
        assert_eq!(observer.stats.event_count, 0);
    }
}
