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

/// Scale filter capping height without upscaling, keeping width even.
fn scale_filter(max_height: u32) -> String {
    format!("scale=-2:'min({max_height},ih)'")
}

/// Cuts a last odd row or column: most video encoders need even sizes.
const EVEN_SIZE: &str = "crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0";

/// [`EVEN_SIZE`] for pictures that need it, or whose size is not known.
fn even_filter(info: &MediaInfo) -> Option<String> {
    let even = |side: Option<u32>| side.is_some_and(|side| side.is_multiple_of(2));
    (!even(info.width) || !even(info.height)).then(|| EVEN_SIZE.to_owned())
}

fn crop_filter(rect: Rect) -> String {
    format!("crop={}:{}:{}:{}", rect.w & !1, rect.h & !1, rect.x, rect.y)
}

fn check_rect(rect: Rect, info: &MediaInfo) -> Result<(), PlanError> {
    let fits = |pos: u32, len: u32, limit: Option<u32>| {
        len >= 2 && limit.is_none_or(|limit| pos.saturating_add(len) <= limit)
    };
    if fits(rect.x, rect.w, info.width) && fits(rect.y, rect.h, info.height) {
        Ok(())
    } else {
        Err(PlanError::InvalidRect)
    }
}

/// The concrete video codec for a container and the user's choice.
fn effective_encoder(format: VideoFormat, chosen: VideoEncoder) -> VideoEncoder {
    if chosen != VideoEncoder::Auto && format.encoder_choices().contains(&chosen) {
        chosen
    } else {
        format.default_encoder()
    }
}

fn hardware_encoder(encoder: VideoEncoder, hw: HwAccel) -> Option<String> {
    let family = match encoder {
        VideoEncoder::H264 => "h264",
        VideoEncoder::H265 => "hevc",
        VideoEncoder::Av1 => "av1",
        _ => return None,
    };
    hw.suffix().map(|suffix| format!("{family}_{suffix}"))
}

fn uses_vaapi(format: VideoFormat, opts: &Options) -> bool {
    opts.video.hw == HwAccel::Vaapi
        && effective_encoder(format, opts.video.encoder).supports_hardware()
}

fn mp4_family(format: VideoFormat) -> bool {
    matches!(
        format,
        VideoFormat::Mp4 | VideoFormat::Mp4Hevc | VideoFormat::Mov | VideoFormat::ThreeGp
    )
}

/// Video encoder flags for a container format and the output settings.
fn video_codec(format: VideoFormat, opts: &Options) -> Vec<OsString> {
    let q = opts.quality;
    let settings = &opts.video;
    let rate = settings
        .bitrate_kbps
        .map(|k| format!("{}k", k.clamp(1, options::MAX_VIDEO_KBPS)));
    let encoder = effective_encoder(format, settings.encoder);
    let rate_or = |quality_flags: &[&str]| match &rate {
        Some(r) => strings(&["-b:v", r]),
        None => strings(quality_flags),
    };

    let mut out = if let Some(name) = hardware_encoder(encoder, settings.hw) {
        let mut v = strings(&["-c:v", &name]);
        v.extend(match settings.hw {
            HwAccel::Nvenc => rate_or(&[
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                q.pick("19", "25", "31"),
                "-b:v",
                "0",
            ]),
            HwAccel::Qsv => rate_or(&["-global_quality", q.pick("20", "25", "30")]),
            HwAccel::Vaapi => rate_or(&["-rc_mode", "CQP", "-qp", q.pick("20", "25", "30")]),
            HwAccel::Off => Vec::new(),
        });
        v
    } else {
        software_video_codec(format, encoder, q, &rate_or)
    };
    if encoder == VideoEncoder::H265 && mp4_family(format) {
        out.extend(strings(&["-tag:v", "hvc1"]));
    }
    if let Some(fps) = settings.fps {
        out.extend(strings(&["-r", &fps.to_string()]));
    }
    out
}

fn software_video_codec(
    format: VideoFormat,
    encoder: VideoEncoder,
    q: Quality,
    rate_or: &dyn Fn(&[&str]) -> Vec<OsString>,
) -> Vec<OsString> {
    let qscale = q.pick("2", "5", "9");
    let mut out = match encoder {
        VideoEncoder::H264 => {
            let mut v = strings(&["-c:v", "libx264", "-preset", "faster"]);
            if format == VideoFormat::ThreeGp {
                v.extend(strings(&["-profile:v", "baseline"]));
            }
            v.extend(rate_or(&["-crf", q.pick("18", "23", "28")]));
            v
        }
        VideoEncoder::H265 => {
            let mut v = strings(&["-c:v", "libx265", "-preset", "fast"]);
            v.extend(rate_or(&["-crf", q.pick("22", "27", "31")]));
            v
        }
        VideoEncoder::Av1 => {
            let mut v = strings(&["-c:v", "libsvtav1", "-preset", "8"]);
            v.extend(rate_or(&["-crf", q.pick("28", "35", "42")]));
            v
        }
        VideoEncoder::Vp9 => {
            let mut v = strings(&[
                "-c:v",
                "libvpx-vp9",
                "-deadline",
                "good",
                "-cpu-used",
                "4",
                "-row-mt",
                "1",
            ]);
            v.extend(rate_or(&["-b:v", "0", "-crf", q.pick("24", "32", "40")]));
            v
        }
        VideoEncoder::Auto | VideoEncoder::Legacy => {
            let (codec, quality): (&str, &[&str]) = match format {
                VideoFormat::Avi => ("mpeg4", &["-q:v", qscale]),
                VideoFormat::Wmv => ("wmv2", &["-q:v", qscale]),
                VideoFormat::Mpg | VideoFormat::Vob => ("mpeg2video", &["-q:v", qscale]),
                VideoFormat::Ogv => ("libtheora", &["-q:v", q.pick("9", "7", "5")]),
                VideoFormat::Swf => ("flv", &["-q:v", qscale]),
                VideoFormat::Webp => (
                    "libwebp_anim",
                    &[
                        "-lossless",
                        "0",
                        "-q:v",
                        q.pick("85", "75", "60"),
                        "-loop",
                        "0",
                    ],
                ),
                VideoFormat::Gif => ("gif", &[]),
                _ => ("libx264", &["-crf", "23"]),
            };
            let mut v = strings(&["-c:v", codec]);
            v.extend(if quality.is_empty() {
                Vec::new()
            } else {
                rate_or(quality)
            });
            return v;
        }
    };
    out.extend(strings(&["-pix_fmt", "yuv420p"]));
    out
}

/// Audio bitrate: the user's override or the quality default.
fn audio_rate(opts: &Options, high: &str, medium: &str, low: &str) -> String {
    opts.audio.bitrate_kbps.map_or_else(
        || opts.quality.pick(high, medium, low).to_owned(),
        |k| format!("{}k", k.clamp(8, options::MAX_AUDIO_KBPS)),
    )
}

/// The sample rates an encoder takes, from low to high; empty when it takes all.
fn encoder_rates(encoder: &str) -> &'static [u32] {
    match encoder {
        "libopus" => &[8_000, 12_000, 16_000, 24_000, 48_000],
        "libmp3lame" => &[
            8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
        ],
        // MP2 takes lower rates too, but not with the bitrates used here.
        "mp2" | "ac3" => &[32_000, 44_100, 48_000],
        "wmav2" => &[8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000],
        "libopencore_amrnb" => &[8_000],
        _ => &[],
    }
}

/// The rate `encoder` takes that keeps what `wanted` asks for, or the next best.
fn fitting_rate(encoder: &str, wanted: u32) -> u32 {
    let rates = encoder_rates(encoder);
    let enough = rates.iter().find(|rate| **rate >= wanted);
    enough.or(rates.last()).copied().unwrap_or(wanted)
}

/// Sample-rate, channel, and volume flags from the advanced audio settings,
/// for the encoder that `codec` names (`-c:a NAME …`).
fn audio_tail(codec: &[OsString], opts: &Options) -> Vec<OsString> {
    let encoder = codec.get(1).and_then(|name| name.to_str());
    let mut out = Vec::new();
    // Shockwave Flash has one usual rate, which its flags already set.
    if let Some(rate) = opts.audio.sample_rate
        && !codec.iter().any(|flag| flag == "-ar")
    {
        let rate = fitting_rate(encoder.unwrap_or_default(), rate);
        out.extend(strings(&["-ar", &rate.to_string()]));
    }
    if let Some(n) = opts.audio.channels.count() {
        out.extend(strings(&["-ac", &n.to_string()]));
    }
    let gain = opts
        .audio
        .volume_db
        .clamp(-options::MAX_VOLUME_DB, options::MAX_VOLUME_DB);
    if gain.abs() >= 0.1 {
        out.extend(strings(&["-af", &format!("volume={gain:.1}dB")]));
    }
    out
}

/// Audio encoder flags that suit a video container.
fn audio_codec_for_video(format: VideoFormat, opts: &Options) -> Vec<OsString> {
    let br = audio_rate(opts, "192k", "160k", "128k");
    let mut out = match format {
        VideoFormat::Gif | VideoFormat::Webp => return strings(&["-an"]),
        VideoFormat::Webm => strings(&[
            "-c:a",
            "libopus",
            "-b:a",
            &audio_rate(opts, "160k", "128k", "96k"),
        ]),
        VideoFormat::Avi => strings(&["-c:a", "libmp3lame", "-b:a", &br]),
        VideoFormat::Swf => strings(&["-c:a", "libmp3lame", "-b:a", &br, "-ar", "44100"]),
        VideoFormat::Wmv => strings(&["-c:a", "wmav2", "-b:a", &br]),
        VideoFormat::Mpg => strings(&[
            "-c:a",
            "mp2",
            "-b:a",
            &audio_rate(opts, "256k", "192k", "160k"),
        ]),
        VideoFormat::Vob => strings(&[
            "-c:a",
            "ac3",
            "-b:a",
            &audio_rate(opts, "384k", "256k", "192k"),
        ]),
        VideoFormat::Ogv => strings(&[
            "-c:a",
            "libvorbis",
            "-q:a",
            opts.quality.pick("7", "5", "3"),
        ]),
        VideoFormat::ThreeGp => strings(&[
            "-c:a",
            "aac",
            "-b:a",
            &audio_rate(opts, "96k", "96k", "64k"),
            "-ac",
            "1",
        ]),
        _ => strings(&["-c:a", "aac", "-b:a", &br]),
    };
    out.extend(audio_tail(&out, opts));
    out
}

/// Encoder flags for an audio-only output.
fn audio_codec(format: AudioFormat, opts: &Options) -> Vec<OsString> {
    let br = audio_rate(opts, "256k", "192k", "128k");
    let mut out = match format {
        AudioFormat::Mp3 => strings(&[
            "-c:a",
            "libmp3lame",
            "-b:a",
            &audio_rate(opts, "320k", "192k", "128k"),
        ]),
        AudioFormat::Aac | AudioFormat::M4a | AudioFormat::Mka => {
            strings(&["-c:a", "aac", "-b:a", &br])
        }
        AudioFormat::M4r => strings(&["-c:a", "aac", "-b:a", &br, "-f", "ipod"]),
        AudioFormat::Flac => strings(&["-c:a", "flac"]),
        // APE is encoded from this WAV by Monkey's Audio afterwards.
        AudioFormat::Wav | AudioFormat::Ape => strings(&["-c:a", "pcm_s16le"]),
        AudioFormat::Aiff | AudioFormat::Caf | AudioFormat::Au => strings(&["-c:a", "pcm_s16be"]),
        AudioFormat::Alac => strings(&["-c:a", "alac"]),
        AudioFormat::Wv => strings(&["-c:a", "wavpack"]),
        AudioFormat::Ogg => strings(&[
            "-c:a",
            "libvorbis",
            "-q:a",
            opts.quality.pick("8", "6", "4"),
        ]),
        AudioFormat::Opus => strings(&[
            "-c:a",
            "libopus",
            "-b:a",
            &audio_rate(opts, "160k", "128k", "96k"),
        ]),
        AudioFormat::Wma => strings(&["-c:a", "wmav2", "-b:a", &br]),
        AudioFormat::Ac3 => strings(&[
            "-c:a",
            "ac3",
            "-b:a",
            &audio_rate(opts, "448k", "384k", "256k"),
        ]),
        AudioFormat::Mp2 => strings(&["-c:a", "mp2", "-b:a", &br]),
        AudioFormat::Mmf => strings(&["-c:a", "adpcm_yamaha", "-ar", "22050", "-ac", "1"]),
        AudioFormat::Amr => strings(&[
            "-c:a",
            "libopencore_amrnb",
            "-ar",
            "8000",
            "-ac",
            "1",
            "-b:a",
            "12.2k",
        ]),
    };
    out.extend(audio_tail(&out, opts));
    out
}

/// The video filter graph of a conversion: a linear chain, an optional
/// watermark overlay, and a format-specific tail.
struct VideoGraph {
    chain: Vec<String>,
    watermark: Option<(usize, Corner)>,
    tail: Option<String>,
}

impl VideoGraph {
    fn new(
        format: VideoFormat,
        opts: &Options,
        edit: &Edit,
        info: &MediaInfo,
        extra: &[String],
        watermark_input: Option<usize>,
    ) -> Self {
        let mut chain: Vec<String> = Vec::new();
        if !format.is_animation() {
            chain.extend(even_filter(info));
        }
        chain.extend(edit.crop.map(crop_filter));
        chain.extend(edit.rotation.map(|r| r.video_filter().to_owned()));
        chain.extend(extra.iter().cloned());
        if let Some(subs) = &edit.subtitle {
            chain.push(format!(
                "subtitles=filename={}",
                escape_filter_value(&subs.to_string_lossy())
            ));
        }
        let height = match (opts.resolution.max_height(), format.is_animation()) {
            (Some(h), _) => Some(h),
            (None, true) => Some(ANIMATION_HEIGHT),
            (None, false) => None,
        };
        chain.extend(height.map(scale_filter));
        let fps = opts.video.fps.unwrap_or(opts.quality.pick(15, 12, 10));
        let tail = match format {
            VideoFormat::Gif => Some(format!(
                "fps={fps},split[pa][pb];[pa]palettegen=stats_mode=diff[pp];[pb][pp]paletteuse=dither=bayer"
            )),
            VideoFormat::Webp => Some(format!("fps={fps}")),
            _ if uses_vaapi(format, opts) => Some("format=nv12,hwupload".to_owned()),
            _ => None,
        };
        let watermark =
            watermark_input.map(|i| (i, edit.watermark_corner.unwrap_or(Corner::BottomRight)));
        Self {
            chain,
            watermark,
            tail,
        }
    }

    fn args(self) -> Vec<OsString> {
        let Some((index, corner)) = self.watermark else {
            let all: Vec<String> = self.chain.into_iter().chain(self.tail).collect();
            return if all.is_empty() {
                Vec::new()
            } else {
                strings(&["-vf", &all.join(",")])
            };
        };
        let pre = if self.chain.is_empty() {
            "null".to_owned()
        } else {
            self.chain.join(",")
        };
        let mut graph = format!(
            "[0:v:0]{pre}[base];[{index}:v]format=rgba[wm];[base][wm]overlay={}",
            corner.overlay_position()
        );
        if let Some(tail) = self.tail {
            graph.push_str(&format!("[ov];[ov]{tail}"));
        }
        graph.push_str("[v]");
        strings(&["-filter_complex", &graph, "-map", "[v]", "-map", "0:a:0?"])
    }
}

/// Full encode flags (filters + video + audio + container tweaks).
fn video_encode(
    format: VideoFormat,
    opts: &Options,
    edit: &Edit,
    info: &MediaInfo,
    extra: &[String],
    watermark_input: Option<usize>,
) -> Vec<OsString> {
    let mut out = VideoGraph::new(format, opts, edit, info, extra, watermark_input).args();
    out.extend(video_codec(format, opts));
    out.extend(audio_codec_for_video(format, opts));
    if mp4_family(format) {
        out.extend(strings(&["-movflags", "+faststart"]));
    }
    out
}

fn require_count(inputs: &[Input], needed: usize, exact: bool) -> Result<(), PlanError> {
    let got = inputs.len();
    if got < needed || (exact && got != needed) {
        return Err(PlanError::WrongInputCount { needed, got });
    }
    Ok(())
}

fn single(inputs: &[Input]) -> Result<&Input, PlanError> {
    require_count(inputs, 1, true)?;
    Ok(&inputs[0])
}

fn with_video(input: &Input) -> Result<&Input, PlanError> {
    if input.info.has_video {
        Ok(input)
    } else {
        Err(PlanError::NoVideoStream)
    }
}

fn with_audio(input: &Input) -> Result<&Input, PlanError> {
    if input.info.has_audio {
        Ok(input)
    } else {
        Err(PlanError::NoAudioStream)
    }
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

/// Splits a speed factor into `atempo` stages, each within ffmpeg's 0.5–2.0 range.
pub fn atempo_chain(speed: f64) -> String {
    let mut remaining = speed.clamp(f64::from(options::MIN_SPEED), f64::from(options::MAX_SPEED));
    if !remaining.is_finite() || remaining <= 0.0 {
        remaining = 1.0;
    }
    let mut stages = Vec::new();
    while remaining > 2.0 {
        stages.push(2.0);
        remaining /= 2.0;
    }
    while remaining < 0.5 {
        stages.push(0.5);
        remaining /= 0.5;
    }
    stages.push(remaining);
    stages
        .iter()
        .map(|s| format!("atempo={s}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Video bitrate (bits/s) needed to hit a file size, if achievable.
pub fn target_video_bps(target_mb: u32, duration_s: f64, has_audio: bool) -> Option<f64> {
    if duration_s <= 0.0 {
        return None;
    }
    let total_bps = f64::from(target_mb) * BITS_PER_MB * CONTAINER_HEADROOM / duration_s;
    let audio = if has_audio { COMPRESS_AUDIO_BPS } else { 0.0 };
    let video = total_bps - audio;
    (video >= MIN_VIDEO_BPS).then_some(video)
}

/// Validates an [`Edit`], ensuring clip times, crop areas and file paths are valid.
pub fn validate_edit(edit: &Edit, duration: Option<f64>) -> Result<(), PlanError> {
    let parse = |text: &str| {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.len() > 32 || trimmed.chars().any(|c| c.is_control()) {
            return Err(PlanError::BadTimestamp(trimmed.to_owned()));
        }
        parse_timestamp(trimmed).map_err(|()| PlanError::BadTimestamp(trimmed.to_owned()))
    };
    let start = parse(&edit.trim_start)?.unwrap_or(0.0);
    let end = parse(&edit.trim_end)?;
    if duration.is_some_and(|d| start >= d) {
        return Err(PlanError::EmptyTrimWindow);
    }
    let stop = end.or(duration);
    if stop.is_some_and(|stop| stop <= start) {
        return Err(PlanError::EmptyTrimWindow);
    }
    if let Some(crop) = edit.crop
        && (crop.w < 2 || crop.h < 2)
    {
        return Err(PlanError::InvalidRect);
    }
    if let Some(sub) = &edit.subtitle {
        let s = sub.to_string_lossy();
        if s.is_empty() || s.contains('\0') || s.chars().any(|c| c.is_control()) {
            return Err(PlanError::NoSubtitleFile);
        }
    }
    if let Some(wm) = &edit.watermark {
        let s = wm.to_string_lossy();
        if s.is_empty() || s.contains('\0') || s.chars().any(|c| c.is_control()) {
            return Err(PlanError::InvalidWatermark);
        }
    }
    Ok(())
}

/// Validates [`Options`] for the given [`Tool`], including the shared edit settings.
/// Returns a [`PlanError`] for invalid values. Audio recording requires a sound
/// source selection and an MP3, WAV, FLAC, OGG, Opus, or M4A output format.
pub fn validate_options(opts: &Options, tool: Tool) -> Result<(), PlanError> {
    if matches!(tool, Tool::RemoveImageMetadata | Tool::MediaInfo) {
        return Ok(());
    }
    opts.edit.validate(None)?;
    media_tools::validate(tool, &opts.media_tools)?;
    match tool {
        Tool::Slideshow => {
            if !opts.slide_duration.is_finite() || !(1.0..=60.0).contains(&opts.slide_duration) {
                return Err(PlanError::InvalidValue(
                    tr("slideshow.photo_duration").to_owned(),
                ));
            }
            if !opts.slide_transition_duration.is_finite()
                || !(0.1..=5.0).contains(&opts.slide_transition_duration)
            {
                return Err(PlanError::InvalidValue(
                    tr("slideshow.transition_duration").to_owned(),
                ));
            }
        }
        Tool::Crop => {
            let rect = opts.edit.crop.ok_or(PlanError::NoCropArea)?;
            if rect.w < 2 || rect.h < 2 {
                return Err(PlanError::InvalidRect);
            }
        }
        Tool::Delogo => {
            if opts.delogo.w < 2 || opts.delogo.h < 2 {
                return Err(PlanError::InvalidRect);
            }
        }
        Tool::AddSubtitles if !opts.edit.match_subtitles => {
            let sub = opts
                .edit
                .subtitle
                .as_ref()
                .ok_or(PlanError::NoSubtitleFile)?;
            let s = sub.to_string_lossy();
            if s.is_empty() || s.contains('\0') || s.chars().any(|c| c.is_control()) {
                return Err(PlanError::NoSubtitleFile);
            }
        }
        Tool::Split => {
            if opts.split_by_parts {
                if opts.split_parts < 2 || opts.split_parts > options::MAX_SPLIT_PARTS {
                    return Err(PlanError::InvalidValue(tr("option.parts").to_owned()));
                }
            } else if !opts.split_secs.is_finite()
                || opts.split_secs < options::MIN_SPLIT_SECS
                || opts.split_secs > 86_400.0
            {
                return Err(PlanError::InvalidValue(
                    tr("option.segment_length").to_owned(),
                ));
            }
        }
        Tool::Speed => {
            if !opts.speed.is_finite()
                || opts.speed < options::MIN_SPEED
                || opts.speed > options::MAX_SPEED
            {
                return Err(PlanError::InvalidValue(tr("option.speed").to_owned()));
            }
        }
        Tool::Compress => {
            if opts.target_size_mb < options::MIN_TARGET_MB
                || opts.target_size_mb > options::MAX_TARGET_MB
            {
                return Err(PlanError::TargetTooSmall);
            }
        }
        Tool::Rotate if opts.orientation.is_unchanged() => return Err(PlanError::NoRotation),
        Tool::ExtractFrames => match opts.frame_mode {
            FrameMode::Interval
                if !opts.frame_interval_s.is_finite()
                    || opts.frame_interval_s < options::MIN_FRAME_INTERVAL_S
                    || opts.frame_interval_s > options::MAX_FRAME_INTERVAL_S =>
            {
                return Err(PlanError::InvalidValue(tr("option.interval").to_owned()));
            }
            FrameMode::Times
                if opts.frame_times.is_empty()
                    || opts.frame_times.len() > options::MAX_FRAME_TIMES =>
            {
                return Err(PlanError::NoFrameTimes);
            }
            _ => {}
        },
        Tool::Volume => {
            if !opts.audio.volume_db.is_finite()
                || opts.audio.volume_db < -options::MAX_VOLUME_DB
                || opts.audio.volume_db > options::MAX_VOLUME_DB
            {
                return Err(PlanError::InvalidValue(tr("option.volume").to_owned()));
            }
        }
        Tool::PdfToImages => {
            if opts.pdf_dpi < options::MIN_PDF_DPI || opts.pdf_dpi > options::MAX_PDF_DPI {
                return Err(PlanError::InvalidValue(tr("option.dpi").to_owned()));
            }
        }
        Tool::IsoToCso => {
            if opts.cso_level == 0 || opts.cso_level > options::MAX_CSO_LEVEL {
                return Err(PlanError::InvalidValue(tr("option.compression").to_owned()));
            }
        }
        Tool::RecordAudio => {
            if !matches!(
                opts.sound_format,
                AudioFormat::Mp3
                    | AudioFormat::Wav
                    | AudioFormat::Flac
                    | AudioFormat::Ogg
                    | AudioFormat::Opus
                    | AudioFormat::M4a
            ) {
                return Err(PlanError::InvalidValue(
                    tr("option.output_format").to_owned(),
                ));
            }
            if opts.sound_record.audio == options::RecordAudio::None {
                return Err(PlanError::InvalidValue(tr("record.no_audio").to_owned()));
            }
        }
        Tool::Record => {
            let rec = &opts.record;
            if rec.fps == 0 || rec.fps > options::MAX_RECORD_FPS {
                return Err(PlanError::InvalidValue(tr("option.fps").to_owned()));
            }
            check_region(rec.area, rec.region)?;
        }
        Tool::Screenshot => {
            let shot = &opts.screenshot;
            if shot.delay_s > options::MAX_SHOT_DELAY_S {
                return Err(PlanError::InvalidValue(tr("shot.delay").to_owned()));
            }
            // On Wayland a custom area is drawn in the system's dialog instead.
            if !crate::capture::system_picks_area() {
                check_region(shot.area, shot.region)?;
            }
        }
        _ => {}
    }
    if let Some(fps) = opts.video.fps
        && (fps == 0 || fps > 240)
    {
        return Err(PlanError::InvalidValue(tr("option.fps").to_owned()));
    }
    if let Some(bitrate) = opts.video.bitrate_kbps
        && (bitrate == 0 || bitrate > options::MAX_VIDEO_KBPS)
    {
        return Err(PlanError::InvalidValue(
            tr("option.video_bitrate").to_owned(),
        ));
    }
    if let Some(bitrate) = opts.audio.bitrate_kbps
        && (bitrate == 0 || bitrate > options::MAX_AUDIO_KBPS)
    {
        return Err(PlanError::InvalidValue(
            tr("option.audio_bitrate").to_owned(),
        ));
    }
    if opts.name_tag.len() > options::MAX_NAME_TAG_LEN
        || opts.name_tag.chars().any(|c| c.is_control())
    {
        return Err(PlanError::InvalidValue(tr("settings.name_tag").to_owned()));
    }
    if opts.iso_label.len() > 32 || opts.iso_label.chars().any(|c| c.is_control()) {
        return Err(PlanError::InvalidValue(
            tr("option.volume_label").to_owned(),
        ));
    }
    if tool == Tool::Download {
        crate::download::validate(&opts.download)
            .map_err(|key| PlanError::InvalidValue(tr(key).to_owned()))?;
    }
    if opts.download.subtitle_langs.len() > options::MAX_SUBTITLE_LANGS_LEN
        || opts.download.subtitle_langs.chars().any(|c| c.is_control())
    {
        return Err(PlanError::InvalidValue(
            tr("download.subtitles_label").to_owned(),
        ));
    }
    if let Some(limit) = opts.download.rate_limit_kbps
        && (limit == 0 || limit > options::MAX_RATE_LIMIT_KBPS)
    {
        return Err(PlanError::InvalidValue(
            tr("download.speed_label").to_owned(),
        ));
    }
    Ok(())
}

/// Saves frames as images: one every few seconds or every frame (of the
/// clip window, if set), or one at each chosen moment.
fn extract_frames(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    let ext = opts.frame_format.ext();
    let quality = ["-q:v", "2"];
    if opts.frame_mode == FrameMode::Times {
        // One input per moment, each seeked straight to it: fast and exact.
        let duration = input.info.duration_s.unwrap_or(f64::INFINITY);
        let times: Vec<f64> = opts
            .frame_times
            .iter()
            .copied()
            .filter(|t| *t < duration)
            .collect();
        if times.is_empty() {
            return Err(PlanError::NoFrameTimes);
        }
        let mut args = base();
        for t in &times {
            args = args.flag("-ss", format!("{t:.3}")).input(&input.path);
        }
        for (i, t) in times.iter().enumerate() {
            args = args
                .flag("-map", format!("{i}:v:0"))
                .flag("-frames:v", "1")
                .extend(strings(&quality))
                .output_more(&output.join(format!("frame_{}.{ext}", time_name(*t))));
        }
        return Ok(args.output_done().expect(None));
    }
    let mut args = base();
    let mut expected = input.info.duration_s;
    if opts.edit.has_trim() {
        let (start, end) = trim_window(&opts.edit, input.info.duration_s)?;
        args = args.flag("-ss", format!("{start:.3}"));
        if let Some(end) = end {
            args = args.flag("-t", format!("{:.3}", end - start));
        }
        expected = end.or(expected).map(|e| e - start);
    }
    args = args.input(&input.path);
    args = match opts.frame_mode {
        FrameMode::All => args.flag("-fps_mode", "passthrough"),
        _ => {
            let interval = opts
                .frame_interval_s
                .clamp(options::MIN_FRAME_INTERVAL_S, options::MAX_FRAME_INTERVAL_S);
            args.flag("-vf", format!("fps=1/{interval}"))
        }
    };
    Ok(args
        .extend(strings(&quality))
        .output(&output.join(format!("frame_%05d.{ext}")))
        .expect(expected))
}

/// A moment as a file-name part that sorts in order: `00m10.500s`, `1h02m05.000s`.
fn time_name(secs: f64) -> String {
    let millis = (secs.max(0.0) * 1000.0).round() as u64;
    let (s, ms) = (millis / 1000, millis % 1000);
    let minutes = format!("{:02}m{:02}.{ms:03}s", s / 60 % 60, s % 60);
    if s >= 3600 {
        format!("{}h{minutes}", s / 3600)
    } else {
        minutes
    }
}

/// Parses a clip window; `end` is `None` when it runs to the end of the file.
fn trim_window(edit: &Edit, duration: Option<f64>) -> Result<(f64, Option<f64>), PlanError> {
    edit.validate(duration)?;
    let start = parse_timestamp(&edit.trim_start)
        .map_err(|()| PlanError::BadTimestamp(edit.trim_start.trim().to_owned()))?
        .unwrap_or(0.0);
    let end = parse_timestamp(&edit.trim_end)
        .map_err(|()| PlanError::BadTimestamp(edit.trim_end.trim().to_owned()))?;
    Ok((start, end))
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

/// Maps the tracks of `input` that a copy can keep. Cameras and phones add data
/// tracks (a clock, movement) that no container takes from another one.
fn copied_tracks(args: Args, input: &Input, output: &Path) -> Args {
    let args = args.flag("-map", "0").flag("-map", "-0:d?");
    let args = args.switch("-ignore_unknown").flag("-c", "copy");
    if !output.extension().is_some_and(|ext| ext == "mkv") {
        return args;
    }
    // Matroska has no place for the subtitles of MP4, so they become SRT.
    let subtitles = input.info.streams.iter().filter(|s| s.kind == "subtitle");
    subtitles
        .enumerate()
        .filter(|(_, stream)| stream.codec.as_deref() == Some("mov_text"))
        .fold(args, |args, (n, _)| args.flag(&format!("-c:s:{n}"), "srt"))
}

/// Encodes the sound again through `filter`, with everything else copied.
fn with_audio_filter(input: &Input, output: &Path, filter: String) -> Plan {
    let mut args = base().input(&input.path).flag("-af", filter);
    // Otherwise ffmpeg picks the container's usual encoder; for 3GP that is a
    // telephone one that takes no other sound.
    if same_format(output) == VideoFormat::ThreeGp {
        args = args.flag("-c:a", "aac");
    }
    args.flag("-c:v", "copy")
        .output(output)
        .expect(input.info.duration_s)
}

fn shortest(inputs: &[Input]) -> Option<f64> {
    inputs
        .iter()
        .filter_map(|i| i.info.duration_s)
        .reduce(f64::min)
}

fn longest(inputs: &[Input]) -> Option<f64> {
    inputs
        .iter()
        .filter_map(|i| i.info.duration_s)
        .reduce(f64::max)
}

fn total_duration(inputs: &[Input]) -> Option<f64> {
    inputs.iter().map(|i| i.info.duration_s).sum()
}

fn trim(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    let (start, end) = trim_window(&opts.edit, input.info.duration_s)?;
    let mut args = base().flag("-ss", format!("{start:.3}"));
    if let Some(end) = end {
        args = args.flag("-to", format!("{end:.3}"));
    }
    args = args.input(&input.path);
    args = if opts.stream_copy {
        copied_tracks(args, input, output).flag("-avoid_negative_ts", "make_zero")
    } else if input.info.has_video {
        args.extend(video_encode(
            same_format(&input.path),
            opts,
            &Edit::default(),
            &input.info,
            &[],
            None,
        ))
    } else {
        args
    };
    let expected = end.or(input.info.duration_s).map(|stop| stop - start);
    Ok(args.output(output).expect(expected))
}

/// Encodes a video again, in its own format, through one more filter.
fn with_video_filter(input: &Input, output: &Path, opts: &Options, filter: String) -> Plan {
    let format = same_format(&input.path);
    let none = Edit::default();
    base()
        .input(&input.path)
        .extend(video_encode(
            format,
            opts,
            &none,
            &input.info,
            &[filter],
            None,
        ))
        .output(output)
        .expect(input.info.duration_s)
}

fn compress(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    let duration = input.info.duration_s.ok_or(PlanError::UnknownDuration)?;
    let target = opts
        .target_size_mb
        .clamp(options::MIN_TARGET_MB, options::MAX_TARGET_MB);
    let bps = target_video_bps(target, duration, input.info.has_audio)
        .ok_or(PlanError::TargetTooSmall)?;
    let mut args = base().input(&input.path);
    let mut filters: Vec<String> = even_filter(&input.info).into_iter().collect();
    filters.extend(opts.resolution.max_height().map(scale_filter));
    if !filters.is_empty() {
        args = args.flag("-vf", filters.join(","));
    }
    let rate = |factor: f64| format!("{}", (bps * factor) as u64);
    Ok(args
        .extend(strings(&[
            "-c:v",
            "libx264",
            "-preset",
            "faster",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            &rate(1.0),
            "-maxrate",
            &rate(1.3),
            "-bufsize",
            &rate(2.0),
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            "-movflags",
            "+faststart",
        ]))
        .output(output)
        .expect(Some(duration)))
}

fn speed(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    let factor = f64::from(opts.speed.clamp(options::MIN_SPEED, options::MAX_SPEED));
    let mut args = base().input(&input.path);
    if input.info.has_audio {
        args = args.flag("-filter:a", atempo_chain(factor));
    }
    if input.info.has_video {
        let setpts = format!("setpts=PTS/{factor}");
        // The atempo filter above is the only audio filter allowed on this stream.
        let mut no_gain = opts.clone();
        no_gain.audio.volume_db = 0.0;
        args = args.extend(video_encode(
            same_format(&input.path),
            &no_gain,
            &Edit::default(),
            &input.info,
            &[setpts],
            None,
        ));
    }
    let expected = input.info.duration_s.map(|d| d / factor);
    Ok(args.output(output).expect(expected))
}

fn split(input: &Input, output_dir: &Path, opts: &Options) -> Result<Plan, PlanError> {
    let duration = input.info.duration_s.ok_or(PlanError::UnknownDuration)?;
    let segment = if opts.split_by_parts {
        let parts = opts.split_parts.clamp(2, options::MAX_SPLIT_PARTS);
        duration / f64::from(parts)
    } else {
        f64::from(opts.split_secs)
    }
    .max(f64::from(options::MIN_SPLIT_SECS));
    let pattern = output_dir.join(format!("part_%03d.{}", copy_container_ext(&input.path)));
    Ok(copied_tracks(base().input(&input.path), input, &pattern)
        .flag("-f", "segment")
        .flag("-segment_time", format!("{segment:.3}"))
        .flag("-reset_timestamps", "1")
        .output(&pattern)
        .expect(Some(duration)))
}

/// Still images are looped; animated GIFs are treated as video clips.
fn slide_is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"]
                .contains(&ext.to_ascii_lowercase().as_str())
        })
}

/// Builds an MP4 slideshow in input order, looping photos and retaining clip audio.
/// Transition overlaps are limited by adjacent durations and aligned to frames;
/// missing audio is filled with silence when another clip has audio.
fn slideshow(inputs: &[Input], output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    require_count(inputs, 1, false)?;
    validate_options(opts, Tool::Slideshow)?;
    inputs.iter().try_for_each(|i| with_video(i).map(drop))?;
    // Frame-aligned lengths make the xfade offsets and audio overlaps agree.
    let durations = inputs
        .iter()
        .map(|input| {
            let seconds = if slide_is_photo(&input.path) {
                f64::from(opts.slide_duration)
            } else {
                input.info.duration_s.ok_or(PlanError::UnknownDuration)?
            };
            if !seconds.is_finite() || seconds < 2.0 / f64::from(JOIN_FPS) {
                return Err(PlanError::UnknownDuration);
            }
            Ok((seconds * f64::from(JOIN_FPS)).floor() / f64::from(JOIN_FPS))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let with_audio = inputs
        .iter()
        .any(|i| i.info.has_audio && !slide_is_photo(&i.path));
    let mut args = base().flag("-filter_complex_threads", "1");
    let mut graph = String::new();
    for (i, input) in inputs.iter().enumerate() {
        if slide_is_photo(&input.path) {
            args = args
                .flag("-loop", "1")
                .flag("-framerate", "30")
                .input(&input.path);
        } else {
            args = args.input(&input.path);
        }
        let d = durations[i];
        graph.push_str(&format!("[{i}:v:0]scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={JOIN_FPS},trim=duration={d:.6},settb=1/{JOIN_FPS},setpts=PTS-STARTPTS,format=yuv420p[v{i}];"));
        if with_audio {
            if input.info.has_audio && !slide_is_photo(&input.path) {
                graph.push_str(&format!("[{i}:a:0]aresample={JOIN_SAMPLE_RATE},aformat=sample_fmts=fltp:channel_layouts=stereo,apad,atrim=duration={d:.6},asetpts=PTS-STARTPTS[a{i}];"));
            } else {
                graph.push_str(&format!("anullsrc=r={JOIN_SAMPLE_RATE}:cl=stereo,atrim=duration={d:.6},asetpts=PTS-STARTPTS[a{i}];"));
            }
        }
    }
    let mut elapsed = durations[0];
    let mut video = "v0".to_owned();
    let mut audio = "a0".to_owned();
    let choices = ["fade", "slideleft", "slideright", "slideup", "slidedown"];
    let mut seed = opts.slide_random_seed;
    for i in 1..inputs.len() {
        let next_video = format!("outv{i}");
        let next_audio = format!("outa{i}");
        if opts.slide_transition == SlideTransition::Cut {
            graph.push_str(&format!("[{video}][v{i}]concat=n=2:v=1:a=0[{next_video}];"));
            if with_audio {
                graph.push_str(&format!("[{audio}][a{i}]concat=n=2:v=0:a=1[{next_audio}];"));
            }
            elapsed += durations[i];
        } else {
            let overlap = ((f64::from(opts.slide_transition_duration)
                .min(durations[i - 1] / 2.0)
                .min(durations[i] / 2.0)
                * f64::from(JOIN_FPS))
            .floor()
            .max(1.0))
                / f64::from(JOIN_FPS);
            let transition = match opts.slide_transition {
                SlideTransition::Fade => "fade",
                SlideTransition::SlideLeft => "slideleft",
                SlideTransition::SlideRight => "slideright",
                SlideTransition::SlideUp => "slideup",
                SlideTransition::SlideDown => "slidedown",
                SlideTransition::Random => {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    choices[((seed >> 32) as usize) % choices.len()]
                }
                SlideTransition::Cut => unreachable!(),
            };
            let offset = elapsed - overlap;
            graph.push_str(&format!("[{video}][v{i}]xfade=transition={transition}:duration={overlap:.6}:offset={offset:.6}[{next_video}];"));
            if with_audio {
                graph.push_str(&format!(
                    "[{audio}][a{i}]acrossfade=d={overlap:.6}[{next_audio}];"
                ));
            }
            elapsed += durations[i] - overlap;
        }
        video = next_video;
        audio = next_audio;
    }
    graph.pop(); // trailing semicolon
    args = args
        .flag("-filter_complex", graph)
        .flag("-map", format!("[{video}]"));
    if with_audio {
        args = args.flag("-map", format!("[{audio}]"));
    }
    // The slideshow always outputs standard H.264 at its normalized frame rate.
    let mut encode_opts = opts.clone();
    encode_opts.video = Default::default();
    Ok(args
        .extend(video_codec(VideoFormat::Mp4, &encode_opts))
        .extend(if with_audio {
            audio_codec_for_video(VideoFormat::Mp4, &encode_opts)
        } else {
            strings(&["-an"])
        })
        .extend(strings(&["-movflags", "+faststart"]))
        .output(output)
        .expect(Some(elapsed)))
}

fn join_video(inputs: &[Input], output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    require_count(inputs, 2, false)?;
    inputs.iter().try_for_each(|i| with_video(i).map(drop))?;
    let with_audio = inputs.iter().any(|i| i.info.has_audio);
    let first = &inputs[0].info;
    let (src_w, src_h) = match (first.width, first.height) {
        (Some(w), Some(h)) => (w, h),
        _ => FALLBACK_SIZE,
    };
    let height = opts
        .resolution
        .max_height()
        .map_or(src_h, |cap| cap.min(src_h));
    let width = (u64::from(src_w) * u64::from(height) / u64::from(src_h.max(1))) as u32;
    let (w, h) = (width & !1, height & !1);

    let mut graph = String::new();
    let mut pads = String::new();
    for (i, input) in inputs.iter().enumerate() {
        graph.push_str(&format!(
            "[{i}:v:0]scale={w}:{h}:force_original_aspect_ratio=decrease,\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={JOIN_FPS},format=yuv420p[v{i}];"
        ));
        pads.push_str(&format!("[v{i}]"));
        if with_audio {
            // A clip without sound is silent for as long as it lasts.
            let sound = if input.info.has_audio {
                format!("[{i}:a:0]aresample={JOIN_SAMPLE_RATE},aformat=channel_layouts=stereo")
            } else {
                let secs = input.info.duration_s.ok_or(PlanError::UnknownDuration)?;
                format!("anullsrc=r={JOIN_SAMPLE_RATE}:cl=stereo,atrim=duration={secs:.6}")
            };
            graph.push_str(&format!("{sound}[a{i}];"));
            pads.push_str(&format!("[a{i}]"));
        }
    }
    let n = inputs.len();
    let a = u8::from(with_audio);
    graph.push_str(&format!("{pads}concat=n={n}:v=1:a={a}[v]"));
    if with_audio {
        graph.push_str("[a]");
    }

    let mut args = inputs.iter().fold(base(), |args, i| args.input(&i.path));
    args = args.flag("-filter_complex", graph).flag("-map", "[v]");
    if with_audio {
        args = args.flag("-map", "[a]");
    }
    let format = VideoFormat::Mp4;
    Ok(args
        .extend(video_codec(format, opts))
        .extend(if with_audio {
            audio_codec_for_video(format, opts)
        } else {
            strings(&["-an"])
        })
        .extend(strings(&["-movflags", "+faststart"]))
        .output(output)
        .expect(total_duration(inputs)))
}

fn normalized_audio_inputs(inputs: &[Input]) -> Result<String, PlanError> {
    inputs.iter().try_for_each(|i| with_audio(i).map(drop))?;
    Ok((0..inputs.len())
        .map(|i| {
            format!("[{i}:a:0]aresample={JOIN_SAMPLE_RATE},aformat=channel_layouts=stereo[a{i}];")
        })
        .collect())
}

/// The outputs of [`normalized_audio_inputs`]: `[a0][a1]…`.
fn audio_pads(count: usize) -> String {
    (0..count).map(|i| format!("[a{i}]")).collect()
}

/// Shared input, codec and output setup for concatenated or mixed audio.
fn audio_graph(
    inputs: &[Input],
    output: &Path,
    opts: &Options,
    graph: String,
    expected: Option<f64>,
) -> Plan {
    inputs
        .iter()
        .fold(base(), |args, i| args.input(&i.path))
        .flag("-filter_complex", graph)
        .flag("-map", "[a]")
        .extend(audio_codec(opts.join_audio_format, opts))
        .output(output)
        .expect(expected)
}

fn join_audio(inputs: &[Input], output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    require_count(inputs, 2, false)?;
    let mut graph = normalized_audio_inputs(inputs)?;
    let pads = audio_pads(inputs.len());
    graph.push_str(&format!("{pads}concat=n={}:v=0:a=1[a]", inputs.len()));
    Ok(audio_graph(
        inputs,
        output,
        opts,
        graph,
        total_duration(inputs),
    ))
}

fn audio_mix(inputs: &[Input], output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    require_count(inputs, 2, false)?;
    let mut graph = normalized_audio_inputs(inputs)?;
    let pads = audio_pads(inputs.len());
    graph.push_str(&format!(
        "{pads}amix=inputs={}:duration=longest:normalize=0[a]",
        inputs.len()
    ));
    Ok(audio_graph(inputs, output, opts, graph, longest(inputs)))
}

fn video_mix(inputs: &[Input], output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    require_count(inputs, 2, true)?;
    let (a, b) = (with_video(&inputs[0])?, with_video(&inputs[1])?);
    let dim = |pick: fn(&MediaInfo) -> Option<u32>, fallback: u32| {
        let smallest = pick(&a.info)
            .unwrap_or(fallback)
            .min(pick(&b.info).unwrap_or(fallback));
        opts.resolution
            .max_height()
            .map_or(smallest, |cap| cap.min(smallest))
            & !1
    };
    let graph = match opts.mix_layout {
        MixLayout::SideBySide => {
            let h = dim(|i| i.height, FALLBACK_SIZE.1);
            format!(
                "[0:v]scale=-2:{h},setsar=1[l];[1:v]scale=-2:{h},setsar=1[r];[l][r]hstack=inputs=2:shortest=1[v]"
            )
        }
        MixLayout::TopBottom => {
            let w = dim(|i| i.width, FALLBACK_SIZE.0);
            format!(
                "[0:v]scale={w}:-2,setsar=1[t];[1:v]scale={w}:-2,setsar=1[b];[t][b]vstack=inputs=2:shortest=1[v]"
            )
        }
        MixLayout::PictureInPicture => {
            format!(
                "[1:v]scale=trunc(iw/8)*2:-2[s];[0:v]{EVEN_SIZE}[m];[m][s]overlay=W-w-16:H-h-16:shortest=1[v]"
            )
        }
    };
    let format = VideoFormat::Mp4;
    Ok(base()
        .input(&a.path)
        .input(&b.path)
        .flag("-filter_complex", graph)
        .flag("-map", "[v]")
        .flag("-map", "0:a:0?")
        .extend(video_codec(format, opts))
        .extend(audio_codec_for_video(format, opts))
        .extend(strings(&["-movflags", "+faststart"]))
        .output(output)
        .expect(shortest(inputs)))
}

/// libdvdnav wants the disc root, not its `VIDEO_TS` folder.
pub fn dvd_root(path: &Path) -> PathBuf {
    let is_video_ts = path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("VIDEO_TS"));
    match path.parent() {
        Some(parent) if is_video_ts => parent.to_path_buf(),
        _ => path.to_path_buf(),
    }
}

/// Scales into a box without upscaling, keeping both sides even.
fn fit_filter(max_width: u32, max_height: u32) -> String {
    format!(
        "scale='min({max_width},iw)':'min({max_height},ih)':force_original_aspect_ratio=decrease,\
         scale=trunc(iw/2)*2:trunc(ih/2)*2"
    )
}

/// MP4 tuned for a device: size box, H.264 profile/level, bitrate and frame-rate caps.
fn to_device(
    device: Device,
    input: &Input,
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
    let profile = device.profile();
    let edit = &opts.edit;
    if let Some(rect) = edit.crop {
        check_rect(rect, &input.info)?;
    }
    let (args, expected, wm) = conversion_inputs(input, edit, opts)?;
    // The device box replaces the resolution choice.
    let mut boxed = opts.clone();
    boxed.resolution = options::Resolution::Original;
    let filters = VideoGraph::new(
        VideoFormat::Mp4,
        &boxed,
        edit,
        &input.info,
        &[fit_filter(profile.max_width, profile.max_height)],
        wm,
    )
    .args();
    let kbps = profile.max_kbps;
    let mut codec = strings(&[
        "-c:v",
        "libx264",
        "-preset",
        "faster",
        "-profile:v",
        profile.profile,
        "-level",
        profile.level,
        "-crf",
        opts.quality.pick("19", "23", "27"),
        "-maxrate",
        &format!("{kbps}k"),
        "-bufsize",
        &format!("{}k", kbps * 2),
        "-pix_fmt",
        "yuv420p",
    ]);
    if let (Some(cap), Some(fps)) = (profile.max_fps, input.info.fps)
        && fps > f64::from(cap) + 0.5
    {
        codec.extend(strings(&["-r", &cap.to_string()]));
    }
    let audio = format!("{}k", profile.audio_kbps);
    Ok(args
        .extend(filters)
        .extend(codec)
        .extend(strings(&[
            "-c:a",
            "aac",
            "-b:a",
            &audio,
            "-ac",
            "2",
            "-movflags",
            "+faststart",
        ]))
        .output(output)
        .expect(expected))
}

fn dvd(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
    let mut args = base().flag("-f", DVD_DEMUXER);
    if opts.dvd_title > 0 {
        args = args.flag("-title", opts.dvd_title.to_string());
    }
    let format = opts.disc_video_format;
    Ok(args
        .flag("-i", input_url(&dvd_root(&input.path), Some(DVD_DEMUXER)))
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

/// One audio-CD track as a standalone file.
pub fn cd_track(device: &Path, track: (f64, f64), output: &Path, opts: &Options) -> Plan {
    let (start, end) = track;
    base()
        .flag("-f", CD_DEMUXER)
        .flag("-ss", format!("{start:.3}"))
        .flag("-to", format!("{end:.3}"))
        .flag("-i", input_url(device, Some(CD_DEMUXER)))
        .switch("-vn")
        .extend(audio_codec(opts.cd_audio_format, opts))
        .output(output)
        .expect(Some(end - start))
}

/// Builds an ffmpeg plan to record live audio without screen capture.
///
/// `sounds` contains ffmpeg input format and device pairs. Multiple inputs are
/// mixed for the duration of the longest input. The plan stops by asking ffmpeg
/// to quit so it can finalize the output; this function does not run the plan.
pub fn record_audio(output: &Path, opts: &Options, sounds: &[(&str, String)]) -> Plan {
    let mut args = base();
    args.0.retain(|a| a != "-nostdin");
    for (format, device) in sounds {
        args = args
            .flag("-thread_queue_size", "1024")
            .flag("-f", *format)
            .flag("-i", device.as_str());
    }
    if sounds.len() > 1 {
        let pads: String = (0..sounds.len()).map(|i| format!("[{i}:a]")).collect();
        args = args
            .flag(
                "-filter_complex",
                format!("{pads}amix=inputs={}:duration=longest[a]", sounds.len()),
            )
            .flag("-map", "[a]");
    } else {
        args = args.flag("-map", "0:a");
    }
    // The converters' advanced audio settings aren't shown for recordings, and
    // some (such as a 44.1 kHz rate with Opus) would make the encoder fail.
    let opts = Options {
        audio: options::AudioSettings::default(),
        ..opts.clone()
    };
    args = args
        .switch("-vn")
        .extend(audio_codec(opts.sound_format, &opts));
    Plan {
        stop: StopMode::Quit,
        ..args.output(output).expect(None)
    }
}

/// Where a recording's picture comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capture {
    /// An X11 display such as `:0`, and the rectangle to grab (`None` for all).
    X11 {
        display: String,
        area: Option<ScreenRect>,
    },
    /// The Windows desktop, or a rectangle of it.
    Desktop { area: Option<ScreenRect> },
    /// A macOS screen by its AVFoundation device index, cut to a rectangle
    /// if given.
    MacScreen {
        device: String,
        area: Option<ScreenRect>,
    },
    /// YUV4MPEG frames on stdin, from the Wayland screen-cast pipeline.
    Stdin,
}

fn check_region(area: RecordArea, region: ScreenRect) -> Result<(), PlanError> {
    let side = options::MIN_RECORD_SIDE..=options::MAX_RECORD_SIDE;
    if area == RecordArea::Region
        && !(side.contains(&region.width) && side.contains(&region.height))
    {
        return Err(PlanError::InvalidValue(tr("record.area").to_owned()));
    }
    Ok(())
}

/// Adds the picture input for `capture`; returns the rectangle still to
/// cut from it, where the input itself cannot.
fn screen_input(
    args: Args,
    capture: &Capture,
    fps: &str,
    cursor: bool,
) -> (Args, Option<ScreenRect>) {
    let cursor = if cursor { "1" } else { "0" };
    // About a second of raw frames: an encoder that falls behind then drops
    // frames instead of piling up gigabytes and lagging further each second.
    let args = args.flag("-thread_queue_size", "32");
    match capture {
        Capture::X11 { display, area } => {
            let mut args = args
                .flag("-f", "x11grab")
                .flag("-framerate", fps)
                .flag("-draw_mouse", cursor);
            let mut source = display.clone();
            if let Some(r) = area {
                args = args.flag("-video_size", format!("{}x{}", r.width, r.height));
                source = format!("{display}+{},{}", r.x, r.y);
            }
            (args.flag("-i", source), None)
        }
        Capture::Desktop { area } => {
            let mut args = args
                .flag("-f", "gdigrab")
                .flag("-framerate", fps)
                .flag("-draw_mouse", cursor);
            if let Some(r) = area {
                args = args
                    .flag("-offset_x", r.x.to_string())
                    .flag("-offset_y", r.y.to_string())
                    .flag("-video_size", format!("{}x{}", r.width, r.height));
            }
            (args.flag("-i", "desktop"), None)
        }
        Capture::MacScreen { device, area } => {
            let args = args
                .flag("-f", "avfoundation")
                .flag("-framerate", fps)
                .flag("-capture_cursor", cursor)
                .flag("-i", format!("{device}:none"));
            (args, *area)
        }
        // Frames are stamped as they arrive, so ones GStreamer drops leave a
        // gap rather than shortening the video and putting the sound out of step.
        Capture::Stdin => (
            args.flag("-use_wallclock_as_timestamps", "1")
                .flag("-f", "yuv4mpegpipe")
                .flag("-i", "pipe:0"),
            None,
        ),
    }
}

/// A crop filter followed by a comma, or nothing.
fn crop_to(area: Option<ScreenRect>) -> String {
    area.map_or_else(String::new, |r| {
        format!("crop={}:{}:{}:{},", r.width, r.height, r.x, r.y)
    })
}

/// One picture of the screen.
pub fn screenshot(output: &Path, shot: &ScreenshotOptions, capture: &Capture) -> Plan {
    let (args, crop) = screen_input(base(), capture, "30", shot.cursor);
    // AVFoundation's first frames can be blank while the screen starts.
    let skip = if matches!(capture, Capture::MacScreen { .. }) {
        "select=gte(n\\,10),"
    } else {
        ""
    };
    let filter = format!("{}{skip}null", crop_to(crop));
    let mut args = args.flag("-vf", filter).flag("-frames:v", "1");
    if shot.format == ShotFormat::Jpeg {
        args = args.flag("-q:v", "2");
    }
    args.output(output).expect(None)
}

/// Screen capture until stopped. `sounds` are ffmpeg's input format and
/// device for each sound recorded with the picture (see `capture.rs`).
pub fn record(
    output: &Path,
    rec: &RecordOptions,
    capture: &Capture,
    sounds: &[(&str, String)],
) -> Plan {
    let fps = rec.fps.clamp(1, options::MAX_RECORD_FPS).to_string();
    let mut args = base();
    // Stopping sends `q` on stdin, so ffmpeg must keep reading it, unless
    // the picture itself arrives there and stops by ending.
    if *capture != Capture::Stdin {
        args.0.retain(|a| a != "-nostdin");
    }
    let (mut args, crop) = screen_input(args, capture, &fps, rec.cursor);

    // Sound inputs after the picture, numbered from 1.
    for (format, device) in sounds {
        args = args
            .flag("-thread_queue_size", "1024")
            .flag("-f", *format)
            .flag("-i", device.as_str());
    }

    // Resize after selecting the capture region. Keep the aspect ratio and
    // avoid upscaling; both encoders require even dimensions.
    let scale = rec
        .resolution
        .max_height()
        .map_or_else(String::new, |height| {
            format!("scale=-2:trunc(min(ih\\,{height})/2)*2,")
        });
    let mut graph = format!(
        "[0:v]{}{scale}crop=trunc(iw/2)*2:trunc(ih/2)*2[v]",
        crop_to(crop)
    );
    let audio_map = match sounds.len() {
        0 => None,
        1 => Some("1:a".to_owned()),
        n => {
            let pads: String = (1..=n).map(|i| format!("[{i}:a]")).collect();
            graph.push_str(&format!(";{pads}amix=inputs={n}:duration=longest[a]"));
            Some("[a]".to_owned())
        }
    };
    args = args.flag("-filter_complex", graph).flag("-map", "[v]");
    let webm = rec.format == RecordFormat::Webm;
    args = if webm {
        // VP9's fastest settings, so it keeps up with the screen.
        args.extend(strings(&[
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-row-mt",
            "1",
            "-crf",
            rec.quality.vp9_crf(),
            "-b:v",
            "0",
            "-pix_fmt",
            "yuv420p",
        ]))
    } else {
        let (crf, preset) = rec.quality.x264();
        args.extend(strings(&[
            "-c:v", "libx264", "-preset", preset, "-crf", crf, "-pix_fmt", "yuv420p",
        ]))
    };
    // No `+faststart`: it rewrites the whole file after Stop, which takes
    // minutes for a long recording, and the file plays just as well without.
    args = match audio_map {
        Some(map) => {
            let codec = if webm {
                ["-c:a", "libopus", "-b:a", "128k"]
            } else {
                ["-c:a", "aac", "-b:a", "160k"]
            };
            let args = args.flag("-map", map).extend(strings(&codec));
            // Sound never ends on its own: finish with the picture.
            if *capture == Capture::Stdin {
                args.switch("-shortest")
            } else {
                args
            }
        }
        None => args,
    };
    Plan {
        stop: if *capture == Capture::Stdin {
            StopMode::Kill
        } else {
            StopMode::Quit
        },
        ..args.output(output).expect(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::Resolution;

    #[test]
    fn audio_recording_has_no_screen_and_quits_gracefully() {
        for (format, codec) in [
            (AudioFormat::Mp3, "libmp3lame"),
            (AudioFormat::Wav, "pcm_s16le"),
            (AudioFormat::Flac, "flac"),
            (AudioFormat::Ogg, "libvorbis"),
            (AudioFormat::Opus, "libopus"),
            (AudioFormat::M4a, "aac"),
        ] {
            let opts = Options {
                sound_format: format,
                audio: options::AudioSettings {
                    sample_rate: Some(44_100),
                    volume_db: 6.0,
                    ..options::AudioSettings::default()
                },
                ..Options::default()
            };
            for sounds in [
                vec![("pulse", "default".to_owned())],
                vec![
                    ("pulse", "default".to_owned()),
                    ("pulse", "monitor".to_owned()),
                ],
            ] {
                let plan = record_audio(Path::new("/tmp/sound.mp3"), &opts, &sounds);
                assert_eq!(plan.stop, StopMode::Quit);
                let args: Vec<_> = plan.args.iter().map(|a| a.to_string_lossy()).collect();
                assert!(args.iter().any(|a| a == codec));
                assert!(
                    !args
                        .iter()
                        .any(|a| a == "-nostdin" || a == "-c:v" || a == "x11grab")
                );
                assert_eq!(args.iter().filter(|a| *a == "-i").count(), sounds.len());
                // Converter-only audio settings don't reach the recorder.
                assert!(!args.iter().any(|a| a == "-ar" || a.contains("volume=")));
                assert_eq!(
                    args.iter().any(|a| a.contains("amix=inputs=2")),
                    sounds.len() == 2
                );
            }
        }
    }

    fn media(video: bool, audio: bool, secs: f64) -> MediaInfo {
        MediaInfo {
            duration_s: Some(secs),
            has_video: video,
            has_audio: audio,
            width: video.then_some(1920),
            height: video.then_some(1080),
            chapters: Vec::new(),
            has_subtitles: false,
            fps: Some(60.0),
            tags: None,
            ..Default::default()
        }
    }

    fn input(name: &str, info: MediaInfo) -> Input {
        Input {
            path: PathBuf::from(format!("/in/{name}")),
            info,
        }
    }

    fn joined(plan: &Plan) -> String {
        plan.args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn plan(tool: Tool, inputs: &[Input], opts: &Options) -> String {
        joined(&build(tool, inputs, Path::new("/out/o"), opts).expect("plan"))
    }

    /// Checks slideshow timing and rejects invalid options or unknown clip duration.
    #[test]
    fn slideshow_checks_inputs_and_timing() {
        let photo = input("photo.png", media(true, false, 0.0));
        let clip = input("clip.mp4", media(true, true, 3.0));
        let opts = Options {
            slide_duration: 2.0,
            slide_transition_duration: 1.0,
            slide_transition: SlideTransition::SlideRight,
            ..Options::default()
        };
        let p = build(
            Tool::Slideshow,
            &[photo.clone(), clip.clone()],
            Path::new("/out.mp4"),
            &opts,
        )
        .unwrap();
        let cmd = joined(&p);
        assert!(cmd.contains(
            "-loop 1 -framerate 30 -protocol_whitelist file,pipe,crypto -i file:/in/photo.png"
        ));
        assert!(cmd.contains("xfade=transition=slideright:duration=1.000000:offset=1.000000"));
        assert!(cmd.contains("anullsrc") && cmd.contains("acrossfade"));
        assert_eq!(p.expected_secs, Some(4.0));
        let invalid = Options {
            slide_duration: f32::NAN,
            ..opts.clone()
        };
        assert!(build(Tool::Slideshow, &[photo], Path::new("/out.mp4"), &invalid).is_err());
        let no_duration = input(
            "missing.mp4",
            MediaInfo {
                duration_s: None,
                ..clip.info
            },
        );
        assert_eq!(
            build(
                Tool::Slideshow,
                &[no_duration],
                Path::new("/out.mp4"),
                &opts
            ),
            Err(PlanError::UnknownDuration)
        );
    }

    #[test]
    fn mp4_conversion_uses_x264_aac_faststart() {
        let inputs = [input("a.avi", media(true, true, 10.0))];
        let p = build(
            Tool::ToVideo(VideoFormat::Mp4),
            &inputs,
            Path::new("/out/a.mp4"),
            &Options::default(),
        )
        .expect("plan");
        let cmd = joined(&p);
        assert!(cmd.contains("-i file:/in/a.avi"));
        assert!(cmd.contains("-c:v libx264") && cmd.contains("-c:a aac"));
        assert!(cmd.contains("+faststart"));
        assert!(cmd.ends_with("file:/out/a.mp4"));
        assert_eq!(p.expected_secs, Some(10.0));
    }

    #[test]
    fn resolution_adds_non_upscaling_scale() {
        let opts = Options {
            resolution: Resolution::P720,
            ..Options::default()
        };
        let cmd = plan(
            Tool::ToVideo(VideoFormat::Webm),
            &[input("a.mkv", media(true, true, 1.0))],
            &opts,
        );
        assert!(cmd.contains("scale=-2:'min(720,ih)'"));
    }

    #[test]
    fn encoder_choice_and_hardware_are_honoured() {
        let mut opts = Options::default();
        opts.video.encoder = VideoEncoder::H265;
        opts.video.hw = HwAccel::Nvenc;
        let cmd = plan(
            Tool::ToVideo(VideoFormat::Mp4),
            &[input("a.mkv", media(true, true, 1.0))],
            &opts,
        );
        assert!(
            cmd.contains("-c:v hevc_nvenc") && cmd.contains("-tag:v hvc1"),
            "{cmd}"
        );

        opts.video.hw = HwAccel::Vaapi;
        let cmd = plan(
            Tool::ToVideo(VideoFormat::Mp4),
            &[input("a.mkv", media(true, true, 1.0))],
            &opts,
        );
        assert!(cmd.contains("-vaapi_device /dev/dri/renderD128"));
        assert!(cmd.contains("format=nv12,hwupload"));

        // AVI cannot hold H.265; the choice falls back to the container default.
        let cmd = plan(
            Tool::ToVideo(VideoFormat::Avi),
            &[input("a.mkv", media(true, true, 1.0))],
            &opts,
        );
        assert!(cmd.contains("-c:v mpeg4"));
    }

    #[test]
    fn bitrate_fps_and_audio_settings_apply() {
        let mut opts = Options::default();
        opts.video.bitrate_kbps = Some(2500);
        opts.video.fps = Some(25);
        opts.audio.bitrate_kbps = Some(96);
        opts.audio.sample_rate = Some(44_100);
        opts.audio.channels = crate::options::Channels::Mono;
        opts.audio.volume_db = 3.0;
        let cmd = plan(
            Tool::ToVideo(VideoFormat::Mkv),
            &[input("a.mp4", media(true, true, 1.0))],
            &opts,
        );
        for part in [
            "-b:v 2500k",
            "-r 25",
            "-b:a 96k",
            "-ar 44100",
            "-ac 1",
            "-af volume=3.0dB",
        ] {
            assert!(cmd.contains(part), "missing {part}: {cmd}");
        }
        assert!(!cmd.contains("-crf"));
    }

    #[test]
    fn edits_build_filter_chain_and_clip() {
        let edit = Edit {
            trim_start: "5".into(),
            trim_end: "15".into(),
            crop: Some(Rect {
                x: 10,
                y: 20,
                w: 641,
                h: 360,
            }),
            rotation: Some(crate::options::Rotation::Clockwise),
            subtitle: Some(PathBuf::from("/s/it's: a,b.srt")),
            ..Edit::default()
        };
        let opts = Options {
            edit,
            ..Options::default()
        };
        let p = build(
            Tool::ToVideo(VideoFormat::Mp4),
            &[input("a.mp4", media(true, true, 60.0))],
            Path::new("/o.mp4"),
            &opts,
        )
        .expect("plan");
        let cmd = joined(&p);
        assert!(cmd.contains("-ss 5.000 -to 15.000 -protocol_whitelist file,pipe,crypto -i"));
        assert!(
            cmd.contains(
                "-vf crop=640:360:10:20,transpose=1,subtitles=filename=/s/it\\\\\\'s\\\\: a\\,b.srt"
            ),
            "{cmd}"
        );
        assert_eq!(p.expected_secs, Some(10.0));
    }

    #[test]
    fn crop_outside_frame_is_rejected() {
        let mut opts = Options::default();
        opts.edit.crop = Some(Rect {
            x: 1900,
            y: 0,
            w: 100,
            h: 100,
        });
        let err = build(
            Tool::ToVideo(VideoFormat::Mp4),
            &[input("a.mp4", media(true, true, 1.0))],
            Path::new("/o"),
            &opts,
        );
        assert_eq!(err, Err(PlanError::InvalidRect));
    }

    #[test]
    fn watermark_uses_overlay_graph() {
        let mut opts = Options::default();
        opts.edit.watermark = Some(PathBuf::from("/logo.png"));
        opts.edit.watermark_corner = Some(Corner::TopRight);
        let cmd = plan(
            Tool::ToVideo(VideoFormat::Gif),
            &[input("a.mp4", media(true, true, 1.0))],
            &opts,
        );
        assert!(cmd.contains("-i file:/logo.png"));
        assert!(
            cmd.contains("[base][wm]overlay=W-w-16:16[ov];[ov]fps=12,split"),
            "{cmd}"
        );
        assert!(cmd.contains("-map [v]") && cmd.contains("-an"));
    }

    #[test]
    fn audio_only_input_is_rejected_for_video() {
        let err = build(
            Tool::ToVideo(VideoFormat::Mp4),
            &[input("a.mp3", media(false, true, 1.0))],
            Path::new("/o.mp4"),
            &Options::default(),
        );
        assert_eq!(err, Err(PlanError::NoVideoStream));
    }

    #[test]
    fn audio_conversion_drops_video_and_caps_ringtones() {
        let cmd = plan(
            Tool::ToAudio(AudioFormat::Mp3),
            &[input("a.mp4", media(true, true, 5.0))],
            &Options::default(),
        );
        assert!(cmd.contains("-vn") && cmd.contains("libmp3lame"));
        let p = build(
            Tool::ToAudio(AudioFormat::M4r),
            &[input("a.mp3", media(false, true, 200.0))],
            Path::new("/o.m4r"),
            &Options::default(),
        )
        .expect("plan");
        assert!(joined(&p).contains("-f ipod") && joined(&p).contains("-t 40"));
        assert_eq!(p.expected_secs, Some(40.0));
    }

    #[test]
    fn trim_copy_uses_input_seeking() {
        let mut opts = Options::default();
        opts.edit.trim_start = "0:10".into();
        opts.edit.trim_end = "0:25".into();
        let p = build(
            Tool::Trim,
            &[input("a.mp4", media(true, true, 60.0))],
            Path::new("/o.mp4"),
            &opts,
        )
        .expect("plan");
        let cmd = joined(&p);
        assert!(cmd.find("-ss 10.000").expect("ss") < cmd.find("-i ").expect("i"));
        assert!(cmd.contains("-c copy"));
        assert_eq!(p.expected_secs, Some(15.0));
    }

    #[test]
    fn trim_rejects_bad_and_empty_windows() {
        let inputs = [input("a.mp4", media(true, true, 60.0))];
        let with = |s: &str, e: &str| {
            let mut o = Options::default();
            o.edit.trim_start = s.into();
            o.edit.trim_end = e.into();
            build(Tool::Trim, &inputs, Path::new("/o"), &o)
        };
        assert!(matches!(with("x", ""), Err(PlanError::BadTimestamp(_))));
        assert_eq!(with("30", "10"), Err(PlanError::EmptyTrimWindow));
        assert_eq!(with("90", ""), Err(PlanError::EmptyTrimWindow));
    }

    #[test]
    fn atempo_stages_stay_in_range() {
        assert_eq!(atempo_chain(1.5), "atempo=1.5");
        assert_eq!(atempo_chain(4.0), "atempo=2,atempo=2");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.5");
        // Evil inputs: non-positive, out of range, NaN, and Infinity should never infinite-loop.
        assert_eq!(atempo_chain(0.0), "atempo=0.5,atempo=0.5");
        assert_eq!(atempo_chain(-5.0), "atempo=0.5,atempo=0.5");
        assert_eq!(atempo_chain(f64::NAN), "atempo=1");
        assert_eq!(atempo_chain(f64::INFINITY), "atempo=2,atempo=2");
        assert_eq!(atempo_chain(f64::NEG_INFINITY), "atempo=0.5,atempo=0.5");
    }

    #[test]
    fn target_bitrate_math() {
        let bps = target_video_bps(10, 80.0, true).expect("feasible");
        assert!((bps - 878_778.0).abs() < 1_000.0, "{bps}");
        assert_eq!(target_video_bps(1, 3600.0, true), None);
        assert_eq!(target_video_bps(10, 0.0, false), None);
    }

    #[test]
    fn join_video_builds_concat_graph() {
        let inputs = [
            input("a.mp4", media(true, true, 3.0)),
            input("b.mov", media(true, true, 4.0)),
        ];
        let p = build(
            Tool::JoinVideo,
            &inputs,
            Path::new("/j.mp4"),
            &Options::default(),
        )
        .expect("plan");
        let cmd = joined(&p);
        assert!(cmd.contains("[v0][a0][v1][a1]concat=n=2:v=1:a=1[v][a]"));
        assert!(cmd.contains("scale=1920:1080"));
        assert_eq!(p.expected_secs, Some(7.0));
    }

    #[test]
    fn join_video_fills_silent_clips_with_silence() {
        let inputs = [
            input("a.mp4", media(true, false, 3.0)),
            input("b.mp4", media(true, true, 4.0)),
        ];
        let cmd = plan(Tool::JoinVideo, &inputs, &Options::default());
        assert!(cmd.contains("anullsrc=r=48000:cl=stereo,atrim=duration=3.000000[a0]"));
        assert!(cmd.contains("concat=n=2:v=1:a=1[v][a]"));
        let silent = [
            input("a.mp4", media(true, false, 3.0)),
            input("b.mp4", media(true, false, 4.0)),
        ];
        let cmd = plan(Tool::JoinVideo, &silent, &Options::default());
        assert!(cmd.contains("concat=n=2:v=1:a=0[v]") && cmd.contains("-an"));
    }

    #[test]
    fn join_requires_two_inputs() {
        assert_eq!(
            build(
                Tool::JoinAudio,
                &[input("a.mp3", media(false, true, 3.0))],
                Path::new("/j.mp3"),
                &Options::default()
            ),
            Err(PlanError::WrongInputCount { needed: 2, got: 1 })
        );
    }

    #[test]
    fn mux_copies_streams_and_uses_shortest() {
        let inputs = [
            input("v.mp4", media(true, false, 10.0)),
            input("a.mp3", media(false, true, 8.0)),
        ];
        let p = build(Tool::Mux, &inputs, Path::new("/m.mkv"), &Options::default()).expect("plan");
        assert!(joined(&p).contains("-map 0:v:0 -map 1:a:0 -c copy -shortest"));
        assert_eq!(p.expected_secs, Some(8.0));
    }

    #[test]
    fn mixers_and_split() {
        let two_audio = [
            input("a.mp3", media(false, true, 3.0)),
            input("b.wav", media(false, true, 5.0)),
        ];
        assert!(
            plan(Tool::AudioMix, &two_audio, &Options::default())
                .contains("amix=inputs=2:duration=longest")
        );
        let two_video = [
            input("a.mp4", media(true, true, 3.0)),
            input("b.mp4", media(true, true, 5.0)),
        ];
        assert!(plan(Tool::VideoMix, &two_video, &Options::default()).contains("hstack=inputs=2"));
        let opts = Options {
            split_by_parts: true,
            split_parts: 4,
            ..Options::default()
        };
        let cmd = plan(
            Tool::Split,
            &[input("a.webm", media(true, true, 100.0))],
            &opts,
        );
        assert!(
            cmd.contains("-segment_time 25.000") && cmd.ends_with("part_%03d.webm"),
            "{cmd}"
        );
    }

    #[test]
    fn delogo_keeps_band_inside_frame() {
        let opts = Options {
            delogo: Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 100,
            },
            ..Options::default()
        };
        let cmd = plan(
            Tool::Delogo,
            &[input("a.mp4", media(true, true, 1.0))],
            &opts,
        );
        assert!(cmd.contains("delogo=x=1:y=1:w=1918:h=100"), "{cmd}");
    }

    #[test]
    fn dvd_and_cd_use_raw_device_paths() {
        assert_eq!(
            dvd_root(Path::new("/media/DISC/VIDEO_TS")),
            PathBuf::from("/media/DISC")
        );
        let opts = Options {
            dvd_title: 2,
            ..Options::default()
        };
        let cmd = plan(
            Tool::DvdToVideo,
            &[input("VIDEO_TS", media(true, true, 100.0))],
            &opts,
        );
        assert!(cmd.contains("-f dvdvideo -title 2 -i /in"), "{cmd}");
        let cd = joined(&cd_track(
            Path::new("/dev/cdrom"),
            (10.0, 70.5),
            Path::new("/o/t.mp3"),
            &Options::default(),
        ));
        assert!(cd.contains("-f libcdio -ss 10.000 -to 70.500 -i /dev/cdrom"));
    }

    #[test]
    fn device_profiles_box_and_cap() {
        let cmd = plan(
            Tool::ToDevice(Device::Psp),
            &[input("a.mkv", media(true, true, 9.0))],
            &Options::default(),
        );
        assert!(cmd.contains("scale='min(480,iw)':'min(272,ih)'"), "{cmd}");
        assert!(cmd.contains("-profile:v main -level 3.0") && cmd.contains("-maxrate 768k"));
        assert!(cmd.contains("-r 30"), "60 fps source is capped: {cmd}");
        let iphone = plan(
            Tool::ToDevice(Device::Iphone),
            &[input("a.mkv", media(true, true, 9.0))],
            &Options::default(),
        );
        assert!(!iphone.contains("-r "), "no cap for iPhone");
    }

    #[test]
    fn hardware_decoding_goes_before_input() {
        let mut opts = Options::default();
        opts.video.hw_decode = true;
        let cmd = plan(
            Tool::ToVideo(VideoFormat::Mp4),
            &[input("a.mkv", media(true, true, 1.0))],
            &opts,
        );
        assert!(cmd.find("-hwaccel auto").expect("hwaccel") < cmd.find("-i ").expect("input"));
    }

    #[test]
    fn crop_and_subtitle_tools() {
        let inputs = [input("a.mp4", media(true, true, 5.0))];
        assert_eq!(
            build(Tool::Crop, &inputs, Path::new("/o"), &Options::default()),
            Err(PlanError::NoCropArea)
        );
        let mut opts = Options::default();
        opts.edit.crop = Some(Rect {
            x: 0,
            y: 0,
            w: 640,
            h: 360,
        });
        assert!(plan(Tool::Crop, &inputs, &opts).contains("crop=640:360:0:0"));
        assert_eq!(
            build(
                Tool::AddSubtitles,
                &inputs,
                Path::new("/o"),
                &Options::default()
            ),
            Err(PlanError::NoSubtitleFile)
        );
        opts.edit.subtitle = Some(PathBuf::from("/s.srt"));
        assert!(
            plan(Tool::AddSubtitles, &inputs, &opts)
                .contains("-map 0 -map -0:d? -ignore_unknown -c copy -map 1:0")
        );
        assert_eq!(
            build(Tool::ExtractSubtitles, &inputs, Path::new("/o"), &opts),
            Err(PlanError::NoSubtitleStream)
        );
    }

    #[test]
    fn bluray_uses_protocol_url() {
        let cmd = plan(
            Tool::BluRayToVideo,
            &[input("disc", media(true, true, 100.0))],
            &Options::default(),
        );
        assert!(cmd.contains("-i bluray:/in/disc"), "{cmd}");
    }

    #[test]
    fn recording_stops_gracefully() {
        let x11 = Capture::X11 {
            display: ":0".to_owned(),
            area: None,
        };
        let p = record(
            Path::new("/o/rec.mkv"),
            &RecordOptions::default(),
            &x11,
            &[],
        );
        assert_eq!(p.stop, StopMode::Quit);
        assert_eq!(p.expected_secs, None);
        assert!(p.args.iter().all(|a| a != "-nostdin"));
    }

    fn record_cmd(capture: &Capture, sounds: &[(&str, String)]) -> String {
        let p = record(
            Path::new("/o/rec.mkv"),
            &RecordOptions::default(),
            capture,
            sounds,
        );
        p.args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn pulse(device: &str) -> (&'static str, String) {
        ("pulse", device.to_owned())
    }

    #[test]
    fn recording_grabs_a_region_and_mixes_both_sounds() {
        let area = Some(ScreenRect {
            x: 10,
            y: 20,
            width: 641,
            height: 480,
        });
        let rec = RecordOptions {
            cursor: false,
            ..RecordOptions::default()
        };
        let x11 = Capture::X11 {
            display: ":1".to_owned(),
            area,
        };
        let sounds = [pulse("default"), pulse("@DEFAULT_MONITOR@")];
        let p = record(Path::new("/o/rec.mkv"), &rec, &x11, &sounds);
        let cmd = p
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            cmd.contains("-draw_mouse 0 -video_size 641x480 -i :1+10,20"),
            "{cmd}"
        );
        assert!(cmd.contains("-f pulse -i default"), "{cmd}");
        assert!(cmd.contains("-f pulse -i @DEFAULT_MONITOR@"), "{cmd}");
        assert!(cmd.contains("[1:a][2:a]amix=inputs=2"), "{cmd}");
        assert!(cmd.contains("-map [a]"), "{cmd}");
        assert!(!cmd.contains("-shortest"), "{cmd}");
    }

    #[test]
    fn recording_resolution_applies_to_each_capture_backend() {
        let rec = RecordOptions {
            resolution: Resolution::P720,
            ..RecordOptions::default()
        };
        let captures = [
            Capture::X11 {
                display: ":0".into(),
                area: None,
            },
            Capture::Desktop { area: None },
            Capture::MacScreen {
                device: "0".into(),
                area: Some(ScreenRect {
                    x: 10,
                    y: 20,
                    width: 1920,
                    height: 1080,
                }),
            },
            Capture::Stdin,
        ];
        for capture in captures {
            let plan = record(Path::new("rec.mkv"), &rec, &capture, &[]);
            let filter = plan
                .args
                .windows(2)
                .find(|pair| pair[0] == "-filter_complex")
                .unwrap()[1]
                .to_string_lossy();
            assert!(
                filter.contains("scale=-2:trunc(min(ih\\,720)/2)*2,"),
                "{filter}"
            );
            if matches!(capture, Capture::MacScreen { .. }) {
                assert!(
                    filter.starts_with("[0:v]crop=1920:1080:10:20,scale="),
                    "{filter}"
                );
            }
        }
        let restored: RecordOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(restored.resolution, Resolution::Original);
    }

    #[test]
    fn piped_recording_ends_with_its_picture() {
        let sounds = [pulse("@DEFAULT_MONITOR@")];
        let p = record(
            Path::new("/o/rec.mkv"),
            &RecordOptions::default(),
            &Capture::Stdin,
            &sounds,
        );
        let cmd = record_cmd(&Capture::Stdin, &sounds);
        assert_eq!(p.stop, StopMode::Kill);
        assert!(cmd.contains("-nostdin"), "{cmd}");
        assert!(cmd.contains("-f yuv4mpegpipe -i pipe:0"), "{cmd}");
        assert!(cmd.contains("-map 1:a"), "{cmd}");
        assert!(cmd.contains("-shortest"), "{cmd}");
    }

    #[test]
    fn windows_records_the_desktop_with_a_named_microphone() {
        let area = Some(ScreenRect {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        });
        let mic = [("dshow", "audio=Microphone (USB)".to_owned())];
        let cmd = record_cmd(&Capture::Desktop { area }, &mic);
        assert!(
            cmd.contains("-f gdigrab -framerate 30 -draw_mouse 1 -offset_x 100 -offset_y 50 -video_size 800x600 -i desktop"),
            "{cmd}"
        );
        assert!(cmd.contains("-f dshow -i audio=Microphone (USB)"), "{cmd}");
        assert!(cmd.contains("-map 1:a"), "{cmd}");
    }

    #[test]
    fn mac_records_the_chosen_screen_and_crops_a_region() {
        let area = Some(ScreenRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        });
        let capture = Capture::MacScreen {
            device: "2".to_owned(),
            area,
        };
        let cmd = record_cmd(&capture, &[("avfoundation", ":1".to_owned())]);
        assert!(cmd.contains("-capture_cursor 1 -i 2:none"), "{cmd}");
        assert!(cmd.contains("-f avfoundation -i :1"), "{cmd}");
        assert!(cmd.contains("[0:v]crop=1280:720:0:0,"), "{cmd}");
    }

    #[test]
    fn webm_recordings_use_vp9_and_opus() {
        let rec = RecordOptions {
            format: RecordFormat::Webm,
            ..RecordOptions::default()
        };
        let p = record(
            Path::new("/o/rec.webm"),
            &rec,
            &Capture::Desktop { area: None },
            &[pulse("default")],
        );
        let cmd = p
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(cmd.contains("-c:v libvpx-vp9 -deadline realtime"), "{cmd}");
        assert!(cmd.contains("-c:a libopus"), "{cmd}");
        assert!(
            !cmd.contains("libx264") && !cmd.contains("faststart"),
            "{cmd}"
        );
    }

    /// Moving the index to the front rewrites the whole file: 129 seconds for
    /// 3 GB, long after Stop was pressed.
    #[test]
    fn stopping_a_recording_does_not_rewrite_it() {
        for format in [RecordFormat::Mp4, RecordFormat::Mov] {
            let rec = RecordOptions {
                format,
                ..RecordOptions::default()
            };
            let screen = Capture::Desktop { area: None };
            let p = record(Path::new("/o/rec"), &rec, &screen, &[]);
            assert!(!p.args.iter().any(|a| a == "+faststart"));
        }
    }

    #[test]
    fn screenshots_take_one_frame() {
        let shot = ScreenshotOptions {
            format: ShotFormat::Jpeg,
            ..ScreenshotOptions::default()
        };
        let x11 = Capture::X11 {
            display: ":0".to_owned(),
            area: None,
        };
        let p = screenshot(Path::new("/o/shot.jpg"), &shot, &x11);
        let cmd = p
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(cmd.contains("-draw_mouse 0 -i :0"), "{cmd}");
        assert!(cmd.contains("-vf null -frames:v 1 -q:v 2"), "{cmd}");
        assert_eq!(p.stop, StopMode::Kill);
    }

    #[test]
    fn mac_screenshots_skip_the_first_frames_and_crop() {
        let area = Some(ScreenRect {
            x: 5,
            y: 6,
            width: 100,
            height: 50,
        });
        let capture = Capture::MacScreen {
            device: "1".to_owned(),
            area,
        };
        let p = screenshot(
            Path::new("/o/s.png"),
            &ScreenshotOptions::default(),
            &capture,
        );
        assert!(
            p.args
                .iter()
                .any(|a| a == "crop=100:50:5:6,select=gte(n\\,10),null"),
            "{:?}",
            p.args
        );
    }

    #[test]
    fn silent_recording_has_no_sound_inputs() {
        let cmd = record_cmd(&Capture::Desktop { area: None }, &[]);
        assert!(!cmd.contains("-c:a"), "{cmd}");
    }

    #[test]
    fn filter_escaping_handles_both_levels() {
        assert_eq!(escape_filter_value("C:\\x"), "C\\\\:\\\\\\\\x");
        assert_eq!(escape_filter_value("a,b[c]"), "a\\,b\\[c\\]");
    }

    #[test]
    fn output_names_starting_with_dash_are_not_options() {
        let p = build(
            Tool::RemoveAudio,
            &[input("-rf.mp4", media(true, true, 1.0))],
            Path::new("-x.mp4"),
            &Options::default(),
        )
        .expect("plan");
        assert!(p.args.iter().all(|a| a != "-x.mp4"));
    }
}
