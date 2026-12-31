//! The current time, which tests can choose.

use jiff::Timestamp;
#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    static FAKE: Cell<Option<Timestamp>> = const { Cell::new(None) };
}

pub(super) fn now() -> Timestamp {
    #[cfg(test)]
    if let Some(time) = FAKE.get() {
        return time;
    }

    Timestamp::now()
}

/// Stops the clock at this time for the rest of the test, but only on this thread.
#[cfg(test)]
pub(super) fn set(time: Timestamp) {
    FAKE.set(Some(time));
}
