//! Recording the screen and sound, and screenshots.
use super::*;

/// A recording smaller than this holds a file header and nothing to play.
pub(super) const MIN_RECORDING_BYTES: u64 = 4096;

/// Whether a job that failed or was stopped left something that cannot be
/// made again by starting it once more, or only with much waiting.
pub(super) fn is_worth_keeping(tool: Tool, output: &Path) -> bool {
    match tool {
        Tool::Record | Tool::RecordAudio => {
            std::fs::metadata(output).is_ok_and(|m| m.is_file() && m.len() >= MIN_RECORDING_BYTES)
        }
        Tool::CdToAudio => {
            std::fs::read_dir(output).is_ok_and(|mut tracks| tracks.next().is_some())
        }
        _ => false,
    }
}

/// Records the screen until cancelled, which ends the recording normally.
pub(super) fn record_screen(
    out: &Path,
    rec: &RecordOptions,
    ffmpeg: &Path,
    cancel: &AtomicBool,
    on_detail: &mut dyn FnMut(String),
) -> Result<(), JobError> {
    let devices = capture::detect(Some(ffmpeg));
    let sounds = devices.sound_inputs(rec.audio);
    #[cfg(target_os = "linux")]
    if capture::is_wayland() {
        use crate::screencast::{self, Cast};
        const GST_LAUNCH: &str = "gst-launch-1.0";
        if !in_path(GST_LAUNCH) {
            return Err(JobError::Recorder(tr("record.needs_gstreamer").to_owned()));
        }
        on_detail(tr("record.choose_screen").to_owned());
        let cursor = rec.cursor;
        let cast = ask_portal(cancel, move || Cast::start(cursor))?;
        countdown(record_wait(rec), rec.minimize, cancel, on_detail)?;
        let frames = cast
            .spawn_frames(Path::new(GST_LAUNCH), rec.fps)
            .map_err(|e| JobError::Run(RunError::Spawn(GST_LAUNCH.to_owned(), e)))?;
        let plan = plan::record(out, rec, &Capture::Stdin, &sounds);
        let result = process::run_fed(
            frames,
            screencast::interrupt,
            ffmpeg,
            &live_args(ffmpeg, &plan.args),
            cancel,
            recording_lines(Some(rec.fps), on_detail),
        );
        drop::<Cast>(cast);
        return result.map_err(JobError::Run);
    }
    let capture = screen_capture(rec.area, rec.region, &devices)?;
    countdown(record_wait(rec), rec.minimize, cancel, on_detail)?;
    let plan = plan::record(out, rec, &capture, &sounds);
    process::run(
        ffmpeg,
        &live_args(ffmpeg, &plan.args),
        plan.stop,
        cancel,
        recording_lines(Some(rec.fps), on_detail),
    )
    .map_err(JobError::Run)
}

/// Where the picture comes from outside Wayland, for the chosen area.
pub(super) fn screen_capture(
    choice: RecordArea,
    region: ScreenRect,
    devices: &capture::Devices,
) -> Result<Capture, JobError> {
    let monitor = match choice {
        RecordArea::Monitor(i) => devices.monitors.get(i as usize),
        _ => None,
    };
    let area = match choice {
        RecordArea::Screen => None,
        RecordArea::Monitor(_) => monitor.and_then(|m| m.rect),
        RecordArea::Region => Some(region),
    };
    Ok(if cfg!(windows) {
        Capture::Desktop { area }
    } else if cfg!(target_os = "macos") {
        // AVFoundation captures one screen at a time: the chosen or the first.
        let device = monitor
            .or(devices.monitors.first())
            .and_then(|m| m.device.clone())
            .ok_or_else(|| JobError::Recorder(tr("record.no_screen").to_owned()))?;
        Capture::MacScreen { device, area }
    } else {
        Capture::X11 {
            display: std::env::var("DISPLAY").unwrap_or_else(|_| ":0".to_owned()),
            area,
        }
    })
}

/// Takes one picture of the screen after the chosen delay.
pub(super) fn take_screenshot(
    out: &Path,
    shot: &ScreenshotOptions,
    ffmpeg: &Path,
    cancel: &AtomicBool,
    on_detail: &mut dyn FnMut(String),
) -> Result<(), JobError> {
    // Minimizing takes a moment; FMX must be gone from the picture.
    let wait = if shot.minimize {
        shot.delay_s.max(1)
    } else {
        shot.delay_s
    };
    #[cfg(target_os = "linux")]
    if capture::is_wayland() {
        countdown(wait, shot.minimize, cancel, on_detail)?;
        use crate::screencast;
        let interactive = shot.area == RecordArea::Region;
        let saved = match ask_portal(cancel, move || screencast::screenshot(interactive)) {
            // GNOME lets apps outside a sandbox take screenshots only through
            // its own capture tool.
            Err(JobError::Recorder(_)) if !interactive => {
                ask_portal(cancel, || screencast::screenshot(true))?
            }
            result => result?,
        };
        return keep_screenshot(&saved, out, ffmpeg, cancel);
    }
    let devices = capture::detect(Some(ffmpeg));
    let capture = screen_capture(shot.area, shot.region, &devices)?;
    countdown(wait, shot.minimize, cancel, on_detail)?;
    let plan = plan::screenshot(out, shot, &capture);
    process::run(
        ffmpeg,
        &live_args(ffmpeg, &plan.args),
        plan.stop,
        cancel,
        |_| {},
    )
    .map_err(JobError::Run)
}

/// Moves the portal's PNG to `out`, converting it when another format was
/// chosen; the portal's copy goes, so the picture is not saved twice.
#[cfg(target_os = "linux")]
pub(super) fn keep_screenshot(
    saved: &Path,
    out: &Path,
    ffmpeg: &Path,
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let same_format = saved
        .extension()
        .zip(out.extension())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
    if same_format {
        if std::fs::rename(saved, out).is_err() {
            std::fs::copy(saved, out).map_err(JobError::Io)?;
            let _ = std::fs::remove_file(saved);
        }
        return Ok(());
    }
    let args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        saved.into(),
        "-q:v".into(),
        "2".into(),
        out.into(),
    ];
    run_plain(ffmpeg, &args, cancel)?;
    let _ = std::fs::remove_file(saved);
    Ok(())
}

/// Whether a program can be found on `PATH`.
#[cfg(target_os = "linux")]
pub(super) fn in_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Feeds ffmpeg's progress lines to `on_detail` as "Recording 1:05 · 12.4 MB".
/// `fps` is the frame rate asked of a screen recording, to notice dropped frames.
pub(super) fn recording_lines(
    fps: Option<u32>,
    on_detail: &mut dyn FnMut(String),
) -> impl FnMut(&str) + '_ {
    let mut progress = RecordingProgress::new(fps);
    move |line| {
        if let Some(detail) = progress.update(line) {
            on_detail(detail);
        }
    }
}

/// Runs a desktop portal request (which may wait on the user in a system
/// dialog) on its own thread, giving up if the job is stopped meanwhile.
#[cfg(target_os = "linux")]
pub(super) fn ask_portal<T: Send + 'static>(
    cancel: &AtomicBool,
    request: impl FnOnce() -> Result<T, crate::screencast::CastError> + Send + 'static,
) -> Result<T, JobError> {
    use crate::screencast::CastError;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(request());
    });
    let failed = |e: &str| JobError::Recorder(trf("error.screen_share", &[("error", &e)]));
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(JobError::Run(RunError::Cancelled));
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(CastError::Cancelled)) => return Err(JobError::Run(RunError::Cancelled)),
            Ok(Err(CastError::Failed(e))) => return Err(failed(&e)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(failed("")),
        }
    }
}

/// Set when a recording wants FMX's window out of the way.
pub(super) static MINIMIZE_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Whether a recording asked to minimize the window since the last call.
pub fn take_minimize_request() -> bool {
    MINIMIZE_REQUESTED.swap(false, Ordering::Relaxed)
}

/// Seconds a recording waits before it starts: three to get ready, if
/// wanted or if FMX minimizes first.
pub(super) fn record_wait(rec: &RecordOptions) -> u32 {
    if rec.countdown || rec.minimize { 3 } else { 0 }
}

/// Counts `seconds` down in the job's detail, minimizing the window first if
/// asked (the detail sent next wakes the window to do it).
pub(super) fn countdown(
    seconds: u32,
    minimize: bool,
    cancel: &AtomicBool,
    on_detail: &mut dyn FnMut(String),
) -> Result<(), JobError> {
    if minimize {
        MINIMIZE_REQUESTED.store(true, Ordering::Relaxed);
    }
    for left in (1..=seconds).rev() {
        on_detail(trf("record.starting_in", &[("seconds", &left)]));
        for _ in 0..10 {
            if cancel.load(Ordering::Relaxed) {
                return Err(JobError::Run(RunError::Cancelled));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}
