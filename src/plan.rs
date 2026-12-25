//! Pure translation of (tool, inputs, options) into ffmpeg arguments.
//! No I/O happens here, so every recipe is unit-testable.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::catalog::{AudioFormat, Device, Tool, VideoEncoder, VideoFormat};
use crate::i18n::{tr, trf};
use crate::options::{
    self, Corner, Edit, FrameMode, HwAccel, MixLayout, Options, Quality, RecordArea, RecordFormat,
    RecordOptions, Rect, ScreenRect, ScreenshotOptions, ShotFormat, SlideTransition,
    parse_timestamp,
};
use crate::probe::MediaInfo;
use crate::process::StopMode;

mod capture;
mod checks;
mod clips;
mod codecs;
mod devices;
mod filters;
mod joins;
#[cfg(test)]
mod tests;

pub use capture::*;
pub use checks::*;
pub use clips::*;
use codecs::*;
pub use devices::*;
pub use filters::*;
use joins::*;

#[path = "media_tools.rs"]
mod media_tools;

/// One input together with what probing found out about it.
#[derive(Clone, Debug)]
pub struct Input {
    pub path: PathBuf,
    pub info: MediaInfo,
}

/// A ready-to-run ffmpeg invocation.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub args: Vec<OsString>,
    /// Length of the output, used to turn ffmpeg's clock into a percentage.
    pub expected_secs: Option<f64>,
    pub stop: StopMode,
    /// Aggregate memory ceiling for buffering filters, enforced before decoding.
    pub memory_limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlanError {
    WrongInputCount {
        needed: usize,
        got: usize,
    },
    NoVideoStream,
    NoAudioStream,
    BadTimestamp(String),
    EmptyTrimWindow,
    UnknownDuration,
    TargetTooSmall,
    InvalidRect,
    NoCropArea,
    NoTracks,
    NoSubtitleFile,
    NoSubtitleStream,
    UnsupportedTool,
    MetadataNotSaved(String),
    MetadataVerification,
    InvalidWatermark,
    InvalidValue(String),
    /// Extract Frames at chosen moments, but none are chosen (or inside the video).
    NoFrameTimes,
    /// Rotate, with the picture neither turned nor flipped.
    NoRotation,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongInputCount { needed, got } => f.write_str(&trf(
                "error.wrong_input_count",
                &[("needed", needed), ("got", got)],
            )),
            Self::NoVideoStream => f.write_str(tr("error.no_video")),
            Self::NoAudioStream => f.write_str(tr("error.no_audio")),
            Self::BadTimestamp(t) => f.write_str(&trf("error.bad_timestamp", &[("value", t)])),
            Self::EmptyTrimWindow => f.write_str(tr("error.empty_trim")),
            Self::UnknownDuration => f.write_str(tr("error.unknown_duration")),
            Self::TargetTooSmall => f.write_str(tr("error.target_too_small")),
            Self::InvalidRect => f.write_str(tr("error.invalid_rect")),
            Self::NoTracks => f.write_str(tr("error.no_tracks")),
            Self::NoCropArea => f.write_str(tr("error.no_crop")),
            Self::NoSubtitleFile => f.write_str(tr("error.no_subtitle_file")),
            Self::NoSubtitleStream => f.write_str(tr("error.no_subtitle_stream")),
            Self::UnsupportedTool => f.write_str(tr("error.unsupported_tool")),
            Self::MetadataNotSaved(key) => f.write_str(&trf("tags.not_saved", &[("tag", key)])),
            Self::MetadataVerification => f.write_str(tr("tags.verify_failed")),
            Self::InvalidWatermark => f.write_str(tr("error.invalid_watermark")),
            Self::InvalidValue(name) => f.write_str(&trf("error.invalid_value", &[("name", name)])),
            Self::NoFrameTimes => f.write_str(tr("error.no_frame_times")),
            Self::NoRotation => f.write_str(tr("error.no_rotation")),
        }
    }
}

impl std::error::Error for PlanError {}

/// Bits per megabyte for target-size math (MiB, matching file managers).
const BITS_PER_MB: f64 = 8.0 * 1024.0 * 1024.0;
/// Fraction of the target size left for the container after muxing overhead.
const CONTAINER_HEADROOM: f64 = 0.96;
const COMPRESS_AUDIO_BPS: f64 = 128_000.0;
const MIN_VIDEO_BPS: f64 = 64_000.0;
const JOIN_FPS: u32 = 30;
const JOIN_SAMPLE_RATE: u32 = 48_000;
const FALLBACK_SIZE: (u32, u32) = (1280, 720);
/// Default height for animated GIF/WebP when no resolution is chosen.
const ANIMATION_HEIGHT: u32 = 480;
/// iPhone ringtones may not exceed 40 seconds.
const RINGTONE_MAX_SECS: f64 = 40.0;
const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

/// Demuxers that take a device or disc path rather than a file URL.
pub const DVD_DEMUXER: &str = "dvdvideo";
pub const CD_DEMUXER: &str = "libcdio";
/// Blu-ray is read through ffmpeg's `bluray:` protocol rather than a demuxer.
pub const BLURAY_PROTOCOL: &str = "bluray";

/// `file:` stops ffmpeg from treating names like `-x.mp4` or `http:x` specially.
/// Disc/device demuxers read the raw path.
pub fn input_url(path: &Path, demuxer: Option<&str>) -> OsString {
    if demuxer == Some(BLURAY_PROTOCOL) {
        let mut url = OsString::from("bluray:");
        url.push(path.as_os_str());
        return url;
    }
    if demuxer.is_some() {
        return path.as_os_str().to_owned();
    }
    let mut url = OsString::from("file:");
    url.push(path.as_os_str());
    url
}

/// Small builder so recipes read as a sequence of flags.
#[derive(Default)]
struct Args(Vec<OsString>);

impl Args {
    fn flag(mut self, flag: &str, value: impl Into<OsString>) -> Self {
        self.0.push(flag.into());
        self.0.push(value.into());
        self
    }

    fn switch(mut self, flag: &str) -> Self {
        self.0.push(flag.into());
        self
    }

    fn extend(mut self, items: Vec<OsString>) -> Self {
        self.0.extend(items);
        self
    }

    fn input(self, path: &Path) -> Self {
        // A crafted playlist or container must not make ffmpeg open URLs or
        // other protocols: user files may only read local files. `crypto`
        // decrypts local AES-128 HLS segments and can only wrap those.
        self.flag("-protocol_whitelist", "file,pipe,crypto")
            .flag("-i", input_url(path, None))
    }

    fn output(mut self, path: &Path) -> PendingPlan {
        self.0.push(input_url(path, None));
        PendingPlan(self.0)
    }

    /// One of several outputs; finish with [`Args::output_done`].
    fn output_more(mut self, path: &Path) -> Self {
        self.0.push(input_url(path, None));
        self
    }

    fn output_done(self) -> PendingPlan {
        PendingPlan(self.0)
    }
}

/// Arguments with the output attached, awaiting the expected duration.
struct PendingPlan(Vec<OsString>);

impl PendingPlan {
    fn expect(self, secs: Option<f64>) -> Plan {
        Plan {
            args: self.0,
            expected_secs: secs,
            stop: StopMode::Kill,
            memory_limit: None,
        }
    }
}

/// Flags shared by every run: quiet logs, machine-readable progress on stdout.
fn base() -> Args {
    Args::default()
        .switch("-hide_banner")
        .switch("-nostdin")
        .switch("-y")
        .flag("-loglevel", "error")
        .flag("-progress", "pipe:1")
        .switch("-nostats")
}

fn strings(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

/// Escapes a value for an ffmpeg filter option, then for the filtergraph
/// (the two quoting levels described in the ffmpeg-filters manual).
pub fn escape_filter_value(value: &str) -> String {
    let clean: String = value.chars().filter(|c| !c.is_control()).collect();
    let escape = |text: &str, special: &[char]| {
        text.chars().fold(String::new(), |mut out, c| {
            if special.contains(&c) {
                out.push('\\');
            }
            out.push(c);
            out
        })
    };
    let option_level = escape(&clean, &['\\', '\'', ':']);
    escape(&option_level, &['\\', '\'', '[', ']', ',', ';'])
}

/// The container to re-encode into when an operation keeps the input's format.
pub fn same_format(path: &Path) -> VideoFormat {
    path.extension()
        .and_then(|e| e.to_str())
        .and_then(VideoFormat::from_ext)
        .filter(|f| !f.is_animation())
        .unwrap_or(VideoFormat::Mp4)
}

/// A container extension ffmpeg can mux for this input, used by copy-only tools.
pub fn copy_container_ext(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let audio = AudioFormat::ALL.into_iter().map(AudioFormat::ext);
    let video = VideoFormat::ALL.into_iter().map(VideoFormat::ext);
    audio
        .chain(video)
        .find(|known| *known == ext)
        .unwrap_or("mkv")
}

/// Adds the main input (with clip seeking) and any watermark input.
/// Returns the args, the expected output length, and the watermark's input index.
fn conversion_inputs(
    input: &Input,
    edit: &Edit,
    opts: &Options,
) -> Result<(Args, Option<f64>, Option<usize>), PlanError> {
    let mut args = base();
    if opts.video.hw_decode && input.info.has_video {
        args = args.flag("-hwaccel", "auto");
    }
    let mut expected = input.info.duration_s;
    if edit.has_trim() {
        let (start, end) = trim_window(edit, input.info.duration_s)?;
        args = args.flag("-ss", format!("{start:.3}"));
        if let Some(end) = end {
            args = args.flag("-to", format!("{end:.3}"));
        }
        expected = end.or(input.info.duration_s).map(|stop| stop - start);
    }
    args = args.input(&input.path);
    let watermark = match &edit.watermark {
        Some(wm) => {
            args = args.input(wm);
            Some(1)
        }
        None => None,
    };
    Ok((args, expected, watermark))
}

/// Builds the ffmpeg invocation for `tool`. `output` is the final file path
/// (or, for tools that write many files, the destination directory).
pub fn build(
    tool: Tool,
    inputs: &[Input],
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
    if let Some(plan) = media_tools::build(tool, inputs, output, opts) {
        return plan;
    }
    let none = Edit::default();
    match tool {
        Tool::ToVideo(format) => {
            let input = with_video(single(inputs)?)?;
            let edit = &opts.edit;
            if let Some(rect) = edit.crop {
                check_rect(rect, &input.info)?;
            }
            let (mut args, expected, wm) = conversion_inputs(input, edit, opts)?;
            if uses_vaapi(format, opts) {
                args = args.flag("-vaapi_device", VAAPI_DEVICE);
            }
            Ok(args
                .extend(video_encode(format, opts, edit, &input.info, &[], wm))
                .output(output)
                .expect(expected))
        }
        Tool::ToAudio(format) => {
            let input = with_audio(single(inputs)?)?;
            let edit = Edit {
                watermark: None,
                ..opts.edit.clone()
            };
            let (mut args, mut expected, _) = conversion_inputs(input, &edit, opts)?;
            args = args.switch("-vn").extend(audio_codec(format, opts));
            if format == AudioFormat::M4r && expected.is_none_or(|d| d > RINGTONE_MAX_SECS) {
                args = args.flag("-t", RINGTONE_MAX_SECS.to_string());
                expected = Some(expected.map_or(RINGTONE_MAX_SECS, |d| d.min(RINGTONE_MAX_SECS)));
            }
            Ok(args.output(output).expect(expected))
        }
        Tool::Trim => trim(single(inputs)?, output, opts),
        Tool::RemoveAudio => {
            let input = with_video(single(inputs)?)?;
            Ok(copied_tracks(base().input(&input.path), input, output)
                .flag("-map", "-0:a?")
                .output(output)
                .expect(input.info.duration_s))
        }
        Tool::Mux => {
            require_count(inputs, 2, true)?;
            let (video, audio) = (with_video(&inputs[0])?, with_audio(&inputs[1])?);
            // Matroska accepts any codec pair, so both streams are copied untouched.
            Ok(base()
                .input(&video.path)
                .input(&audio.path)
                .flag("-map", "0:v:0")
                .flag("-map", "1:a:0")
                .flag("-c", "copy")
                .switch("-shortest")
                .output(output)
                .expect(shortest(inputs)))
        }
        Tool::Compress => compress(with_video(single(inputs)?)?, output, opts),
        Tool::ExtractFrames => {
            let input = with_video(single(inputs)?)?;
            extract_frames(input, output, opts)
        }
        Tool::Rotate => {
            let input = with_video(single(inputs)?)?;
            let filter = opts
                .orientation
                .video_filter()
                .ok_or(PlanError::NoRotation)?;
            Ok(with_video_filter(input, output, opts, filter))
        }
        Tool::Delogo => {
            let input = with_video(single(inputs)?)?;
            let r = opts.delogo;
            check_rect(r, &input.info)?;
            // delogo needs a 1-pixel border of real picture around the band.
            let (x, y) = (r.x.max(1), r.y.max(1));
            let w =
                r.w.min(input.info.width.map_or(r.w, |fw| fw.saturating_sub(x + 1)));
            let h =
                r.h.min(input.info.height.map_or(r.h, |fh| fh.saturating_sub(y + 1)));
            let filter = format!("delogo=x={x}:y={y}:w={w}:h={h}");
            Ok(with_video_filter(input, output, opts, filter))
        }
        Tool::Speed => speed(single(inputs)?, output, opts),
        Tool::Normalize => {
            let input = with_audio(single(inputs)?)?;
            // The filter works at 192 kHz: go back to the rate of the source.
            let mut streams = input.info.streams.iter();
            let rate = streams
                .find_map(|s| s.sample_rate)
                .unwrap_or(JOIN_SAMPLE_RATE);
            // It hands over short sounds in one piece, too large for FLAC.
            let filter =
                format!("loudnorm=I=-16:TP=-1.5:LRA=11,aresample={rate},asetnsamples=4096:p=0");
            Ok(with_audio_filter(input, output, filter))
        }
        Tool::Volume => {
            let input = with_audio(single(inputs)?)?;
            let gain = opts
                .audio
                .volume_db
                .clamp(-options::MAX_VOLUME_DB, options::MAX_VOLUME_DB);
            Ok(with_audio_filter(
                input,
                output,
                format!("volume={gain:.1}dB"),
            ))
        }
        Tool::Repair => {
            let input = single(inputs)?;
            let args = base()
                .flag("-fflags", "+genpts+discardcorrupt")
                .flag("-err_detect", "ignore_err")
                .input(&input.path);
            Ok(copied_tracks(args, input, output)
                .output(output)
                .expect(input.info.duration_s))
        }
        Tool::Split => split(single(inputs)?, output, opts),
        Tool::JoinVideo => join_video(inputs, output, opts),
        Tool::Slideshow => slideshow(inputs, output, opts),
        Tool::JoinAudio => join_audio(inputs, output, opts),
        Tool::AudioMix => audio_mix(inputs, output, opts),
        Tool::VideoMix => video_mix(inputs, output, opts),
        Tool::DvdToVideo => dvd(single(inputs)?, output, opts),
        Tool::BluRayToVideo => {
            let input = single(inputs)?;
            let format = opts.disc_video_format;
            Ok(base()
                .flag("-i", input_url(&input.path, Some(BLURAY_PROTOCOL)))
                .flag("-map", "0:v:0")
                .flag("-map", "0:a:0?")
                .extend(video_encode(
                    format,
                    opts,
                    &Edit::default(),
                    &input.info,
                    &[],
                    None,
                ))
                .output(output)
                .expect(input.info.duration_s))
        }
        Tool::ToDevice(device) => to_device(device, with_video(single(inputs)?)?, output, opts),
        Tool::Crop => {
            let input = with_video(single(inputs)?)?;
            let rect = opts.edit.crop.ok_or(PlanError::NoCropArea)?;
            check_rect(rect, &input.info)?;
            Ok(base()
                .input(&input.path)
                .extend(video_encode(
                    same_format(&input.path),
                    opts,
                    &none,
                    &input.info,
                    &[crop_filter(rect)],
                    None,
                ))
                .output(output)
                .expect(input.info.duration_s))
        }
        Tool::AddSubtitles => {
            let input = with_video(single(inputs)?)?;
            let subs = opts
                .edit
                .subtitle
                .as_ref()
                .ok_or(PlanError::NoSubtitleFile)?;
            // Matroska stores SRT, ASS and WebVTT tracks as they are.
            let args = base().input(&input.path).input(subs);
            Ok(copied_tracks(args, input, output)
                .flag("-map", "1:0")
                .output(output)
                .expect(input.info.duration_s))
        }
        Tool::ExtractSubtitles => {
            let input = single(inputs)?;
            if !input.info.has_subtitles {
                return Err(PlanError::NoSubtitleStream);
            }
            Ok(base()
                .input(&input.path)
                .flag("-map", "0:s:0")
                .flag("-c:s", "srt")
                .output(output)
                .expect(input.info.duration_s))
        }
        _ => Err(PlanError::UnsupportedTool),
    }
}
