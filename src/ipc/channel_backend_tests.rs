use super::*;
use crate::key::Key;
use crossbeam_channel::{bounded, unbounded, TryRecvError};

fn make_backend(
    rows: u16,
    cols: u16,
) -> (
    ChannelBackend,
    Sender<InputEvent>,
    Receiver<Vec<u8>>,
    Receiver<()>,
) {
    let (input_tx, input_rx) = bounded(8);
    let (output_tx, output_rx) = unbounded();
    let (detach_tx, detach_rx) = bounded(1);
    let backend = ChannelBackend::new(input_rx, output_tx, detach_tx, Size { rows, cols });
    (backend, input_tx, output_rx, detach_rx)
}

#[test]
fn get_size_returns_initial_size() {
    let (backend, _, _, _) = make_backend(24, 80);
    let size = backend.get_size().unwrap();
    assert_eq!(size.rows, 24);
    assert_eq!(size.cols, 80);
}

#[test]
fn poll_returns_true_on_key() {
    let (mut backend, input_tx, _, _) = make_backend(24, 80);
    input_tx.send(InputEvent::Key(Key::char('x'))).unwrap();
    assert!(backend.poll(Duration::from_millis(100)).unwrap());
}

#[test]
fn poll_returns_false_on_timeout() {
    let (mut backend, _input_tx, _, _) = make_backend(24, 80);
    assert!(!backend.poll(Duration::from_millis(1)).unwrap());
}

#[test]
fn poll_updates_size_on_resize() {
    let (mut backend, input_tx, _, _) = make_backend(24, 80);
    input_tx.send(InputEvent::Resize(100, 50)).unwrap();
    backend.poll(Duration::from_millis(100)).unwrap();
    let size = backend.get_size().unwrap();
    assert_eq!(size.cols, 100);
    assert_eq!(size.rows, 50);
}

#[test]
fn read_event_returns_pending_and_clears() {
    let (mut backend, input_tx, _, _) = make_backend(24, 80);
    input_tx.send(InputEvent::Key(Key::char('a'))).unwrap();
    backend.poll(Duration::from_millis(100)).unwrap();
    assert_eq!(
        backend.read_event().unwrap(),
        Some(InputEvent::Key(Key::char('a')))
    );
    assert_eq!(backend.read_event().unwrap(), None);
}

#[test]
fn repeated_poll_keeps_unread_event() {
    let (mut backend, input_tx, _, _) = make_backend(24, 80);
    input_tx.send(InputEvent::Key(Key::char('a'))).unwrap();
    input_tx.send(InputEvent::Key(Key::char('b'))).unwrap();

    assert!(backend.poll(Duration::from_millis(100)).unwrap());
    assert!(backend.poll(Duration::ZERO).unwrap());

    assert_eq!(
        backend.read_event().unwrap(),
        Some(InputEvent::Key(Key::char('a')))
    );
    assert!(backend.poll(Duration::from_millis(100)).unwrap());
    assert_eq!(
        backend.read_event().unwrap(),
        Some(InputEvent::Key(Key::char('b')))
    );
}

#[test]
fn editor_receives_all_keys_typed_over_channel() {
    let (backend, input_tx, _output_rx, _detach_rx) = make_backend(24, 80);
    let mut editor = crate::editor::Editor::with_file(backend, None).unwrap();
    let keys = ['i', 'a', 'b', 'c'];
    for c in keys {
        input_tx.send(InputEvent::Key(Key::char(c))).unwrap();
    }

    for _ in keys {
        if !editor.term.poll(Duration::ZERO).unwrap() {
            break;
        }
        editor.tick().unwrap();
    }

    assert_eq!(editor.active_document().buffer().to_string(), "abc");
}

#[test]
fn background_job_wakes_an_idle_editor_without_keyboard_input() {
    use crate::job_manager::{CancellationSignal, Job, JobMessage};

    #[derive(Debug)]
    struct WaitForRelease(Receiver<()>);

    impl Job for WaitForRelease {
        fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, _: CancellationSignal) {
            self.0.recv().unwrap();
            sender
                .send(JobMessage::Error(id, "background failure".into()))
                .unwrap();
        }
    }

    let (backend, input, output, _detach) = make_backend(24, 80);
    let mut editor = crate::editor::Editor::with_file(backend, None).unwrap();
    let (release, gate) = bounded(1);
    editor.job_manager.spawn(WaitForRelease(gate));

    let (done, received) = bounded(1);
    let sender = std::thread::spawn(move || {
        release.send(()).unwrap();
        // A lost wakeup must fail the test rather than hang the test process.
        if received.recv_timeout(Duration::from_secs(3)).is_err() {
            drop(input);
        }
    });
    while !output
        .try_iter()
        .any(|bytes| String::from_utf8_lossy(&bytes).contains("background failure"))
    {
        editor.tick().unwrap();
    }
    done.send(()).unwrap();
    sender.join().unwrap();
}

#[test]
fn write_and_flush_sends_frame() {
    let (mut backend, _, output_rx, _) = make_backend(24, 80);
    backend.write(b"hello").unwrap();
    backend.write(b" world").unwrap();
    backend.flush().unwrap();
    let frame = output_rx.recv_timeout(Duration::from_millis(100)).unwrap();
    assert_eq!(frame, b"hello world");
}

#[test]
fn flush_noop_when_empty() {
    let (mut backend, _, output_rx, _) = make_backend(24, 80);
    backend.flush().unwrap();
    assert!(output_rx.try_recv().is_err());
}

#[test]
fn flush_returns_err_when_output_disconnected() {
    let (mut backend, _, output_rx, _) = make_backend(24, 80);
    drop(output_rx);
    backend.write(b"data").unwrap();
    assert!(backend.flush().is_err());
}

#[test]
fn poll_returns_err_when_input_disconnected() {
    let (mut backend, input_tx, _, _) = make_backend(24, 80);
    let mut wait = Select::new();
    assert!(backend.register_input(&mut wait));
    drop(input_tx);
    assert!(wait.try_ready().is_ok());
    drop(wait);
    assert!(backend.poll(Duration::ZERO).is_err());
}

#[test]
fn readiness_preserves_resize_before_disconnect() {
    let (mut backend, input_tx, _, _) = make_backend(24, 80);
    let mut wait = Select::new();
    assert!(backend.register_input(&mut wait));
    assert!(wait.try_ready().is_err());
    input_tx.send(InputEvent::Resize(120, 40)).unwrap();
    assert!(wait.try_ready().is_ok());
    drop(wait);
    assert!(backend.poll(Duration::ZERO).unwrap());
    drop(input_tx);
    assert_eq!(
        backend.read_event().unwrap(),
        Some(InputEvent::Resize(120, 40))
    );
    assert_eq!(backend.get_size().unwrap().cols, 120);
    assert!(backend.poll(Duration::ZERO).is_err());
}

#[test]
fn request_detach_sends_on_channel() {
    let (mut backend, _, _, detach_rx) = make_backend(24, 80);
    backend.request_detach();
    assert!(detach_rx.try_recv().is_ok());
}

#[test]
fn quit_detaches_only_the_current_remote_client() {
    let (backend, input, _output, detach) = make_backend(24, 80);
    let mut editor = crate::editor::Editor::with_file(backend, None).unwrap();
    editor.set_remote(true);

    for _ in 0..2 {
        input.send(InputEvent::Key(Key::char('q'))).unwrap();
        editor.tick().unwrap();
        detach.try_recv().expect("q detaches the current client");

        input.send(InputEvent::Resize(80, 24)).unwrap();
        editor.tick().unwrap();
        assert!(matches!(detach.try_recv(), Err(TryRecvError::Empty)));
    }
}
