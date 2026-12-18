use super::{NamedRegisters, Register};
use crate::character::Character;
use crate::clipboard::Clip;
use crate::wrap::RangeKind;

#[test]
fn saved_registers_preserve_kinds_and_distinct_byte_sequences() {
    let dir = tempfile::tempdir().unwrap();
    let load = || NamedRegisters::load(dir.path().to_owned(), |msg| panic!("{msg}"));
    let mut named = load();
    let text = vec![
        Character::Unicode('λ'),
        Character::Byte(0xc3),
        Character::Byte(0xa9),
        Character::Control(0x1b),
        Character::Tab,
        Character::Newline,
    ];
    for (slot, kind) in [
        (0, RangeKind::Charwise),
        (12, RangeKind::Blockwise),
        (25, RangeKind::Linewise),
    ] {
        named
            .set(slot, Some(Clip::new(text.clone(), kind)))
            .unwrap();
    }
    let restored = load();
    assert_eq!(
        restored
            .iter()
            .map(|(name, clip)| (name, clip.kind(), clip.text()))
            .collect::<Vec<_>>(),
        [
            ('a', RangeKind::Charwise, text.as_slice()),
            ('m', RangeKind::Blockwise, &text),
            ('z', RangeKind::Linewise, &text)
        ]
    );
}

#[test]
fn a_damaged_register_does_not_hide_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let mut named = NamedRegisters::load(dir.path().to_owned(), |msg| panic!("{msg}"));
    let clip = Clip::from_plain(vec![Character::Unicode('x')]);
    named.set(1, Some(clip.clone())).unwrap();
    std::fs::write(dir.path().join("a.v1"), b"invalid").unwrap();
    let mut warnings = Vec::new();
    let restored = NamedRegisters::load(dir.path().to_owned(), |msg| warnings.push(msg));
    assert!(warnings.iter().any(|msg| msg.contains("register a")));
    assert!(restored.get(0).is_none());
    assert_eq!(restored.get(1), Some(&clip));
}

#[test]
fn every_supported_register_name_round_trips() {
    for ch in "\"abcdefghijklmnopqrstuvwxyz0123456789_.:/".chars() {
        let register = Register::from_char(ch).unwrap();
        assert_eq!(register.name(), ch);
    }
}

#[test]
fn registers_for_features_that_do_not_exist_yet_are_rejected() {
    for ch in "ABZ+*-=#%@ ".chars() {
        assert_eq!(Register::from_char(ch), None, "{ch:?}");
    }
}
