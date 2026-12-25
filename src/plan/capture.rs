//! Recording the screen and sound, and screenshots.
use super::*;

/// Builds an ffmpeg plan to record live audio without screen capture.
///
/// `sounds` contains ffmpeg input format and device pairs. Multiple inputs are
/// mixed for the duration of the longest input. The plan stops by asking ffmpeg
/// to quit so it can finalize the output; this function does not run the plan.
pub fn record_audio(output: &Path, opts: &Options, sounds: &[(&str, String)]) -> Plan {
    let mut args = base();
    args.0.retain(|a| a != "-nostdin");
    for (format, device) in sounds {
        args = args
            .flag("-thread_queue_size", "1024")
            .flag("-f", *format)
            .flag("-i", device.as_str());
    }
    if sounds.len() > 1 {
        let pads: String = (0..sounds.len()).map(|i| format!("[{i}:a]")).collect();
        args = args
            .flag(
                "-filter_complex",
                format!("{pads}amix=inputs={}:duration=longest[a]", sounds.len()),
            )
            .flag("-map", "[a]");
    } else {
        args = args.flag("-map", "0:a");
    }
    // The converters' advanced audio settings aren't shown for recordings, and
    // some (such as a 44.1 kHz rate with Opus) would make the encoder fail.
    let opts = Options {
        audio: options::AudioSettings::default(),
        ..opts.clone()
    };
    args = args
        .switch("-vn")
        .extend(audio_codec(opts.sound_format, &opts));
    Plan {
        stop: StopMode::Quit,
        ..args.output(output).expect(None)
    }
}

/// Where a recording's picture comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capture {
    /// An X11 display such as `:0`, and the rectangle to grab (`None` for all).
    X11 {
        display: String,
        area: Option<ScreenRect>,
    },
    /// The Windows desktop, or a rectangle of it.
    Desktop { area: Option<ScreenRect> },
    /// A macOS screen by its AVFoundation device index, cut to a rectangle
    /// if given.
    MacScreen {
        device: String,
        area: Option<ScreenRect>,
    },
    /// YUV4MPEG frames on stdin, from the Wayland screen-cast pipeline.
    Stdin,
}

pub(super) fn check_region(area: RecordArea, region: ScreenRect) -> Result<(), PlanError> {
    let side = options::MIN_RECORD_SIDE..=options::MAX_RECORD_SIDE;
    if area == RecordArea::Region
        && !(side.contains(&region.width) && side.contains(&region.height))
    {
        return Err(PlanError::InvalidValue(tr("record.area").to_owned()));
    }
    Ok(())
}

/// Adds the picture input for `capture`; returns the rectangle still to
/// cut from it, where the input itself cannot.
pub(super) fn screen_input(
    args: Args,
    capture: &Capture,
    fps: &str,
    cursor: bool,
) -> (Args, Option<ScreenRect>) {
    let cursor = if cursor { "1" } else { "0" };
    // About a second of raw frames: an encoder that falls behind then drops
    // frames instead of piling up gigabytes and lagging further each second.
    let args = args.flag("-thread_queue_size", "32");
    match capture {
        Capture::X11 { display, area } => {
            let mut args = args
                .flag("-f", "x11grab")
                .flag("-framerate", fps)
                .flag("-draw_mouse", cursor);
            let mut source = display.clone();
            if let Some(r) = area {
                args = args.flag("-video_size", format!("{}x{}", r.width, r.height));
                source = format!("{display}+{},{}", r.x, r.y);
            }
            (args.flag("-i", source), None)
        }
        Capture::Desktop { area } => {
            let mut args = args
                .flag("-f", "gdigrab")
                .flag("-framerate", fps)
                .flag("-draw_mouse", cursor);
            if let Some(r) = area {
                args = args
                    .flag("-offset_x", r.x.to_string())
                    .flag("-offset_y", r.y.to_string())
                    .flag("-video_size", format!("{}x{}", r.width, r.height));
            }
            (args.flag("-i", "desktop"), None)
        }
        Capture::MacScreen { device, area } => {
            let args = args
                .flag("-f", "avfoundation")
                .flag("-framerate", fps)
                .flag("-capture_cursor", cursor)
                .flag("-i", format!("{device}:none"));
            (args, *area)
        }
        // Frames are stamped as they arrive, so ones GStreamer drops leave a
        // gap rather than shortening the video and putting the sound out of step.
        Capture::Stdin => (
            args.flag("-use_wallclock_as_timestamps", "1")
                .flag("-f", "yuv4mpegpipe")
                .flag("-i", "pipe:0"),
            None,
        ),
    }
}

/// A crop filter followed by a comma, or nothing.
pub(super) fn crop_to(area: Option<ScreenRect>) -> String {
    area.map_or_else(String::new, |r| {
        format!("crop={}:{}:{}:{},", r.width, r.height, r.x, r.y)
    })
}

/// One picture of the screen.
pub fn screenshot(output: &Path, shot: &ScreenshotOptions, capture: &Capture) -> Plan {
    let (args, crop) = screen_input(base(), capture, "30", shot.cursor);
    // AVFoundation's first frames can be blank while the screen starts.
    let skip = if matches!(capture, Capture::MacScreen { .. }) {
        "select=gte(n\\,10),"
    } else {
        ""
    };
    let filter = format!("{}{skip}null", crop_to(crop));
    let mut args = args.flag("-vf", filter).flag("-frames:v", "1");
    if shot.format == ShotFormat::Jpeg {
        args = args.flag("-q:v", "2");
    }
    args.output(output).expect(None)
}

/// Screen capture until stopped. `sounds` are ffmpeg's input format and
/// device for each sound recorded with the picture (see `capture.rs`).
pub fn record(
    output: &Path,
    rec: &RecordOptions,
    capture: &Capture,
    sounds: &[(&str, String)],
) -> Plan {
    let fps = rec.fps.clamp(1, options::MAX_RECORD_FPS).to_string();
    let mut args = base();
    // Stopping sends `q` on stdin, so ffmpeg must keep reading it, unless
    // the picture itself arrives there and stops by ending.
    if *capture != Capture::Stdin {
        args.0.retain(|a| a != "-nostdin");
    }
    let (mut args, crop) = screen_input(args, capture, &fps, rec.cursor);

    // Sound inputs after the picture, numbered from 1.
    for (format, device) in sounds {
        args = args
            .flag("-thread_queue_size", "1024")
            .flag("-f", *format)
            .flag("-i", device.as_str());
    }

    // Resize after selecting the capture region. Keep the aspect ratio and
    // avoid upscaling; both encoders require even dimensions.
    let scale = rec
        .resolution
        .max_height()
        .map_or_else(String::new, |height| {
            format!("scale=-2:trunc(min(ih\\,{height})/2)*2,")
        });
    let mut graph = format!(
        "[0:v]{}{scale}crop=trunc(iw/2)*2:trunc(ih/2)*2[v]",
        crop_to(crop)
    );
    let audio_map = match sounds.len() {
        0 => None,
        1 => Some("1:a".to_owned()),
        n => {
            let pads: String = (1..=n).map(|i| format!("[{i}:a]")).collect();
            graph.push_str(&format!(";{pads}amix=inputs={n}:duration=longest[a]"));
            Some("[a]".to_owned())
        }
    };
    args = args.flag("-filter_complex", graph).flag("-map", "[v]");
    let webm = rec.format == RecordFormat::Webm;
    args = if webm {
        // VP9's fastest settings, so it keeps up with the screen.
        args.extend(strings(&[
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-row-mt",
            "1",
            "-crf",
            rec.quality.vp9_crf(),
            "-b:v",
            "0",
            "-pix_fmt",
            "yuv420p",
        ]))
    } else {
        let (crf, preset) = rec.quality.x264();
        args.extend(strings(&[
            "-c:v", "libx264", "-preset", preset, "-crf", crf, "-pix_fmt", "yuv420p",
        ]))
    };
    // No `+faststart`: it rewrites the whole file after Stop, which takes
    // minutes for a long recording, and the file plays just as well without.
    args = match audio_map {
        Some(map) => {
            let codec = if webm {
                ["-c:a", "libopus", "-b:a", "128k"]
            } else {
                ["-c:a", "aac", "-b:a", "160k"]
            };
            let args = args.flag("-map", map).extend(strings(&codec));
            // Sound never ends on its own: finish with the picture.
            if *capture == Capture::Stdin {
                args.switch("-shortest")
            } else {
                args
            }
        }
        None => args,
    };
    Plan {
        stop: if *capture == Capture::Stdin {
            StopMode::Kill
        } else {
            StopMode::Quit
        },
        ..args.output(output).expect(None)
    }
}
