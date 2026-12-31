//! Limits how often a client may do something.

use std::time::Duration;

/// How many times a client may do something right now. Refilled as time passes.
pub(crate) struct Allowance {
    left: f32,
    /// When, as the time since the app started.
    refilled: Duration,
}

impl Allowance {
    pub fn new() -> Self {
        Self {
            // The first use lowers it to the limit.
            left: f32::MAX,
            refilled: Duration::ZERO,
        }
    }

    /// Uses it once, if there's any left. It refills by `rate` a second, up to `burst`.
    /// `now` is the time since the app started.
    pub fn take(&mut self, now: Duration, rate: f32, burst: f32) -> bool {
        let refill = now.saturating_sub(self.refilled).as_secs_f32() * rate;
        self.refilled = now;
        // An infinite rate times no time at all isn't a number; `min` then gives the burst.
        self.left = (self.left + refill).min(burst);

        let allowed = self.left >= 1.0;
        if allowed {
            self.left -= 1.0;
        }
        allowed
    }
}
