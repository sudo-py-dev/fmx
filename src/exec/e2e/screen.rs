//! Recordings and screenshots.
use super::*;

#[test]
fn recording_detail_shows_time_and_size() {
    let mut p = RecordingProgress::new(None);
    assert_eq!(p.update("out_time_us=65000000"), None);
    assert_eq!(p.update("total_size=12400000"), None);
    let detail = p.update("progress=continue").expect("detail");
    assert!(
        detail.contains("1:05") && detail.contains("12.4 MB"),
        "{detail}"
    );
}

#[test]
fn recording_time_follows_the_wall_clock() {
    let mut p = RecordingProgress::new(None);
    let start = Instant::now();
    p.update_at("out_time_us=0", start);
    p.update_at("progress=continue", start);
    // ffmpeg's frames trail behind, but the clock does not wait for them.
    p.update_at("out_time_us=3000000", start + Duration::from_secs(10));
    let detail = p
        .update_at("progress=continue", start + Duration::from_secs(10))
        .expect("detail");
    assert!(detail.contains("0:10"), "{detail}");
}

#[test]
fn recording_notices_dropped_frames() {
    let mut p = RecordingProgress::new(Some(30));
    let start = Instant::now();
    let report = |p: &mut RecordingProgress, secs: u64, frames: u32, dup: u32| {
        let at = start + Duration::from_secs(secs);
        p.update_at(&format!("frame={frames}"), at);
        p.update_at(&format!("dup_frames={dup}"), at);
        p.update_at("progress=continue", at).expect("detail")
    };
    let dropping = tr("record.dropping_frames");
    assert!(!report(&mut p, 0, 0, 0).contains(dropping));
    assert!(!report(&mut p, 2, 60, 0).contains(dropping));
    // Written at full rate, but most of them are repeats of old frames.
    assert!(report(&mut p, 4, 120, 40).contains(dropping));
    assert!(!report(&mut p, 6, 180, 40).contains(dropping));
}

/// May need a person to allow screenshots once: `cargo test -- --ignored screenshot`.
#[test]
#[ignore]
fn screenshot_end_to_end() {
    let Some(tb) = toolbox() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    for format in [ShotFormat::Png, ShotFormat::Jpeg] {
        let spec = JobSpec {
            tool: Tool::Screenshot,
            inputs: Vec::new(),
            url: None,
            output: dir.path().join(format!("shot.{}", format.ext())),
            options: Options {
                screenshot: ScreenshotOptions {
                    format,
                    minimize: false,
                    ..ScreenshotOptions::default()
                },
                ..Options::default()
            },
        };
        let result = execute(&spec, &tb, &AtomicBool::new(false), |_| {});
        assert!(result.is_ok(), "{result:?}");
        let info = ffmpeg::probe(
            tb.get(External::Ffmpeg).expect("ffmpeg"),
            &spec.output,
            None,
        )
        .expect("probe");
        assert!(info.width.unwrap_or(0) > 100, "{format:?}");
    }
}

/// Needs a person to answer the system's dialog: `cargo test -- --ignored wayland`.
#[test]
#[ignore]
fn wayland_recording_end_to_end() {
    let Some(tb) = toolbox() else {
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let spec = JobSpec {
        tool: Tool::Record,
        inputs: Vec::new(),
        url: None,
        output: dir.path().join("rec.mkv"),
        options: Options {
            record: RecordOptions {
                audio: RecordAudio::System,
                countdown: false,
                ..RecordOptions::default()
            },
            ..Options::default()
        },
    };
    let cancel = AtomicBool::new(false);
    let mut details = Vec::new();
    let result = std::thread::scope(|s| {
        let cancel = &cancel;
        s.spawn(move || {
            // Time to answer the dialog, then two seconds of recording.
            std::thread::sleep(Duration::from_secs(12));
            cancel.store(true, Ordering::Relaxed);
        });
        execute_with_detail(&spec, &tb, cancel, |_| {}, |d| details.push(d))
    });
    assert!(result.is_ok(), "{result:?}");
    assert!(
        details.iter().any(|d| d.contains("MB") || d.contains("KB")),
        "{details:?}"
    );
    let info = ffmpeg::probe(
        tb.get(External::Ffmpeg).expect("ffmpeg"),
        &spec.output,
        None,
    )
    .expect("probe");
    assert!(info.has_video && info.has_audio);
}

#[test]
fn screen_recording_stops_gracefully() {
    let Some(tb) = toolbox() else {
        return;
    };
    if std::env::var_os("DISPLAY").is_none() || capture::is_wayland() {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let spec = JobSpec {
        tool: Tool::Record,
        inputs: Vec::new(),
        url: None,
        output: dir.path().join("rec.mkv"),
        options: Options {
            record: RecordOptions {
                audio: RecordAudio::None,
                fps: 10,
                countdown: false,
                ..RecordOptions::default()
            },
            ..Options::default()
        },
    };
    let cancel = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_secs(2));
            cancel.store(true, Ordering::Relaxed);
        });
        execute(&spec, &tb, &cancel, |_| {})
    });
    assert!(result.is_ok(), "{result:?}");
    let info = ffmpeg::probe(
        tb.get(External::Ffmpeg).expect("ffmpeg"),
        &spec.output,
        None,
    )
    .expect("probe");
    assert!(info.has_video);
}
