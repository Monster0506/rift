use super::Mode;

#[test]
fn each_mode_reports_its_own_spec_string() {
    assert_eq!(Mode::Visual.as_str(), "visual");
    assert_eq!(Mode::VisualLine.as_str(), "visual_line");
    assert_eq!(Mode::VisualBlock.as_str(), "visual_block");
    assert_eq!(Mode::OperatorPending.as_str(), "operator_pending");
}

#[test]
fn is_visual_true_only_for_visual_variants() {
    assert!(Mode::Visual.is_visual());
    assert!(Mode::VisualLine.is_visual());
    assert!(Mode::VisualBlock.is_visual());
    assert!(!Mode::Normal.is_visual());
    assert!(!Mode::OperatorPending.is_visual());
    assert!(!Mode::Insert.is_visual());
}
