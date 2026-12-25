use super::*;
use crate::options::Resolution;

mod capture;
mod joins;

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
