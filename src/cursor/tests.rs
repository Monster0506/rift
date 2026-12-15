use super::{CursorAnimator, Instant, FRAME_INTERVAL};
use std::time::Duration;

#[test]
fn extra_paints_do_not_accelerate_motion() {
    let start = Instant::now();
    let mut sparse = CursorAnimator::new();
    let mut frequent = CursorAnimator::new();
    for cursor in [&mut sparse, &mut frequent] {
        cursor.snap_to(0, 0);
        cursor.step(64, 128, 0.5, start);
    }
    for ms in [0, 2, 8, 9, 12, 19, 27] {
        frequent.step(64, 128, 0.5, start + Duration::from_millis(ms));
    }
    for cursor in [&mut sparse, &mut frequent] {
        cursor.step(64, 128, 0.5, start + FRAME_INTERVAL * 2);
        assert_eq!(cursor.display_pos(), (56, 112));
        cursor.step(64, 128, 0.5, start + FRAME_INTERVAL * 9);
        assert_eq!(cursor.display_pos(), (64, 128));
        assert!(!cursor.is_animating());
    }
}

#[test]
fn retargeting_samples_old_motion_then_starts_a_new_clock() {
    let mut cursor = CursorAnimator::new();
    let start = Instant::now();
    cursor.snap_to(0, 0);
    cursor.step(0, 80, 0.5, start);
    cursor.step(40, 0, 0.5, start + FRAME_INTERVAL);
    assert_eq!(cursor.display_pos(), (20, 30));
    cursor.step(40, 0, 0.5, start + FRAME_INTERVAL * 2);
    assert_eq!(cursor.display_pos(), (30, 15));
}

#[test]
fn idle_time_does_not_skip_the_first_step() {
    let mut cursor = CursorAnimator::new();
    let start = Instant::now();
    cursor.step(10, 20, 0.8, start);
    assert_eq!(cursor.display_pos(), (10, 20));
    cursor.step(20, 30, 0.8, start + Duration::from_secs(3600));
    assert_eq!(cursor.display_pos(), (18, 28));
    assert!(cursor.is_animating());
}

#[test]
fn speed_endpoints_cancel_motion_without_leaving_pending_frames() {
    let now = Instant::now();
    for speed in [0.0, 1.0] {
        let mut cursor = CursorAnimator::new();
        cursor.snap_to(0, 0);
        cursor.step(20, 40, 0.5, now);
        cursor.step(20, 40, speed, now);
        assert_eq!(cursor.display_pos(), (20, 40));
        assert!(!cursor.is_animating());
    }
}
