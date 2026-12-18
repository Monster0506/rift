use super::Register;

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
