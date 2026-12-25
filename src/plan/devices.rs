//! Files for phones and players, and reading discs.
use super::*;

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

/// MP4 tuned for a device: size box, H.264 profile/level, bitrate and frame-rate caps.
pub(super) fn to_device(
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

pub(super) fn dvd(input: &Input, output: &Path, opts: &Options) -> Result<Plan, PlanError> {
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
