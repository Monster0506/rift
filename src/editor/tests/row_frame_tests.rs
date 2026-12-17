use super::*;
use crate::test_utils::VtScreen;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

const STEPS: &[(&str, Option<&str>)] = &[
    ("j", None),
    ("k", None),
    ("j", None),
    ("k", None),
    ("7j", None),
    ("6k", None),
    ("<PageDown>", None),
    ("<PageUp>", None),
    ("G", None),
    ("gg", None),
    ("$", None),
    ("0", None),
    ("x", None),
    ("dd", None),
    ("u", None),
    ("ihello world ", Some("<Esc>")),
    ("onew line with some text<Esc>", None),
    (":echo", Some("<Esc>")),
    (":nosuchcommand", Some("<CR>")),
    ("vjj", Some("<Esc>")),
    (":vs", Some("<CR>")),
    (":sp", Some("<CR>")),
    ("<C-w>l", None),
    ("<C-w>j", None),
];

fn editor(rows: usize, cols: usize, text: &str) -> Editor<VtScreen> {
    let mut editor = Editor::new(VtScreen::new(rows, cols)).unwrap();
    editor.state.settings.motion = crate::motion::MotionSettings::STILL;
    crate::state::definitions::create_settings_registry()
        .set(
            "appearance.cursor_speed",
            Some("0"),
            &mut editor.state.settings,
        )
        .unwrap();
    let doc = editor.active_document();
    let text = format!("{text}{}", doc.buffer());
    doc.replace_content(&text, crate::document::ops::ContentKind::Render);
    editor
}

fn press(editor: &mut Editor<VtScreen>, seq: &str) {
    for key in crate::key::notation::parse_key_sequence(seq).expect("valid key sequence") {
        editor.handle_key_press(key);
    }
}

fn resize(editor: &mut Editor<VtScreen>, rows: usize, cols: usize) {
    editor.term.resize(rows, cols);
    editor.render_system.resize(rows, cols);
    editor.request_full_redraw();
}

#[test]
fn incremental_frames_match_a_forced_full_repaint_across_random_sessions() {
    use std::fmt::Write as _;
    let mut text = String::new();
    for i in 0..240 {
        let _ = write!(text, "line {i}: fn value_{i}() -> usize {{ {i} }}");
        if i % 7 == 0 {
            text.push_str(" and a long tail that wraps past the right edge of the window ");
            text.push_str(&"word ".repeat(i % 23));
        }
        if i % 11 == 0 {
            text.push_str("\ttabbed fox");
        }
        text.push('\n');
    }

    for seed in 1..=6u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let (mut rows, mut cols) = (20, 70);
        let mut live = editor(rows, cols, &text);
        let mut reference = editor(rows, cols, &text);
        let mut follow_up: Option<&str> = None;

        for step in 0..90 {
            let label = if let Some(keys) = follow_up.take() {
                press(&mut live, keys);
                press(&mut reference, keys);
                keys.to_string()
            } else if rng.below(15) == 0 {
                rows = 8 + rng.below(20);
                cols = 30 + rng.below(70);
                resize(&mut live, rows, cols);
                resize(&mut reference, rows, cols);
                format!("resize {rows}x{cols}")
            } else if live.split_tree.window_count() > 1 && rng.below(8) == 0 {
                for editor in [&mut live, &mut reference] {
                    editor.close_window(editor.split_tree.focused_window_id());
                }
                "close window".to_string()
            } else {
                let (keys, then) = STEPS[rng.below(STEPS.len())];
                if (keys.starts_with(":vs") || keys.starts_with(":sp"))
                    && live.split_tree.window_count() >= 3
                {
                    continue;
                }
                press(&mut live, keys);
                press(&mut reference, keys);
                follow_up = then;
                keys.to_string()
            };
            assert!(!live.should_quit(), "seed {seed} step {step}: {label} quit");

            live.update_and_render().unwrap();
            reference.request_full_redraw();
            reference.update_and_render().unwrap();

            let live_cells = live
                .render_system
                .compositor
                .get_composited_slice()
                .to_vec();
            let reference_cells = reference.render_system.compositor.get_composited_slice();
            let mismatch = live_cells
                .iter()
                .zip(reference_cells)
                .position(|(a, b)| a != b)
                .map(|i| (i / cols, i % cols, live_cells[i], reference_cells[i]));
            assert!(
                mismatch.is_none(),
                "seed {seed} step {step} ({label}): composited grid diverged from a full repaint at {mismatch:?}\n{}",
                live.term.text()
            );
            let grid_text = live_cells
                .chunks(cols)
                .map(|row| row.iter().map(|cell| cell.to_char()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(
                live.term.text(),
                grid_text,
                "seed {seed} step {step} ({label}): terminal text diverged from the composited grid"
            );
            assert!(
                live.term.cells == reference.term.cells,
                "seed {seed} step {step} ({label}): terminal diverged from a full repaint"
            );
        }
    }
}
