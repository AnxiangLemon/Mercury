//! Per-operation measurements. Instrument the resolver and connector of the
//! actual transport: a separate probe would measure a different connection.
use reqwest::{
    RequestBuilder, Response,
    dns::{Addrs, Name, Resolve, Resolving},
};
use serde_json::{Value, json};
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tower::{Layer, Service};

#[derive(Default, Clone)]
pub struct NetworkClock(Arc<Mutex<Measurements>>);

// Keep open spans visible if cancellation or a deadline drops the future.
// Concurrent setup attempts count once for their shared wall-clock time.
#[derive(Default)]
struct Span {
    elapsed: Duration,
    since: Option<Instant>,
    active: usize,
}

impl Span {
    fn start(&mut self, at: Instant) {
        self.since.get_or_insert(at);
        self.active += 1;
    }

    fn stop(&mut self, at: Instant) {
        self.active -= 1;
        if self.active == 0 {
            self.elapsed = self.elapsed_at(at);
            self.since = None;
        }
    }

    fn elapsed_at(&self, at: Instant) -> Duration {
        self.elapsed
            + self
                .since
                .map(|since| at.duration_since(since))
                .unwrap_or_default()
    }
}

#[derive(Default)]
struct Measurements {
    dns: Span,
    connector: Span,
    connects: usize,
    exchanges: Span,
    reused: Option<bool>,
    secure: bool,
    via_proxy: bool,
}

impl NetworkClock {
    fn update<T>(&self, f: impl FnOnce(&mut Measurements) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub async fn send(
        &self,
        request: RequestBuilder,
        secure: bool,
        proxy: bool,
    ) -> Result<(Response, Duration, bool), String> {
        let begin = Instant::now();
        let previous = self.update(|m| {
            m.secure |= secure;
            m.via_proxy |= proxy;
            m.exchanges.start(begin);
            m.reused = None;
            m.connects
        });
        let result = request.send().await;
        let end = Instant::now();
        let elapsed = end.duration_since(begin);
        let reused = self.update(|m| {
            m.exchanges.stop(end);
            let reused = m.connects == previous;
            if result.is_ok() {
                m.reused = Some(reused);
            }
            reused
        });
        Ok((
            result.map_err(super::transport::network_error)?,
            elapsed,
            reused,
        ))
    }

    pub fn report(&self, total: Duration, before_body: Duration) -> Value {
        self.update(|m| {
            let now = Instant::now();
            let network = m.exchanges.elapsed_at(now).min(before_body);
            // The reqwest connector includes resolution and (for https) the
            // handshake. Subtract the nested DNS span exactly once. No split
            // between TCP, tunnelling and TLS is exposed by this connector.
            let setup = m.connector.elapsed_at(now).min(network);
            let dns = m.dns.elapsed_at(now).min(setup);
            let ms = |value: Duration| value.as_secs_f64() * 1000.0;
            json!({
                "prepare": ms(before_body - network),
                "dns": ms(dns),
                "connect": ms(setup - dns),
                "connectIncludesTls": m.secure,
                "connectMayIncludeProxy": m.via_proxy,
                "ttfb": ms(network - setup),
                "download": ms(total - before_body),
                "total": ms(total),
                "reused": m.reused,
            })
        })
    }
}

impl Resolve for NetworkClock {
    fn resolve(&self, name: Name) -> Resolving {
        let clock = self.clone();
        Box::pin(async move {
            clock.update(|m| m.dns.start(Instant::now()));
            let result = tokio::net::lookup_host((name.as_str(), 0)).await;
            clock.update(|m| m.dns.stop(Instant::now()));
            let addresses = result?.collect::<Vec<_>>();
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

#[derive(Clone)]
pub struct MeasuredConnector<S> {
    clock: NetworkClock,
    inner: S,
}

impl<S> Layer<S> for NetworkClock {
    type Service = MeasuredConnector<S>;

    fn layer(&self, inner: S) -> Self::Service {
        MeasuredConnector {
            clock: self.clone(),
            inner,
        }
    }
}

impl<S, T> Service<T> for MeasuredConnector<S>
where
    S: Service<T>,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: T) -> Self::Future {
        let clock = self.clock.clone();
        clock.update(|m| {
            m.connects += 1;
            m.connector.start(Instant::now());
        });
        let future = self.inner.call(req);
        Box::pin(async move {
            let result = future.await;
            clock.update(|m| m.connector.stop(Instant::now()));
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfinished_and_overlapping_attempts_count_wall_time_once() {
        let mut span = Span::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        span.start(start);
        span.start(at(5));
        span.stop(at(9));
        assert_eq!(span.elapsed_at(at(12)), Duration::from_millis(12));
        span.stop(at(15));
        span.start(at(20));
        // An operation was cancelled before the next stop.
        assert_eq!(span.elapsed_at(at(23)), Duration::from_millis(18));
    }
}
