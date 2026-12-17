use crate::time::{Instant, FRAME_INTERVAL};
use std::cell::Cell;
use std::time::Duration;

#[must_use]
pub(crate) fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MotionSettings {
    pub(crate) scroll: u64,
    pub(crate) split: u64,
    pub(crate) window: u64,
    pub(crate) notification: u64,
}

const DEFAULT_DURATION_MS: u64 = 250;

impl MotionSettings {
    #[cfg(test)]
    pub(crate) const STILL: Self = Self {
        scroll: 0,
        split: 0,
        window: 0,
        notification: 0,
    };
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self {
            scroll: DEFAULT_DURATION_MS,
            split: DEFAULT_DURATION_MS,
            window: DEFAULT_DURATION_MS,
            notification: DEFAULT_DURATION_MS,
        }
    }
}

const RAPID_GAP: Duration = Duration::from_millis(45);
const RAPID_HOLD: Duration = Duration::from_millis(150);

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct InputPace {
    last: Option<Instant>,
    rapid_until: Option<Instant>,
}

impl InputPace {
    pub(crate) fn note(&mut self, now: Instant) {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < RAPID_GAP)
        {
            self.rapid_until = Some(now + RAPID_HOLD);
        }
        self.last = Some(now);
    }

    #[must_use]
    pub(crate) fn rapid_until(&self, now: Instant) -> Option<Instant> {
        self.rapid_until.filter(|until| *until > now)
    }
}

pub(crate) struct Frame {
    pub(crate) now: Instant,
    pub(crate) enabled: bool,
    pub(crate) still_until: Option<Instant>,
    tick: Instant,
    wake: Cell<Option<Instant>>,
}

fn next_tick(due: Instant, now: Instant) -> Instant {
    let late = now.saturating_duration_since(due).as_nanos();
    u32::try_from(late / FRAME_INTERVAL.as_nanos() + 1).map_or(now + FRAME_INTERVAL, |periods| {
        due + FRAME_INTERVAL * periods
    })
}

impl Frame {
    #[must_use]
    pub(crate) fn new(now: Instant, pace: &InputPace) -> Self {
        Self {
            now,
            enabled: pace.rapid_until(now).is_none(),
            still_until: None,
            tick: now + FRAME_INTERVAL,
            wake: Cell::new(None),
        }
    }

    #[must_use]
    pub(crate) fn after(mut self, previous: &Self) -> Self {
        self.still_until = if previous.enabled {
            previous.still_until
        } else {
            Some(previous.now)
        };
        if !self.enabled {
            self.still_until = Some(self.now);
        }
        if let Some(due) = previous.wake().filter(|due| *due <= self.now) {
            self.tick = next_tick(due, self.now);
        }
        self
    }

    pub(crate) fn request_frame(&self) {
        self.wake_at(self.tick);
    }

    pub(crate) fn wake_at(&self, at: Instant) {
        let at = at.max(self.now);
        if self.wake.get().is_none_or(|current| at < current) {
            self.wake.set(Some(at));
        }
    }

    #[must_use]
    pub(crate) fn wake(&self) -> Option<Instant> {
        self.wake.get()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tween {
    pub(crate) from: f64,
    pub(crate) to: f64,
    start: Instant,
    duration: Duration,
}

impl Tween {
    #[must_use]
    pub(crate) fn new(from: f64, to: f64, now: Instant, duration: Duration) -> Self {
        let start = now.checked_sub(FRAME_INTERVAL.min(duration)).unwrap_or(now);
        Self {
            from,
            to,
            start,
            duration,
        }
    }

    #[must_use]
    pub(crate) fn progress(&self, now: Instant) -> f64 {
        if self.duration.is_zero() {
            return 1.0;
        }
        now.saturating_duration_since(self.start)
            .div_duration_f64(self.duration)
            .min(1.0)
    }

    #[must_use]
    pub(crate) fn value(&self, now: Instant) -> f64 {
        self.from + (self.to - self.from) * ease_out(self.progress(now))
    }

    #[must_use]
    pub(crate) fn done(&self, now: Instant) -> bool {
        self.progress(now) >= 1.0
    }
}

#[cfg(test)]
#[path = "motion_tests.rs"]
mod tests;
