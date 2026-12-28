//! An operation can stop while the server is still sending headers or bytes.
//! Only the caller can commit photos, release a new page or initiate a retry.
use super::limits::{TemporaryFailure, retry, retry_after};
use crate::batch::Controls;
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Read,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

type HttpReply = Result<ureq::http::Response<ureq::Body>, ureq::Error>;
type Body = (u16, Vec<u8>);

/// A Retry-After applies to both photo workers and to subsequent refreshes
/// during this connection. Expire it against a monotonic clock.
#[derive(Clone, Default)]
pub(super) struct Requests {
    hold: Arc<Mutex<Option<(Instant, Duration)>>>,
}

impl Requests {
    pub(super) fn remaining(&self) -> Duration {
        self.hold
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map_or(Duration::ZERO, |(when, delay)| {
                delay.saturating_sub(when.elapsed())
            })
    }

    fn defer(&self, delay: Duration) {
        let mut hold = self.hold.lock().unwrap_or_else(|e| e.into_inner());
        if hold.is_none_or(|(when, prior)| prior.saturating_sub(when.elapsed()) < delay) {
            *hold = Some((Instant::now(), delay));
        }
    }

    pub(super) fn ready(&self, ctrl: &Controls) -> Result<()> {
        loop {
            ensure!(ctrl.ready(), "Sync stopped");
            let remaining = self.remaining();
            if remaining.is_zero() {
                return Ok(());
            }
            if remaining > Duration::from_secs(60) {
                let seconds = remaining.as_secs().saturating_add(1);
                return Err(TemporaryFailure("Shopify requested a longer pause"))
                    .with_context(|| format!("Try again in {seconds} seconds"));
            }
            thread::sleep(remaining.min(Duration::from_millis(100)));
        }
    }

    fn read(
        &self,
        mut reply: ureq::http::Response<ureq::Body>,
        limit: u64,
        ctrl: &Controls,
    ) -> Result<Body, ureq::Error> {
        let status = reply.status().as_u16();
        if status != 200 {
            if matches!(status, 429 | 500..=599)
                && let Some(delay) = reply
                    .headers()
                    .get("retry-after")
                    .and_then(|s| retry_after(s.to_str().ok()?, SystemTime::now()))
            {
                self.defer(delay);
            }
            return Ok((status, vec![]));
        }
        let expected = reply
            .headers()
            .get("content-length")
            .and_then(|s| s.to_str().ok()?.parse::<u64>().ok());
        let mut reader = reply.body_mut().with_config().limit(limit).reader();
        let mut bytes = Vec::new();
        let mut buf = [0; 65536];
        while !ctrl.cancelled() {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
        }
        if expected.is_some_and(|n| n != bytes.len() as u64) {
            return Err(ureq::Error::Io(std::io::ErrorKind::UnexpectedEof.into()));
        }
        Ok((status, bytes))
    }

    /// Both queries and image GETs are read-only. A reset mid-body discards
    /// all bytes before another attempt. Never include response data, signed
    /// URLs or authentication headers in a user-facing error.
    pub(super) fn request(
        &self,
        send: impl FnOnce() -> HttpReply + Send + 'static,
        limit: u64,
        ctrl: &Controls,
        attempt: u32,
        context: &'static str,
    ) -> Result<Option<Body>> {
        self.ready(ctrl)?;
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = self.clone();
        let stop = ctrl.clone();
        thread::Builder::new()
            .name("Shopify read".into())
            .spawn(move || {
                if !stop.cancelled() {
                    let read = send().and_then(|r| reader.read(r, limit, &stop));
                    let _ = tx.send(read);
                }
            })?;
        let read = loop {
            ensure!(ctrl.ready(), "Sync stopped");
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(v) => break v,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    ensure!(!ctrl.cancelled(), "Sync stopped");
                    bail!("Shopify reader stopped unexpectedly")
                }
            }
        };
        ensure!(ctrl.ready(), "Sync stopped");
        match read {
            Ok((429 | 500..=599, _)) => {
                self.defer(Duration::from_secs(1 << attempt));
                if attempt >= 3 {
                    return Err(
                        TemporaryFailure("Shopify is busy. Try syncing again later.").into(),
                    );
                }
                self.ready(ctrl)?;
                Ok(None)
            }
            Ok(reply) => Ok(Some(reply)),
            Err(
                ureq::Error::Io(_)
                | ureq::Error::Timeout(_)
                | ureq::Error::ConnectionFailed
                | ureq::Error::HostNotFound
                | ureq::Error::BodyStalled
                | ureq::Error::Protocol(_),
            ) => {
                if attempt >= 3 {
                    return Err(TemporaryFailure(context).into());
                }
                retry(ctrl, attempt, Duration::ZERO)?;
                Ok(None)
            }
            Err(ureq::Error::BodyExceedsLimit(_)) => bail!(
                "Shopify response exceeds the {} MiB limit",
                limit / (1024 * 1024)
            ),
            Err(_) => bail!("{context}"),
        }
    }
}
