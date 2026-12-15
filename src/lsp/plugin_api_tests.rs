use super::*;
use serde_json::json;
use std::time::Duration;

fn session() -> (LspManager, tests::WireSession) {
    let mut manager = LspManager::new(None);
    let wire = manager.capture_wire_session(&[]);
    (manager, wire)
}

fn plugin_responses(messages: Vec<LspMessage>) -> Vec<(u64, Result<Value, String>)> {
    messages
        .into_iter()
        .filter_map(|message| match message {
            LspMessage::PluginResponse { token, result } => Some((token, result)),
            _ => None,
        })
        .collect()
}

fn request_id(request: &Value) -> u64 {
    request["id"].as_u64().expect("request id")
}

#[test]
fn plugin_request_response_reaches_its_token_and_skips_builtin_routing() {
    let (mut manager, wire) = session();
    manager
        .plugin_request(1, 7, "custom/echo".into(), json!({ "a": 1 }), None)
        .unwrap();
    let request = wire.next_request();
    assert_eq!(request["method"], "custom/echo");
    assert_eq!(request["params"], json!({ "a": 1 }));

    wire.respond(request_id(&request), json!({ "ok": true }));
    let messages = manager.poll();
    assert!(messages
        .iter()
        .all(|message| !matches!(message, LspMessage::Error { .. })));
    assert_eq!(
        plugin_responses(messages),
        vec![(7, Ok(json!({ "ok": true })))]
    );
}

#[test]
fn plugin_request_error_response_carries_the_server_message() {
    let (mut manager, wire) = session();
    manager
        .plugin_request(1, 9, "custom/fail".into(), json!({}), None)
        .unwrap();
    let request = wire.next_request();
    wire.respond_error(request_id(&request), "no such thing");

    let messages = manager.poll();
    assert!(messages
        .iter()
        .all(|message| !matches!(message, LspMessage::Error { .. })));
    assert_eq!(
        plugin_responses(messages),
        vec![(9, Err("no such thing".to_owned()))]
    );
}

#[test]
fn plugin_request_to_missing_or_starting_clients_is_refused() {
    let mut manager = LspManager::new(None);
    let _wire = manager.capture_wire_requests(&[]);
    let starting = manager
        .plugin_request(1, 1, "custom/x".into(), json!({}), None)
        .unwrap_err();
    assert!(starting.contains("still starting"), "{starting}");
    let missing = manager
        .plugin_request(42, 2, "custom/x".into(), json!({}), None)
        .unwrap_err();
    assert!(missing.contains("not running"), "{missing}");
    let notify = manager
        .plugin_notify(1, "custom/x".into(), json!({}))
        .unwrap_err();
    assert!(notify.contains("still starting"), "{notify}");
}

#[test]
fn cancelled_plugin_request_sends_cancel_and_drops_the_late_response() {
    let (mut manager, wire) = session();
    manager
        .plugin_request(1, 3, "custom/slow".into(), json!({}), None)
        .unwrap();
    let request = wire.next_request();
    let id = request_id(&request);

    manager.cancel_plugin_request(3);
    let cancel = wire.next_request();
    assert_eq!(cancel["method"], "$/cancelRequest");
    assert_eq!(cancel["params"], json!({ "id": id }));

    wire.respond(id, json!(null));
    assert!(plugin_responses(manager.poll()).is_empty());
}

#[test]
fn plugin_request_times_out_with_an_error_and_a_cancel() {
    let (mut manager, wire) = session();
    manager
        .plugin_request(
            1,
            4,
            "custom/hang".into(),
            json!({}),
            Some(Duration::from_millis(1)),
        )
        .unwrap();
    let id = request_id(&wire.next_request());
    let deadline = manager.next_deadline().expect("scheduled request timeout");
    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));

    assert_eq!(
        plugin_responses(manager.poll()),
        vec![(4, Err("request timed out".to_owned()))]
    );
    assert_eq!(wire.next_request()["params"], json!({ "id": id }));
}

#[test]
fn plugin_requests_fail_when_their_server_goes_away() {
    let (mut manager, wire) = session();
    manager
        .plugin_request(1, 5, "custom/x".into(), json!({}), None)
        .unwrap();
    let _ = wire.next_request();

    manager.forget_server("wire-test");
    assert!(manager.has_pending_logs());
    assert_eq!(
        plugin_responses(manager.poll()),
        vec![(5, Err("language server exited".to_owned()))]
    );
}

#[test]
fn a_batch_limit_cannot_time_out_a_response_already_in_the_inbox() {
    let (mut manager, wire) = session();
    manager
        .plugin_request(1, 7, "custom/echo".into(), json!({}), None)
        .unwrap();
    let id = request_id(&wire.next_request());
    for _ in 0..POLL_LIMIT {
        wire.notify("window/logMessage", json!({ "message": "busy" }));
    }
    wire.respond(id, json!(42));
    let client = manager.clients.get_mut("wire-test").unwrap();
    let request = client
        .pending
        .get_mut(&id)
        .unwrap()
        .plugin
        .as_mut()
        .unwrap();
    request.deadline = Some(Instant::now());

    let mut replies = Vec::new();
    for _ in 0..=POLL_LIMIT {
        replies.extend(plugin_responses(manager.poll()));
        if !replies.is_empty() {
            break;
        }
    }
    assert_eq!(replies, vec![(7, Ok(json!(42)))]);
    assert_eq!(manager.next_deadline(), None);
}

#[test]
fn only_subscribed_server_notifications_are_forwarded_with_the_client_id() {
    let (mut manager, wire) = session();
    manager.subscribe_notifications("custom/event".into());
    wire.notify("custom/other", json!({ "skip": true }));
    wire.notify("custom/event", json!({ "n": 1 }));

    let forwarded: Vec<_> = manager
        .poll()
        .into_iter()
        .filter_map(|message| match message {
            LspMessage::ServerNotification {
                client,
                method,
                params,
            } => Some((client, method, params)),
            _ => None,
        })
        .collect();
    assert_eq!(
        forwarded,
        vec![(1, "custom/event".to_owned(), json!({ "n": 1 }))]
    );
}
