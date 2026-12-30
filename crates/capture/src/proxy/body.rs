use super::{MAX_STREAM_CAPTURE_BYTES, ProxyBody, STREAM_DIRECT_THRESHOLD};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use http_body_util::{BodyExt, BodyStream, StreamBody};
use hyper::body::{Body, Frame};
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Per-manager limit for bodies retained by concurrent transfers, independent
/// of the history quota. Never stall a connection waiting for a long-lived SSE.
pub(super) type Reservation = Arc<OwnedSemaphorePermit>;
pub(super) fn reserve(
    budget: &Arc<Semaphore>,
    body: &ProxyBody,
    editing: bool,
    encoded: bool,
) -> Option<Reservation> {
    let bytes = if editing || encoded {
        MAX_STREAM_CAPTURE_BYTES
    } else {
        body.size_hint()
            .exact()
            .unwrap_or(u64::MAX)
            .min(MAX_STREAM_CAPTURE_BYTES as u64) as usize
    };
    budget
        .clone()
        .try_acquire_many_owned(bytes as u32)
        .ok()
        .map(Arc::new)
}

/// An edit needs the complete entity. If a chunked upload/download outgrows
/// the budget, replay exactly the bytes already read before polling its tail.
pub(super) enum Prepared {
    Complete(Vec<u8>),
    Stream(ProxyBody),
}

pub(super) async fn prepare(
    mut body: ProxyBody,
    editing: bool,
    immediate: bool,
) -> std::io::Result<Prepared> {
    let limit = if editing {
        MAX_STREAM_CAPTURE_BYTES
    } else {
        STREAM_DIRECT_THRESHOLD as usize
    };
    if body.is_end_stream() {
        return Ok(Prepared::Complete(Vec::new()));
    }
    if immediate
        || body
            .size_hint()
            .exact()
            .map_or(!editing, |len| len > limit as u64)
    {
        return Ok(Prepared::Stream(body));
    }
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame?;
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
    count_only: bool,
}

impl Sample {
    pub(super) fn finish(&mut self) -> Vec<u8> {
        self.count_only = true;
        std::mem::take(&mut self.bytes)
    }

    pub(super) fn new(record: bool) -> Self {
        Self {
            count_only: !record,
            ..Default::default()
        }
    }

    pub(super) fn push(&mut self, data: &[u8]) {
        self.total = self.total.saturating_add(data.len());
        if self.count_only {
            return;
        }
        let take = data.len().min(MAX_STREAM_CAPTURE_BYTES - self.bytes.len());
        self.bytes.extend_from_slice(&data[..take]);
    }

    pub(super) fn wrap(
        body: ProxyBody,
        sample: Arc<Mutex<Self>>,
        permit: Option<Reservation>,
    ) -> ProxyBody {
        body.map_frame(move |frame| {
            let _hold = &permit;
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

    #[test]
    fn aggregate_budget_sheds_only_the_capture_copy_and_returns_capacity() {
        let budget = Arc::new(Semaphore::new(5));
        let body = super::super::full_body("1234");
        let first = reserve(&budget, &body, false, false).unwrap();
        assert!(reserve(&budget, &body, false, false).is_none());
        let mut sample = Sample::new(false);
        sample.push(b"1234");
        assert_eq!(sample.total, 4);
        assert_eq!(sample.bytes.capacity(), 0);
        drop(first);
        assert!(reserve(&budget, &body, false, false).is_some());
        assert!(reserve(&budget, &body, true, false).is_none());
    }

    #[tokio::test]
    async fn unknown_length_is_not_polled_before_forwarding() {
        let input = stream::pending::<Result<Frame<Bytes>, std::io::Error>>();
        let body = BodyExt::boxed(StreamBody::new(input));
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
        let mut sample = Sample::default();
        sample.push(&bytes);
        assert_eq!(sample.total, MAX_STREAM_CAPTURE_BYTES + 4);
        assert_eq!(sample.bytes.len(), MAX_STREAM_CAPTURE_BYTES);
    }
}
