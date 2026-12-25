//! Conversions, joins, pictures and discs.
use super::*;

#[test]
fn photo_privacy_rejects_real_animated_png_and_webp() {
    let Some(tb) = toolbox() else { return };
    let ffmpeg = tb.get(External::Ffmpeg).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (ext, encoder) in [("png", "apng"), ("webp", "libwebp_anim")] {
        if !tb.has_encoder(encoder) {
            continue;
        }
        let source = dir.path().join(format!("animation.{ext}"));
        generate(
            ffmpeg,
            &source,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=32x32:rate=2:duration=1",
                "-c:v",
                encoder,
                "-f",
                if ext == "png" { "apng" } else { "webp" },
            ],
        );
        let original = std::fs::read(&source).unwrap();
        let output = dir.path().join("clean.png");
        assert!(
            imaging::remove_metadata(&source, &output, &AtomicBool::new(false)).is_err(),
            "{ext}: animation must not be flattened"
        );
        assert!(!output.exists());
        assert_eq!(std::fs::read(&source).unwrap(), original);
    }
}

#[test]
fn matched_subtitle_batch_muxes_the_right_track() {
    let Some(tb) = toolbox() else { return };
    let ffmpeg = tb.get(External::Ffmpeg).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let videos: Vec<_> = ["first", "second"]
        .iter()
        .map(|name| {
            let video = dir.path().join(format!("{name}.mp4"));
            generate(
                ffmpeg,
                &video,
                &["-f", "lavfi", "-i", "color=size=64x64:rate=1", "-t", "1"],
            );
            std::fs::write(
                dir.path().join(format!("{name}.srt")),
                format!("1\n00:00:00,000 --> 00:00:00,900\n{name}\n"),
            )
            .unwrap();
            video
        })
        .collect();
    let mut opts = Options::default();
    opts.edit.match_subtitles = true;
    let outputs = run(
        &tb,
        Tool::AddSubtitles,
        &videos,
        &opts,
        dir.path(),
        &mut HashSet::new(),
    )
    .unwrap();
    assert_eq!(outputs.len(), 2);
    for (output, expected) in outputs.iter().zip(["first", "second"]) {
        let extracted = Command::new(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(output)
            .args(["-map", "0:s:0", "-f", "srt", "-"])
            .output()
            .unwrap();
        assert!(extracted.status.success());
        assert!(String::from_utf8_lossy(&extracted.stdout).contains(expected));
    }
}

#[test]
fn added_lossless_audio_formats_round_trip() {
    let Some(tb) = toolbox() else { return };
    let ffmpeg = tb.get(External::Ffmpeg).expect("ffmpeg");
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.wav");
    generate(
        ffmpeg,
        &source,
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=0.1",
            "-c:a",
            "pcm_s16le",
        ],
    );
    let pcm = |path: &Path| {
        let result = Command::new(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-f", "s16le", "-c:a", "pcm_s16le", "-"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let original = pcm(&source);
    assert!(!original.is_empty());
    let mut claimed = HashSet::new();
    for format in [AudioFormat::Alac, AudioFormat::Caf, AudioFormat::Au] {
        let outputs = run(
            &tb,
            Tool::ToAudio(format),
            std::slice::from_ref(&source),
            &Options::default(),
            dir.path(),
            &mut claimed,
        )
        .unwrap();
        assert_eq!(pcm(&outputs[0]), original, "{format:?} changed samples");
    }
}

/// Compares exported image corners with the preview for each rotation and flip.
#[test]
fn rotation_exports_match_preview_for_every_turn_and_flip() {
    let Some(tb) = toolbox() else { return };
    let ffmpeg = tb.get(External::Ffmpeg).expect("ffmpeg");
    let dir = tempfile::tempdir().expect("tempdir");
    let picture = dir.path().join("corners.png");
    let colors = [
        [240u8, 20, 20],
        [20, 220, 20],
        [20, 20, 240],
        [240, 220, 20],
    ];
    let image = image::RgbImage::from_fn(96, 64, |x, y| {
        image::Rgb(colors[usize::from(x >= 48) + 2 * usize::from(y >= 32)])
    });
    image.save(&picture).expect("save corners");
    let source = dir.path().join("source.mp4");
    generate(
        ffmpeg,
        &source,
        &[
            "-loop",
            "1",
            "-i",
            picture.to_str().expect("path"),
            "-t",
            "0.2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
    );
    let mut claimed = HashSet::new();
    for turns in 0..4 {
        for mirror in [false, true] {
            let orientation = crate::options::Orientation { turns, mirror };
            if orientation.is_unchanged() {
                continue;
            }
            let opts = Options {
                orientation,
                ..Options::default()
            };
            let outputs = run(
                &tb,
                Tool::Rotate,
                std::slice::from_ref(&source),
                &opts,
                dir.path(),
                &mut claimed,
            )
            .expect("rotate");
            let decoded = crate::process::command(ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-i"])
                .arg(&outputs[0])
                .args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"])
                .output()
                .expect("decode rotated video");
            assert!(decoded.status.success());
            let actual = image::load_from_memory(&decoded.stdout)
                .expect("frame")
                .to_rgb8();
            assert_eq!(actual.dimensions(), orientation.transformed_size(96, 64));
            for (index, expected) in colors.iter().enumerate() {
                let uv = (
                    if index % 2 == 0 { 0.25 } else { 0.75 },
                    if index < 2 { 0.25 } else { 0.75 },
                );
                let (x, y) = orientation.map_point(uv);
                let pixel = actual.get_pixel(
                    (x * actual.width() as f32) as u32,
                    (y * actual.height() as f32) as u32,
                );
                for channel in 0..3 {
                    assert!(
                        pixel[channel].abs_diff(expected[channel]) < 35,
                        "orientation {orientation:?}: corner {index}, pixel {pixel:?}"
                    );
                }
            }
        }
    }
}

/// Checks mixed-slide exports with cuts, directional and random transitions, including audio.
#[test]
fn e2e_slideshow_mixes_photos_video_and_audio() {
    let Some(tb) = toolbox() else {
        eprintln!("FMX_FFMPEG not set; skipping");
        return;
    };
    let ffmpeg = tb.get(External::Ffmpeg).unwrap();
    let fx = fixture(ffmpeg);
    for transition in [
        crate::options::SlideTransition::Cut,
        crate::options::SlideTransition::SlideLeft,
        crate::options::SlideTransition::Random,
    ] {
        let output = fx.root.join(format!("slide-{transition:?}.mp4"));
        let options = Options {
            slide_duration: 1.0,
            slide_transition_duration: 0.5,
            slide_transition: transition,
            ..Options::default()
        };
        let spec = JobSpec {
            tool: Tool::Slideshow,
            inputs: vec![fx.images[0].clone(), fx.video.clone(), fx.images[1].clone()],
            url: None,
            output: output.clone(),
            options,
        };
        execute(&spec, &tb, &AtomicBool::new(false), |_| {}).expect("slideshow export");
        let info = ffmpeg::probe(ffmpeg, &output, None).expect("probe slideshow");
        assert!(info.has_video && info.has_audio);
        assert_eq!((info.width, info.height), (Some(1280), Some(720)));
        let expected = if transition == crate::options::SlideTransition::Cut {
            5.0
        } else {
            4.0
        };
        assert!(
            (info.duration_s.unwrap() - expected).abs() < 0.15,
            "{info:?}"
        );
        if transition == crate::options::SlideTransition::SlideLeft {
            let frame = |at: &str| {
                let decoded = Command::new(ffmpeg)
                    .args(["-v", "error", "-ss", at, "-i"])
                    .arg(&output)
                    .args([
                        "-vf",
                        "scale=1:1",
                        "-frames:v",
                        "1",
                        "-pix_fmt",
                        "rgb24",
                        "-f",
                        "rawvideo",
                        "pipe:1",
                    ])
                    .output()
                    .unwrap();
                assert!(decoded.status.success() && decoded.stdout.len() == 3);
                decoded.stdout
            };
            let first = frame("0.2");
            let last = frame("3.8");
            assert!(
                last[1] > first[1] + 20,
                "photos should appear in list order: {first:?}, {last:?}"
            );
            let sound = Command::new(ffmpeg)
                .args(["-v", "error", "-ss", "2", "-i"])
                .arg(&output)
                .args([
                    "-t", "0.2", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1",
                ])
                .output()
                .unwrap();
            assert!(sound.status.success());
            assert!(
                sound
                    .stdout
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() > 100)
            );
        }
    }
}

#[test]
fn every_media_tool_produces_output() {
    let Some(tb) = toolbox() else {
        eprintln!("FMX_FFMPEG not set; skipping");
        return;
    };
    let fx = fixture(tb.get(External::Ffmpeg).expect("ffmpeg"));
    let out_dir = fx.root.join("out");
    std::fs::create_dir(&out_dir).expect("out dir");
    let subbed = fx.root.join("subbed.mkv");
    let ffmpeg = tb.get(External::Ffmpeg).expect("ffmpeg");
    let video_arg = fx.video.to_string_lossy().into_owned();
    let subs_arg = fx.subs.to_string_lossy().into_owned();
    generate(
        ffmpeg,
        &subbed,
        &[
            "-i", &video_arg, "-i", &subs_arg, "-map", "0", "-map", "1", "-c", "copy",
        ],
    );

    let mut opts = Options::default();
    opts.edit.trim_start = "0:01".into();
    opts.edit.trim_end = "0:02".into();
    opts.target_size_mb = 1;
    opts.delogo = Rect {
        x: 10,
        y: 10,
        w: 100,
        h: 40,
    };
    let mut edited = Options::default();
    edited.edit.crop = Some(Rect {
        x: 0,
        y: 0,
        w: 320,
        h: 240,
    });
    edited.edit.subtitle = Some(fx.subs.clone());
    edited.edit.watermark = Some(fx.logo.clone());
    edited.edit.watermark_corner = Some(Corner::TopLeft);
    edited.video.fps = Some(15);
    edited.audio.volume_db = -3.0;

    let split_opts = Options {
        split_by_parts: true,
        split_parts: 2,
        ..Options::default()
    };
    let turned = Options {
        orientation: crate::options::Orientation::default()
            .rotate_cw()
            .flip_horizontal(),
        ..Options::default()
    };
    let mut louder = Options::default();
    louder.audio.volume_db = 6.0;
    let mut cases: Vec<(Tool, Vec<PathBuf>, &Options)> = VideoFormat::ALL
        .into_iter()
        .map(|f| (Tool::ToVideo(f), vec![fx.video.clone()], &opts))
        .chain(
            AudioFormat::ALL
                .into_iter()
                .filter(|f| {
                    tb.has_encoder(f.required_encoder())
                        && tb.missing(Tool::ToAudio(*f).requires()).is_none()
                })
                .map(|f| (Tool::ToAudio(f), vec![fx.video.clone()], &opts)),
        )
        .collect();
    cases.extend([
        (
            Tool::ToVideo(VideoFormat::Mp4),
            vec![fx.video.clone()],
            &edited,
        ),
        (
            Tool::ToVideo(VideoFormat::Gif),
            vec![fx.video.clone()],
            &edited,
        ),
        (
            Tool::JoinVideo,
            vec![fx.video.clone(), fx.video2.clone()],
            &opts,
        ),
        (
            Tool::JoinAudio,
            vec![fx.audio.clone(), fx.video.clone()],
            &opts,
        ),
        (
            Tool::AudioMix,
            vec![fx.audio.clone(), fx.video.clone()],
            &opts,
        ),
        (
            Tool::VideoMix,
            vec![fx.video.clone(), fx.video2.clone()],
            &opts,
        ),
        (Tool::Mux, vec![fx.video2.clone(), fx.audio.clone()], &opts),
        (Tool::Trim, vec![fx.video.clone()], &opts),
        (Tool::Split, vec![fx.video.clone()], &split_opts),
        (Tool::Compress, vec![fx.video.clone()], &opts),
        (Tool::RemoveAudio, vec![fx.video.clone()], &opts),
        (Tool::Delogo, vec![fx.video.clone()], &opts),
        (Tool::ExtractFrames, vec![fx.video.clone()], &opts),
        (Tool::Rotate, vec![fx.video2.clone()], &turned),
        (Tool::Speed, vec![fx.video.clone()], &opts),
        (Tool::Volume, vec![fx.audio.clone()], &louder),
        (Tool::Normalize, vec![fx.audio.clone()], &opts),
        (Tool::Repair, vec![fx.video.clone()], &opts),
        (Tool::Crop, vec![fx.video.clone()], &edited),
        (Tool::AddSubtitles, vec![fx.video.clone()], &edited),
        (Tool::ExtractSubtitles, vec![subbed.clone()], &opts),
    ]);
    let mut hw_decode = Options::default();
    hw_decode.video.hw_decode = true;
    cases.push((
        Tool::ToVideo(VideoFormat::Mkv),
        vec![fx.video.clone()],
        &hw_decode,
    ));
    for device in crate::catalog::Device::ALL {
        cases.push((Tool::ToDevice(device), vec![fx.video.clone()], &edited));
    }
    let mut vaapi = Options::default();
    vaapi.video.hw = crate::options::HwAccel::Vaapi;
    if Path::new("/dev/dri/renderD128").exists() && tb.has_encoder("h264_vaapi") {
        cases.push((
            Tool::ToVideo(VideoFormat::Mp4),
            vec![fx.video.clone()],
            &vaapi,
        ));
    }
    let mut claimed = HashSet::new();
    let mut failures = Vec::new();
    for (tool, files, options) in cases {
        match run(&tb, tool, &files, options, &out_dir, &mut claimed) {
            Ok(outputs) if outputs.iter().all(|o| produced_media(&tb, o)) => {}
            Ok(_) => failures.push(format!("{tool:?}: output is not valid media")),
            Err(e) => failures.push(format!("{tool:?}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "failed tools:\n{}",
        failures.join("\n")
    );
}

#[test]
fn document_image_and_disc_tools() {
    let Some(tb) = toolbox() else {
        return;
    };
    let fx = fixture(tb.get(External::Ffmpeg).expect("ffmpeg"));
    let out = fx.root.join("docs");
    std::fs::create_dir(&out).expect("dir");
    let opts = Options::default();
    let mut claimed = HashSet::new();
    let mut failures = Vec::new();
    let mut check = |tool: Tool, files: Vec<PathBuf>| -> Option<PathBuf> {
        if let Some(missing) = tb.missing(tool.requires()) {
            eprintln!("{tool:?}: skipped, {} not installed", missing.name());
            return None;
        }
        match run(&tb, tool, &files, &opts, &out, &mut claimed) {
            Ok(outputs) => {
                let o = outputs.into_iter().next()?;
                let ok = if o.is_dir() {
                    std::fs::read_dir(&o).is_ok_and(|mut d| d.next().is_some())
                } else {
                    std::fs::metadata(&o).is_ok_and(|m| m.len() > 0)
                };
                if !ok {
                    failures.push(format!("{tool:?}: empty output"));
                }
                ok.then_some(o)
            }
            Err(e) => {
                failures.push(format!("{tool:?}: {e}"));
                None
            }
        }
    };
    for format in ImageFormat::ALL {
        check(Tool::ToImage(format), vec![fx.images[0].clone()]);
    }
    let pdf = check(Tool::ImagesToPdf, fx.images.clone()).expect("pdf");
    for tool in [
        Tool::PdfToImages,
        Tool::PdfToText,
        Tool::PdfToHtml,
        Tool::PdfSplit,
        Tool::PdfCompress,
    ] {
        check(tool, vec![pdf.clone()]);
    }
    check(Tool::PdfMerge, vec![pdf.clone(), pdf.clone()]);
    check(Tool::PdfToExcel, vec![pdf.clone()]);
    check(Tool::JoinImages, fx.images.clone());
    let disc = fx.root.join("disc");
    std::fs::create_dir(&disc).expect("disc");
    std::fs::copy(&fx.video, disc.join("clip.mp4")).expect("copy");
    if let Some(iso) = check(Tool::FolderToIso, vec![disc])
        && let Some(cso) = check(Tool::IsoToCso, vec![iso.clone()])
        && let Some(back) = check(Tool::CsoToIso, vec![cso])
    {
        assert_eq!(
            std::fs::read(&back).expect("back"),
            std::fs::read(&iso).expect("iso")
        );
        // The same image read back as a "disc" copies byte for byte.
        if let Some(copy) = check(Tool::DiscToIso, vec![iso.clone()]) {
            assert_eq!(
                std::fs::read(&copy).expect("copy"),
                std::fs::read(&iso).expect("iso")
            );
        }
    }
    assert!(
        failures.is_empty(),
        "failed tools:\n{}",
        failures.join("\n")
    );
}

#[test]
fn frames_at_chosen_moments_and_from_a_part() {
    let Some(tb) = toolbox() else {
        return;
    };
    let fx = fixture(tb.get(External::Ffmpeg).expect("ffmpeg"));
    let run = |opts: Options, name: &str| -> Vec<String> {
        let spec = JobSpec {
            tool: Tool::ExtractFrames,
            inputs: vec![fx.video.clone()],
            url: None,
            output: fx.root.join(name),
            options: opts,
        };
        let result = execute(&spec, &tb, &AtomicBool::new(false), |_| {});
        assert!(result.is_ok(), "{result:?}");
        let mut names: Vec<String> = std::fs::read_dir(&spec.output)
            .expect("read")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    // The clip is 3 s long: the moment past its end is left out.
    let times = run(
        Options {
            frame_mode: FrameMode::Times,
            frame_times: vec![0.5, 2.25, 9.0],
            frame_format: ImageFormat::Png,
            ..Options::default()
        },
        "times",
    );
    assert_eq!(times, ["frame_00m00.500s.png", "frame_00m02.250s.png"]);
    // Every frame from 1 s to 1.4 s of a 25 fps clip: ten frames.
    let mut part = Options {
        frame_mode: FrameMode::All,
        ..Options::default()
    };
    part.edit.trim_start = "1".into();
    part.edit.trim_end = "1.4".into();
    assert_eq!(run(part, "part").len(), 10);
}
