//! Portable `Instant`/`SystemTime`: std's panics on wasm32 ("time not
//! implemented on this platform"); `web_time` is an API-compatible drop-in.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::{Instant, SystemTime, UNIX_EPOCH};

pub(crate) const FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_nanos(16_666_667);

#[cfg(windows)]
const PRECISE_MARGIN: std::time::Duration = std::time::Duration::from_millis(2);

#[cfg(windows)]
pub(crate) fn coarse_wait(remaining: std::time::Duration) -> std::time::Duration {
    let coarse = remaining.saturating_sub(PRECISE_MARGIN);
    std::time::Duration::new(coarse.as_secs(), coarse.subsec_millis() * 1_000_000)
}

#[cfg(not(windows))]
pub(crate) fn coarse_wait(remaining: std::time::Duration) -> std::time::Duration {
    remaining
}

#[cfg(windows)]
pub(crate) mod windows {
    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(period: u32) -> u32;
        fn timeEndPeriod(period: u32) -> u32;
    }

    pub(crate) struct TimerResolution(());

    impl TimerResolution {
        pub(crate) fn for_wait(duration: std::time::Duration) -> Option<Self> {
            if duration > std::time::Duration::from_millis(50) {
                return None;
            }
            (unsafe { timeBeginPeriod(1) } == 0).then(|| Self(()))
        }
    }

    impl Drop for TimerResolution {
        fn drop(&mut self) {
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

#[cfg(test)]
#[path = "time_tests.rs"]
mod time_tests;
