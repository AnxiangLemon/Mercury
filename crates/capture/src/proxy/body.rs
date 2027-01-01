use super::{MAX_STREAM_CAPTURE_BYTES, ProxyBody, STREAM_DIRECT_THRESHOLD};
use crate::storage::search::decode_for_capture;
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use http_body_util::{BodyExt, BodyStream, StreamBody};
use hyper::body::{Body, Frame};
use parking_lot::Mutex;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Per-manager limit for bodies retained by concurrent transfers, independent
/// of the history quota. Never stall a connection waiting for a long-lived SSE.
#[derive(Clone)]
pub(super) struct Budget {
    free: Arc<AtomicUsize>,
    pub(super) limit: usize,
    headroom: usize,
}

impl Default for Budget {
    fn default() -> Self {
        // Keep room for an ordinary edited or encoded request and response.
        Self::new(256 << 20, 2 * MAX_STREAM_CAPTURE_BYTES)
    }
}

impl Budget {
    pub(super) fn used_bytes(&self) -> usize {
        self.limit.saturating_sub(self.free.load(Ordering::Relaxed))
    }

    fn new(bytes: usize, headroom: usize) -> Self {
        Self {
            free: Arc::new(AtomicUsize::new(bytes)),
            limit: bytes,
            headroom,
        }
    }
}

/// Only the sampler grows a live transfer. Once it finishes, the capture
/// owner can extend the same charge for decoded bytes even with a live reader.
pub(super) type Reservation = Arc<Lease>;
pub(super) struct Lease {
    budget: Budget,
    held: AtomicUsize,
    streaming: bool,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.budget
            .free
            .fetch_add(*self.held.get_mut(), Ordering::Relaxed);
    }
}

impl Lease {
    fn capacity_for(&self, target: usize) -> usize {
        if self.streaming {
            self.grow_to(target)
        } else {
            self.held.load(Ordering::Relaxed).min(target)
        }
    }

    fn grow_to(&self, target: usize) -> usize {
        let held = self.held.load(Ordering::Relaxed);
        if held >= target {
            return target;
        }
        let want = target - held;
        let floor = if self.streaming {
            self.budget.headroom
        } else {
            0
        };
        let available = |free: usize| want.min(free.saturating_sub(floor));
        let Ok(previous) =
            self.budget
                .free
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |free| {
                    (free > floor).then(|| free - available(free))
                })
        else {
            return held;
        };
        let added = available(previous);
        self.held.fetch_add(added, Ordering::Relaxed);
        held + added
    }
}

fn buffer_limit(editing: bool) -> usize {
    if editing {
        MAX_STREAM_CAPTURE_BYTES
    } else {
        STREAM_DIRECT_THRESHOLD as usize
    }
}

fn stream_direct(body: &ProxyBody, editing: bool, immediate: bool) -> bool {
    immediate
        || body
            .size_hint()
            .exact()
            .map_or(!editing, |len| len > buffer_limit(editing) as u64)
}

pub(super) fn reserve(
    budget: &Budget,
    body: &ProxyBody,
    editing: bool,
    encoded: bool,
    force_stream: bool,
) -> Option<Reservation> {
    let streaming = stream_direct(body, editing, force_stream);
    let bytes = if streaming {
        0
    } else if editing || encoded {
        MAX_STREAM_CAPTURE_BYTES
    } else {
        // The non-editing buffered path has a known size below the threshold.
        body.size_hint().exact().unwrap_or_default() as usize
    };
    if bytes != 0 {
        budget
            .free
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |free| {
                free.checked_sub(bytes)
            })
            .ok()?;
    }
    Some(Arc::new(Lease {
        budget: budget.clone(),
        held: AtomicUsize::new(bytes),
        streaming,
    }))
}

/// Charge the retained request or response after decoding and before waiting
/// for storage. Only the capture copy can be shortened, never the wire body.
pub(super) fn account_capture(
    reservation: &mut Option<Reservation>,
    capture: &mut CapturedBody,
) -> bool {
    let retained = reservation
        .as_ref()
        .map_or(0, |lease| lease.grow_to(capture.bytes.len()));
    let shortfall = retained < capture.bytes.len();
    if shortfall {
        capture.bytes.truncate(retained);
        capture.truncated = true;
    }
    // Vec::truncate alone would keep the entire decompression buffer alive.
    if capture.bytes.capacity() > retained {
        capture.bytes = std::mem::take(&mut capture.bytes)
            .into_boxed_slice()
            .into_vec();
    }
    // An early reply can still have a live upload reader. Keep its allowance
    // until it goes away, even if the decoded representation is smaller.
    if let Some(lease) = reservation.as_mut().and_then(Arc::get_mut) {
        let held = lease.held.get_mut();
        if retained < *held {
            lease
                .budget
                .free
                .fetch_add(*held - retained, Ordering::Relaxed);
            *held = retained;
        }
    }
    shortfall
}

/// An edit needs the complete entity. If a chunked upload/download outgrows
/// the budget, replay exactly the bytes already read before polling its tail.
pub(super) enum Prepared {
    Complete(Vec<u8>),
    Stream(ProxyBody),
}

/// The bytes kept for inspection can be shorter (capture/preview limit) or
/// longer (decompression) than the body that actually passed through the proxy.
#[derive(Default)]
pub(super) struct CapturedBody {
    pub bytes: Vec<u8>,
    pub wire_size: usize,
    pub decoded: bool,
    pub truncated: bool,
    pub decode_failed: bool,
}

impl CapturedBody {
    pub(super) fn capture<'a>(
        wire: impl Into<Cow<'a, [u8]>>,
        headers: &BTreeMap<String, String>,
        wire_size: usize,
        incomplete: bool,
    ) -> Self {
        let wire = wire.into();
        let truncated = incomplete || wire_size > wire.len();
        let mut decode_failed = false;
        if !truncated && !wire.is_empty() {
            match decode_for_capture(&wire, headers) {
                Ok(Some((bytes, truncated))) => {
                    return Self {
                        bytes,
                        wire_size,
                        decoded: true,
                        truncated,
                        decode_failed: false,
                    };
                }
                Ok(None) => {}
                Err(_) => decode_failed = true,
            }
        }
        Self {
            bytes: wire.into_owned(),
            wire_size,
            decoded: false,
            truncated,
            decode_failed,
        }
    }
}

pub(super) async fn prepare(
    body: ProxyBody,
    editing: bool,
    immediate: bool,
) -> std::io::Result<Prepared> {
    prepare_observed(body, editing, immediate, || {}).await
}

pub(super) async fn prepare_observed(
    mut body: ProxyBody,
    editing: bool,
    immediate: bool,
    first_data: impl FnOnce(),
) -> std::io::Result<Prepared> {
    if body.is_end_stream() {
        return Ok(Prepared::Complete(Vec::new()));
    }
    if stream_direct(&body, editing, immediate) {
        return Ok(Prepared::Stream(body));
    }
    let limit = buffer_limit(editing);
    let mut bytes = Vec::new();
    let mut first_data = Some(first_data);
    while let Some(frame) = body.frame().await {
        let frame = frame?;
        if frame.data_ref().is_some_and(|data| !data.is_empty())
            && let Some(mark) = first_data.take()
        {
            mark();
        }
        if let Some(chunk) = frame.data_ref()
            && chunk.len() <= limit - bytes.len()
        {
            bytes.extend_from_slice(chunk);
            continue;
        }
        let prefix = (!bytes.is_empty()).then(|| Ok(Frame::data(Bytes::from(bytes))));
        let frames =
            stream::iter(prefix.into_iter().chain([Ok(frame)])).chain(BodyStream::new(body));
        return Ok(Prepared::Stream(BodyExt::boxed(StreamBody::new(frames))));
    }
    Ok(Prepared::Complete(bytes))
}

#[derive(Default)]
pub(super) struct Sample {
    pub(super) bytes: Vec<u8>,
    pub(super) total: usize,
    reservation: Option<Reservation>,
    allowance: usize,
    budget_exhausted: bool,
    finished: bool,
}

impl Sample {
    pub(super) fn finish(&mut self) -> Vec<u8> {
        self.finished = true;
        std::mem::take(&mut self.bytes)
    }

    pub(super) fn new(reservation: Option<&Reservation>) -> Self {
        Self {
            reservation: reservation.cloned(),
            ..Default::default()
        }
    }

    pub(super) fn budget_exhausted(&self) -> bool {
        self.budget_exhausted
    }

    /// True only on the first budget shortfall. After a gap, never append
    /// later bytes to a partial prefix, even if another transfer frees space.
    pub(super) fn push(&mut self, data: &[u8]) -> bool {
        self.total = self.total.saturating_add(data.len());
        let Some(lease) = &self.reservation else {
            return false;
        };
        if self.finished
            || self.budget_exhausted
            || self.bytes.len() == MAX_STREAM_CAPTURE_BYTES
            || data.is_empty()
        {
            return false;
        }
        let len = self.bytes.len();
        let needed = len + data.len().min(MAX_STREAM_CAPTURE_BYTES - len);
        if needed > self.allowance {
            // Charge before copying. Geometric growth avoids reallocating on
            // every event. Idle streams do not need any permits.
            let target = needed
                .max(self.allowance * 2)
                .clamp(1024, MAX_STREAM_CAPTURE_BYTES);
            self.allowance = lease.capacity_for(target);
            self.bytes.reserve_exact(self.allowance - len);
            self.budget_exhausted = self.allowance < needed;
        }
        self.bytes
            .extend_from_slice(&data[..needed.min(self.allowance) - len]);
        self.budget_exhausted
    }

    pub(super) fn wrap(body: ProxyBody, sample: Arc<Mutex<Self>>) -> ProxyBody {
        body.map_frame(move |frame| {
            if let Some(chunk) = frame.data_ref() {
                sample.lock().push(chunk);
            }
            frame
        })
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unknown_length() -> ProxyBody {
        let input = stream::pending::<Result<Frame<Bytes>, std::io::Error>>();
        BodyExt::boxed(StreamBody::new(input))
    }

    #[test]
    fn idle_and_tiny_streams_charge_only_their_growing_buffers() {
        let budget = Budget::default();
        let initial = budget.free.load(Ordering::Relaxed);
        let mut samples: Vec<_> = (0..20)
            .map(|i| {
                let lease = reserve(&budget, &unknown_length(), false, i % 2 == 0, false).unwrap();
                Sample::new(Some(&lease))
            })
            .collect();
        assert_eq!(budget.free.load(Ordering::Relaxed), initial);
        for sample in &mut samples {
            assert!(!sample.push(b"data: x\n\n"));
        }
        assert_eq!(initial - budget.free.load(Ordering::Relaxed), 20 * 1024);
        assert!(!samples[0].push(&[b'x'; 1024]));
        assert_eq!(initial - budget.free.load(Ordering::Relaxed), 21 * 1024);
        drop(samples);
        assert_eq!(budget.free.load(Ordering::Relaxed), initial);
    }

    #[test]
    fn concurrent_streams_do_not_race_away_the_headroom() {
        let budget = Budget::new(32 << 10, 8 << 10);
        let barrier = std::sync::Barrier::new(12);
        let samples: Vec<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..12)
                .map(|_| {
                    scope.spawn(|| {
                        let lease = reserve(&budget, &unknown_length(), false, false, false);
                        let mut sample = Sample::new(lease.as_ref());
                        barrier.wait();
                        sample.push(&[0; 4096]);
                        sample
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect()
        });
        assert_eq!(
            samples.iter().map(|s| s.bytes.len()).sum::<usize>(),
            24 << 10
        );
        assert_eq!(budget.free.load(Ordering::Relaxed), 8 << 10);
        drop(samples);
        assert_eq!(budget.free.load(Ordering::Relaxed), 32 << 10);
    }

    #[test]
    fn streaming_quota_protects_small_requests_and_never_splices_a_gap() {
        let budget = Budget::new(12, 4);
        let fixed = super::super::full_body("1234");
        let competing = reserve(&budget, &fixed, false, false, false).unwrap();
        let streaming = reserve(&budget, &unknown_length(), false, false, false).unwrap();
        let mut sample = Sample::new(Some(&streaming));
        assert!(sample.push(b"012345"));
        assert_eq!(sample.bytes, b"0123");
        assert!(sample.budget_exhausted());
        let small = reserve(&budget, &fixed, false, false, false).unwrap();
        assert_eq!(budget.free.load(Ordering::Relaxed), 0);
        drop((competing, small));
        assert!(!sample.push(b"6789"));
        assert_eq!(sample.total, 10);
        let captured =
            CapturedBody::capture(sample.finish(), &BTreeMap::new(), sample.total, false);
        assert_eq!(captured.bytes, b"0123");
        assert!(captured.truncated);
        drop(sample);
        assert_eq!(budget.free.load(Ordering::Relaxed), 8);
        drop(streaming);
        assert_eq!(budget.free.load(Ordering::Relaxed), 12);
    }

    #[test]
    fn an_early_response_cannot_restart_sampling_or_release_live_uploads() {
        let budget = Budget::new(8 << 10, 0);
        let mut lease = reserve(&budget, &unknown_length(), false, false, false);
        let mut sample = Sample::new(lease.as_ref());
        sample.push(b"abc");
        let mut request = CapturedBody::capture(sample.finish(), &BTreeMap::new(), 3, false);
        assert_eq!(request.bytes, b"abc");
        let available = budget.free.load(Ordering::Relaxed);
        assert!(!account_capture(&mut lease, &mut request));
        assert_eq!(budget.free.load(Ordering::Relaxed), available);
        assert!(!sample.push(&[b'x'; 4096]));
        assert!(sample.bytes.is_empty());
        assert_eq!(sample.total, 4099);
        assert_eq!(budget.free.load(Ordering::Relaxed), available);
        drop(sample);
        assert!(!account_capture(&mut lease, &mut request));
        assert_eq!(budget.free.load(Ordering::Relaxed), (8 << 10) - 3);
        drop(lease);
        assert_eq!(budget.free.load(Ordering::Relaxed), 8 << 10);
    }

    fn gzip(plain: &[u8]) -> Vec<u8> {
        use flate2::{Compression, write::GzEncoder};
        use std::io::Write;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(plain).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn decoded_chunked_upload_grows_the_live_lease_or_keeps_only_a_prefix() {
        let plain = b"abcdefg!".repeat(1024);
        let wire = gzip(&plain);
        assert!(wire.len() < 1024);
        let headers = BTreeMap::from([("Content-Encoding".into(), "gzip".into())]);
        for limit in [3072, plain.len()] {
            let budget = Budget::new(limit + 1024, 1024);
            let mut lease = reserve(&budget, &unknown_length(), false, true, false);
            let mut reader = Sample::new(lease.as_ref());
            assert!(!reader.push(&wire));
            assert_eq!(budget.free.load(Ordering::Relaxed), limit);
            let mut request = CapturedBody::capture(reader.finish(), &headers, reader.total, false);
            assert_eq!(request.bytes, plain);
            let shortfall = limit < plain.len();
            assert_eq!(account_capture(&mut lease, &mut request), shortfall);
            assert_eq!(request.bytes, plain[..limit]);
            assert_eq!(request.bytes.capacity(), limit);
            assert_eq!(request.truncated, shortfall);
            assert_eq!(request.wire_size, wire.len());
            assert!(request.decoded && !request.decode_failed);
            assert!(!reader.push(b"late"));
            assert!(reader.bytes.is_empty());
            drop((request, lease));
            assert_eq!(budget.free.load(Ordering::Relaxed), 1024);
            drop(reader);
            assert_eq!(budget.free.load(Ordering::Relaxed), limit + 1024);
        }
    }

    #[test]
    fn competing_request_limits_only_the_decoded_copy_of_a_buffered_gzip_response() {
        let total = MAX_STREAM_CAPTURE_BYTES + 2048;
        let budget = Budget::new(total, 0);
        let plain = b"response".repeat(total / 8);
        let wire = gzip(&plain);
        let original = wire.clone();
        let body = super::super::full_body(wire.clone());
        let mut download = reserve(&budget, &body, false, true, false);
        assert_eq!(budget.free.load(Ordering::Relaxed), 2048);
        let small = super::super::full_body(vec![0; 1024]);
        let upload = reserve(&budget, &small, false, false, false).unwrap();
        let headers = BTreeMap::from([("content-encoding".into(), "gzip".into())]);
        let mut response = CapturedBody::capture(wire.as_slice(), &headers, wire.len(), false);
        assert_eq!(response.bytes, plain);
        assert!(account_capture(&mut download, &mut response));
        assert_eq!(response.bytes, plain[..total - 1024]);
        assert_eq!(response.bytes.capacity(), total - 1024);
        assert!(response.truncated && response.decoded && !response.decode_failed);
        assert_eq!(response.wire_size, original.len());
        assert_eq!(wire, original);
        assert_eq!(budget.free.load(Ordering::Relaxed), 0);
        drop((response, download, upload));
        assert_eq!(budget.free.load(Ordering::Relaxed), total);
    }

    #[test]
    fn buffered_upload_can_expand_to_the_decoding_limit_without_exceeding_budget() {
        use crate::storage::search::MAX_DECODED_BODY_BYTES;

        for limit in [MAX_STREAM_CAPTURE_BYTES + 1, MAX_DECODED_BODY_BYTES] {
            let budget = Budget::new(limit, MAX_STREAM_CAPTURE_BYTES);
            let body = super::super::full_body("gzip");
            let mut lease = reserve(&budget, &body, false, true, false);
            let mut request = CapturedBody {
                bytes: vec![0; MAX_DECODED_BODY_BYTES],
                decoded: true,
                wire_size: 4,
                ..Default::default()
            };
            let shortfall = limit < MAX_DECODED_BODY_BYTES;
            assert_eq!(account_capture(&mut lease, &mut request), shortfall);
            assert_eq!(request.truncated, shortfall);
            assert_eq!(request.bytes.len(), limit);
            assert_eq!(request.bytes.capacity(), limit);
            assert_eq!(budget.free.load(Ordering::Relaxed), 0);
            drop((request, lease));
            assert_eq!(budget.free.load(Ordering::Relaxed), limit);
        }
    }

    #[test]
    fn only_bufferable_edits_and_encoded_bodies_need_an_upfront_allowance() {
        let budget = Budget::new(MAX_STREAM_CAPTURE_BYTES, 0);
        let forced_sse = super::super::full_body("data: x\n\n");
        let known_large = super::super::full_body(vec![0; MAX_STREAM_CAPTURE_BYTES + 1]);
        let _first = reserve(&budget, &forced_sse, true, true, true).unwrap();
        let _second = reserve(&budget, &known_large, true, true, false).unwrap();
        assert_eq!(
            budget.free.load(Ordering::Relaxed),
            MAX_STREAM_CAPTURE_BYTES
        );
        let mut request = reserve(&budget, &unknown_length(), true, false, false);
        assert_eq!(budget.free.load(Ordering::Relaxed), 0);
        let mut captured = CapturedBody::capture(vec![0; 8], &BTreeMap::new(), 8, false);
        assert!(!account_capture(&mut request, &mut captured));
        assert_eq!(
            budget.free.load(Ordering::Relaxed),
            MAX_STREAM_CAPTURE_BYTES - 8
        );
        drop(request);
        assert!(reserve(&budget, &forced_sse, false, true, false).is_some());
        assert_eq!(
            budget.free.load(Ordering::Relaxed),
            MAX_STREAM_CAPTURE_BYTES
        );
    }

    #[tokio::test]
    async fn exhausted_upload_still_forwards_all_bytes_and_trailers() {
        let mut trailers = http::HeaderMap::new();
        trailers.insert("x-end", "ok".parse().unwrap());
        let frames = vec![
            Ok(Frame::data(Bytes::from_static(b"12345"))),
            Ok(Frame::data(Bytes::from_static(b"6789"))),
            Ok(Frame::trailers(trailers)),
        ];
        let body = BodyExt::boxed(StreamBody::new(stream::iter(frames)));
        let budget = Budget::new(7, 4);
        let lease = reserve(&budget, &body, false, false, false);
        let sample = Arc::new(Mutex::new(Sample::new(lease.as_ref())));
        let result = Sample::wrap(body, sample.clone()).collect().await.unwrap();
        assert_eq!(result.trailers().unwrap()["x-end"], "ok");
        assert_eq!(result.to_bytes(), "123456789");
        assert_eq!(sample.lock().bytes, b"123");
        assert_eq!(sample.lock().total, 9);
        assert!(sample.lock().budget_exhausted());
    }

    #[test]
    fn aggregate_budget_sheds_only_the_capture_copy_and_returns_capacity() {
        let budget = Budget::new(5, 0);
        let body = super::super::full_body("1234");
        let first = reserve(&budget, &body, false, false, false).unwrap();
        assert!(reserve(&budget, &body, false, false, false).is_none());
        let mut sample = Sample::new(None);
        sample.push(b"1234");
        assert_eq!(sample.total, 4);
        assert_eq!(sample.bytes.capacity(), 0);
        drop(first);
        assert!(reserve(&budget, &body, false, false, false).is_some());
        assert!(reserve(&budget, &body, true, false, false).is_none());
    }

    #[tokio::test]
    async fn unknown_length_is_not_polled_before_forwarding() {
        let body = unknown_length();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            prepare(body, false, false),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(result, Prepared::Stream(_)));
    }

    #[tokio::test]
    async fn crossing_edit_limit_preserves_bytes_and_trailers() {
        let mut trailers = http::HeaderMap::new();
        trailers.insert("x-end", "1".parse().unwrap());
        let frames = vec![
            Ok(Frame::data(Bytes::from(vec![1; MAX_STREAM_CAPTURE_BYTES]))),
            Ok(Frame::data(Bytes::from_static(b"tail"))),
            Ok(Frame::trailers(trailers)),
        ];
        let body = BodyExt::boxed(StreamBody::new(stream::iter(frames)));
        let Prepared::Stream(stream) = prepare(body, true, false).await.unwrap() else {
            panic!()
        };
        let result = stream.collect().await.unwrap();
        assert_eq!(result.trailers().unwrap()["x-end"], "1");
        let bytes = result.to_bytes();
        assert_eq!(&bytes[MAX_STREAM_CAPTURE_BYTES..], b"tail");
        let budget = Budget::default();
        let other = super::super::full_body("");
        let lease = reserve(&budget, &other, true, false, false).unwrap();
        let mut sample = Sample::new(Some(&lease));
        sample.push(&bytes);
        assert_eq!(sample.total, MAX_STREAM_CAPTURE_BYTES + 4);
        assert_eq!(sample.bytes.len(), MAX_STREAM_CAPTURE_BYTES);
    }
}
