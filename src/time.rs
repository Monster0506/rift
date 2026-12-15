//! Portable `Instant`/`SystemTime`: std's panics on wasm32 ("time not
//! implemented on this platform"); `web_time` is an API-compatible drop-in.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::{Instant, SystemTime, UNIX_EPOCH};

pub(crate) const FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_nanos(16_666_667);

// Windows can round a 16.67 ms park to two 15.6 ms ticks. Request finer
// resolution only for short timed waits, never for an idle event wait.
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
            // SAFETY: winmm takes a millisecond value and no pointers. Only a
            // successful request owns a matching timeEndPeriod call.
            (unsafe { timeBeginPeriod(1) } == 0).then(|| Self(()))
        }
    }

    impl Drop for TimerResolution {
        fn drop(&mut self) {
            // SAFETY: the private constructor acquired this exact period.
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

#[cfg(test)]
#[path = "time_tests.rs"]
mod time_tests;
