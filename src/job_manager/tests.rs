use super::*;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

#[derive(Debug)]
struct TestJob {
    duration_ms: u64,
    succeed: bool,
}

#[derive(Debug)]
struct NamedJob {
    name: &'static str,
    silent: bool,
}

impl Job for NamedJob {
    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, _signal: CancellationSignal) {
        let _ = sender.send(JobMessage::Finished(id, self.silent));
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn is_silent(&self) -> bool {
        self.silent
    }
}

impl Job for TestJob {
    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, signal: CancellationSignal) {
        // Simulate work
        for i in 0..5 {
            if signal.is_cancelled() {
                let _ = sender.send(JobMessage::Cancelled(id));
                return;
            }
            if sender
                .send(JobMessage::Progress(id, i * 20, format!("Step {}", i + 1)))
                .is_err()
            {
                return; // Channel closed
            }
            thread::sleep(Duration::from_millis(self.duration_ms / 5));
        }

        if self.succeed {
            let _ = sender.send(JobMessage::Finished(id, false));
        } else {
            let _ = sender.send(JobMessage::Error(id, "Failed artificially".into()));
        }
    }
}

#[test]
fn test_job_lifecycle() {
    let mut manager = JobManager::new();
    let job = TestJob {
        duration_ms: 100,
        succeed: true,
    };

    let id = manager.spawn(job);
    let receiver = manager.receiver();

    // End each batch after one message, even if more are already queued.
    let mut wait = crossbeam_channel::Select::new();
    wait.recv(receiver);
    let mut next = || loop {
        wait.ready_timeout(Duration::from_secs(5)).unwrap();
        if let Ok(msg) = receiver.try_recv() {
            break msg;
        }
    };
    assert!(matches!(next(), JobMessage::Started(mid, _) if mid == id));
    for step in 0..5 {
        assert!(matches!(
            next(),
            JobMessage::Progress(mid, percent, _) if mid == id && percent == step * 20
        ));
    }
    assert!(matches!(next(), JobMessage::Finished(mid, _) if mid == id));
}

#[test]
fn test_manager_state_update() {
    let mut manager = JobManager::new();
    let job = TestJob {
        duration_ms: 10,
        succeed: true,
    };
    let id = manager.spawn(job);

    // Consume messages
    thread::sleep(Duration::from_millis(50));
    while let Ok(msg) = manager.receiver().try_recv() {
        manager.update_job_state(&msg);
    }

    let job_handle = manager.jobs.get(&id).expect("Job should exist");
    assert_eq!(job_handle.state, JobState::Finished);

    // Test cleanup
    let cleaned = manager.cleanup_finished_jobs();
    assert!(cleaned.contains(&id));
    assert!(!manager.jobs.contains_key(&id));
}

#[test]
fn test_job_cancellation() {
    let mut manager = JobManager::new();
    // Long running job
    let job = TestJob {
        duration_ms: 1000,
        succeed: true,
    };
    let id = manager.spawn(job);

    // Wait a bit then cancel
    thread::sleep(Duration::from_millis(10));
    manager.cancel_job(id);

    let receiver = manager.receiver();
    // Should get Started
    let _ = receiver.recv();

    // Drain until cancelled or finished
    let mut cancelled = false;
    while let Ok(msg) = receiver.recv_timeout(Duration::from_millis(200)) {
        match msg {
            JobMessage::Cancelled(mid) if mid == id => {
                cancelled = true;
                break;
            }
            _ => {}
        }
    }

    assert!(cancelled, "Job should have received cancelled message");
}

#[test]
fn test_job_default_name() {
    let job = TestJob {
        duration_ms: 0,
        succeed: true,
    };
    assert_eq!(job.name(), "job"); // default from trait
}

#[test]
fn test_named_job_name() {
    let job = NamedJob {
        name: "file-save",
        silent: false,
    };
    assert_eq!(job.name(), "file-save");
}

#[test]
fn test_job_name_stored_in_handle() {
    let mut manager = JobManager::new();
    let id = manager.spawn(NamedJob {
        name: "syntax-parse",
        silent: true,
    });

    // Drain the Started message so the handle is registered
    let _ = manager.receiver().recv_timeout(Duration::from_millis(200));

    assert_eq!(manager.jobs.get(&id).unwrap().name, "syntax-parse");
}

#[test]
fn test_job_name_accessor() {
    let mut manager = JobManager::new();
    let id = manager.spawn(NamedJob {
        name: "fs-copy",
        silent: false,
    });

    // Drain messages
    let _ = manager.receiver().recv_timeout(Duration::from_millis(200));
    let _ = manager.receiver().recv_timeout(Duration::from_millis(200));

    assert_eq!(manager.job_name(id), "fs-copy");
}

#[test]
fn test_job_name_unknown_id_returns_default() {
    let manager = JobManager::new();
    assert_eq!(manager.job_name(9999), "job");
}

#[test]
fn test_silent_job_name_preserved() {
    let mut manager = JobManager::new();
    let id = manager.spawn(NamedJob {
        name: "cache-warming",
        silent: true,
    });

    let _ = manager.receiver().recv_timeout(Duration::from_millis(200));

    let handle = manager.jobs.get(&id).unwrap();
    assert!(handle.silent);
    assert_eq!(handle.name, "cache-warming");
}

#[test]
fn test_multiple_jobs_have_independent_names() {
    let mut manager = JobManager::new();
    let id1 = manager.spawn(NamedJob {
        name: "file-load",
        silent: true,
    });
    let id2 = manager.spawn(NamedJob {
        name: "undotree-render",
        silent: true,
    });

    // Drain
    for _ in 0..4 {
        let _ = manager.receiver().recv_timeout(Duration::from_millis(100));
    }

    assert_eq!(manager.job_name(id1), "file-load");
    assert_eq!(manager.job_name(id2), "undotree-render");
}

#[test]
fn test_completion_job_name() {
    use crate::job_manager::jobs::completion::CompletionJob;
    let job = CompletionJob {
        input: String::new(),
        current_settings: None,
        current_doc_options: None,
        plugin_commands: vec![],
        line_count: 0,
        buf_words: vec![],
    };
    assert_eq!(job.name(), "completion");
    assert!(job.is_silent());
}

#[test]
fn test_directory_list_job_name() {
    use crate::job_manager::jobs::explorer::DirectoryListJob;
    let job = DirectoryListJob::new(
        crate::document::DocumentId::new(1),
        std::path::PathBuf::from("/tmp"),
        false,
    );
    assert_eq!(job.name(), "directory-list");
    assert!(job.is_silent());
}

#[test]
fn test_fs_copy_job_name() {
    use crate::job_manager::jobs::fs::FsCopyJob;
    let job = FsCopyJob::new(
        std::path::PathBuf::from("/a"),
        std::path::PathBuf::from("/b"),
    );
    assert_eq!(job.name(), "fs-copy");
    assert!(!job.is_silent());
}

#[test]
fn test_fs_move_job_name() {
    use crate::job_manager::jobs::fs::FsMoveJob;
    let job = FsMoveJob::new(
        std::path::PathBuf::from("/a"),
        std::path::PathBuf::from("/b"),
    );
    assert_eq!(job.name(), "fs-move");
}

#[test]
fn test_fs_delete_job_name() {
    use crate::job_manager::jobs::fs::FsDeleteJob;
    let job = FsDeleteJob::new(std::path::PathBuf::from("/a"));
    assert_eq!(job.name(), "fs-delete");
}

#[test]
fn test_fs_create_job_name() {
    use crate::job_manager::jobs::fs::FsCreateJob;
    let job = FsCreateJob::new(std::path::PathBuf::from("/a/b.txt"), false);
    assert_eq!(job.name(), "fs-create");
}

#[test]
fn test_fs_batch_delete_job_name() {
    use crate::job_manager::jobs::fs::FsBatchDeleteJob;
    let job = FsBatchDeleteJob::new(vec![]);
    assert_eq!(job.name(), "fs-batch-delete");
}

#[derive(Debug)]
struct ConcurrencyProbeJob {
    current: Arc<AtomicUsize>,
    max_seen: Arc<AtomicUsize>,
}

impl Job for ConcurrencyProbeJob {
    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, _signal: CancellationSignal) {
        let now = self.current.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_seen.fetch_max(now, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(30));
        self.current.fetch_sub(1, Ordering::SeqCst);
        let _ = sender.send(JobMessage::Finished(id, true));
    }
}

#[test]
fn test_spawn_caps_concurrently_running_jobs() {
    const CAP: usize = MAX_CONCURRENT_JOBS;
    const JOB_COUNT: usize = 50;

    let mut manager = JobManager::new();
    let current = Arc::new(AtomicUsize::new(0));
    let max_seen = Arc::new(AtomicUsize::new(0));

    for _ in 0..JOB_COUNT {
        manager.spawn(ConcurrencyProbeJob {
            current: current.clone(),
            max_seen: max_seen.clone(),
        });
    }

    // Drain messages until every job has finished.
    let mut finished = 0;
    while finished < JOB_COUNT {
        match manager.receiver().recv_timeout(Duration::from_secs(5)) {
            Ok(JobMessage::Finished(_, _)) => finished += 1,
            Ok(_) => {}
            Err(_) => break,
        }
    }

    assert_eq!(finished, JOB_COUNT, "all jobs should finish");
    assert!(
        max_seen.load(Ordering::SeqCst) <= CAP,
        "observed {} concurrently running jobs, expected at most {}",
        max_seen.load(Ordering::SeqCst),
        CAP
    );
}

#[derive(Debug)]
struct PanickingJob;

impl Job for PanickingJob {
    fn run(self: Box<Self>, _id: usize, _sender: Sender<JobMessage>, _signal: CancellationSignal) {
        panic!("intentional test panic");
    }
}

#[test]
fn test_panicking_job_reaches_terminal_state() {
    let mut manager = JobManager::new();
    let id = manager.spawn(PanickingJob);

    // Drain Started and the resulting Error message.
    for _ in 0..2 {
        if let Ok(msg) = manager.receiver().recv_timeout(Duration::from_millis(500)) {
            manager.update_job_state(&msg);
        }
    }

    let job_handle = manager.jobs.get(&id).expect("Job should exist");
    assert_eq!(
        job_handle.state,
        JobState::Failed,
        "panicked job should be marked Failed, not stuck Running"
    );

    // Give the thread a moment to fully terminate before cleanup.
    thread::sleep(Duration::from_millis(50));
    let cleaned = manager.cleanup_finished_jobs();
    assert!(cleaned.contains(&id), "panicked job should be reapable");
    assert!(!manager.jobs.contains_key(&id));
}

#[test]
fn test_async_token_advances_epoch_and_invalidates_older() {
    let mut manager = JobManager::new();
    let handle = DocumentHandle::new(crate::document::DocumentId::new(1), 1);
    let kind = BufferKindId::FILE;
    let domain = AsyncOpDomain::FileLoad;

    let token1 = manager.next_token(handle, kind, domain);
    assert_eq!(token1.epoch, 1);
    assert!(manager.is_token_current(&token1));

    let token2 = manager.next_token(handle, kind, domain);
    assert_eq!(token2.epoch, 2);
    assert!(manager.is_token_current(&token2));
    // Older token is now invalidated
    assert!(!manager.is_token_current(&token1));
}

#[test]
fn test_domain_isolation_for_epochs() {
    let mut manager = JobManager::new();
    let handle = DocumentHandle::new(crate::document::DocumentId::new(1), 1);
    let kind = BufferKindId::FILE;

    let token_load = manager.next_token(handle, kind, AsyncOpDomain::FileLoad);
    let token_save = manager.next_token(handle, kind, AsyncOpDomain::FileSave);
    let token_syntax = manager.next_token(handle, kind, AsyncOpDomain::SyntaxParse);

    assert!(manager.is_token_current(&token_load));
    assert!(manager.is_token_current(&token_save));
    assert!(manager.is_token_current(&token_syntax));

    // Newer load request only invalidates older load, not save or syntax
    let token_load2 = manager.next_token(handle, kind, AsyncOpDomain::FileLoad);
    assert!(!manager.is_token_current(&token_load));
    assert!(manager.is_token_current(&token_load2));
    assert!(manager.is_token_current(&token_save));
    assert!(manager.is_token_current(&token_syntax));
}

#[test]
fn test_cancel_jobs_for_handle_purges_tokens_and_epochs() {
    let mut manager = JobManager::new();
    let handle1 = DocumentHandle::new(crate::document::DocumentId::new(1), 1);
    let handle2 = DocumentHandle::new(crate::document::DocumentId::new(2), 1);
    let kind = BufferKindId::FILE;

    let token1 = manager.next_token(handle1, kind, AsyncOpDomain::FileLoad);
    let token2 = manager.next_token(handle2, kind, AsyncOpDomain::FileLoad);

    let job1 = NamedJob {
        name: "j1",
        silent: true,
    };
    let job2 = NamedJob {
        name: "j2",
        silent: true,
    };

    let id1 = manager.spawn_with_token(job1, token1);
    let id2 = manager.spawn_with_token(job2, token2);

    assert_eq!(manager.job_token(id1), Some(token1));
    assert_eq!(manager.job_token(id2), Some(token2));
    assert!(manager.is_token_current(&token1));
    assert!(manager.is_token_current(&token2));

    // Cancel jobs for handle1
    let cancelled = manager.cancel_jobs_for_handle(handle1);
    assert!(cancelled.contains(&id1));
    assert!(!cancelled.contains(&id2));

    assert_eq!(manager.job_token(id1), None);
    assert!(!manager.is_token_current(&token1));
    assert_eq!(manager.job_token(id2), Some(token2));
    assert!(manager.is_token_current(&token2));
}

#[test]
fn test_spawn_document_job_auto_generates_token() {
    let mut manager = JobManager::new();
    let handle = DocumentHandle::new(crate::document::DocumentId::new(10), 1);
    manager.register_document_handle(handle, BufferKindId::DIRECTORY);

    let job = crate::job_manager::jobs::explorer::DirectoryListJob::new(
        crate::document::DocumentId::new(10),
        std::path::PathBuf::from("/tmp"),
        false,
    );

    let id = manager.spawn(job);
    let token = manager
        .job_token(id)
        .expect("token should be automatically generated");
    assert_eq!(token.handle, handle);
    assert_eq!(token.expected_kind, BufferKindId::DIRECTORY);
    assert_eq!(token.domain, AsyncOpDomain::DirectoryListing);
    assert!(manager.is_token_current(&token));

    // Spawning a newer request for the same document and domain advances the epoch
    let job2 = crate::job_manager::jobs::explorer::DirectoryListJob::new(
        crate::document::DocumentId::new(10),
        std::path::PathBuf::from("/tmp"),
        false,
    );
    let id2 = manager.spawn(job2);
    let token2 = manager
        .job_token(id2)
        .expect("token should be automatically generated");
    assert_eq!(token2.epoch, token.epoch + 1);
    assert!(manager.is_token_current(&token2));
    assert!(!manager.is_token_current(&token));
}

#[derive(Debug)]
struct PermitHoldingJob {
    started: Arc<AtomicUsize>,
    release: Arc<AtomicBool>,
}

impl Job for PermitHoldingJob {
    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, _signal: CancellationSignal) {
        self.started.fetch_add(1, Ordering::SeqCst);
        while !self.release.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(2));
        }
        let _ = sender.send(JobMessage::Finished(id, true));
    }
}

#[derive(Debug)]
struct LongLivedProbeJob;

impl Job for LongLivedProbeJob {
    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, _signal: CancellationSignal) {
        let _ = sender.send(JobMessage::Progress(id, 0, "ran".to_string()));
    }

    fn is_long_lived(&self) -> bool {
        true
    }
}

#[test]
fn test_long_lived_job_runs_while_every_permit_is_held() {
    let mut manager = JobManager::new();
    let started = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    for _ in 0..MAX_CONCURRENT_JOBS {
        manager.spawn(PermitHoldingJob {
            started: started.clone(),
            release: release.clone(),
        });
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while started.load(Ordering::SeqCst) < MAX_CONCURRENT_JOBS {
        assert!(std::time::Instant::now() < deadline, "permits never filled");
        thread::sleep(Duration::from_millis(2));
    }

    let probe = manager.spawn(LongLivedProbeJob);
    let ran = loop {
        match manager.receiver().recv_timeout(Duration::from_secs(5)) {
            Ok(JobMessage::Progress(id, ..)) if id == probe => break true,
            Ok(_) => {}
            Err(_) => break false,
        }
    };
    release.store(true, Ordering::SeqCst);

    assert!(
        ran,
        "a long-lived job must not wait for a concurrency permit"
    );
}

#[cfg(feature = "terminal_emulation")]
#[test]
fn terminal_listeners_do_not_starve_short_jobs_or_swallow_child_exit() {
    use crate::term::TerminalEvent;
    use jobs::terminal_job::TerminalInputJob;

    let mut manager = JobManager::new();
    let terminals: Vec<_> = (1..=MAX_CONCURRENT_JOBS)
        .map(|id| {
            let doc = DocumentId::new(id as u64);
            let handle = DocumentHandle::new(doc, 1);
            let kind = crate::document::runtime::BufferKindId::TERMINAL;
            let token = AsyncToken::with_domain(handle, kind, 1, AsyncOpDomain::Terminal);
            let (tx, rx) = std::sync::mpsc::channel();
            let job = manager.spawn(TerminalInputJob::new(token, rx));
            (job, tx)
        })
        .collect();
    let short = manager.spawn(NamedJob {
        name: "short job",
        silent: true,
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let msg = manager
            .receiver()
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .expect("short work must finish with every terminal still open");
        if matches!(msg, JobMessage::Finished(id, _) if id == short) {
            break;
        }
    }

    let (terminal, tx) = &terminals[0];
    tx.send(TerminalEvent::Wakeup).unwrap();
    tx.send(TerminalEvent::Wakeup).unwrap();
    tx.send(TerminalEvent::ChildExit(Some(0))).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut saw_output = false;
    loop {
        let msg = manager
            .receiver()
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .expect("child exit must be delivered even if the channel stays open");
        if let JobMessage::CustomToken(id, _, payload) = msg {
            assert_eq!(id, *terminal);
            if payload.is_terminal_output() {
                saw_output = true;
            } else {
                assert!(saw_output);
                break;
            }
        }
    }
}
