use super::*;
use crate::catalog::{AudioFormat, ImageFormat, VideoFormat};
use crate::jobs::{Selection, plan_jobs};
use crate::options::{Corner, FrameMode, Options, RecordAudio, Rect, ShotFormat};
use image::GenericImageView;
use std::collections::HashSet;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

mod edits;
mod formats;
mod screen;

#[test]
fn input_queue_pairs_are_dropped_whole() {
    let args: Vec<OsString> = ["-f", "x11grab", "-thread_queue_size", "32", "-i", ":0"]
        .iter()
        .map(OsString::from)
        .collect();
    let kept = without_input_queue(&args);
    let kept: Vec<_> = kept
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(kept, ["-f", "x11grab", "-i", ":0"]);
}

#[test]
fn reversal_rejects_compressed_audio_exceeding_memory_budget() {
    let Some(tb) = toolbox() else { return };
    let ffmpeg = tb.get(External::Ffmpeg).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("constant.flac");
    let status = Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "aevalsrc=0.25|0.25:s=192000:d=1800",
            "-c:a",
            "flac",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(std::fs::metadata(&source).unwrap().len() < 10 * 1024 * 1024);
    for tool in [Tool::Reverse, Tool::TrimSilence] {
        let output = dir.path().join(format!("{tool:?}.mkv"));
        let input = Input {
            path: source.clone(),
            // Deliberately false metadata: the runtime limit must still work.
            info: crate::probe::MediaInfo {
                has_audio: true,
                duration_s: Some(0.01),
                ..Default::default()
            },
        };
        let plan = plan::build(tool, &[input], &output, &Options::default()).unwrap();
        let started = Instant::now();
        let result = ffmpeg::run(ffmpeg, &plan, &AtomicBool::new(false), |_| {});
        assert!(
            matches!(result, Err(RunError::Failed { .. })),
            "{tool:?}: {result:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}

/// The ffmpeg the integration tests use, from `FMX_FFMPEG`. Without it they
/// skip, unless `FMX_REQUIRE_FFMPEG` is set (CI does), which makes a
/// missing or unusable ffmpeg a failure instead of a silent skip.
pub fn toolbox() -> Option<Toolbox> {
    let required = std::env::var_os("FMX_REQUIRE_FFMPEG").is_some();
    let Some(path) = std::env::var_os("FMX_FFMPEG") else {
        assert!(!required, "FMX_REQUIRE_FFMPEG is set but FMX_FFMPEG is not");
        return None;
    };
    let toolbox = Toolbox::detect(Some(Path::new(&path)));
    if required {
        // Being found is not enough: it has to run.
        let runs = toolbox.get(External::Ffmpeg).is_some_and(|ffmpeg| {
            Command::new(ffmpeg)
                .arg("-version")
                .output()
                .is_ok_and(|out| out.status.success())
        });
        assert!(
            runs,
            "FMX_REQUIRE_FFMPEG is set but {path:?} is not a usable ffmpeg"
        );
    }
    Some(toolbox)
}

pub fn generate(ffmpeg: &Path, out: &Path, extra: &[impl AsRef<std::ffi::OsStr>]) {
    let status = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(extra)
        .arg(out)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "could not generate {}", out.display());
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    video: PathBuf,
    video2: PathBuf,
    audio: PathBuf,
    logo: PathBuf,
    subs: PathBuf,
    images: Vec<PathBuf>,
}

fn fixture(ffmpeg: &Path) -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_path_buf();
    let video = root.join("clip.mp4");
    let video2 = root.join("other.mkv");
    let audio = root.join("tone.wav");
    let av = |src: &str, hz: &str| -> Vec<String> {
        let tone = format!("sine=frequency={hz}");
        [
            "-f",
            "lavfi",
            "-i",
            src,
            "-f",
            "lavfi",
            "-i",
            tone.as_str(),
            "-t",
            "3",
            "-pix_fmt",
            "yuv420p",
        ]
        .map(str::to_owned)
        .to_vec()
    };
    generate(ffmpeg, &video, &av("testsrc=size=640x360:rate=25", "440"));
    generate(ffmpeg, &video2, &av("testsrc2=size=320x240:rate=30", "660"));
    generate(
        ffmpeg,
        &audio,
        &["-f", "lavfi", "-i", "sine=frequency=330:duration=2"],
    );
    let logo = root.join("logo.png");
    image::RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 160]))
        .save(&logo)
        .expect("logo");
    // A name with characters that need filtergraph escaping.
    let subs = root.join("it's: subs, [1].srt");
    std::fs::write(&subs, "1\n00:00:00,000 --> 00:00:02,000\nHello\n").expect("subs");
    let images = (0..2)
        .map(|i| {
            let p = root.join(format!("page{i}.png"));
            image::RgbImage::from_pixel(200, 120, image::Rgb([20, 80 * i as u8, 200]))
                .save(&p)
                .expect("img");
            p
        })
        .collect();
    Fixture {
        _dir: dir,
        root,
        video,
        video2,
        audio,
        logo,
        subs,
        images,
    }
}

/// Plans and runs one selection; returns the outputs or a failure label.
pub fn run(
    toolbox: &Toolbox,
    tool: Tool,
    files: &[PathBuf],
    opts: &Options,
    out_dir: &Path,
    claimed: &mut HashSet<PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    let sel = Selection {
        tool,
        files,
        url: "",
        output_dir: Some(out_dir),
        options: opts,
    };
    let specs = plan_jobs(&sel, claimed).map_err(|e| e.to_string())?;
    let mut outputs = Vec::new();
    for spec in specs {
        let started = Instant::now();
        let mut last = 0.0f32;
        let result = execute(&spec, toolbox, &AtomicBool::new(false), |p| last = p);
        eprintln!(
            "{:<28} {:>6.2}s {:?}",
            format!("{tool:?}"),
            started.elapsed().as_secs_f32(),
            result.as_ref().err().map(ToString::to_string)
        );
        result.map_err(|e| e.to_string())?;
        if last < 1.0 {
            return Err("progress did not reach 100%".into());
        }
        outputs.push(spec.output);
    }
    Ok(outputs)
}

fn produced_media(toolbox: &Toolbox, path: &Path) -> bool {
    if path.is_dir() {
        return std::fs::read_dir(path).is_ok_and(|mut d| d.next().is_some());
    }
    let ffmpeg = toolbox.get(External::Ffmpeg).expect("ffmpeg");
    ffmpeg::probe(ffmpeg, path, None).is_ok_and(|i| i.has_audio || i.has_video || i.has_subtitles)
}

#[test]
fn cancelling_stops_ffmpeg_and_removes_output() {
    let Some(tb) = toolbox() else {
        return;
    };
    let ffmpeg = tb.get(External::Ffmpeg).expect("ffmpeg");
    let dir = tempfile::tempdir().expect("tempdir");
    let video = dir.path().join("long.mp4");
    generate(
        ffmpeg,
        &video,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1280x720:rate=30",
            "-t",
            "60",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
        ],
    );
    let spec = JobSpec {
        tool: Tool::ToVideo(VideoFormat::Webm),
        inputs: vec![video],
        url: None,
        output: dir.path().join("long.webm"),
        options: Options::default(),
    };
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let result = execute(&spec, &tb, &cancel, |p| {
        if p > 0.0 {
            cancel.store(true, Ordering::Relaxed);
        }
    });
    assert!(
        result.as_ref().is_err_and(JobError::is_cancelled),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(!spec.output.exists(), "partial output left behind");
}
