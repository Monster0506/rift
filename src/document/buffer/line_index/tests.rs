use super::*;
use crate::character::Character;

fn chars(s: &str) -> Vec<Character> {
    s.chars().map(Character::from).collect()
}

#[test]
fn test_new_line_index() {
    let idx = LineIndex::new();
    assert_eq!(idx.line_count(), 1);
    assert_eq!(idx.len(), 0);
    assert!(idx.is_empty());
}

#[test]
fn test_insert_basic() {
    let mut idx = LineIndex::new();
    idx.insert(0, &chars("Hello"));
    assert_eq!(idx.len(), 5);
    assert_eq!(idx.line_count(), 1);
    assert_eq!(idx.get_start(0), Some(0));
}

#[test]
fn test_insert_newlines() {
    let mut idx = LineIndex::new();
    idx.insert(0, &chars("Line 1\nLine 2"));
    assert_eq!(idx.line_count(), 2);
    assert_eq!(idx.get_start(0), Some(0));
    assert_eq!(idx.get_start(1), Some(7)); // "Line 1\n" is 7 chars
}

#[test]
fn test_get_end() {
    let mut idx = LineIndex::new();
    // "Line 1\nLine 2"
    idx.insert(0, &chars("Line 1\nLine 2"));
    let total_len = idx.len();

    // Line 0: "Line 1" (len 6). Newline at 6.
    // get_end returns position of newline (exclusive end of content)
    assert_eq!(idx.get_end(0, total_len), Some(6));

    // Line 1: "Line 2" (len 6). End of buffer at 13.
    assert_eq!(idx.get_end(1, total_len), Some(13));

    assert_eq!(idx.get_end(2, total_len), None);
}

#[test]
fn test_get_line_at() {
    let mut idx = LineIndex::new();
    idx.insert(0, &chars("A\nB\nC"));
    // "A\nB\nC": offsets 0-1 are line 0, 2-3 are line 1, 4 is line 2.

    assert_eq!(idx.get_line_at(0), 0);
    assert_eq!(idx.get_line_at(1), 0); // Newline belongs to line 0
    assert_eq!(idx.get_line_at(2), 1);
    assert_eq!(idx.get_line_at(3), 1);
    assert_eq!(idx.get_line_at(4), 2);
}

#[test]
fn test_delete() {
    let mut idx = LineIndex::new();
    idx.insert(0, &chars("Line 1\nLine 2"));
    // Delete "\nLine " (indices 6 to 11)
    // "Line 12"
    idx.delete(6, 6);

    assert_eq!(idx.line_count(), 1);
    let bytes = idx.bytes_range(0..idx.len());
    assert_eq!(bytes, b"Line 12");
}

#[test]
fn test_char_access() {
    let mut idx = LineIndex::new();
    idx.insert(0, &chars("Hello"));
    assert_eq!(idx.char_at(0), Character::from('H'));
    assert_eq!(idx.char_at(4), Character::from('o'));

    let range = idx.bytes_range(1..4);
    assert_eq!(range, b"ell");
}

fn oracle_starts(text: &[char]) -> Vec<usize> {
    let mut starts = vec![0];
    for (i, &c) in text.iter().enumerate() {
        if c == '\n' {
            starts.push(i + 1);
        }
    }
    starts
}

fn assert_matches_oracle(idx: &LineIndex, model: &[char], context: &str) {
    let expected = oracle_starts(model);
    let total = model.len();
    assert_eq!(idx.len(), total, "len {context}");
    assert_eq!(idx.line_count(), expected.len(), "line count {context}");
    for (line, &want) in expected.iter().enumerate() {
        assert_eq!(
            idx.get_start(line),
            Some(want),
            "get_start({line}) {context}"
        );
        assert_eq!(
            idx.get_line_start(line),
            want,
            "get_line_start({line}) {context}"
        );
        let want_end = expected.get(line + 1).map_or(total, |next| next - 1);
        assert_eq!(
            idx.get_end(line, total),
            Some(want_end),
            "get_end({line}) {context}"
        );
    }
    assert_eq!(
        idx.get_start(expected.len()),
        None,
        "get_start past end {context}"
    );
    assert_eq!(
        idx.get_line_start(expected.len()),
        total,
        "get_line_start past end {context}"
    );
    for pos in 0..=total + 1 {
        let want = expected.partition_point(|&s| s <= pos) - 1;
        assert_eq!(idx.get_line_at(pos), want, "get_line_at({pos}) {context}");
    }
    for first in [0, 1, expected.len() / 2, expected.len() - 1, expected.len()] {
        let got: Vec<usize> = idx.line_starts(first).collect();
        assert_eq!(
            got,
            expected[first.min(expected.len())..],
            "line_starts({first}) {context}"
        );
    }
    let chars = as_chars(model);
    assert!(idx.table.iter().eq(chars.iter().copied()), "text {context}");
    let mut byte = 0;
    for (pos, c) in chars.iter().enumerate() {
        assert_eq!(idx.char_to_byte(pos), byte, "char_to_byte({pos}) {context}");
        assert_eq!(
            idx.byte_to_char(byte),
            pos,
            "byte_to_char({byte}) {context}"
        );
        byte += c.len_utf8();
    }
    assert_eq!(idx.char_to_byte(total), byte, "char_to_byte(len) {context}");
    assert!(idx.check_invariants().is_empty(), "invariants {context}");
}

fn random_text(rng: &mut impl FnMut() -> usize, max_len: usize) -> Vec<char> {
    const ALPHABET: [char; 7] = ['a', 'b', '\n', '\r', 'é', '\n', '😀'];
    let n = 1 + rng() % max_len;
    (0..n).map(|_| ALPHABET[rng() % ALPHABET.len()]).collect()
}

fn as_chars(text: &[char]) -> Vec<Character> {
    text.iter().copied().map(Character::from).collect()
}

#[test]
fn line_queries_match_a_fresh_scan_under_random_edits_and_snapshots() {
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rng = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap()
    };

    let mut model = random_text(&mut rng, 300);
    let mut idx = LineIndex::from_table(PieceTable::new(as_chars(&model)));
    assert_matches_oracle(&idx, &model, "initial");
    let mut snapshots: Vec<(usize, LineIndex, Vec<char>)> = Vec::new();

    for step in 0..2500 {
        let len = model.len();
        let op = rng() % 10;
        if op < 5 || len == 0 {
            let pos = rng() % (len + 1);
            let max_len = if rng() % 8 == 0 { 40 } else { 4 };
            let text = random_text(&mut rng, max_len);
            idx.insert(pos, &as_chars(&text));
            model.splice(pos..pos, text);
        } else if op < 8 {
            let pos = rng() % len;
            let n = (1 + rng() % if len > 400 { 60 } else { 6 }).min(len - pos);
            idx.delete(pos, n);
            model.drain(pos..pos + n);
        } else {
            let pos = rng() % len;
            let count = (1 + rng() % 8).min(len - pos);
            let text = random_text(&mut rng, 8);
            idx.replace(pos, count, &as_chars(&text));
            model.splice(pos..pos + count, text);
        }

        assert_matches_oracle(&idx, &model, &format!("at step {step}"));

        if step % 97 == 0 {
            snapshots.push((step, idx.clone(), model.clone()));
        }
        if step % 250 == 0 {
            for (taken, snapshot, snapshot_model) in &snapshots {
                assert_matches_oracle(
                    snapshot,
                    snapshot_model,
                    &format!("snapshot from step {taken} checked at step {step}"),
                );
            }
        }
    }
}

#[test]
fn clones_keep_their_text_while_the_original_types_far_past_them() {
    let mut idx = LineIndex::from_table(PieceTable::new(as_chars(
        &"ab\ncd\n".chars().collect::<Vec<_>>(),
    )));
    let mut model: Vec<char> = "ab\ncd\n".chars().collect();
    let mut snapshots: Vec<(LineIndex, Vec<char>)> = Vec::new();
    let paste: Vec<char> = "pasted line é\n".chars().cycle().take(3000).collect();

    for key in 0..6000 {
        let ch = match key % 13 {
            0 => '\n',
            5 => '😀',
            _ => char::from(b'a' + u8::try_from(key % 26).unwrap()),
        };
        let pos = if key % 3 == 0 {
            model.len()
        } else {
            model.len() / 2
        };
        idx.insert(pos, &as_chars(&[ch]));
        model.insert(pos, ch);
        if key == 2500 {
            idx.insert(1, &as_chars(&paste));
            model.splice(1..1, paste.iter().copied());
        }
        if key % 9 == 0 {
            let pos = model.len() / 3;
            idx.delete(pos, 1);
            model.remove(pos);
        }
        if key % 700 == 0 {
            snapshots.push((idx.clone(), model.clone()));
        }
    }

    let (mut fork, mut fork_model) = snapshots[3].clone();
    for i in 0..1500 {
        let pos = fork_model.len();
        fork.insert(pos, &as_chars(&['x']));
        fork_model.push('x');
        if i % 50 == 0 {
            fork.insert(0, &as_chars(&['\n']));
            fork_model.insert(0, '\n');
        }
    }
    assert_matches_oracle(&fork, &fork_model, "fork of snapshot 3");

    assert_matches_oracle(&idx, &model, "original after typing");
    for (n, (snapshot, snapshot_model)) in snapshots.iter().enumerate() {
        assert_matches_oracle(snapshot, snapshot_model, &format!("snapshot {n}"));
    }
}

#[test]
fn clone_keeps_its_lines_after_the_original_is_edited() {
    let mut idx = LineIndex::new();
    idx.insert(0, &chars("one\ntwo\nthree"));
    assert_eq!(idx.get_start(2), Some(8));
    let snapshot = idx.clone();

    idx.insert(0, &chars("zero\n"));
    idx.delete(9, 4);

    assert_eq!(snapshot.line_count(), 3);
    assert_eq!(snapshot.get_start(1), Some(4));
    assert_eq!(snapshot.get_start(2), Some(8));
    assert_eq!(snapshot.get_line_at(9), 2);
    assert_eq!(idx.line_count(), 3);
    assert_eq!(idx.get_start(2), Some(9));
}
