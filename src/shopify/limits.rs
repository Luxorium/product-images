//! Cooperative, cancellable backoff for Shopify GraphQL and CDN reads.
use crate::batch::Controls;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    thread,
    time::{Duration, Instant, SystemTime},
};

/// Network failures that can be retried at the next scheduled refresh. An
/// expired token, bad domain or malformed catalog needs user intervention.
#[derive(Debug)]
pub struct TemporaryFailure(pub(super) &'static str);

impl std::fmt::Display for TemporaryFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for TemporaryFailure {}

pub(super) fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let text = value.trim();
    if let Ok(seconds) = text.parse::<f64>() {
        return Duration::try_from_secs_f64(seconds).ok();
    }
    httpdate::parse_http_date(text)
        .ok()
        .map(|date| date.duration_since(now).unwrap_or_default())
}

fn wait(ctrl: &Controls, duration: Duration) -> Result<()> {
    // Don't hang the desktop or retry earlier than a long server cooldown.
    ensure!(
        duration <= Duration::from_secs(60),
        "Shopify requested a longer pause. Try syncing again in {} seconds.",
        duration
            .as_secs()
            .saturating_add(u64::from(duration.subsec_nanos() > 0))
    );
    let started = Instant::now();
    loop {
        ensure!(ctrl.ready(), "Sync stopped");
        let left = duration.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Ok(());
        }
        thread::sleep(left.min(Duration::from_millis(100)));
    }
}

pub(super) fn retry(ctrl: &Controls, attempt: u32, delay: Duration) -> Result<()> {
    wait(ctrl, delay.max(Duration::from_secs(1 << attempt)))
}

/// Admin reports cost per query and capacity shared by queries for one store.
/// Track the latest capacity, with separate estimates for products and media.
#[derive(Default)]
pub(super) struct Budget {
    costs: [Option<f64>; 2],
    state: Option<(Instant, f64, f64)>,
}

impl Budget {
    pub fn observe(&mut self, gallery: bool, reply: &Value) {
        let cost = &reply["extensions"]["cost"];
        let throttle = &cost["throttleStatus"];
        if let (Some(request), Some(remaining), Some(rate)) = (
            cost["requestedQueryCost"].as_f64(),
            throttle["currentlyAvailable"].as_f64(),
            throttle["restoreRate"].as_f64(),
        ) && request > 0.
            && remaining >= 0.
            && rate > 0.
        {
            self.costs[usize::from(gallery)] = Some(request);
            self.state = Some((Instant::now(), remaining, rate));
        }
    }

    fn delay(&self, gallery: bool, now: Instant) -> Duration {
        let (Some(cost), Some((measured, remaining, rate))) =
            (self.costs[usize::from(gallery)], self.state)
        else {
            return Duration::ZERO;
        };
        let seconds = (cost - remaining).max(0.) / rate;
        Duration::try_from_secs_f64(seconds)
            .unwrap_or(Duration::MAX)
            .saturating_sub(now.saturating_duration_since(measured))
    }

    pub fn ready(&self, gallery: bool, ctrl: &Controls) -> Result<()> {
        wait(ctrl, self.delay(gallery, Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn obeys_retry_after_and_never_sleeps_through_cancellation() {
        let now = SystemTime::UNIX_EPOCH;
        assert_eq!(retry_after("2.5", now), Some(Duration::from_millis(2500)));
        assert_eq!(
            retry_after("Thu, 01 Jan 1970 00:00:08 GMT", now),
            Some(Duration::from_secs(8))
        );
        for value in ["", "-2", "inf", "NaN", "yesterday"] {
            assert_eq!(retry_after(value, now), None);
        }
        let ctrl = Controls::default();
        assert!(retry(&ctrl, 0, Duration::MAX).is_err());
        ctrl.cancel();
        assert!(retry(&ctrl, 3, Duration::ZERO).is_err());
    }

    #[test]
    fn admin_budget_is_shared_but_query_costs_differ() {
        let mut budget = Budget::default();
        let info = |requested, left| {
            json!({"extensions":{"cost":{
                "requestedQueryCost":requested,
                "throttleStatus":{"currentlyAvailable":left,"restoreRate":100}
            }}})
        };
        budget.observe(false, &info(250, 500));
        budget.observe(true, &info(30, 50));
        let now = budget.state.unwrap().0;
        assert_eq!(budget.delay(true, now), Duration::ZERO);
        assert_eq!(budget.delay(false, now), Duration::from_secs(2));
        assert_eq!(
            budget.delay(false, now + Duration::from_millis(850)),
            Duration::from_millis(1150)
        );
        budget.observe(false, &Value::Null);
        assert_eq!(
            budget.delay(false, now + Duration::from_secs(4)),
            Duration::ZERO
        );
    }
}
