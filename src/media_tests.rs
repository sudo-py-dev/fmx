//! Video and sound files as phones, cameras and old programs make them, run
//! through real ffmpeg. Skipped without `FMX_FFMPEG`, like the tests in `exec`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::catalog::{AudioFormat, Tool, VideoFormat};
use crate::exec::e2e::{generate, run, toolbox};
use crate::externals::{External, Toolbox};
use crate::options::{Options, Rect};
use crate::probe::MediaInfo;

const VIDEO: [&str; 4] = ["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"];
const SOUND: [&str; 4] = ["-f", "lavfi", "-i", "sine=440:r=44100"];
const PLAIN: [&str; 4] = ["-t", "2", "-pix_fmt", "yuv420p"];

struct Bench {
    dir: tempfile::TempDir,
    toolbox: Toolbox,
    failed: Vec<String>,
}

impl Bench {
    fn new() -> Option<Self> {
        Some(Self {
            toolbox: toolbox()?,
            dir: tempfile::tempdir().unwrap(),
            failed: Vec::new(),
        })
    }

    fn ffmpeg(&self) -> &Path {
        self.toolbox.get(External::Ffmpeg).unwrap()
    }

    fn make(&self, name: &str, args: &[&[&str]]) -> PathBuf {
        let path = self.dir.path().join(name);
        generate(self.ffmpeg(), &path, &args.concat());
        path
    }

    fn info(&self, path: &Path) -> MediaInfo {
        crate::ffmpeg::probe(self.ffmpeg(), path, None).unwrap()
    }

    /// Runs a tool on `files` and notes it when it fails.
    fn go(&mut self, tool: Tool, files: &[&Path], opts: &Options) -> Option<MediaInfo> {
        let out = tempfile::tempdir_in(self.dir.path()).unwrap().keep();
        let files: Vec<PathBuf> = files.iter().map(|f| f.to_path_buf()).collect();
        match run(&self.toolbox, tool, &files, opts, &out, &mut HashSet::new()) {
            Ok(made) if made[0].is_file() => Some(self.info(&made[0])),
            Ok(_) => None,
            Err(e) => {
                let name = files[0].file_name().unwrap().to_string_lossy();
                self.failed.push(format!("{tool:?} on {name}: {e}"));
                None
            }
        }
    }

    fn finish(self) {
        assert!(self.failed.is_empty(), "{}", self.failed.join("\n"));
    }
}

fn kinds(info: &MediaInfo) -> Vec<&str> {
    info.streams.iter().map(|s| s.kind.as_str()).collect()
}

#[test]
fn camera_tracks_and_phone_subtitles_do_not_stop_copying() {
    let Some(mut bench) = Bench::new() else {
        return;
    };
    let srt = bench.dir.path().join("s.srt");
    std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:01,000\nHi\n").unwrap();
    let timecode: &[&str] = &["-timecode", "01:00:00:00"];
    let mov = bench.make("clock.mov", &[&VIDEO, &SOUND, &PLAIN, timecode]);
    let mp4 = bench.make("clock.mp4", &[&VIDEO, &SOUND, &PLAIN, timecode]);
    let subs: &[&str] = &["-i", srt.to_str().unwrap()];
    let titled = bench.make("titled.mp4", &[&VIDEO, subs, &PLAIN, &["-c:s", "mov_text"]]);
    let mut opts = Options::default();
    opts.edit.subtitle = Some(srt);
    opts.edit.trim_end = "1".into();
    opts.stream_copy = true;
    opts.split_by_parts = true;
    opts.split_parts = 2;
    for file in [&mov, &mp4, &titled] {
        for tool in [
            Tool::AddSubtitles,
            Tool::Repair,
            Tool::Trim,
            Tool::RemoveAudio,
            Tool::Split,
        ] {
            bench.go(tool, &[file], &opts);
        }
    }
    if let Some(info) = bench.go(Tool::AddSubtitles, &[&titled], &opts) {
        assert_eq!(kinds(&info), ["video", "subtitle", "subtitle"]);
    }
    if let Some(info) = bench.go(Tool::Repair, &[&mov], &opts) {
        assert_eq!(kinds(&info), ["video", "audio"]);
    }
    bench.finish();
}

#[test]
fn odd_sizes_convert() {
    let Some(mut bench) = Bench::new() else {
        return;
    };
    let gif = bench.make(
        "odd.gif",
        &[&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=321x241:rate=10",
            "-t",
            "1",
        ]],
    );
    let mut opts = Options {
        speed: 2.0,
        ..Options::default()
    };
    opts.orientation.turns = 1;
    opts.delogo = Rect {
        x: 9,
        y: 9,
        w: 40,
        h: 40,
    };
    for tool in [
        Tool::ToVideo(VideoFormat::Mp4),
        Tool::ToVideo(VideoFormat::Mkv),
        Tool::ToVideo(VideoFormat::Webm),
        Tool::Compress,
        Tool::Speed,
        Tool::Rotate,
        Tool::Delogo,
        Tool::Sharpen,
    ] {
        if let Some(info) = bench.go(tool, &[&gif], &opts) {
            let mut size = [info.width.unwrap(), info.height.unwrap()];
            size.sort_unstable();
            assert_eq!(size, [240, 320], "{tool:?}");
        }
    }
    // A height limit above the picture's own height leaves it alone.
    opts.resolution = crate::options::Resolution::P720;
    for tool in [Tool::ToVideo(VideoFormat::Mp4), Tool::Compress] {
        bench.go(tool, &[&gif], &opts);
    }
    bench.go(Tool::VideoMix, &[&gif, &gif], &opts);
    opts.mix_layout = crate::options::MixLayout::PictureInPicture;
    bench.go(Tool::VideoMix, &[&gif, &gif], &opts);
    bench.finish();
}

#[test]
fn portrait_phone_videos_are_portrait() {
    let Some(mut bench) = Bench::new() else {
        return;
    };
    let lying = bench.make("lying.mp4", &[&VIDEO, &PLAIN]);
    let phone = bench.make(
        "phone.mp4",
        &[
            &["-display_rotation", "90", "-i", lying.to_str().unwrap()],
            &["-c", "copy"],
        ],
    );
    let size = |info: &MediaInfo| (info.width, info.height);
    assert_eq!(size(&bench.info(&phone)), (Some(240), Some(320)));
    let low = Rect {
        x: 10,
        y: 250,
        w: 100,
        h: 40,
    };
    let mut opts = Options {
        delogo: low,
        ..Options::default()
    };
    opts.edit.crop = Some(low);
    if let Some(info) = bench.go(Tool::Crop, &[&phone], &opts) {
        assert_eq!(size(&info), (Some(100), Some(40)));
    }
    opts.edit.crop = None;
    bench.go(Tool::Delogo, &[&phone], &opts);
    if let Some(info) = bench.go(Tool::JoinVideo, &[&phone, &phone], &opts) {
        assert_eq!(size(&info), (Some(240), Some(320)));
    }
    bench.finish();
}

#[test]
fn joining_a_silent_clip_keeps_the_sound_of_the_others() {
    let Some(mut bench) = Bench::new() else {
        return;
    };
    let silent = bench.make("silent.mp4", &[&VIDEO, &PLAIN]);
    let loud = bench.make("loud.mp4", &[&VIDEO, &SOUND, &PLAIN]);
    for files in [[&*silent, &*loud], [&*loud, &*silent]] {
        if let Some(info) = bench.go(Tool::JoinVideo, &files, &Options::default()) {
            assert!(info.has_audio, "{files:?}");
            let length = info.duration_s.unwrap();
            assert!((length - 4.0).abs() < 0.2, "{length}");
        }
    }
    if let Some(info) = bench.go(Tool::JoinVideo, &[&silent, &silent], &Options::default()) {
        assert!(!info.has_audio);
    }
    bench.finish();
}

#[test]
fn sound_keeps_its_rate_and_every_format_takes_every_rate() {
    let Some(mut bench) = Bench::new() else {
        return;
    };
    let opts = Options::default();
    let rate = |info: &MediaInfo| info.streams.iter().find_map(|s| s.sample_rate);
    for name in [
        "a.wav", "a.flac", "a.mp3", "a.m4a", "a.wma", "a.ogg", "a.mka",
    ] {
        let file = bench.make(name, &[&SOUND, &["-t", "2"]]);
        for tool in [Tool::Normalize, Tool::Volume] {
            if let Some(info) = bench.go(tool, &[&file], &opts) {
                assert_eq!(rate(&info), Some(44_100), "{tool:?} {name}");
            }
        }
    }
    let phone = bench.make(
        "a.3gp",
        &[&VIDEO, &SOUND, &PLAIN, &["-c:v", "libx264", "-c:a", "aac"]],
    );
    let web = bench.make("a.webm", &[&VIDEO, &SOUND, &PLAIN]);
    for file in [&phone, &web] {
        bench.go(Tool::Normalize, &[file], &opts);
        bench.go(Tool::Volume, &[file], &opts);
    }
    let source = bench.dir.path().join("a.wav");
    for wanted in crate::options::SAMPLE_RATES {
        let mut opts = Options::default();
        opts.audio.sample_rate = Some(wanted);
        for format in AudioFormat::ALL {
            // These two need programs or encoders a computer may not have.
            if !matches!(format, AudioFormat::Ape | AudioFormat::Amr) {
                bench.go(Tool::ToAudio(format), &[&source], &opts);
            }
        }
    }
    bench.finish();
}

#[test]
fn old_hebrew_subtitles_stay_readable() {
    let Some(mut bench) = Bench::new() else {
        return;
    };
    let line = "שלום לכולם וברוכים הבאים לסרט הישן שלנו";
    let text = format!("1\n00:00:00,000 --> 00:00:01,000\n{line}\n");
    let srt = bench.dir.path().join("old.srt");
    std::fs::write(&srt, encoding_rs::WINDOWS_1255.encode(&text).0).unwrap();
    let video = bench.make("film.mp4", &[&VIDEO, &PLAIN]);
    let mut opts = Options::default();
    opts.edit.subtitle = Some(srt);
    let out = tempfile::tempdir().unwrap();
    let files = [video];
    let mut claimed = HashSet::new();
    let mut go = |tool, files: &[PathBuf]| {
        run(&bench.toolbox, tool, files, &opts, out.path(), &mut claimed).unwrap()
    };
    let titled = go(Tool::AddSubtitles, &files);
    let read = go(Tool::ExtractSubtitles, &titled);
    let read = std::fs::read(&read[0]).unwrap();
    assert!(String::from_utf8_lossy(&read).contains(line));
    bench.go(Tool::ToVideo(VideoFormat::Mp4), &[&files[0]], &opts);
    bench.finish();
}

#[test]
fn phone_photos_open_with_the_exact_pixels_ffmpeg_sees() {
    let Some(bench) = Bench::new() else {
        return;
    };
    for depth in ["yuv420p", "yuv420p10le"] {
        let still = ["-frames:v", "1", "-pix_fmt", depth, "-c:v", "libaom-av1"];
        let photo = bench.make(&format!("{depth}.avif"), &[&VIDEO, &still]);
        let plain = bench.make(
            &format!("{depth}.png"),
            &[&["-i", photo.to_str().unwrap()], &["-frames:v", "1"]],
        );
        let opened = crate::imaging::collage_photo(&photo, Some(bench.ffmpeg())).unwrap();
        // This function also fits the picture into 640 x 640.
        let plain = image::open(plain).unwrap().thumbnail(640, 640);
        assert!(opened == plain, "{depth}");
    }
}
