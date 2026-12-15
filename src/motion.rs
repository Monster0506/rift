//! Shared animation clock and settings.
//!
//! Every animation samples the same frame time. Logical state (cursor,
//! viewport, split ratios) changes immediately; only the painted view
//! interpolates, so commands never wait for an animation to finish.

use crate::time::{Instant, FRAME_INTERVAL};
use std::cell::Cell;
use std::time::Duration;

/// Map linear progress in `0..=1` onto a decelerating curve.
#[must_use]
pub(crate) fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Durations are milliseconds; 0 turns that animation off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MotionSettings {
    pub(crate) scroll_duration: u64,
    pub(crate) split_duration: u64,
    pub(crate) window_duration: u64,
    pub(crate) notification_duration: u64,
}

const DEFAULT_DURATION_MS: u64 = 250;

impl MotionSettings {
    /// Every animation off, for tests that check settled frames.
    #[cfg(test)]
    pub(crate) const STILL: Self = Self {
        scroll_duration: 0,
        split_duration: 0,
        window_duration: 0,
        notification_duration: 0,
    };
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self {
            scroll_duration: DEFAULT_DURATION_MS,
            split_duration: DEFAULT_DURATION_MS,
            window_duration: DEFAULT_DURATION_MS,
            notification_duration: DEFAULT_DURATION_MS,
        }
    }
}

/// Keys closer together than this count as rapid input (key repeat, paste).
const RAPID_GAP: Duration = Duration::from_millis(45);
/// Animations stay off this long after the last rapid key.
const RAPID_HOLD: Duration = Duration::from_millis(150);

/// Input timing that frames use to suppress animation.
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

/// One paint's view of time. Animations read `now`, and register the next
/// time they need a paint with [`Frame::request_frame`] or [`Frame::wake_at`].
pub(crate) struct Frame {
    pub(crate) now: Instant,
    /// False during rapid input: every animation snaps.
    pub(crate) enabled: bool,
    /// The last frame drawn with motion off. Changes shown then are final
    /// and must not start animating once motion resumes.
    pub(crate) still_until: Option<Instant>,
    wake: Cell<Option<Instant>>,
}

impl Frame {
    #[must_use]
    pub(crate) fn new(now: Instant, pace: &InputPace) -> Self {
        Self {
            now,
            enabled: pace.rapid_until(now).is_none(),
            still_until: None,
            wake: Cell::new(None),
        }
    }

    /// Carry the last still frame forward from the previous paint.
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
        self
    }

    /// Ask for the next paint at the frame rate.
    pub(crate) fn request_frame(&self) {
        self.wake_at(self.now + FRAME_INTERVAL);
    }

    /// Ask for a paint no later than `at`.
    pub(crate) fn wake_at(&self, at: Instant) {
        let at = at.max(self.now);
        if self.wake.get().is_none_or(|current| at < current) {
            self.wake.set(Some(at));
        }
    }

    /// The earliest paint any animation asked for.
    #[must_use]
    pub(crate) fn wake(&self) -> Option<Instant> {
        self.wake.get()
    }
}

/// A value easing from `from` to `to`. Animations triggered by input start
/// one frame in, so the input's own frame already shows movement.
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

    /// Linear progress in `0..=1`.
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
