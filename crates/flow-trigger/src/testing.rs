//! Test helpers.

use std::sync::Mutex;

use chrono::{DateTime, Utc};
use tokio::time::Instant;

use crate::Clock;

/// A wall clock that follows tokio's (pausable) clock from `start`, plus
/// any [`jump`](Self::jump)s, which stand in for the computer sleeping.
pub struct PausedClock {
    start: DateTime<Utc>,
    origin: Instant,
    jumped: Mutex<chrono::Duration>,
}

impl PausedClock {
    pub fn new(start: DateTime<Utc>) -> Self {
        Self {
            start,
            origin: Instant::now(),
            jumped: Mutex::new(chrono::Duration::zero()),
        }
    }

    /// Moves the wall clock forward without moving tokio's clock.
    pub fn jump(&self, by: chrono::Duration) {
        *self.jumped.lock().unwrap() += by;
    }
}

impl Clock for PausedClock {
    fn now(&self) -> DateTime<Utc> {
        let elapsed = chrono::Duration::from_std(self.origin.elapsed()).unwrap_or_default();
        self.start + elapsed + *self.jumped.lock().unwrap()
    }
}
