use super::*;

#[test]
fn ease_out_starts_at_zero_ends_at_one_and_decelerates() {
    assert!(ease_out(0.0).abs() < f64::EPSILON);
    assert!((ease_out(1.0) - 1.0).abs() < f64::EPSILON);
    assert!((ease_out(2.0) - 1.0).abs() < f64::EPSILON);
    assert!(ease_out(0.5) > 0.5);
}

#[test]
fn rapid_keys_suspend_animation_until_input_settles() {
    let start = Instant::now();
    let mut pace = InputPace::default();
    pace.note(start);
    assert!(Frame::new(start, &pace).enabled, "one key is not rapid");

    let repeat = start + Duration::from_millis(30);
    pace.note(repeat);
    let rapid = Frame::new(repeat, &pace);
    assert!(!rapid.enabled);
    assert_eq!(rapid.wake(), None, "no paint is scheduled just to resume");

    assert!(Frame::new(repeat + RAPID_HOLD, &pace).enabled);
}

#[test]
fn wake_keeps_the_earliest_request_and_never_the_past() {
    let now = Instant::now();
    let frame = Frame::new(now, &InputPace::default());
    frame.wake_at(now + Duration::from_secs(1));
    frame.request_frame();
    frame.wake_at(now + Duration::from_millis(500));
    assert_eq!(frame.wake(), Some(now + FRAME_INTERVAL));
    frame.wake_at(now.checked_sub(Duration::from_secs(1)).unwrap());
    assert_eq!(frame.wake(), Some(now));
}

#[test]
fn tween_starts_one_frame_in_and_lands_exactly() {
    let now = Instant::now();
    let tween = Tween::new(0.0, 100.0, now, Duration::from_millis(100));
    let first = tween.value(now);
    assert!(first > 0.0 && first < 100.0, "{first}");
    assert!(!tween.done(now));
    let end = now + Duration::from_millis(100);
    assert!(tween.done(end));
    assert!((tween.value(end) - 100.0).abs() < f64::EPSILON);
}
