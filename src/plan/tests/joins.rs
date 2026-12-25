//! Several files into one, and discs and devices.
use super::*;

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
