//! Sound that ffmpeg cannot write or read by itself: APE files and CDs.
use super::*;

/// Decodes to WAV with ffmpeg, then compresses with Monkey's Audio.
pub(super) fn to_ape(
    spec: &JobSpec,
    toolbox: &Toolbox,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
) -> Result<(), JobError> {
    let ffmpeg = need(toolbox, External::Ffmpeg)?;
    let mac = need(toolbox, External::MonkeysAudio)?;
    let input = first_input(spec)?;
    let parent = spec.output.parent().unwrap_or(Path::new("."));
    let wav = tempfile::Builder::new()
        .suffix(".wav")
        .tempfile_in(parent)
        .map_err(JobError::Io)?;
    let info = ffmpeg::probe(ffmpeg, input, None).map_err(JobError::Run)?;
    let plan = plan::build(
        Tool::ToAudio(AudioFormat::Wav),
        &[Input {
            path: input.to_path_buf(),
            info,
        }],
        wav.path(),
        &spec.options,
    )?;
    // Decoding is most of the work; compression is the last tenth.
    ffmpeg::run(ffmpeg, &plan, cancel, |p| on_progress(p * 0.9)).map_err(JobError::Run)?;
    let level = spec.options.quality.pick("-c4000", "-c2000", "-c1000");
    let args: Vec<OsString> = vec![wav.path().into(), spec.output.clone().into(), level.into()];
    run_plain(mac, &args, cancel)
}

/// Rips each track of an audio CD into its own file.
pub(super) fn rip_cd(
    spec: &JobSpec,
    ffmpeg: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
) -> Result<(), JobError> {
    let device = first_input(spec)?;
    let info = ffmpeg::probe(ffmpeg, device, Some(CD_DEMUXER)).map_err(JobError::Run)?;
    if info.chapters.is_empty() {
        return Err(PlanError::NoTracks.into());
    }
    std::fs::create_dir_all(&spec.output).map_err(JobError::Io)?;
    let total: f64 = info.chapters.iter().map(|(s, e)| e - s).sum();
    let mut done = 0.0;
    let mut failed = Vec::new();
    let mut first_error = None;
    let ext = spec.options.cd_audio_format.ext();
    for (n, &track) in info.chapters.iter().enumerate() {
        let output = spec.output.join(format!("Track {:02}.{ext}", n + 1));
        let plan = plan::cd_track(device, track, &output, &spec.options);
        let length = track.1 - track.0;
        let result = ffmpeg::run(ffmpeg, &plan, cancel, |p| {
            on_progress(((done + f64::from(p) * length) / total) as f32);
        });
        done += length;
        let Err(error) = result else { continue };
        // Half a track must not look like a finished one.
        let _ = std::fs::remove_file(&output);
        if matches!(error, RunError::Cancelled) {
            return Err(JobError::Run(error));
        }
        tracing::warn!(track = n + 1, %error, "could not read a CD track");
        failed.push((n + 1).to_string());
        first_error.get_or_insert(error);
    }
    match first_error {
        None => Ok(()),
        Some(error) if failed.len() == info.chapters.len() => Err(JobError::Run(error)),
        Some(_) => Err(JobError::TracksFailed(failed.join(", "))),
    }
}
