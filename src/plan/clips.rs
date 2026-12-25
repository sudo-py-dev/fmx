//! Tools that change one file.
use super::*;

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

/// Saves frames as images: one every few seconds or every frame (of the
/// clip window, if set), or one at each chosen moment.
pub(super) fn extract_frames(
    input: &Input,
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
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
pub(super) fn time_name(secs: f64) -> String {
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
pub(super) fn trim_window(
    edit: &Edit,
    duration: Option<f64>,
) -> Result<(f64, Option<f64>), PlanError> {
    edit.validate(duration)?;
    let start = parse_timestamp(&edit.trim_start)
        .map_err(|()| PlanError::BadTimestamp(edit.trim_start.trim().to_owned()))?
        .unwrap_or(0.0);
    let end = parse_timestamp(&edit.trim_end)
        .map_err(|()| PlanError::BadTimestamp(edit.trim_end.trim().to_owned()))?;
    Ok((start, end))
}

/// Maps the tracks of `input` that a copy can keep. Cameras and phones add data
/// tracks (a clock, movement) that no container takes from another one.
pub(super) fn copied_tracks(args: Args, input: &Input, output: &Path) -> Args {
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
pub(super) fn with_audio_filter(input: &Input, output: &Path, filter: String) -> Plan {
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

pub(super) fn trim(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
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
pub(super) fn with_video_filter(
    input: &Input,
    output: &Path,
    opts: &Options,
    filter: String,
) -> Plan {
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

pub(super) fn compress(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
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

pub(super) fn speed(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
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

pub(super) fn split(input: &Input, output_dir: &Path, opts: &Options) -> Result<Plan, PlanError> {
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
