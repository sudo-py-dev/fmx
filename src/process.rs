//! Running external programs with cancellation, line streaming, and
//! guaranteed cleanup of the child process.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::i18n::{tr, trf};

#[path = "process_memory.rs"]
mod memory_limit;

/// How often a running job checks for cancellation.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Lines of stderr kept for the error message.
const ERROR_TAIL_LINES: usize = 6;
/// Bound both individual lines and queued output from untrusted tools.
const MAX_LINE_BYTES: usize = 16 * 1024;
const OUTPUT_QUEUE_LINES: usize = 64;
/// How long a program asked to quit gracefully may take to finish its file.
/// Long enough for a slow disk; what was written so far is kept after that.
const QUIT_GRACE: Duration = Duration::from_secs(60);

/// A `Command` that never inherits our stdin and opens no console window.
pub fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Starts a program that runs on its own (a file opener, a notification),
/// with its output discarded so it never floods our terminal. A background
/// thread waits for it so no zombie process is left behind.
pub fn spawn_detached<S: AsRef<std::ffi::OsStr>>(
    program: &str,
    args: impl IntoIterator<Item = S>,
) -> std::io::Result<()> {
    let mut child = command(Path::new(program))
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// What cancelling means for a running program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopMode {
    /// Kill it; the job counts as cancelled.
    Kill,
    /// Send `q` on stdin so ffmpeg finalizes its file; the job counts as done.
    Quit,
}

#[derive(Debug)]
pub enum RunError {
    Spawn(String, std::io::Error),
    Cancelled,
    Failed {
        program: String,
        code: Option<i32>,
        log: String,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(program, e) => {
                f.write_str(&trf("error.spawn", &[("program", program), ("error", e)]))
            }
            Self::Cancelled => f.write_str(tr("status.cancelled")),
            Self::Failed { program, code, log } => {
                let code = code.map_or_else(|| "?".to_owned(), |c| c.to_string());
                f.write_str(&trf(
                    "error.tool_failed",
                    &[("program", program), ("code", &code), ("log", log)],
                ))
            }
        }
    }
}

impl std::error::Error for RunError {}

/// Kills the child if we leave early (error, cancel, panic) so nothing is orphaned.
pub struct KillOnDrop(pub Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// A program that is stopped with everything it started, unless it ended.
/// yt-dlp and LibreOffice, for one, work in a second program of their own.
pub struct ProgramTree {
    child: Child,
    ended: bool,
    /// On Windows, closing it stops every program in it.
    _group: memory_limit::Group,
}

impl ProgramTree {
    /// Starts `cmd`, with a hard limit on the memory its programs use together.
    pub fn spawn(cmd: &mut Command, memory: Option<usize>) -> std::io::Result<Self> {
        memory_limit::prepare_tree(cmd);
        if let Some(bytes) = memory {
            memory_limit::prepare(cmd, bytes)?;
        }
        let mut child = cmd.spawn()?;
        // On Windows the child starts suspended, and joining the group resumes it.
        match memory_limit::attach_tree(&child, memory) {
            Ok(group) => Ok(Self {
                child,
                ended: false,
                _group: group,
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    pub fn take_stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<std::process::ChildStderr> {
        self.child.stderr.take()
    }

    /// How the program ended, once it has.
    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let status = self.child.try_wait()?;
        self.ended |= status.is_some();
        Ok(status)
    }
}

impl Drop for ProgramTree {
    fn drop(&mut self) {
        if !self.ended {
            memory_limit::kill_tree(&self.child);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Upper bound on how much output [`capture`] reads, so a broken program
/// can't flood memory.
const MAX_CAPTURE_BYTES: u64 = 1 << 20;

/// Which output of a program [`capture`] reads; the other is discarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipe {
    Stdout,
    Stderr,
}

/// Runs a short helper program and returns what it printed. Output and time
/// are limited separately, so one that hangs, never closes its pipe or prints
/// without end is stopped, together with the programs it started: one of them
/// could keep the pipe open, and the thread reading it waiting.
pub fn capture<S: AsRef<std::ffi::OsStr>>(
    program: &Path,
    args: impl IntoIterator<Item = S>,
    pipe: Pipe,
    timeout: Duration,
) -> Result<(Vec<u8>, std::process::ExitStatus), RunError> {
    let name = program
        .file_stem()
        .unwrap_or(program.as_os_str())
        .to_string_lossy()
        .into_owned();
    let spawn_error = |e| RunError::Spawn(name.clone(), e);
    let stopped = |key| RunError::Failed {
        program: name.clone(),
        code: None,
        log: tr(key).into(),
    };
    let shown = |wanted| {
        if pipe == wanted {
            Stdio::piped()
        } else {
            Stdio::null()
        }
    };
    let mut cmd = command(program);
    cmd.args(args)
        .stdout(shown(Pipe::Stdout))
        .stderr(shown(Pipe::Stderr));
    let mut helper = ProgramTree::spawn(&mut cmd, None).map_err(spawn_error)?;
    let source: Option<Box<dyn Read + Send>> = match pipe {
        Pipe::Stdout => helper.take_stdout().map(|p| Box::new(p) as _),
        Pipe::Stderr => helper.take_stderr().map(|p| Box::new(p) as _),
    };
    let source = source.ok_or_else(|| spawn_error(std::io::Error::other("missing output pipe")))?;
    let (tx, rx) = mpsc::sync_channel(1);
    let read = move || {
        let mut bytes = Vec::new();
        let result = source
            .take(MAX_CAPTURE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = tx.send(result);
    };
    thread::Builder::new().spawn(read).map_err(spawn_error)?;
    let start = Instant::now();
    let mut bytes = None;
    loop {
        if bytes.is_none() {
            match rx.try_recv() {
                Ok(result) => {
                    let output = result.map_err(spawn_error)?;
                    if output.len() as u64 > MAX_CAPTURE_BYTES {
                        return Err(stopped("error.probe_limit"));
                    }
                    bytes = Some(output);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(spawn_error(std::io::Error::other("reader disconnected")));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        // Waited for only once the pipe is closed, see `kill_tree`.
        if bytes.is_some()
            && let Some(status) = helper.try_wait().map_err(spawn_error)?
        {
            return Ok((bytes.unwrap_or_default(), status));
        }
        if start.elapsed() >= timeout {
            return Err(stopped("error.probe_timeout"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// What a helper program printed, or nothing when it failed or took longer
/// than `timeout`: for lists the app can go on without.
pub fn capture_text<S: AsRef<std::ffi::OsStr>>(
    program: &Path,
    args: impl IntoIterator<Item = S>,
    pipe: Pipe,
    timeout: Duration,
) -> String {
    match capture(program, args, pipe, timeout) {
        Ok((bytes, _)) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => {
            tracing::warn!(error = %e, "could not read a helper program's list");
            String::new()
        }
    }
}

fn spawn_line_reader<R: Read + Send + 'static>(mut source: R, tx: mpsc::SyncSender<String>) {
    thread::spawn(move || {
        let mut chunk = [0; 4096];
        let mut line = Vec::with_capacity(MAX_LINE_BYTES);
        loop {
            let count = match source.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            for &byte in &chunk[..count] {
                if matches!(byte, b'\r' | b'\n') {
                    if !line.is_empty() {
                        if tx
                            .send(String::from_utf8_lossy(&line).into_owned())
                            .is_err()
                        {
                            return;
                        }
                        line.clear();
                    }
                } else if line.len() < MAX_LINE_BYTES {
                    line.push(byte);
                }
                // Discard the rest of an oversized line until its delimiter.
            }
        }
        if !line.is_empty() {
            let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
        }
    });
}

fn program_name(program: &Path) -> String {
    program.file_stem().map_or_else(
        || program.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Which output stream carries the progress lines a caller wants to see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watch {
    Stdout,
    Stderr,
}

/// Runs `program args…`, feeding each line of the watched stream to `on_line`,
/// until it exits or `cancel` is set.
pub fn run(
    program: &Path,
    args: &[OsString],
    stop: StopMode,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<(), RunError> {
    run_watching(program, args, stop, Watch::Stdout, cancel, on_line)
}

/// Like [`run`], choosing which stream is watched. stderr lines always feed
/// the error tail as well.
pub fn run_watching(
    program: &Path,
    args: &[OsString],
    stop: StopMode,
    watch: Watch,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<(), RunError> {
    run_with_limit(program, args, stop, watch, None, cancel, on_line)
}

/// Runs a buffering conversion with an OS-enforced aggregate child memory limit.
pub fn run_limited(
    program: &Path,
    args: &[OsString],
    stop: StopMode,
    memory_limit: Option<usize>,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<(), RunError> {
    run_with_limit(
        program,
        args,
        stop,
        Watch::Stdout,
        memory_limit,
        cancel,
        on_line,
    )
}

fn run_with_limit(
    program: &Path,
    args: &[OsString],
    stop: StopMode,
    watch: Watch,
    memory_limit: Option<usize>,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<(), RunError> {
    let name = program_name(program);
    tracing::debug!(program = %name, ?args, "running");
    let mut cmd = command(program);
    if stop == StopMode::Quit {
        cmd.stdin(Stdio::piped());
    }
    let mut program = spawn(cmd.args(args), memory_limit, &name)?;
    let quit = match stop {
        StopMode::Kill => None,
        StopMode::Quit => {
            let mut stdin = program.child.stdin.take();
            Some(move || {
                if let Some(stdin) = stdin.as_mut() {
                    // The child may have exited before receiving q; supervise
                    // still checks its status and enforces the quit deadline.
                    if let Err(error) = stdin.write_all(b"q\n").and_then(|()| stdin.flush()) {
                        tracing::debug!(%error, "could not send graceful quit");
                    }
                }
            })
        }
    };
    supervise(
        name,
        program,
        None::<std::process::ChildStderr>,
        watch,
        cancel,
        quit,
        on_line,
    )
}

/// Runs `program args…` reading `producer`'s stdout as its stdin, watching
/// its stdout. Cancelling calls `end` on the producer, so its output ends and
/// the program finishes its file; the job then counts as done. Only the
/// Wayland screen recorder needs it.
#[cfg(target_os = "linux")]
pub fn run_fed(
    mut producer: Child,
    mut end: impl FnMut(&mut Child),
    program: &Path,
    args: &[OsString],
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<(), RunError> {
    let name = program_name(program);
    tracing::debug!(program = %name, ?args, "running fed");
    let feed = producer.stdout.take().map_or_else(Stdio::null, Stdio::from);
    let producer_log = producer.stderr.take();
    let mut producer = KillOnDrop(producer);
    let mut cmd = command(program);
    let program = spawn(cmd.args(args).stdin(feed), None, &name)?;
    supervise(
        name,
        program,
        producer_log,
        Watch::Stdout,
        cancel,
        Some(move || end(&mut producer.0)),
        on_line,
    )
}

fn spawn(cmd: &mut Command, memory: Option<usize>, name: &str) -> Result<ProgramTree, RunError> {
    ProgramTree::spawn(cmd.stdout(Stdio::piped()).stderr(Stdio::piped()), memory)
        .map_err(|e| RunError::Spawn(name.to_owned(), e))
}

/// Streams a started program's lines until it exits or is cancelled. With
/// `quit`, cancelling asks it to finish gracefully instead of killing it.
fn supervise(
    name: String,
    mut program: ProgramTree,
    extra_log: Option<impl Read + Send + 'static>,
    watch: Watch,
    cancel: &AtomicBool,
    mut quit: Option<impl FnMut()>,
    mut on_line: impl FnMut(&str),
) -> Result<(), RunError> {
    let (out_tx, out_rx) = mpsc::sync_channel(OUTPUT_QUEUE_LINES);
    let (log_tx, log_rx) = mpsc::sync_channel(OUTPUT_QUEUE_LINES);
    if let Some(out) = program.take_stdout() {
        spawn_line_reader(out, out_tx);
    }
    if let Some(log) = extra_log {
        spawn_line_reader(log, log_tx.clone());
    }
    if let Some(err) = program.take_stderr() {
        spawn_line_reader(err, log_tx);
    }

    let mut tail = VecDeque::with_capacity(ERROR_TAIL_LINES + 1);
    let push_log = |tail: &mut VecDeque<String>, line: String| {
        if tail.len() == ERROR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    };
    let mut quit_sent: Option<Instant> = None;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            match (quit.as_mut(), quit_sent) {
                (None, _) => return Err(RunError::Cancelled),
                (Some(quit), None) => {
                    quit();
                    quit_sent = Some(Instant::now());
                }
                (Some(_), Some(at)) if at.elapsed() > QUIT_GRACE => {
                    return Err(RunError::Cancelled);
                }
                _ => {}
            }
        }
        let (watched, other) = match watch {
            Watch::Stdout => (&out_rx, &log_rx),
            Watch::Stderr => (&log_rx, &out_rx),
        };
        match watched.recv_timeout(POLL_INTERVAL) {
            Ok(line) => {
                on_line(&line);
                if watch == Watch::Stderr {
                    push_log(&mut tail, line);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // Closing a pipe does not mean the process has exited. Keep draining
            // its other pipe and checking cancellation until it actually exits.
            Err(mpsc::RecvTimeoutError::Disconnected) => match program.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Err(error) => break Err(error),
                Ok(None) => thread::sleep(POLL_INTERVAL),
            },
        }
        for line in other.try_iter().take(OUTPUT_QUEUE_LINES) {
            if watch == Watch::Stdout {
                push_log(&mut tail, line);
            }
        }
    }
    .map_err(|e| RunError::Spawn(name.clone(), e))?;

    // A graceful quit ends recordings; ffmpeg may report a non-zero code for it.
    if status.success() || quit_sent.is_some() {
        return Ok(());
    }
    // Collect what stderr wrote after stdout closed.
    if let Ok(line) = log_rx.recv_timeout(POLL_INTERVAL) {
        push_log(&mut tail, line);
    }
    for line in log_rx.try_iter().take(OUTPUT_QUEUE_LINES) {
        push_log(&mut tail, line);
    }
    Err(RunError::Failed {
        program: name,
        code: status.code(),
        log: tail.into_iter().collect::<Vec<_>>().join("\n"),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Vec<OsString> {
        vec!["-c".into(), script.into()]
    }

    #[test]
    fn child_address_space_is_limited_before_exec_or_launch_is_refused() {
        let mut lines = Vec::new();
        let result = run_limited(
            Path::new("/bin/sh"),
            &sh("ulimit -v"),
            StopMode::Kill,
            Some(128 * 1024 * 1024),
            &AtomicBool::new(false),
            |line| lines.push(line.to_owned()),
        );
        match result {
            Ok(()) => assert!(lines[0].parse::<usize>().unwrap() <= 128 * 1024),
            // Darwin refuses to lower RLIMIT_AS below the forked process's
            // current VM size (before exec replaces the parent's mappings).
            // Refusing launch preserves the memory limit: never retry uncapped.
            #[cfg(target_os = "macos")]
            Err(RunError::Spawn(_, error)) if error.raw_os_error() == Some(libc::EINVAL) => {
                assert!(lines.is_empty());
            }
            other => panic!("unexpected limited launch result: {other:?}"),
        }
    }

    #[test]
    fn streams_stdout_lines_including_carriage_returns() {
        let mut lines = Vec::new();
        run(
            Path::new("/bin/sh"),
            &sh("printf 'a\\rb\\nc\\n'"),
            StopMode::Kill,
            &AtomicBool::new(false),
            |l| lines.push(l.to_owned()),
        )
        .expect("run");
        assert_eq!(lines, ["a", "b", "c"]);
    }

    #[test]
    fn cancellation_still_works_after_stdout_closes() {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Relaxed);
            });
            run(
                Path::new("/bin/sh"),
                &sh("exec 1>&-; exec sleep 3"),
                StopMode::Kill,
                &cancel,
                |_| {},
            )
        });
        assert!(matches!(result, Err(RunError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// yt-dlp and LibreOffice do their work in a program they start themselves.
    #[test]
    fn cancelling_stops_the_programs_a_job_started_too() {
        let dir = tempfile::tempdir().unwrap();
        let (started, survived) = (dir.path().join("started"), dir.path().join("survived"));
        let script = "(touch \"$0\"; sleep 1; touch \"$1\") & wait";
        let args = [
            "-c".into(),
            script.into(),
            (&started).into(),
            (&survived).into(),
        ];
        let cancel = AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(400));
                cancel.store(true, Ordering::Relaxed);
            });
            run(Path::new("/bin/sh"), &args, StopMode::Kill, &cancel, |_| {})
        });
        assert!(matches!(result, Err(RunError::Cancelled)), "{result:?}");
        assert!(started.exists());
        thread::sleep(Duration::from_millis(1200));
        assert!(!survived.exists(), "still running after Cancel");
    }

    #[test]
    fn failure_reports_stderr_tail_and_code() {
        let err = run(
            Path::new("/bin/sh"),
            &sh("echo boom >&2; exit 3"),
            StopMode::Kill,
            &AtomicBool::new(false),
            |_| {},
        )
        .expect_err("must fail");
        match err {
            RunError::Failed { code, log, .. } => {
                assert_eq!(code, Some(3));
                assert!(log.contains("boom"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn cancel_kills_promptly() {
        let cancel = AtomicBool::new(true);
        let started = Instant::now();
        let err = run(
            Path::new("/bin/sh"),
            &sh("sleep 30"),
            StopMode::Kill,
            &cancel,
            |_| {},
        );
        assert!(matches!(err, Err(RunError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fed_program_finishes_when_its_producer_ends() {
        let producer = command(Path::new("/bin/sh"))
            .args(sh("echo one; echo two; exec sleep 30"))
            .stdout(Stdio::piped())
            .spawn()
            .expect("producer");
        let cancel = AtomicBool::new(false);
        let mut lines = Vec::new();
        let result = std::thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Relaxed);
            });
            run_fed(
                producer,
                |p| {
                    let _ = p.kill();
                },
                Path::new("/bin/cat"),
                &[],
                &cancel,
                |l| lines.push(l.to_owned()),
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(lines, ["one", "two"]);
    }

    #[test]
    fn quit_mode_finishes_successfully() {
        let cancel = AtomicBool::new(true);
        let result = run(
            Path::new("/bin/sh"),
            &sh("read line; echo got $line"),
            StopMode::Quit,
            &cancel,
            |_| {},
        );
        assert!(result.is_ok(), "{result:?}");
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn oversized_lines_are_truncated_and_later_lines_survive() {
        let mut data = vec![b'x'; MAX_LINE_BYTES * 4];
        data.extend_from_slice(b"\rnext\nlast");
        let (tx, rx) = mpsc::sync_channel(OUTPUT_QUEUE_LINES);
        spawn_line_reader(std::io::Cursor::new(data), tx);
        let lines: Vec<_> = rx.iter().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].len(), MAX_LINE_BYTES);
        assert_eq!(lines[1], "next");
        assert_eq!(lines[2], "last");
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_remains_responsive_under_output_flood() {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Relaxed);
            });
            run(
                Path::new("/bin/sh"),
                &[
                    "-c".into(),
                    "while :; do printf 'progress=continue\\n'; printf 'log\\n' >&2; done".into(),
                ],
                StopMode::Kill,
                &cancel,
                |_| {},
            )
        });
        assert!(matches!(result, Err(RunError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn bounded_output_reader_handles_a_slow_consumer() {
        let data = b"progress=continue\n".repeat(OUTPUT_QUEUE_LINES * 4);
        let (tx, rx) = mpsc::sync_channel(OUTPUT_QUEUE_LINES);
        spawn_line_reader(std::io::Cursor::new(data), tx);
        thread::sleep(Duration::from_millis(20));
        assert_eq!(rx.iter().count(), OUTPUT_QUEUE_LINES * 4);
    }
}

#[cfg(all(test, unix))]
mod capture_tests {
    use super::*;
    #[test]
    fn hanging_program_is_stopped_even_without_pipe_output() {
        let started = Instant::now();
        let result = capture(
            Path::new("/bin/sh"),
            ["-c", "exec sleep 5"],
            Pipe::Stdout,
            Duration::from_millis(50),
        );
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    /// A wrapper script can end while a program it started keeps the pipe open.
    #[test]
    fn programs_left_behind_by_a_helper_are_stopped_too() {
        let dir = tempfile::tempdir().unwrap();
        let (started, survived) = (dir.path().join("started"), dir.path().join("survived"));
        let script = "(touch \"$0\"; sleep 1; touch \"$1\") &";
        let args = [
            "-c".as_ref(),
            script.as_ref(),
            started.as_os_str(),
            survived.as_os_str(),
        ];
        let timeout = Duration::from_millis(500);
        let result = capture(Path::new("/bin/sh"), args, Pipe::Stdout, timeout);
        assert!(result.is_err(), "the pipe was still open");
        assert!(started.exists());
        thread::sleep(Duration::from_millis(1500));
        assert!(!survived.exists(), "still running after the time limit");
    }
    #[test]
    fn excessive_output_is_rejected() {
        let result = capture(
            Path::new("/bin/sh"),
            ["-c", "exec head -c 1048577 /dev/zero"],
            Pipe::Stdout,
            Duration::from_secs(2),
        );
        assert!(result.is_err());
    }
}
