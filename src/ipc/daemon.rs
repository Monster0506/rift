use std::io::{BufReader, ErrorKind};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use crossbeam_channel::{bounded, unbounded, Receiver, Sender};

use crate::ipc::channel_backend::ChannelBackend;
use crate::ipc::protocol::{
    b64_encode, InitializeParams, RenderUpdateParams, SessionEndingParams, ERR_UNAUTHORIZED,
};
use crate::ipc::session::{generate_token, session_path, SessionInfo};
use crate::key::InputEvent;
use crate::paths::rift_dir;
use crate::term::Size;
use crate::transport::{read_framed, write_framed};

enum ServeResult {
    Detach,
    EditorExited,
    Shutdown,
    Error,
}

struct EditorInstance {
    thread: std::thread::JoinHandle<()>,
    input_tx: Sender<InputEvent>,
    output_rx: Receiver<Vec<u8>>,
    detach_rx: Receiver<()>,
}

impl EditorInstance {
    fn shutdown(self) {
        // An idle editor may be waiting indefinitely on its input receiver.
        drop(self.input_tx);
        let _ = self.thread.join();
    }
}

fn spawn_editor(file: Option<&str>) -> EditorInstance {
    let file = file.map(str::to_owned);
    let (input_tx, input_rx) = bounded(64);
    let (output_tx, output_rx) = unbounded();
    let (detach_tx, detach_rx) = bounded(1);

    let thread = std::thread::spawn(move || {
        let backend =
            ChannelBackend::new(input_rx, output_tx, detach_tx, Size { rows: 24, cols: 80 });
        eprintln!("rift: editor thread starting");
        match crate::editor::Editor::with_file(backend, file.as_deref()) {
            Ok(mut e) => {
                e.set_remote(true);
                eprintln!("rift: editor initialized, running");
                let r = e.run();
                eprintln!(
                    "rift: editor run returned: {:?}",
                    r.as_ref().map_or("err", |()| "ok")
                );
            }
            Err(e) => eprintln!("rift: editor init error: {e}"),
        }
        eprintln!("rift: editor thread exiting");
    });

    EditorInstance {
        thread,
        input_tx,
        output_rx,
        detach_rx,
    }
}

/// # Errors
/// Returns `Err` if the listener cannot be bound or configured, or the session file cannot be written.
pub fn run(file: Option<&str>) -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();

    let token = generate_token();
    let pid = std::process::id();
    let sess_path = session_path(pid);
    let info = SessionInfo {
        pid,
        host: "127.0.0.1".into(),
        port,
        token: token.clone(),
    };
    crate::ipc::session::write(&info, &sess_path)?;
    let _guard = SessionGuard(sess_path.clone());

    eprintln!("rift daemon  pid={pid}  port={port}  token={token}");
    eprintln!("session: {}", sess_path.display());

    let shutdown = Arc::new(AtomicBool::new(false));
    install_sigterm_handler(Arc::clone(&shutdown));

    // Only Unix has a signal flag to check while awaiting a client.
    listener.set_nonblocking(cfg!(unix))?;
    let mut instance = spawn_editor(file);

    loop {
        if shutdown.load(Ordering::Relaxed) {
            eprintln!("rift: SIGTERM received, shutting down");
            break;
        }

        let pair = loop {
            if shutdown.load(Ordering::Relaxed) {
                break None;
            }
            match listener.accept() {
                Ok(p) => break Some(p),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => {
                    eprintln!("rift accept error: {e}");
                    break None;
                }
            }
        };

        let Some((stream, peer)) = pair else {
            break;
        };

        // Restore blocking I/O on platforms that inherit the listener mode.
        if let Err(e) = stream.set_nonblocking(false) {
            eprintln!("rift: failed to set stream blocking: {e}");
            continue;
        }

        eprintln!("rift: client connected from {peer}");

        if instance.thread.is_finished() {
            eprintln!("rift: editor was not running, starting fresh");
            instance.shutdown();
            instance = spawn_editor(file);
        }

        let reader = BufReader::new(stream);
        match serve_client(
            reader,
            &token,
            &instance.input_tx,
            &instance.output_rx,
            &instance.detach_rx,
            cfg!(unix).then_some(shutdown.as_ref()),
        ) {
            ServeResult::Detach => {
                eprintln!("rift: client detached, waiting for reconnect...");
            }
            ServeResult::EditorExited => {
                eprintln!("rift: editor quit, restarting for next session...");
                instance.shutdown();
                instance = spawn_editor(file);
            }
            ServeResult::Shutdown => break,
            ServeResult::Error => {
                eprintln!("rift: client disconnected unexpectedly, waiting for reconnect...");
            }
        }
    }

    instance.shutdown();
    Ok(())
}

/// Re-launch the current process without `--detach`/`-d`, running in the background.
/// Polls until the daemon writes its session file, then prints startup info.
///
/// # Errors
/// Returns `Err` if the current executable cannot be resolved or the background process cannot be spawned.
pub fn detach() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != "--detach" && a != "-d")
        .collect();

    let sessions_dir = rift_dir().join("sessions");
    let existing: std::collections::HashSet<std::path::PathBuf> = std::fs::read_dir(&sessions_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        use std::process::Command;
        extern "C" {
            fn setsid() -> i32;
        }
        // setsid (async-signal-safe) detaches from the controlling terminal so
        // the daemon survives SIGHUP when the starting SSH session closes.
        unsafe {
            Command::new(&exe)
                .args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .pre_exec(|| {
                    setsid();
                    Ok(())
                })
                .spawn()?;
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        // CREATE_NO_WINDOW hides the console window while keeping a valid
        // console context so Win32 APIs (arboard, etc.) work correctly.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        Command::new(&exe)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .spawn()?;
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let found = loop {
        if std::time::Instant::now() > deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
        let new_file = std::fs::read_dir(&sessions_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| !existing.contains(p) && p.extension().is_some_and(|x| x == "json"));
        if let Some(path) = new_file {
            if let Ok(info) = crate::ipc::session::read(&path) {
                break Some((info, path));
            }
        }
    };

    if let Some((info, sess_path)) = found {
        eprintln!(
            "rift daemon  pid={}  port={}  token={}",
            info.pid, info.port, info.token
        );
        eprintln!("session: {}", sess_path.display());
    }
    eprintln!("rift daemon started in background");
    Ok(())
}

#[cfg(unix)]
fn publish_shutdown_flag(shutdown: Arc<AtomicBool>) {
    SHUTDOWN_FLAG.store(shutdown.as_ptr().cast::<AtomicBool>(), Ordering::Relaxed);
    std::mem::forget(shutdown);
}

#[cfg(unix)]
fn install_sigterm_handler(shutdown: Arc<AtomicBool>) {
    install_sigterm_handler_with(shutdown, || {});
}

/// `after_publish` runs between the flag publish and the OS-level install;
/// tests use it to check the flag is already live there. Production passes a no-op.
#[cfg(unix)]
fn install_sigterm_handler_with(shutdown: Arc<AtomicBool>, after_publish: impl FnOnce()) {
    extern "C" {
        fn signal(signum: i32, handler: extern "C" fn(i32)) -> extern "C" fn(i32);
    }
    // Publish before installing the handler so a signal can never observe a null pointer.
    publish_shutdown_flag(shutdown);
    after_publish();
    let _ = unsafe { signal(15, sigterm_handler) };
}

#[cfg(unix)]
static SHUTDOWN_FLAG: std::sync::atomic::AtomicPtr<AtomicBool> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

#[cfg(unix)]
extern "C" fn sigterm_handler(_: i32) {
    let ptr = SHUTDOWN_FLAG.load(Ordering::Relaxed);
    if !ptr.is_null() {
        unsafe { (*ptr).store(true, Ordering::Relaxed) };
    }
}

#[cfg(not(unix))]
fn install_sigterm_handler(_shutdown: Arc<AtomicBool>) {}

struct SessionGuard(std::path::PathBuf);

impl Drop for SessionGuard {
    fn drop(&mut self) {
        crate::ipc::session::remove(&self.0);
    }
}

fn send_error(
    stream: &mut impl std::io::Write,
    id: &serde_json::Value,
    code: i64,
    message: &str,
) -> anyhow::Result<()> {
    let msg = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    });
    write_framed(stream, &msg)?;
    Ok(())
}

fn do_handshake(reader: &mut BufReader<TcpStream>, expected_token: &str) -> anyhow::Result<Size> {
    let body = read_framed(reader)?;
    let msg: serde_json::Value = serde_json::from_slice(&body)?;
    let id = msg["id"].clone();
    let method = msg["method"].as_str().unwrap_or("").to_string();

    if method != "initialize" {
        let _ = send_error(
            reader.get_mut(),
            &id,
            ERR_UNAUTHORIZED,
            "expected initialize",
        );
        anyhow::bail!("unexpected method: {method}");
    }

    let params: InitializeParams = serde_json::from_value(msg["params"].clone())?;
    if params.token != expected_token {
        let _ = send_error(reader.get_mut(), &id, ERR_UNAUTHORIZED, "invalid token");
        anyhow::bail!("token mismatch");
    }

    let session_id = generate_token();
    let result = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "session_id": session_id },
    });
    write_framed(reader.get_mut(), &result)?;

    Ok(Size {
        rows: params.viewport.rows,
        cols: params.viewport.cols,
    })
}

/// Clamp a peer-supplied dimension into the valid u16 range instead of
/// silently wrapping (e.g. 65536 -> 0) when cast from u64.
fn clamp_dimension(value: u64, default: u16) -> u16 {
    u16::try_from(value)
        .ok()
        .filter(|&v| v != 0)
        .unwrap_or(default)
}

fn forward_input(input_tx: &Sender<InputEvent>, event: InputEvent) -> bool {
    input_tx.send(event).is_ok()
}

fn parse_resize_params(params: &serde_json::Value) -> InputEvent {
    let cols = params["cols"]
        .as_u64()
        .map_or(80, |v| clamp_dimension(v, 80));
    let rows = params["rows"]
        .as_u64()
        .map_or(24, |v| clamp_dimension(v, 24));
    InputEvent::Resize(cols, rows)
}

fn send_session_ending(stream: &mut TcpStream, reason: &str) {
    let end = serde_json::json!({
        "jsonrpc": "2.0",
        "method": "session.ending",
        "params": SessionEndingParams { reason: reason.into() },
    });
    let _ = write_framed(stream, &end);
}

fn handle_client_msg(
    bytes: &[u8],
    input_tx: &Sender<InputEvent>,
    write_stream: &mut TcpStream,
    last_seq: &mut u64,
) -> Option<ServeResult> {
    let msg: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    match msg["method"].as_str().unwrap_or("") {
        "session.detach" => {
            send_session_ending(write_stream, "detached");
            Some(ServeResult::Detach)
        }
        "input.key" => {
            if let Some(seq) = msg["params"]["seq"].as_u64() {
                *last_seq = seq;
            }
            let key = crate::key::notation::parse_key(msg["params"]["key"].as_str()?)?;
            if forward_input(input_tx, InputEvent::Key(key)) {
                None
            } else {
                Some(ServeResult::EditorExited)
            }
        }
        "input.paste" => {
            if let Some(seq) = msg["params"]["seq"].as_u64() {
                *last_seq = seq;
            }
            let text = msg["params"]["text"].as_str()?.to_owned();
            if forward_input(input_tx, InputEvent::Paste(text)) {
                None
            } else {
                Some(ServeResult::EditorExited)
            }
        }
        "focus" => {
            let gained = msg["params"]["gained"].as_bool()?;
            if forward_input(input_tx, InputEvent::Focus(gained)) {
                None
            } else {
                Some(ServeResult::EditorExited)
            }
        }
        "resize" => {
            let resize = parse_resize_params(&msg["params"]);
            if input_tx.try_send(resize).is_err() {
                eprintln!("rift: dropped resize message");
            }
            None
        }
        _ => None,
    }
}

fn serve_client(
    mut reader: BufReader<TcpStream>,
    expected_token: &str,
    input_tx: &Sender<InputEvent>,
    output_rx: &Receiver<Vec<u8>>,
    detach_rx: &Receiver<()>,
    shutdown: Option<&AtomicBool>,
) -> ServeResult {
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .ok();
    let size = match do_handshake(&mut reader, expected_token) {
        Ok(s) => {
            eprintln!("rift: handshake ok, viewport {}x{}", s.cols, s.rows);
            s
        }
        Err(e) => {
            eprintln!("rift handshake error: {e}");
            return ServeResult::Error;
        }
    };
    reader.get_ref().set_read_timeout(None).ok();

    let mut write_stream = match reader.get_ref().try_clone() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("rift: stream clone failed: {e}");
            return ServeResult::Error;
        }
    };

    while output_rx.try_recv().is_ok() {}
    while detach_rx.try_recv().is_ok() {}
    // A reconnect needs a fresh frame even when the previous client filled the queue.
    let _ = input_tx.send(InputEvent::Resize(size.cols, size.rows));

    super::with_frame_reader(reader, &mut write_stream, |stream, messages| {
        // The Unix signal handler can only set a flag, not send on a channel.
        let check_signal = match shutdown {
            Some(_) => crossbeam_channel::tick(Duration::from_millis(200)),
            None => crossbeam_channel::never(),
        };
        let mut last_seq = 0;
        let closed = crossbeam_channel::never();
        let mut detach = detach_rx;
        loop {
            crossbeam_channel::select! {
                recv(check_signal) -> _ => {
                    if shutdown.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                        break ServeResult::Shutdown;
                    }
                }
                recv(messages) -> frame => {
                    let Ok(Ok(bytes)) = frame else {
                        break ServeResult::Error;
                    };
                    if let Some(result) = handle_client_msg(&bytes, input_tx, stream, &mut last_seq) {
                        break result;
                    }
                }
                recv(detach) -> request => {
                    if request.is_ok() {
                        send_session_ending(stream, "detached");
                        break ServeResult::Detach;
                    }
                    // Drain any final renders before reporting editor exit.
                    detach = &closed;
                }
                recv(output_rx) -> render => {
                    let Ok(bytes) = render else {
                        send_session_ending(stream, "editor-quit");
                        break ServeResult::EditorExited;
                    };
                    let msg = serde_json::json!({
                        "jsonrpc": "2.0",
                        "method": "render.update",
                        "params": RenderUpdateParams { screen: b64_encode(&bytes), last_seq },
                    });
                    if write_framed(stream, &msg).is_err() {
                        break ServeResult::Error;
                    }
                }
            }
        }
    })
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod daemon_tests;
