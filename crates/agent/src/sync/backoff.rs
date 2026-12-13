use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const BACKOFF_MIN_SECS: u64 = 1;
pub const BACKOFF_MAX_SECS: u64 = 60;

pub trait JitterRng {
    fn next_u64(&mut self) -> u64;
}

#[derive(Copy, Clone, Debug, Default)]
pub struct SystemJitterRng;

impl JitterRng for SystemJitterRng {
    fn next_u64(&mut self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::from(d.subsec_nanos()))
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407)
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct BackoffState {
    failures: u32,
}

impl BackoffState {
    pub fn new() -> Self {
        Self { failures: 0 }
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn record_failure(&mut self, rng: &mut dyn JitterRng) -> Duration {
        let shift = self.failures.min(6);
        self.failures = self.failures.saturating_add(1);

        let min_ms = BACKOFF_MIN_SECS * 1_000;
        let max_ms = BACKOFF_MAX_SECS * 1_000;
        let raw_ms = (min_ms << shift).min(max_ms);
        let low_ms = (raw_ms * 80 / 100).max(min_ms);
        let high_ms = (raw_ms * 120 / 100).min(max_ms);
        let span = high_ms.saturating_sub(low_ms);
        let jittered_ms = if span == 0 {
            low_ms
        } else {
            low_ms + (rng.next_u64() % (span + 1))
        };
        Duration::from_millis(jittered_ms)
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }
}
