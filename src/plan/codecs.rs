//! Which encoder and settings each format gets.
use super::*;

/// The concrete video codec for a container and the user's choice.
pub(super) fn effective_encoder(format: VideoFormat, chosen: VideoEncoder) -> VideoEncoder {
    if chosen != VideoEncoder::Auto && format.encoder_choices().contains(&chosen) {
        chosen
    } else {
        format.default_encoder()
    }
}

pub(super) fn hardware_encoder(encoder: VideoEncoder, hw: HwAccel) -> Option<String> {
    let family = match encoder {
        VideoEncoder::H264 => "h264",
        VideoEncoder::H265 => "hevc",
        VideoEncoder::Av1 => "av1",
        _ => return None,
    };
    hw.suffix().map(|suffix| format!("{family}_{suffix}"))
}

pub(super) fn uses_vaapi(format: VideoFormat, opts: &Options) -> bool {
    opts.video.hw == HwAccel::Vaapi
        && effective_encoder(format, opts.video.encoder).supports_hardware()
}

pub(super) fn mp4_family(format: VideoFormat) -> bool {
    matches!(
        format,
        VideoFormat::Mp4 | VideoFormat::Mp4Hevc | VideoFormat::Mov | VideoFormat::ThreeGp
    )
}

/// Video encoder flags for a container format and the output settings.
pub(super) fn video_codec(format: VideoFormat, opts: &Options) -> Vec<OsString> {
    let q = opts.quality;
    let settings = &opts.video;
    let rate = settings
        .bitrate_kbps
        .map(|k| format!("{}k", k.clamp(1, options::MAX_VIDEO_KBPS)));
    let encoder = effective_encoder(format, settings.encoder);
    let rate_or = |quality_flags: &[&str]| match &rate {
        Some(r) => strings(&["-b:v", r]),
        None => strings(quality_flags),
    };

    let mut out = if let Some(name) = hardware_encoder(encoder, settings.hw) {
        let mut v = strings(&["-c:v", &name]);
        v.extend(match settings.hw {
            HwAccel::Nvenc => rate_or(&[
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                q.pick("19", "25", "31"),
                "-b:v",
                "0",
            ]),
            HwAccel::Qsv => rate_or(&["-global_quality", q.pick("20", "25", "30")]),
            HwAccel::Vaapi => rate_or(&["-rc_mode", "CQP", "-qp", q.pick("20", "25", "30")]),
            HwAccel::Off => Vec::new(),
        });
        v
    } else {
        software_video_codec(format, encoder, q, &rate_or)
    };
    if encoder == VideoEncoder::H265 && mp4_family(format) {
        out.extend(strings(&["-tag:v", "hvc1"]));
    }
    if let Some(fps) = settings.fps {
        out.extend(strings(&["-r", &fps.to_string()]));
    }
    out
}

pub(super) fn software_video_codec(
    format: VideoFormat,
    encoder: VideoEncoder,
    q: Quality,
    rate_or: &dyn Fn(&[&str]) -> Vec<OsString>,
) -> Vec<OsString> {
    let qscale = q.pick("2", "5", "9");
    let mut out = match encoder {
        VideoEncoder::H264 => {
            let mut v = strings(&["-c:v", "libx264", "-preset", "faster"]);
            if format == VideoFormat::ThreeGp {
                v.extend(strings(&["-profile:v", "baseline"]));
            }
            v.extend(rate_or(&["-crf", q.pick("18", "23", "28")]));
            v
        }
        VideoEncoder::H265 => {
            let mut v = strings(&["-c:v", "libx265", "-preset", "fast"]);
            v.extend(rate_or(&["-crf", q.pick("22", "27", "31")]));
            v
        }
        VideoEncoder::Av1 => {
            let mut v = strings(&["-c:v", "libsvtav1", "-preset", "8"]);
            v.extend(rate_or(&["-crf", q.pick("28", "35", "42")]));
            v
        }
        VideoEncoder::Vp9 => {
            let mut v = strings(&[
                "-c:v",
                "libvpx-vp9",
                "-deadline",
                "good",
                "-cpu-used",
                "4",
                "-row-mt",
                "1",
            ]);
            v.extend(rate_or(&["-b:v", "0", "-crf", q.pick("24", "32", "40")]));
            v
        }
        VideoEncoder::Auto | VideoEncoder::Legacy => {
            let (codec, quality): (&str, &[&str]) = match format {
                VideoFormat::Avi => ("mpeg4", &["-q:v", qscale]),
                VideoFormat::Wmv => ("wmv2", &["-q:v", qscale]),
                VideoFormat::Mpg | VideoFormat::Vob => ("mpeg2video", &["-q:v", qscale]),
                VideoFormat::Ogv => ("libtheora", &["-q:v", q.pick("9", "7", "5")]),
                VideoFormat::Swf => ("flv", &["-q:v", qscale]),
                VideoFormat::Webp => (
                    "libwebp_anim",
                    &[
                        "-lossless",
                        "0",
                        "-q:v",
                        q.pick("85", "75", "60"),
                        "-loop",
                        "0",
                    ],
                ),
                VideoFormat::Gif => ("gif", &[]),
                _ => ("libx264", &["-crf", "23"]),
            };
            let mut v = strings(&["-c:v", codec]);
            v.extend(if quality.is_empty() {
                Vec::new()
            } else {
                rate_or(quality)
            });
            return v;
        }
    };
    out.extend(strings(&["-pix_fmt", "yuv420p"]));
    out
}

/// Audio bitrate: the user's override or the quality default.
pub(super) fn audio_rate(opts: &Options, high: &str, medium: &str, low: &str) -> String {
    opts.audio.bitrate_kbps.map_or_else(
        || opts.quality.pick(high, medium, low).to_owned(),
        |k| format!("{}k", k.clamp(8, options::MAX_AUDIO_KBPS)),
    )
}

/// The sample rates an encoder takes, from low to high; empty when it takes all.
pub(super) fn encoder_rates(encoder: &str) -> &'static [u32] {
    match encoder {
        "libopus" => &[8_000, 12_000, 16_000, 24_000, 48_000],
        "libmp3lame" => &[
            8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
        ],
        // MP2 takes lower rates too, but not with the bitrates used here.
        "mp2" | "ac3" => &[32_000, 44_100, 48_000],
        "wmav2" => &[8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000],
        "libopencore_amrnb" => &[8_000],
        _ => &[],
    }
}

/// The rate `encoder` takes that keeps what `wanted` asks for, or the next best.
pub(super) fn fitting_rate(encoder: &str, wanted: u32) -> u32 {
    let rates = encoder_rates(encoder);
    let enough = rates.iter().find(|rate| **rate >= wanted);
    enough.or(rates.last()).copied().unwrap_or(wanted)
}

/// Sample-rate, channel, and volume flags from the advanced audio settings,
/// for the encoder that `codec` names (`-c:a NAME …`).
pub(super) fn audio_tail(codec: &[OsString], opts: &Options) -> Vec<OsString> {
    let encoder = codec.get(1).and_then(|name| name.to_str());
    let mut out = Vec::new();
    // Shockwave Flash has one usual rate, which its flags already set.
    if let Some(rate) = opts.audio.sample_rate
        && !codec.iter().any(|flag| flag == "-ar")
    {
        let rate = fitting_rate(encoder.unwrap_or_default(), rate);
        out.extend(strings(&["-ar", &rate.to_string()]));
    }
    if let Some(n) = opts.audio.channels.count() {
        out.extend(strings(&["-ac", &n.to_string()]));
    }
    let gain = opts
        .audio
        .volume_db
        .clamp(-options::MAX_VOLUME_DB, options::MAX_VOLUME_DB);
    if gain.abs() >= 0.1 {
        out.extend(strings(&["-af", &format!("volume={gain:.1}dB")]));
    }
    out
}

/// Audio encoder flags that suit a video container.
pub(super) fn audio_codec_for_video(format: VideoFormat, opts: &Options) -> Vec<OsString> {
    let br = audio_rate(opts, "192k", "160k", "128k");
    let mut out = match format {
        VideoFormat::Gif | VideoFormat::Webp => return strings(&["-an"]),
        VideoFormat::Webm => strings(&[
            "-c:a",
            "libopus",
            "-b:a",
            &audio_rate(opts, "160k", "128k", "96k"),
        ]),
        VideoFormat::Avi => strings(&["-c:a", "libmp3lame", "-b:a", &br]),
        VideoFormat::Swf => strings(&["-c:a", "libmp3lame", "-b:a", &br, "-ar", "44100"]),
        VideoFormat::Wmv => strings(&["-c:a", "wmav2", "-b:a", &br]),
        VideoFormat::Mpg => strings(&[
            "-c:a",
            "mp2",
            "-b:a",
            &audio_rate(opts, "256k", "192k", "160k"),
        ]),
        VideoFormat::Vob => strings(&[
            "-c:a",
            "ac3",
            "-b:a",
            &audio_rate(opts, "384k", "256k", "192k"),
        ]),
        VideoFormat::Ogv => strings(&[
            "-c:a",
            "libvorbis",
            "-q:a",
            opts.quality.pick("7", "5", "3"),
        ]),
        VideoFormat::ThreeGp => strings(&[
            "-c:a",
            "aac",
            "-b:a",
            &audio_rate(opts, "96k", "96k", "64k"),
            "-ac",
            "1",
        ]),
        _ => strings(&["-c:a", "aac", "-b:a", &br]),
    };
    out.extend(audio_tail(&out, opts));
    out
}

/// Encoder flags for an audio-only output.
pub(super) fn audio_codec(format: AudioFormat, opts: &Options) -> Vec<OsString> {
    let br = audio_rate(opts, "256k", "192k", "128k");
    let mut out = match format {
        AudioFormat::Mp3 => strings(&[
            "-c:a",
            "libmp3lame",
            "-b:a",
            &audio_rate(opts, "320k", "192k", "128k"),
        ]),
        AudioFormat::Aac | AudioFormat::M4a | AudioFormat::Mka => {
            strings(&["-c:a", "aac", "-b:a", &br])
        }
        AudioFormat::M4r => strings(&["-c:a", "aac", "-b:a", &br, "-f", "ipod"]),
        AudioFormat::Flac => strings(&["-c:a", "flac"]),
        // APE is encoded from this WAV by Monkey's Audio afterwards.
        AudioFormat::Wav | AudioFormat::Ape => strings(&["-c:a", "pcm_s16le"]),
        AudioFormat::Aiff | AudioFormat::Caf | AudioFormat::Au => strings(&["-c:a", "pcm_s16be"]),
        AudioFormat::Alac => strings(&["-c:a", "alac"]),
        AudioFormat::Wv => strings(&["-c:a", "wavpack"]),
        AudioFormat::Ogg => strings(&[
            "-c:a",
            "libvorbis",
            "-q:a",
            opts.quality.pick("8", "6", "4"),
        ]),
        AudioFormat::Opus => strings(&[
            "-c:a",
            "libopus",
            "-b:a",
            &audio_rate(opts, "160k", "128k", "96k"),
        ]),
        AudioFormat::Wma => strings(&["-c:a", "wmav2", "-b:a", &br]),
        AudioFormat::Ac3 => strings(&[
            "-c:a",
            "ac3",
            "-b:a",
            &audio_rate(opts, "448k", "384k", "256k"),
        ]),
        AudioFormat::Mp2 => strings(&["-c:a", "mp2", "-b:a", &br]),
        AudioFormat::Mmf => strings(&["-c:a", "adpcm_yamaha", "-ar", "22050", "-ac", "1"]),
        AudioFormat::Amr => strings(&[
            "-c:a",
            "libopencore_amrnb",
            "-ar",
            "8000",
            "-ac",
            "1",
            "-b:a",
            "12.2k",
        ]),
    };
    out.extend(audio_tail(&out, opts));
    out
}
