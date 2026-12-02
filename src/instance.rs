//! One FMX window at a time.
//!
//! The first FMX holds a lock file. Any later one (a second click on the
//! icon, "Open with", or a right-click conversion, which Windows starts once
//! per selected file) leaves its request in an inbox folder and exits; the
//! running FMX picks it up, waits a moment for the rest of a multi-file
//! selection, and merges what came together, so five images "to PDF" still
//! make one PDF.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use serde::{Deserialize, Serialize};

const LOCK_FILE: &str = "instance.lock";
const INBOX: &str = "inbox";
/// How often the running FMX looks in its inbox.
const POLL: Duration = Duration::from_millis(250);
/// A selection's requests arrive this close together.
const SETTLE: Duration = Duration::from_millis(400);
const MAX_SETTLE: Duration = Duration::from_secs(3);
/// Requests older than this were left by an FMX that closed; they are dropped.
const STALE: Duration = Duration::from_secs(30);

/// Held for as long as this FMX runs.
static LOCK: OnceLock<File> = OnceLock::new();

/// What a start of FMX asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// Just bring the window forward.
    Focus,
    /// Open a particular tool without starting a conversion.
    Tool {
        tool: crate::catalog::Tool,
        files: Vec<PathBuf>,
    },
    /// Add files to the editor.
    Open(Vec<PathBuf>),
    /// Queue files for a right-click conversion (see `shell::tool_for`) and start.
    Convert { target: String, files: Vec<PathBuf> },
    /// Queue files with a saved preset (see `settings::Preset`) and start.
    Preset { id: u32, files: Vec<PathBuf> },
}

fn dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("fmx"))
}

/// Attempts the single-instance lock once, or retries for up to 30 seconds
/// when `restarting` is true to allow the old instance to close.
///
/// Returns false if the lock remains held. If the lock cannot be used for
/// another reason, this permits the instance to run and returns true.
pub fn acquire_for_start(restarting: bool) -> bool {
    acquire_with_retry(restarting, acquire)
}

fn acquire_with_retry(restarting: bool, mut attempt: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if attempt() {
            return true;
        }
        if !restarting || Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Whether this is the only FMX running. If it is, it stays so until it exits.
pub fn acquire() -> bool {
    let Some(dir) = dir() else {
        return true;
    };
    let lock = fs::create_dir_all(&dir).and_then(|()| {
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK_FILE))
    });
    match lock {
        Ok(file) => match file.try_lock() {
            Ok(()) => {
                let _ = LOCK.set(file);
                true
            }
            Err(fs::TryLockError::WouldBlock) => false,
            // Without working locks, every FMX simply runs on its own.
            Err(fs::TryLockError::Error(e)) => {
                tracing::warn!(error = %e, "no single-instance lock");
                true
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, "no single-instance lock");
            true
        }
    }
}

/// Leaves `request` for the running FMX and returns where it waits.
pub fn forward(request: &Request) -> io::Result<PathBuf> {
    let inbox = dir()
        .ok_or_else(|| io::Error::other("no data folder"))?
        .join(INBOX);
    fs::create_dir_all(&inbox)?;
    let name = format!("{}-{}", now_millis(), std::process::id());
    // Written under another name first, so a half-written request is never read.
    let partial = inbox.join(format!("{name}.part"));
    fs::write(&partial, serde_json::to_vec(request)?)?;
    let waiting = inbox.join(format!("{name}.json"));
    fs::rename(partial, &waiting)?;
    Ok(waiting)
}

/// How long a later start waits for the running FMX to take its request.
const PICKUP: Duration = Duration::from_secs(5);
/// How often a later start checks whether its request was taken.
const PICKUP_CHECK: Duration = Duration::from_millis(50);

/// What became of a request left by [`hand_over`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handoff {
    /// The running FMX took it.
    Delivered,
    /// The running FMX is still there but has not taken it yet; it will.
    Waiting,
    /// The running FMX closed before taking it. This start now holds the
    /// lock, has withdrawn the request, and must open the window itself.
    TookOver,
}

/// Leaves `request` for the running FMX, then waits until it is taken. If
/// that FMX closes first, nothing would ever read the request (or a later
/// start would replay it unasked), so this start takes over instead.
pub fn hand_over(request: &Request) -> io::Result<Handoff> {
    let waiting = forward(request)?;
    Ok(await_pickup(
        &waiting,
        Instant::now() + PICKUP,
        PICKUP_CHECK,
        acquire,
    ))
}

fn await_pickup(
    waiting: &Path,
    deadline: Instant,
    check: Duration,
    mut acquire: impl FnMut() -> bool,
) -> Handoff {
    loop {
        if !waiting.exists() {
            return Handoff::Delivered;
        }
        // The lock is free only once the running FMX has exited.
        if acquire() {
            // This start is the only FMX now, so nobody else reads the inbox.
            // Withdrawn here so its own watcher doesn't run the request twice.
            let _ = fs::remove_file(waiting);
            return Handoff::TookOver;
        }
        if Instant::now() >= deadline {
            return Handoff::Waiting;
        }
        std::thread::sleep(check);
    }
}

/// Watches the inbox on a background thread; merged requests arrive on the
/// returned channel, each with a repaint so the UI handles it at once.
pub fn watch(ctx: egui::Context) -> mpsc::Receiver<Request> {
    let (tx, rx) = mpsc::channel();
    let Some(inbox) = dir().map(|d| d.join(INBOX)) else {
        return rx;
    };
    let spawned = std::thread::Builder::new()
        .name("fmx-inbox".into())
        .spawn(move || {
            loop {
                let mut requests = take(&inbox);
                if requests.is_empty() {
                    std::thread::sleep(POLL);
                    continue;
                }
                let started = Instant::now();
                while started.elapsed() < MAX_SETTLE {
                    std::thread::sleep(SETTLE);
                    let more = take(&inbox);
                    if more.is_empty() {
                        break;
                    }
                    requests.extend(more);
                }
                for request in merge(requests) {
                    if tx.send(request).is_err() {
                        return;
                    }
                }
                ctx.request_repaint();
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "could not watch for requests from other FMX starts");
    }
    rx
}

/// Reads and removes the waiting requests, oldest first.
fn take(inbox: &Path) -> Vec<Request> {
    let mut entries: Vec<(u64, PathBuf)> = fs::read_dir(inbox)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?;
            let millis = name.split('-').next()?.parse().ok()?;
            (path.extension()? == "json").then_some((millis, path))
        })
        .collect();
    entries.sort();
    let stale_before = now_millis().saturating_sub(STALE.as_millis() as u64);
    entries
        .into_iter()
        .filter_map(|(millis, path)| {
            let bytes = fs::read(&path).ok();
            let _ = fs::remove_file(&path);
            if millis < stale_before {
                return None;
            }
            let request = serde_json::from_slice(&bytes?);
            if let Err(e) = &request {
                tracing::warn!(error = %e, "unreadable request from another FMX start");
            }
            request.ok()
        })
        .collect()
}

/// Joins requests that came together: all files to open, and the files of
/// each conversion target and preset, each set in name order.
fn merge(requests: Vec<Request>) -> Vec<Request> {
    let mut tools = Vec::new();
    let mut focus = false;
    let mut open: Vec<PathBuf> = Vec::new();
    let mut convert: Vec<(String, Vec<PathBuf>)> = Vec::new();
    let mut presets: Vec<(u32, Vec<PathBuf>)> = Vec::new();
    for request in requests {
        match request {
            request @ Request::Tool { .. } => tools.push(request),
            Request::Focus => focus = true,
            Request::Open(files) => open.extend(files),
            Request::Convert { target, files } => {
                match convert.iter_mut().find(|(t, _)| *t == target) {
                    Some((_, all)) => all.extend(files),
                    None => convert.push((target, files)),
                }
            }
            Request::Preset { id, files } => match presets.iter_mut().find(|(i, _)| *i == id) {
                Some((_, all)) => all.extend(files),
                None => presets.push((id, files)),
            },
        }
    }
    let mut merged = tools;
    if !open.is_empty() {
        open.sort();
        open.dedup();
        merged.push(Request::Open(open));
    }
    for (target, mut files) in convert {
        files.sort();
        files.dedup();
        merged.push(Request::Convert { target, files });
    }
    for (id, mut files) in presets {
        files.sort();
        files.dedup();
        merged.push(Request::Preset { id, files });
    }
    if merged.is_empty() && focus {
        merged.push(Request::Focus);
    }
    merged
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(target: &str, files: &[&str]) -> Request {
        Request::Convert {
            target: target.to_owned(),
            files: files.iter().map(PathBuf::from).collect(),
        }
    }

    fn waiting_request() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let waiting = dir.path().join("1-1.json");
        fs::write(&waiting, b"\"Focus\"").unwrap();
        (dir, waiting)
    }

    #[test]
    fn a_request_taken_by_the_running_fmx_is_delivered() {
        let (_dir, waiting) = waiting_request();
        let mut checks = 0;
        let handoff = await_pickup(
            &waiting,
            Instant::now() + Duration::from_secs(5),
            Duration::ZERO,
            || {
                // The running FMX's watcher takes it on the second look.
                checks += 1;
                if checks == 2 {
                    fs::remove_file(&waiting).unwrap();
                }
                false
            },
        );
        assert_eq!(handoff, Handoff::Delivered);
    }

    // The running FMX made its last inbox check, then closed (freeing the
    // lock) before this start's request arrived. Before the fix, the request
    // stayed in the inbox with nobody to read it.
    #[test]
    fn a_request_left_for_a_closed_fmx_is_taken_back() {
        let (_dir, waiting) = waiting_request();
        let handoff = await_pickup(
            &waiting,
            Instant::now() + Duration::from_secs(5),
            Duration::ZERO,
            || true,
        );
        assert_eq!(handoff, Handoff::TookOver);
        assert!(!waiting.exists(), "withdrawn, so it doesn't run twice");
    }

    #[test]
    fn a_busy_running_fmx_keeps_the_request() {
        let (_dir, waiting) = waiting_request();
        let handoff = await_pickup(&waiting, Instant::now(), Duration::ZERO, || false);
        assert_eq!(handoff, Handoff::Waiting);
        assert!(waiting.exists());
    }

    #[test]
    fn a_selection_becomes_one_request_per_target() {
        let merged = merge(vec![
            convert("pdf", &["b.jpg"]),
            Request::Focus,
            convert("pdf", &["a.jpg"]),
            convert("mp4", &["clip.mov"]),
            convert("pdf", &["a.jpg"]),
        ]);
        assert_eq!(
            merged,
            vec![
                convert("pdf", &["a.jpg", "b.jpg"]),
                convert("mp4", &["clip.mov"])
            ]
        );
        assert_eq!(
            merge(vec![Request::Focus, Request::Focus]),
            vec![Request::Focus]
        );
    }

    #[test]
    fn a_selection_becomes_one_request_per_preset() {
        let preset = |id, files: &[&str]| Request::Preset {
            id,
            files: files.iter().map(PathBuf::from).collect(),
        };
        let merged = merge(vec![
            preset(2, &["b.png"]),
            convert("pdf", &["a.jpg"]),
            preset(2, &["a.png", "b.png"]),
            preset(5, &["c.png"]),
        ]);
        assert_eq!(
            merged,
            vec![
                convert("pdf", &["a.jpg"]),
                preset(2, &["a.png", "b.png"]),
                preset(5, &["c.png"]),
            ]
        );
        let decoded: Request =
            serde_json::from_slice(&serde_json::to_vec(&merged[1]).unwrap()).unwrap();
        assert_eq!(decoded, merged[1]);
    }

    #[test]
    fn tool_requests_survive_merging_and_serialization() {
        let request = Request::Tool {
            tool: crate::catalog::Tool::RecordAudio,
            files: Vec::new(),
        };
        let decoded: Request =
            serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert_eq!(merge(vec![Request::Focus, decoded]), vec![request]);
    }

    #[test]
    fn requests_survive_the_inbox() {
        let dir = tempfile::tempdir().expect("tempdir");
        let request = convert("mp3", &["song.flac"]);
        let name = format!("{}-1.json", now_millis());
        fs::write(
            dir.path().join(name),
            serde_json::to_vec(&request).expect("json"),
        )
        .expect("write");
        fs::write(dir.path().join("1-2.json"), b"{}").expect("write"); // stale
        fs::write(dir.path().join("9-3.part"), b"half").expect("write"); // unfinished
        assert_eq!(take(dir.path()), vec![request]);
        assert!(take(dir.path()).is_empty());
        assert!(dir.path().join("9-3.part").exists());
    }
}

#[cfg(test)]
mod restart_tests {
    use super::*;

    #[test]
    fn restart_waits_until_previous_instance_releases_lock() {
        let mut attempts = 0;
        assert!(acquire_with_retry(true, || {
            attempts += 1;
            attempts == 3
        }));
        assert_eq!(attempts, 3);
    }

    #[test]
    fn normal_start_does_not_wait() {
        let mut attempts = 0;
        assert!(!acquire_with_retry(false, || {
            attempts += 1;
            false
        }));
        assert_eq!(attempts, 1);
    }
}
