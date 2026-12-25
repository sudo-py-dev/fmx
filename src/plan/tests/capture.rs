//! Recording and screenshots.
use super::*;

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

pub(super) fn record_cmd(capture: &Capture, sounds: &[(&str, String)]) -> String {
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

pub(super) fn pulse(device: &str) -> (&'static str, String) {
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
