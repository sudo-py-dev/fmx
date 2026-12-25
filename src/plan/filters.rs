//! Picture filters, and the graph that joins them.
use super::*;

/// Scale filter capping height without upscaling, keeping width even.
pub(super) fn scale_filter(max_height: u32) -> String {
    format!("scale=-2:'min({max_height},ih)'")
}

/// Cuts a last odd row or column: most video encoders need even sizes.
pub(super) const EVEN_SIZE: &str = "crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0";

/// [`EVEN_SIZE`] for pictures that need it, or whose size is not known.
pub(super) fn even_filter(info: &MediaInfo) -> Option<String> {
    let even = |side: Option<u32>| side.is_some_and(|side| side.is_multiple_of(2));
    (!even(info.width) || !even(info.height)).then(|| EVEN_SIZE.to_owned())
}

pub(super) fn crop_filter(rect: Rect) -> String {
    format!("crop={}:{}:{}:{}", rect.w & !1, rect.h & !1, rect.x, rect.y)
}

pub(super) fn check_rect(rect: Rect, info: &MediaInfo) -> Result<(), PlanError> {
    let fits = |pos: u32, len: u32, limit: Option<u32>| {
        len >= 2 && limit.is_none_or(|limit| pos.saturating_add(len) <= limit)
    };
    if fits(rect.x, rect.w, info.width) && fits(rect.y, rect.h, info.height) {
        Ok(())
    } else {
        Err(PlanError::InvalidRect)
    }
}

/// The video filter graph of a conversion: a linear chain, an optional
/// watermark overlay, and a format-specific tail.
pub(super) struct VideoGraph {
    pub(super) chain: Vec<String>,
    pub(super) watermark: Option<(usize, Corner)>,
    pub(super) tail: Option<String>,
}

impl VideoGraph {
    pub(super) fn new(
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

    pub(super) fn args(self) -> Vec<OsString> {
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
pub(super) fn video_encode(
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

/// Scales into a box without upscaling, keeping both sides even.
pub(super) fn fit_filter(max_width: u32, max_height: u32) -> String {
    format!(
        "scale='min({max_width},iw)':'min({max_height},ih)':force_original_aspect_ratio=decrease,\
         scale=trunc(iw/2)*2:trunc(ih/2)*2"
    )
}
