use chrono::Utc;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use uuid::Uuid;

const BREAKPOINT_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_PAUSED_FLOWS: usize = 100;
const MAX_BREAKPOINT_BYTES: usize = 1 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HeaderField {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PausedFlow {
    pub id: String,
    pub phase: String, // "request" | "response"
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub status_code: u16,
    #[serde(default)]
    pub headers: Vec<HeaderField>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub body_kind: String, // "text" | "hex"
    #[serde(default, skip_serializing_if = "is_false")]
    pub body_omitted: bool,
    pub at: i64,
    pub deadline: i64,
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}
fn is_false(v: &bool) -> bool {
    !*v
}

impl PausedFlow {
    pub fn validate(&self) -> Result<(), String> {
        if self.phase == "request" {
            if self.method.trim().is_empty() {
                return Err("请求方法不能为空".into());
            }
            if url::Url::parse(self.url.trim()).is_err() {
                return Err("请求 URL 无效".into());
            }
        } else if self.phase == "response" && !(100..=599).contains(&self.status_code) {
            return Err("状态码需在 100–599 之间".into());
        }
        if !self.body_omitted && self.body_kind == "hex" {
            let compact: String = self.body.chars().filter(|c| !c.is_whitespace()).collect();
            hex::decode(&compact).map_err(|_| "Body Hex 无效".to_owned())?;
        }
        Ok(())
    }

    pub fn decoded_body(&self) -> Option<Vec<u8>> {
        if self.body_omitted {
            return None;
        }
        if self.body_kind == "hex" {
            let compact: String = self.body.chars().filter(|c| !c.is_whitespace()).collect();
            hex::decode(&compact).ok()
        } else {
            Some(self.body.as_bytes().to_vec())
        }
    }

    pub fn headers_map(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for h in &self.headers {
            let name = h.name.trim();
            if !name.is_empty() {
                map.insert(name.to_owned(), h.value.clone());
            }
        }
        map
    }
}

#[derive(Debug)]
pub struct BreakpointDecision {
    pub abort: bool,
    pub edited: Option<PausedFlow>,
}

struct PausedEntry {
    flow: PausedFlow,
    tx: oneshot::Sender<BreakpointDecision>,
}

type OnChange = Arc<dyn Fn(Vec<PausedFlow>) + Send + Sync>;

pub struct BreakpointHub {
    paused: Mutex<Vec<PausedEntry>>,
    on_change: Mutex<Option<OnChange>>,
}

impl Default for BreakpointHub {
    fn default() -> Self {
        Self::new()
    }
}

impl BreakpointHub {
    pub fn new() -> Self {
        Self {
            paused: Mutex::new(Vec::new()),
            on_change: Mutex::new(None),
        }
    }

    pub fn set_on_change(&self, cb: impl Fn(Vec<PausedFlow>) + Send + Sync + 'static) {
        *self.on_change.lock() = Some(Arc::new(cb));
    }

    fn notify(&self) {
        let list = self.list();
        let callback = self.on_change.lock().clone();
        if let Some(cb) = callback {
            cb(list);
        }
    }

    pub fn list(&self) -> Vec<PausedFlow> {
        self.paused.lock().iter().map(|e| e.flow.clone()).collect()
    }

    pub fn resolve(&self, id: &str, abort: bool, edited: Option<PausedFlow>) -> Result<(), String> {
        if let Some(ref flow) = edited {
            flow.validate()?;
        }
        let entry = {
            let mut guard = self.paused.lock();
            let pos = guard
                .iter()
                .position(|e| e.flow.id == id)
                .ok_or_else(|| "断点已结束（超时、客户端断开或已放行）".to_owned())?;
            guard.remove(pos)
        };
        let _ = entry.tx.send(BreakpointDecision { abort, edited });
        self.notify();
        Ok(())
    }

    pub fn release_all(&self) {
        let items: Vec<PausedEntry> = std::mem::take(&mut *self.paused.lock());
        let had = !items.is_empty();
        for entry in items {
            let _ = entry.tx.send(BreakpointDecision {
                abort: false,
                edited: None,
            });
        }
        if had {
            self.notify();
        }
    }

    pub async fn pause(
        &self,
        phase: &str,
        method: &str,
        url: &str,
        status_code: u16,
        headers: &BTreeMap<String, String>,
        body: &[u8],
    ) -> BreakpointDecision {
        self.pause_optional(phase, method, url, status_code, headers, Some(body))
            .await
    }

    pub(crate) async fn pause_optional(
        &self,
        phase: &str,
        method: &str,
        url: &str,
        status_code: u16,
        headers: &BTreeMap<String, String>,
        body: Option<&[u8]>,
    ) -> BreakpointDecision {
        let id = format!("bp-{}", Uuid::new_v4().simple());
        let now_ms = Utc::now().timestamp_millis();
        let deadline_ms = now_ms + BREAKPOINT_TIMEOUT.as_millis() as i64;
        let header_list = headers
            .iter()
            .map(|(k, v)| HeaderField {
                name: k.clone(),
                value: v.clone(),
            })
            .collect();

        let omitted = body.is_none();
        let body = body.unwrap_or_default();
        let (body_text, body_kind, body_omitted) = if omitted || body.len() > MAX_BREAKPOINT_BYTES {
            (String::new(), "text".into(), true)
        } else if crate::types::is_binary_body(body) {
            (hex::encode(body), "hex".into(), false)
        } else {
            (
                String::from_utf8_lossy(body).into_owned(),
                "text".into(),
                false,
            )
        };

        let flow = PausedFlow {
            id: id.clone(),
            phase: phase.to_owned(),
            method: method.to_owned(),
            url: url.to_owned(),
            status_code,
            headers: header_list,
            body: body_text,
            body_kind,
            body_omitted,
            at: now_ms,
            deadline: deadline_ms,
        };

        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.paused.lock();
            if guard.len() >= MAX_PAUSED_FLOWS {
                return BreakpointDecision {
                    abort: false,
                    edited: None,
                };
            }
            guard.push(PausedEntry { flow, tx });
        }
        // The timeout future itself is dropped on client cancellation.
        let _registration = Registration { hub: self, id };
        self.notify();
        match tokio::time::timeout(BREAKPOINT_TIMEOUT, rx).await {
            Ok(Ok(decision)) => decision,
            _ => BreakpointDecision {
                abort: false,
                edited: None,
            },
        }
    }
}

struct Registration<'a> {
    hub: &'a BreakpointHub,
    id: String,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let removed = {
            let mut entries = self.hub.paused.lock();
            entries
                .iter()
                .position(|e| e.flow.id == self.id)
                .map(|i| entries.remove(i))
        };
        if removed.is_some() {
            self.hub.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn abort_releases_slot_and_notifies_once() {
        let hub = Arc::new(BreakpointHub::new());
        let counts = Arc::new(Mutex::new(Vec::new()));
        let log = counts.clone();
        hub.set_on_change(move |items| log.lock().push(items.len()));
        for cancel in [true, false] {
            let target = hub.clone();
            let task = tokio::spawn(async move {
                target
                    .pause(
                        "request",
                        "POST",
                        "https://example.test",
                        0,
                        &BTreeMap::new(),
                        b"body",
                    )
                    .await
            });
            tokio::task::yield_now().await;
            let id = hub.list()[0].id.clone();
            if cancel {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                hub.resolve(&id, true, None).unwrap();
                assert!(task.await.unwrap().abort);
            }
            assert!(hub.list().is_empty());
        }
        assert_eq!(*counts.lock(), [1, 0, 1, 0]);
    }
}
