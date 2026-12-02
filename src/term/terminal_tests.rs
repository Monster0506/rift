use super::*;
use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::term::Config;
use std::sync::mpsc;

fn make_term(rows: u16, cols: u16) -> Arc<FairMutex<Term<TerminalListener>>> {
    let (tx, _rx) = mpsc::channel();
    let listener = TerminalListener(tx);
    let dims = TermDims {
        rows: rows as usize,
        cols: cols as usize,
    };
    Arc::new(FairMutex::new(Term::new(
        Config::default(),
        &dims,
        listener,
    )))
}

fn feed(term: &Arc<FairMutex<Term<TerminalListener>>>, data: &[u8]) {
    let mut parser = alacritty_terminal::vte::ansi::Processor::<
        alacritty_terminal::vte::ansi::StdSyncHandler,
    >::new();
    parser.advance(&mut *term.lock(), data);
}

fn scroll(term: &Arc<FairMutex<Term<TerminalListener>>>, delta: i32) {
    term.lock().scroll_display(Scroll::Delta(delta));
}

fn scroll_bottom(term: &Arc<FairMutex<Term<TerminalListener>>>) {
    term.lock().scroll_display(Scroll::Bottom);
}

#[test]
fn test_display_offset_changes_after_scroll() {
    let term = make_term(5, 40);

    for i in 0..20u32 {
        feed(&term, format!("LINE{i}\r\n").as_bytes());
    }

    let history_before = term.lock().grid().history_size();
    let offset_before = term.lock().grid().display_offset();
    assert!(
        history_before > 0,
        "expected scrollback, got 0 (offset={offset_before})"
    );

    scroll(&term, 3);

    let offset_after = term.lock().grid().display_offset();
    assert_eq!(
        offset_after,
        3.min(history_before),
        "display_offset should be 3 after scroll(+3)"
    );
}

#[test]
fn test_scrollback_changes_visible_content() {
    let term = make_term(5, 40);

    for i in 0..20u32 {
        feed(&term, format!("LINE{i}\r\n").as_bytes());
    }

    let history = term.lock().grid().history_size();
    assert!(history > 0, "need scrollback history, got 0");

    let (bottom_screen, _, _, _, _) = snapshot(&term);

    scroll(&term, 3);
    let offset = term.lock().grid().display_offset();
    let (scrolled_screen, _, _, _, _) = snapshot(&term);

    assert_ne!(
        bottom_screen, scrolled_screen,
        "screen content should differ after scrolling up (display_offset={offset})"
    );

    scroll_bottom(&term);
    let (restored_screen, _, _, _, _) = snapshot(&term);
    assert_eq!(
        bottom_screen, restored_screen,
        "screen should match original after scrolling back"
    );
}

fn snapshot(
    term: &Arc<FairMutex<Term<TerminalListener>>>,
) -> (
    String,
    usize,
    usize,
    crate::color::CellColorSpans,
    ScrollPosition,
) {
    read_term_screen(term, Config::default().scrolling_history)
}

#[test]
fn snapshot_reports_output_scroll_and_scrollback_direction() {
    let term = make_term(3, 40);
    let previous = snapshot(&term).4;
    feed(&term, b"one\r\ntwo\r\nthree\r\nfour\r\n");
    let bottom = snapshot(&term).4;
    assert_eq!(bottom.scroll_since(previous), Some(2));

    scroll(&term, 1);
    let scrolled = snapshot(&term).4;
    assert_eq!(scrolled.scroll_since(bottom), Some(-1));
    scroll_bottom(&term);
    assert_eq!(snapshot(&term).4.scroll_since(scrolled), Some(1));
}

#[test]
fn snapshot_output_keeps_scrolled_view_stationary() {
    let term = make_term(3, 40);
    feed(&term, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\n");
    scroll(&term, 2);
    let previous = snapshot(&term).4;
    feed(&term, b"six\r\n");
    assert_eq!(snapshot(&term).4.scroll_since(previous), Some(0));
}

#[test]
fn snapshot_rejects_resize_and_alternate_screen_transitions() {
    let term = make_term(3, 40);
    feed(&term, b"one\r\ntwo\r\nthree\r\nfour\r\n");
    let previous = snapshot(&term).4;
    term.lock().resize(TermDims { rows: 4, cols: 40 });
    let resized = snapshot(&term).4;
    assert_eq!(resized.scroll_since(previous), None);
    feed(&term, b"\x1b[?1049h");
    let alternate = snapshot(&term).4;
    assert_eq!(alternate.scroll_since(resized), None);
    feed(&term, b"\n\n\n\n");
    assert_eq!(snapshot(&term).4.scroll_since(alternate), None);
    feed(&term, b"\x1b[?1049l");
    assert_eq!(snapshot(&term).4.scroll_since(alternate), None);
}

#[test]
fn snapshot_rejects_cleared_history() {
    let term = make_term(3, 40);
    feed(&term, b"one\r\ntwo\r\nthree\r\nfour\r\n");
    let previous = snapshot(&term).4;
    feed(&term, b"\x1b[3J");
    assert_eq!(snapshot(&term).4.scroll_since(previous), None);
}

#[test]
fn snapshot_rejects_scrollback_saturation_without_changing_history() {
    let term = make_term(3, 40);
    term.lock().grid_mut().update_history(2);
    feed(&term, b"one\r\ntwo\r\nthree\r\n");
    let previous = read_term_screen(&term, 2).4;
    feed(&term, b"four\r\nfive\r\nsix\r\n");
    let saturated = read_term_screen(&term, 2).4;
    assert_eq!(saturated.scroll_since(previous), None);
    assert_eq!(term.lock().grid().history_size(), 2);
    feed(&term, b"seven\r\n");
    assert_eq!(read_term_screen(&term, 2).4.scroll_since(saturated), None);
}

fn metered(rows: u16, cols: u16, limit: usize) -> (TerminalLive, pty_loop::Feeder) {
    let (tx, _rx) = mpsc::channel();
    let dims = TermDims {
        rows: rows as usize,
        cols: cols as usize,
    };
    let config = Config {
        scrolling_history: limit + pty_loop::HISTORY_HEADROOM,
        ..Config::default()
    };
    let term = Arc::new(FairMutex::new(Term::new(
        config,
        &dims,
        TerminalListener(tx),
    )));
    let meter = Arc::new(Meter::new());
    (
        TerminalLive {
            term,
            meter: Arc::clone(&meter),
            history_limit: limit,
        },
        pty_loop::Feeder::new(meter, limit),
    )
}

fn push(live: &TerminalLive, feeder: &mut pty_loop::Feeder, bytes: &[u8]) {
    feeder.feed(&mut live.term.lock(), bytes);
}

#[test]
fn scrolled_lines_keep_counting_after_the_history_limit_evicts() {
    let (live, mut feeder) = metered(3, 20, 5);
    let mut last = 0;
    for chunk in 0..10 {
        for line in 0..10 {
            push(
                &live,
                &mut feeder,
                format!("l{}\r\n", chunk * 10 + line).as_bytes(),
            );
        }
        let counters = live.counters();
        assert!(counters.total_scrolled >= last);
        assert!(counters.history <= 5);
        last = counters.total_scrolled;
    }
    let counters = live.counters();
    assert_eq!(counters.total_scrolled, 98);
    assert_eq!(counters.history, 5);
    assert_eq!(counters.epoch, 0);
}

#[test]
fn a_burst_longer_than_the_whole_grid_is_still_counted_exactly() {
    let (live, mut feeder) = metered(3, 20, 5);
    push(&live, &mut feeder, &vec![b'\n'; 20_000]);
    let counters = live.counters();
    assert_eq!(counters.total_scrolled, 20_000 - 2);
    assert_eq!(counters.history, 5);
    assert_eq!(counters.epoch, 0);
}

#[test]
fn clear_reset_and_alternate_screen_change_the_epoch_without_touching_the_count() {
    let (live, mut feeder) = metered(3, 20, 5);
    push(&live, &mut feeder, &[b'\n'; 30]);
    let scrolled = live.counters().total_scrolled;
    assert_eq!(live.counters().epoch, 0);

    push(&live, &mut feeder, b"\x1b[?1049h");
    assert_eq!(live.counters().epoch, 1);
    assert_eq!(live.counters().history, 0);
    push(&live, &mut feeder, b"\x1b[?1049l");
    assert_eq!(live.counters().epoch, 2);
    assert_eq!(live.counters().total_scrolled, scrolled);
    assert_eq!(live.counters().history, 5);

    push(&live, &mut feeder, b"\x1b[3J");
    assert_eq!(live.counters().epoch, 3);
    assert_eq!(live.counters().history, 0);
    assert_eq!(live.counters().total_scrolled, scrolled);

    push(&live, &mut feeder, &[b'\n'; 4]);
    push(&live, &mut feeder, b"\x1bc");
    assert_eq!(live.counters().epoch, 4);
    assert_eq!(live.counters().total_scrolled, scrolled + 4);
}

#[cfg(feature = "plugins")]
#[test]
fn lines_read_history_and_screen_without_moving_the_viewport() {
    let (live, mut feeder) = metered(3, 20, 5);
    for line in 0..100 {
        push(&live, &mut feeder, format!("l{line}\r\n").as_bytes());
    }
    live.term.lock().grid_mut().scroll_display(Scroll::Delta(2));
    let info = live.info();
    assert_eq!((info.history, info.rows, info.lines()), (5, 3, 8));
    assert_eq!(info.cursor, (8, 0));
    let rows = live.lines(1, None, 5000).unwrap();
    let texts: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(texts, ["l93", "l94", "l95", "l96", "l97", "l98", "l99", ""]);
    assert_eq!(live.term.lock().grid().display_offset(), 2);
    assert_eq!(live.lines(-2, Some(-1), 5000).unwrap().len(), 2);
}

#[cfg(feature = "plugins")]
#[test]
fn lines_report_colors_attributes_wraps_and_the_cursor_byte_column() {
    use crate::color::Color;
    let (live, mut feeder) = metered(4, 12, 10);
    push(
        &live,
        &mut feeder,
        "\x1b[1;31mred\x1b[0m plain \x1b[48;2;1;2;3mb\x1b[0m\r\nabcdefghijklmn\r\n日本 $ "
            .as_bytes(),
    );
    let rows = live.lines(1, Some(4), 10).unwrap();
    assert_eq!(rows[0].text, "red plain b");
    assert!(!rows[0].wrapped);
    assert_eq!(rows[0].spans.len(), 2);
    let red = &rows[0].spans[0];
    assert_eq!((red.start, red.stop), (0, 3));
    assert_eq!(red.fg, Some(Color::DarkRed));
    assert_eq!(red.bg, None);
    assert!(red.attrs.is_bold() && !red.attrs.is_italic());
    let shaded = &rows[0].spans[1];
    assert_eq!((shaded.start, shaded.stop), (10, 11));
    assert_eq!(shaded.bg, Some(Color::Rgb { r: 1, g: 2, b: 3 }));
    assert_eq!(rows[1].text, "abcdefghijkl");
    assert!(rows[1].wrapped);
    assert_eq!(rows[2].text, "mn");
    assert!(!rows[2].wrapped);
    assert_eq!(rows[3].text, "日本 $ ");
    let info = live.info();
    assert_eq!(info.cursor, (4, "日本 $ ".len()));
}

#[cfg(feature = "plugins")]
#[test]
fn lines_reject_out_of_range_and_oversized_requests() {
    let (live, mut feeder) = metered(3, 20, 5);
    push(&live, &mut feeder, b"a\r\nb");
    assert!(matches!(
        live.lines(0, None, 10),
        Err(reads::TermReadError::OutOfRange { .. })
    ));
    assert!(matches!(
        live.lines(1, Some(4), 10),
        Err(reads::TermReadError::OutOfRange { lines: 3, .. })
    ));
    assert!(matches!(
        live.lines(1, None, 2),
        Err(reads::TermReadError::TooMany { rows: 3, limit: 2 })
    ));
    assert!(live.lines(2, Some(1), 2).unwrap().is_empty());
}

#[cfg(feature = "plugins")]
#[test]
fn resizing_a_live_terminal_invalidates_cached_history() {
    let program = if cfg!(windows) { "cmd" } else { "sh" };
    let (mut terminal, _events) =
        Terminal::new(10, 40, TerminalSpec::shell(Some(program.to_string()))).unwrap();
    let live = terminal.live();
    let before = live.counters().epoch;
    terminal.resize(12, 30);
    let info = live.info();
    assert!(info.counters.epoch > before);
    assert_eq!((info.rows, info.cols), (12, 30));
}
