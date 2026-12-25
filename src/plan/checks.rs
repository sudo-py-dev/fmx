//! Which options and edits can work, before anything runs.
use super::*;

pub(super) fn require_count(inputs: &[Input], needed: usize, exact: bool) -> Result<(), PlanError> {
    let got = inputs.len();
    if got < needed || (exact && got != needed) {
        return Err(PlanError::WrongInputCount { needed, got });
    }
    Ok(())
}

pub(super) fn single(inputs: &[Input]) -> Result<&Input, PlanError> {
    require_count(inputs, 1, true)?;
    Ok(&inputs[0])
}

pub(super) fn with_video(input: &Input) -> Result<&Input, PlanError> {
    if input.info.has_video {
        Ok(input)
    } else {
        Err(PlanError::NoVideoStream)
    }
}

pub(super) fn with_audio(input: &Input) -> Result<&Input, PlanError> {
    if input.info.has_audio {
        Ok(input)
    } else {
        Err(PlanError::NoAudioStream)
    }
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
