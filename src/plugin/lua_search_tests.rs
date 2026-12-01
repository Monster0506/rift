use super::services_tests::{exec_err, exec_ok, make_host};
use super::*;

#[test]
fn search_pattern_reads_the_synced_query_and_set_pattern_queues_a_change() {
    let host = make_host();
    exec_ok(&host, "assert(rift.search.pattern() == nil)");
    host.update_state(StateUpdate {
        search_pattern: Some("needle".into()),
        ..Default::default()
    });
    exec_ok(
        &host,
        "assert(rift.search.pattern() == 'needle')
         rift.search.set_pattern('hay')
         rift.search.set_pattern(nil)",
    );
    let changes: Vec<Option<String>> = host
        .drain_mutations()
        .into_iter()
        .filter_map(|m| match m {
            PluginMutation::SetSearchPattern(pattern) => Some(pattern),
            _ => None,
        })
        .collect();
    assert_eq!(changes, [Some("hay".to_string()), None]);
}

#[test]
fn search_set_pattern_rejects_misuse_and_the_flat_call_still_works() {
    let host = make_host();
    assert!(exec_err(&host, "rift.search.set_pattern('')").contains("pattern is empty"));
    assert!(
        exec_err(&host, "rift.search.set_pattern('x', function() end)")
            .contains("callbacks are not supported yet")
    );
    assert!(host.drain_mutations().is_empty());
    exec_ok(&host, "assert(type(rift.search('x')) == 'table')");
}

#[test]
fn ui_size_reports_the_synced_window_size_and_redraw_is_queued() {
    let host = make_host();
    host.update_state(StateUpdate {
        window_size: (24, 80),
        ..Default::default()
    });
    exec_ok(
        &host,
        "local size = rift.ui.size()
         assert(size.rows == 24 and size.cols == 80)
         rift.ui.redraw()",
    );
    assert!(host
        .drain_mutations()
        .iter()
        .any(|m| matches!(m, PluginMutation::RequestRedraw)));
}

#[test]
fn ui_messages_is_not_supported_yet() {
    let host = make_host();
    let error = exec_err(&host, "rift.ui.messages({}, function() end)");
    assert!(error.contains("not supported yet"), "{error}");
}
