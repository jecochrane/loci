//! Invocation-scoped lifecycle activity on stderr.

use std::{
    io::{self, IsTerminal, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub struct Progress(Option<Arc<Reporter>>);

struct Reporter {
    state: Arc<(Mutex<State>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

struct State {
    writer: Box<dyn Write + Send>,
    styled: bool,
    phases: Vec<Activity>,
    next_id: u64,
    last_output: Instant,
    stopped: bool,
    failed: bool,
}

struct Activity {
    id: u64,
    label: String,
    count: Option<Arc<AtomicU64>>,
}

pub struct Phase {
    progress: Progress,
    id: u64,
    count: Option<Arc<AtomicU64>>,
}

impl Progress {
    pub fn stderr(enabled: bool) -> Self {
        if enabled {
            Self::with_styling(
                Box::new(anstream::AutoStream::new(
                    io::stderr(),
                    crate::output::color_choice(io::stderr().is_terminal()),
                )),
                true,
            )
        } else {
            Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn with_writer(writer: Box<dyn Write + Send>) -> Self {
        Self::with_styling(writer, false)
    }

    fn with_styling(writer: Box<dyn Write + Send>, styled: bool) -> Self {
        let state = Arc::new((
            Mutex::new(State {
                writer,
                styled,
                phases: Vec::new(),
                next_id: 0,
                last_output: Instant::now(),
                stopped: false,
                failed: false,
            }),
            Condvar::new(),
        ));
        let worker_state = state.clone();
        let worker = thread::Builder::new()
            .name("workspace-progress".into())
            .spawn(move || {
                let (lock, wake) = &*worker_state;
                let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
                while !state.stopped && !state.failed {
                    state.emit_due(Instant::now());
                    let wait = if state.phases.is_empty() {
                        INTERVAL
                    } else {
                        INTERVAL.saturating_sub(state.last_output.elapsed())
                    };
                    state = wake
                        .wait_timeout(state, wait)
                        .unwrap_or_else(|error| error.into_inner())
                        .0;
                }
            });
        match worker {
            Ok(worker) => Self(Some(Arc::new(Reporter {
                state,
                worker: Some(worker),
            }))),
            Err(error) => {
                let _ = writeln!(io::stderr(), "warning: progress unavailable: {error}");
                Self::default()
            }
        }
    }

    pub fn phase(&self, label: impl Into<String>) -> Phase {
        self.start(label.into(), false)
    }

    pub fn entries(&self, label: impl Into<String>) -> Phase {
        self.start(label.into(), true)
    }

    fn start(&self, label: String, counted: bool) -> Phase {
        let mut phase = Phase {
            progress: self.clone(),
            id: 0,
            count: None,
        };
        if let Some(reporter) = &self.0 {
            let (lock, wake) = &*reporter.state;
            let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
            state.next_id += 1;
            phase.id = state.next_id;
            phase.count = counted.then(|| Arc::new(AtomicU64::new(0)));
            state.phases.push(Activity {
                id: phase.id,
                // Keep redirected progress one line even for unusual paths.
                label: label
                    .chars()
                    .map(|c| if c.is_control() { '?' } else { c })
                    .collect(),
                count: phase.count.clone(),
            });
            state.emit_active(false);
            state.last_output = Instant::now();
            wake.notify_one();
        }
        phase
    }
}

impl State {
    fn emit_active(&mut self, periodic: bool) {
        if self.failed {
            return;
        }
        let Some(activity) = self.phases.last() else {
            return;
        };
        let message = if let Some(count) = &activity.count {
            let count = count.load(Ordering::Relaxed);
            if count == 0 && !periodic {
                format!("{}...", activity.label)
            } else {
                format!("{}: {} entries processed", activity.label, count)
            }
        } else if periodic {
            format!("Still {}...", activity.label)
        } else {
            format!("{}...", activity.label)
        };
        let message = if self.styled {
            let style = if periodic
                || activity
                    .count
                    .as_ref()
                    .is_some_and(|count| count.load(Ordering::Relaxed) > 0)
            {
                crate::output::Style::Activity
            } else {
                crate::output::Style::Phase
            };
            crate::output::styled(&message, style)
        } else {
            message
        };
        if let Err(error) = writeln!(self.writer, "{message}").and_then(|_| self.writer.flush()) {
            self.failed = true;
            let _ = writeln!(io::stderr(), "warning: progress output disabled: {error}");
        }
    }

    fn emit_due(&mut self, now: Instant) {
        if !self.phases.is_empty() && now.duration_since(self.last_output) >= INTERVAL {
            self.emit_active(true);
            self.last_output = now;
        }
    }
}

impl Phase {
    pub fn advance(&self) {
        if let Some(count) = &self.count {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Phase {
    fn drop(&mut self) {
        if let Some(reporter) = &self.progress.0 {
            let (lock, wake) = &*reporter.state;
            let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(index) = state.phases.iter().position(|phase| phase.id == self.id) {
                if index == state.phases.len() - 1
                    && self
                        .count
                        .as_ref()
                        .is_some_and(|count| count.load(Ordering::Relaxed) > 0)
                {
                    state.emit_active(false);
                }
                state.phases.remove(index);
                state.last_output = Instant::now();
            }
            wake.notify_one();
        }
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        let (lock, wake) = &*self.state;
        lock.lock()
            .unwrap_or_else(|error| error.into_inner())
            .stopped = true;
        wake.notify_one();
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                let _ = writeln!(
                    io::stderr(),
                    "warning: progress worker stopped unexpectedly"
                );
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[derive(Clone, Default)]
    pub(crate) struct Output(Arc<Mutex<Vec<u8>>>);

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Output {
        pub(crate) fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    #[test]
    fn terminal_progress_distinguishes_phases_from_counts_and_activity() {
        let output = Output::default();
        let progress = Progress::with_styling(Box::new(output.clone()), true);
        let phase = progress.entries("Scanning workspace");
        phase.advance();
        drop(phase);
        let _phase = progress.phase("Fetching app");
        let mut state = progress.0.as_ref().unwrap().state.0.lock().unwrap();
        let due = state.last_output + INTERVAL;
        state.emit_due(due);
        let text = output.text();
        assert!(text.contains("\x1b[36mScanning workspace...\x1b[0m"));
        assert!(text.contains("\x1b[2mScanning workspace: 1 entries processed\x1b[0m"));
        assert!(text.contains("\x1b[2mStill Fetching app...\x1b[0m"));
    }

    #[test]
    fn phases_emit_immediately_and_heartbeat_is_throttled_with_real_counts() {
        let output = Output::default();
        let progress = Progress::with_writer(Box::new(output.clone()));
        let phase = progress.entries("Scanning workspace");
        phase.advance();
        phase.advance();
        let reporter = progress.0.as_ref().unwrap();
        let mut state = reporter.state.0.lock().unwrap();
        let start = state.last_output;
        state.emit_due(start + Duration::from_secs(4));
        assert_eq!(output.text().lines().count(), 1);
        state.emit_due(start + INTERVAL);
        assert!(output
            .text()
            .contains("Scanning workspace: 2 entries processed"));
        state.emit_due(start + INTERVAL);
        assert_eq!(output.text().lines().count(), 2);
        drop(state);
        drop(phase);
        let fetching = progress.phase("Fetching app from origin");
        let mut state = reporter.state.0.lock().unwrap();
        let due = state.last_output + INTERVAL;
        state.emit_due(due);
        assert!(output.text().contains("Still Fetching app from origin..."));
        drop(state);
        drop(fetching);
        drop(progress);
    }

    #[test]
    fn error_and_unwind_leave_no_active_phase_or_background_reporter() {
        let output = Output::default();
        let progress = Progress::with_writer(Box::new(output.clone()));
        let result: io::Result<()> = {
            let _phase = progress.phase("Removing worktree");
            Err(io::Error::other("fixture failure"))
        };
        assert!(result.is_err());
        assert!(progress
            .0
            .as_ref()
            .unwrap()
            .state
            .0
            .lock()
            .unwrap()
            .phases
            .is_empty());
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _phase = progress.phase("Restoring files");
            panic!("fixture panic");
        }));
        assert!(progress
            .0
            .as_ref()
            .unwrap()
            .state
            .0
            .lock()
            .unwrap()
            .phases
            .is_empty());
        assert!(!output.text().contains("success"));
        drop(progress);
        let before = output.text();
        assert_eq!(before.lines().count(), 2);
    }

    #[test]
    fn nested_phases_restore_parent_and_stop_before_idle_output() {
        let output = Output::default();
        let progress = Progress::with_writer(Box::new(output.clone()));
        let parent = progress.phase("Removing workspace");
        let child = progress.entries("Deleting files");
        child.advance();
        drop(child);
        let mut state = progress.0.as_ref().unwrap().state.0.lock().unwrap();
        let due = state.last_output + INTERVAL;
        state.emit_due(due);
        assert!(output.text().contains("Still Removing workspace..."));
        drop(state);
        drop(parent);
        let before = output.text();
        let mut state = progress.0.as_ref().unwrap().state.0.lock().unwrap();
        let due = state.last_output + INTERVAL;
        state.emit_due(due);
        assert_eq!(output.text(), before);
    }

    #[test]
    fn labels_remain_plain_single_lines_when_redirected() {
        let output = Output::default();
        let progress = Progress::with_writer(Box::new(output.clone()));
        drop(progress.phase("Fetching odd\npath\r\u{1b}[31m\u{7}"));
        assert_eq!(output.text(), "Fetching odd?path??[31m?...\n");
    }

    #[test]
    fn deletion_counts_successful_files_and_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("files");
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("one"), "first").unwrap();
        std::fs::write(root.join("nested").join("two"), "second").unwrap();
        let output = Output::default();
        let progress = Progress::with_writer(Box::new(output.clone()));
        crate::helpers::remove_path_with_progress(&root, &progress).unwrap();
        assert!(!root.exists());
        assert!(
            output.text().contains(": 4 entries processed"),
            "{}",
            output.text()
        );
    }

    #[test]
    fn disabled_reporter_is_a_noop_and_output_failure_disables_further_writes() {
        let phase = Progress::default().entries("Scanning");
        phase.advance();
        assert!(phase.count.is_none());
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "fixture pipe closed",
                ))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let progress = Progress::with_writer(Box::new(Broken));
        drop(progress.phase("Scanning"));
        assert!(progress.0.as_ref().unwrap().state.0.lock().unwrap().failed);
        drop(progress.phase("Deleting"));
    }
}
