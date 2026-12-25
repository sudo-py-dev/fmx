//! Tools that make one file of several.
use super::*;

pub(super) fn shortest(inputs: &[Input]) -> Option<f64> {
    inputs
        .iter()
        .filter_map(|i| i.info.duration_s)
        .reduce(f64::min)
}

pub(super) fn longest(inputs: &[Input]) -> Option<f64> {
    inputs
        .iter()
        .filter_map(|i| i.info.duration_s)
        .reduce(f64::max)
}

pub(super) fn total_duration(inputs: &[Input]) -> Option<f64> {
    inputs.iter().map(|i| i.info.duration_s).sum()
}

/// Still images are looped; animated GIFs are treated as video clips.
pub(super) fn slide_is_photo(path: &Path) -> bool {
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
pub(super) fn slideshow(
    inputs: &[Input],
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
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

pub(super) fn join_video(
    inputs: &[Input],
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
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

pub(super) fn normalized_audio_inputs(inputs: &[Input]) -> Result<String, PlanError> {
    inputs.iter().try_for_each(|i| with_audio(i).map(drop))?;
    Ok((0..inputs.len())
        .map(|i| {
            format!("[{i}:a:0]aresample={JOIN_SAMPLE_RATE},aformat=channel_layouts=stereo[a{i}];")
        })
        .collect())
}

/// The outputs of [`normalized_audio_inputs`]: `[a0][a1]…`.
pub(super) fn audio_pads(count: usize) -> String {
    (0..count).map(|i| format!("[a{i}]")).collect()
}

/// Shared input, codec and output setup for concatenated or mixed audio.
pub(super) fn audio_graph(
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

pub(super) fn join_audio(
    inputs: &[Input],
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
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

pub(super) fn audio_mix(
    inputs: &[Input],
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
    require_count(inputs, 2, false)?;
    let mut graph = normalized_audio_inputs(inputs)?;
    let pads = audio_pads(inputs.len());
    graph.push_str(&format!(
        "{pads}amix=inputs={}:duration=longest:normalize=0[a]",
        inputs.len()
    ));
    Ok(audio_graph(inputs, output, opts, graph, longest(inputs)))
}

pub(super) fn video_mix(
    inputs: &[Input],
    output: &Path,
    opts: &Options,
) -> Result<Plan, PlanError> {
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
