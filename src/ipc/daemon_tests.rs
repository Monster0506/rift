use super::*;
use crate::ipc::protocol::b64_decode;
use crate::key::Key;
use crate::transport::{read_framed, write_framed};
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn connected_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let client = TcpStream::connect(addr).unwrap();
    let (server, _) = listener.accept().unwrap();
    (client, server)
}

fn send_initialize(stream: &mut TcpStream, token: &str, rows: u16, cols: u16) {
    let msg = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "token": token,
            "client_name": "test",
            "viewport": { "rows": rows, "cols": cols }
        }
    });
    write_framed(stream, &msg).unwrap();
}

fn do_handshake_client(client: &mut TcpStream, token: &str, rows: u16, cols: u16) {
    send_initialize(client, token, rows, cols);
    let _resp = read_framed(&mut BufReader::new(client as &TcpStream)).unwrap();
}

type Channels = (
    Sender<InputEvent>,
    Receiver<InputEvent>,
    Sender<Vec<u8>>,
    Receiver<Vec<u8>>,
    Sender<()>,
    Receiver<()>,
);

fn make_channels() -> Channels {
    let (input_tx, input_rx) = bounded(64);
    let (output_tx, output_rx) = unbounded();
    let (detach_tx, detach_rx) = bounded(1);
    (
        input_tx, input_rx, output_tx, output_rx, detach_tx, detach_rx,
    )
}

const EVENT_DEADLINE: Duration = Duration::from_secs(5);

fn wait_for_input(input_rx: &Receiver<InputEvent>, want: &InputEvent) -> bool {
    while let Ok(event) = input_rx.recv_timeout(EVENT_DEADLINE) {
        if event == *want {
            return true;
        }
    }
    false
}

fn wait_until_serving(input_rx: &Receiver<InputEvent>) {
    assert!(wait_for_input(input_rx, &InputEvent::Resize(80, 24)));
}

#[cfg(unix)]
#[test]
fn flag_is_published_before_os_handler_is_installed() {
    let shutdown = Arc::new(AtomicBool::new(false));
    let mut seen_published = false;
    install_sigterm_handler_with(Arc::clone(&shutdown), || {
        seen_published = !SHUTDOWN_FLAG.load(Ordering::Relaxed).is_null();
    });
    assert!(seen_published);
    sigterm_handler(15);
    assert!(shutdown.load(Ordering::Relaxed));
}

#[test]
fn forward_input_blocks_instead_of_dropping_under_burst() {
    const TOTAL: usize = 100;
    let (input_tx, input_rx) = bounded(64);
    let sender = std::thread::spawn(move || {
        for i in 0..TOTAL {
            let c = char::from(b'a' + u8::try_from(i % 26).unwrap());
            assert!(forward_input(&input_tx, InputEvent::Key(Key::char(c))));
        }
    });
    let mut received = 0;
    while received < TOTAL {
        if input_rx.recv_timeout(Duration::from_secs(2)).is_ok() {
            received += 1;
        } else {
            break;
        }
    }
    sender.join().unwrap();
    assert_eq!(received, TOTAL);
}

#[test]
fn resize_params_wrapping_value_clamped_not_wrapped() {
    let params = serde_json::json!({"cols": 65536, "rows": 65616});
    let key = parse_resize_params(&params);
    assert_eq!(key, InputEvent::Resize(80, 24));
}

#[test]
fn resize_params_zero_clamped_to_default() {
    let params = serde_json::json!({"cols": 0, "rows": 0});
    let key = parse_resize_params(&params);
    assert_eq!(key, InputEvent::Resize(80, 24));
}

#[test]
fn resize_params_valid_value_passed_through() {
    let params = serde_json::json!({"cols": 120, "rows": 40});
    let key = parse_resize_params(&params);
    assert_eq!(key, InputEvent::Resize(120, 40));
}

#[test]
fn handshake_valid_token_returns_viewport_size() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let token = "mytoken";
    let handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        do_handshake(&mut reader, token)
    });
    send_initialize(&mut client, token, 40, 120);
    let _resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let size = handle.join().unwrap().unwrap();
    assert_eq!(size.rows, 40);
    assert_eq!(size.cols, 120);
}

#[test]
fn handshake_invalid_token_sends_unauthorized() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        do_handshake(&mut reader, "correct")
    });
    send_initialize(&mut client, "wrong", 24, 80);
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["error"]["code"], ERR_UNAUTHORIZED);
    assert!(handle.join().unwrap().is_err());
}

#[test]
fn handshake_wrong_method_returns_err() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        do_handshake(&mut reader, "tok")
    });
    let msg = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"ping","params":{}});
    write_framed(&mut client, &msg).unwrap();
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert!(resp["error"].is_object());
    assert!(handle.join().unwrap().is_err());
}

#[test]
fn handshake_response_has_session_id() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let token = "tok2";
    let handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        do_handshake(&mut reader, token)
    });
    send_initialize(&mut client, token, 24, 80);
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert!(resp["result"]["session_id"].as_str().is_some());
    handle.join().unwrap().unwrap();
}

#[test]
fn handshake_viewport_size_passed_through() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let token = "tok3";
    let handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        do_handshake(&mut reader, token)
    });
    send_initialize(&mut client, token, 80, 24);
    let _resp = read_framed(&mut BufReader::new(&client)).unwrap();
    let size = handle.join().unwrap().unwrap();
    assert_eq!(size.rows, 80);
    assert_eq!(size.cols, 24);
}

#[test]
fn serve_session_detach_returns_detach() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "detach_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    let msg = serde_json::json!({"jsonrpc":"2.0","method":"session.detach","params":{}});
    write_framed(&mut client, &msg).unwrap();
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["method"], "session.ending");
    assert_eq!(resp["params"]["reason"], "detached");
    drop(input_rx);
    drop(client);
    assert!(matches!(handle.join().unwrap(), ServeResult::Detach));
}

#[test]
fn serve_editor_quit_sends_session_ending() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (input_tx, input_rx, output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "quit_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    drop(output_tx);
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["params"]["reason"], "editor-quit");
    drop(input_rx);
    drop(client);
    assert!(matches!(handle.join().unwrap(), ServeResult::EditorExited));
}

#[test]
fn serve_input_key_routes_to_editor() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "key_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    let msg =
        serde_json::json!({"jsonrpc":"2.0","method":"input.key","params":{"key":"a","seq":1}});
    write_framed(&mut client, &msg).unwrap();
    assert!(wait_for_input(&input_rx, &InputEvent::Key(Key::char('a'))));
    write_framed(
        &mut client,
        &serde_json::json!({"jsonrpc":"2.0","method":"session.detach","params":{}}),
    )
    .unwrap();
    drop(client);
    handle.join().unwrap();
}

fn remote_paste(text: &str) -> String {
    let (mut client, server) = connected_pair();
    let (input_tx, input_rx, output_tx, output_rx, detach_tx, detach_rx) = make_channels();
    let size = Size { rows: 24, cols: 80 };
    let backend = ChannelBackend::new(input_rx, output_tx, detach_tx, size);
    let mut editor = crate::editor::Editor::with_file(backend, None).unwrap();
    let token = "paste_tok";

    let serve = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        );
        output_rx
    });
    do_handshake_client(&mut client, token, 24, 80);

    let insert =
        serde_json::json!({"jsonrpc":"2.0","method":"input.key","params":{"key":"i","seq":1}});
    let paste =
        serde_json::json!({"jsonrpc":"2.0","method":"input.paste","params":{"text":text,"seq":2}});
    let end = serde_json::json!({"jsonrpc":"2.0","method":"session.detach","params":{}});
    for msg in [insert, paste, end] {
        write_framed(&mut client, &msg).unwrap();
    }
    let _output_rx = serve.join().unwrap();

    while editor.tick().is_ok() {}

    editor.active_document().buffer().to_string()
}

#[test]
fn remote_paste_keeps_newline() {
    assert_eq!(remote_paste("a\nb"), "a\nb");
}

#[test]
fn remote_paste_keeps_tab() {
    assert_eq!(remote_paste("a\tb"), "a\tb");
}

#[test]
fn serve_resize_routes_to_editor() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "resize_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    let msg =
        serde_json::json!({"jsonrpc":"2.0","method":"resize","params":{"cols":100,"rows":50}});
    write_framed(&mut client, &msg).unwrap();
    assert!(wait_for_input(&input_rx, &InputEvent::Resize(100, 50)));
    write_framed(
        &mut client,
        &serde_json::json!({"jsonrpc":"2.0","method":"session.detach","params":{}}),
    )
    .unwrap();
    drop(client);
    handle.join().unwrap();
}

#[test]
fn serve_render_update_sent_to_client() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (input_tx, input_rx, output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "render_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    wait_until_serving(&input_rx);
    output_tx.send(b"SCREEN_DATA".to_vec()).unwrap();
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["method"], "render.update");
    let decoded = b64_decode(resp["params"]["screen"].as_str().unwrap()).unwrap();
    assert_eq!(decoded, b"SCREEN_DATA");
    drop(output_tx);
    drop(input_rx);
    drop(client);
    handle.join().unwrap();
}

#[test]
fn serve_editor_detach_signal_returns_detach() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (input_tx, input_rx, _output_tx, output_rx, detach_tx, detach_rx) = make_channels();
    let token = "edetach_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    wait_until_serving(&input_rx);
    detach_tx.send(()).unwrap();
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["params"]["reason"], "detached");
    drop(input_rx);
    drop(client);
    assert!(matches!(handle.join().unwrap(), ServeResult::Detach));
}

#[test]
fn serve_seq_echoed_in_render_update() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (input_tx, input_rx, output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "seq_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    wait_until_serving(&input_rx);
    let key_msg =
        serde_json::json!({"jsonrpc":"2.0","method":"input.key","params":{"key":"a","seq":42}});
    write_framed(&mut client, &key_msg).unwrap();
    assert!(wait_for_input(&input_rx, &InputEvent::Key(Key::char('a'))));
    output_tx.send(b"frame".to_vec()).unwrap();
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["params"]["last_seq"], 42);
    drop(output_tx);
    drop(input_rx);
    drop(client);
    handle.join().unwrap();
}

#[test]
fn serve_stale_renders_drained_on_connect() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (input_tx, input_rx, output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    output_tx.send(b"stale".to_vec()).unwrap();
    let token = "stale_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    wait_until_serving(&input_rx);
    output_tx.send(b"fresh".to_vec()).unwrap();
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    let decoded = b64_decode(resp["params"]["screen"].as_str().unwrap()).unwrap();
    assert_eq!(decoded, b"fresh");
    drop(output_tx);
    drop(input_rx);
    drop(client);
    handle.join().unwrap();
}

#[test]
fn serve_bad_token_returns_error() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            "correct",
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    send_initialize(&mut client, "wrong", 24, 80);
    drop(input_rx);
    assert!(matches!(handle.join().unwrap(), ServeResult::Error));
}

#[test]
fn serve_multiple_render_frames_ordered() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (input_tx, input_rx, output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "frames_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    wait_until_serving(&input_rx);
    for frame in [b"one" as &[u8], b"two", b"three"] {
        output_tx.send(frame.to_vec()).unwrap();
    }
    let mut buf_client = BufReader::new(&client);
    let mut frames = Vec::new();
    for _ in 0..3 {
        let bytes = read_framed(&mut buf_client).unwrap();
        let msg: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let decoded = b64_decode(msg["params"]["screen"].as_str().unwrap()).unwrap();
        frames.push(decoded);
    }
    assert_eq!(frames[0], b"one");
    assert_eq!(frames[1], b"two");
    assert_eq!(frames[2], b"three");
    drop(buf_client);
    drop(output_tx);
    drop(input_rx);
    drop(client);
    handle.join().unwrap();
}

#[test]
fn serve_client_disconnect_returns_error() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "disc_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    drop(client);
    drop(input_rx);
    assert!(matches!(handle.join().unwrap(), ServeResult::Error));
}

#[test]
fn reconnect_delivers_new_viewport_to_same_editor_after_disconnect() {
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    for (rows, cols) in [(24, 80), (40, 120)] {
        let (mut client, server) = connected_pair();
        client.set_read_timeout(Some(EVENT_DEADLINE)).unwrap();
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                serve_client(
                    BufReader::new(server),
                    "reconnect",
                    &input_tx,
                    &output_rx,
                    &detach_rx,
                    None,
                )
            });
            do_handshake_client(&mut client, "reconnect", rows, cols);
            assert_eq!(
                input_rx.recv_timeout(EVENT_DEADLINE).unwrap(),
                InputEvent::Resize(cols, rows)
            );
            drop(client);
            assert!(matches!(handle.join().unwrap(), ServeResult::Error));
        });
    }
}

#[test]
fn serve_unknown_method_ignored() {
    let (mut client, server) = connected_pair();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let token = "unknown_tok";
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            token,
            &input_tx,
            &output_rx,
            &detach_rx,
            None,
        )
    });
    do_handshake_client(&mut client, token, 24, 80);
    write_framed(
        &mut client,
        &serde_json::json!({"jsonrpc":"2.0","method":"no.such.method","params":{}}),
    )
    .unwrap();
    write_framed(
        &mut client,
        &serde_json::json!({"jsonrpc":"2.0","method":"session.detach","params":{}}),
    )
    .unwrap();
    let resp_bytes = read_framed(&mut BufReader::new(&client)).unwrap();
    let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["method"], "session.ending");
    drop(input_rx);
    drop(client);
    handle.join().unwrap();
}

fn join_with_timeout<T: Send + 'static>(
    handle: std::thread::JoinHandle<T>,
    timeout: Duration,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(handle.join());
    });
    rx.recv_timeout(timeout).ok().map(|r| r.unwrap())
}

#[test]
fn shutdown_wakes_idle_editor_before_join() {
    let editor = spawn_editor(None);
    editor.output_rx.recv_timeout(EVENT_DEADLINE).unwrap();
    let shutdown = std::thread::spawn(move || editor.shutdown());
    assert_eq!(join_with_timeout(shutdown, EVENT_DEADLINE), Some(()));
}

#[test]
fn shutdown_stops_idle_session_without_client_input() {
    let (mut client, server) = connected_pair();
    let shutdown = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&shutdown);
    let (input_tx, input_rx, _output_tx, output_rx, _detach_tx, detach_rx) = make_channels();
    let handle = std::thread::spawn(move || {
        serve_client(
            BufReader::new(server),
            "idle",
            &input_tx,
            &output_rx,
            &detach_rx,
            Some(&signal),
        )
    });
    do_handshake_client(&mut client, "idle", 24, 80);
    wait_until_serving(&input_rx);
    shutdown.store(true, Ordering::Relaxed);
    assert!(matches!(
        join_with_timeout(handle, EVENT_DEADLINE),
        Some(ServeResult::Shutdown)
    ));
    drop(client);
}
