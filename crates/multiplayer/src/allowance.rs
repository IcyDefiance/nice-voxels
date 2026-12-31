//! Limits how often a client may do something.

use bevy::platform::time::Instant;

/// How many times a client may do something right now. Refilled as time passes.
pub(crate) struct Allowance {
    left: f32,
    refilled: Instant,
}

impl Allowance {
    pub fn new() -> Self {
        Self {
            // The first use lowers it to the limit.
            left: f32::MAX,
            refilled: Instant::now(),
        }
    }

    /// Uses it once, if there's any left. It refills by `rate` a second, up to `burst`.
    pub fn take(&mut self, rate: f32, burst: f32) -> bool {
        let now = Instant::now();
        let refill = (now - self.refilled).as_secs_f32() * rate;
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
