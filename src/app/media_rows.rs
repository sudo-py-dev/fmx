//! Settings that several media tools share.
use super::*;

/// Trim's options as a GNOME boxed list; its in and out points are set
/// under the video.
pub(super) fn trim_settings(ui: &mut egui::Ui, opts: &mut Options) {
    line_rows(ui, |ui| {
        widgets::pref_row(ui, tr("option.stream_copy"), tr("hint.stream_copy"), |ui| {
            widgets::switch(ui, &mut opts.stream_copy);
        });
        // Re-encoding settings matter only without a fast cut.
        if !opts.stream_copy {
            widgets::pref_row(ui, tr("option.quality"), tr("hint.quality"), |ui| {
                let choices = Quality::ALL.map(|v| (v, v.label()));
                widgets::segmented(ui, &mut opts.quality, &choices);
            });
            widgets::pref_row(ui, tr("option.resolution"), tr("hint.resolution"), |ui| {
                combo(
                    ui,
                    "resolution",
                    &mut opts.resolution,
                    &Resolution::ALL,
                    |v| v.label(),
                );
            });
        }
    });
}

pub(super) fn quality_row(ui: &mut egui::Ui, q: &mut Quality) {
    row_hint(ui, tr("option.quality"), tr("hint.quality"), |ui| {
        let choices = Quality::ALL.map(|v| (v, v.label()));
        widgets::segmented(ui, q, &choices);
    });
}

pub(super) fn resolution_row(ui: &mut egui::Ui, r: &mut Resolution) {
    row_hint(ui, tr("option.resolution"), tr("hint.resolution"), |ui| {
        combo(ui, "resolution", r, &Resolution::ALL, |v| v.label())
    });
}

pub(super) fn volume_row(ui: &mut egui::Ui, db: &mut f32) {
    row(ui, tr("option.volume"), |ui| {
        theme::slider(
            ui,
            Slider::new(db, -options::MAX_VOLUME_DB..=options::MAX_VOLUME_DB)
                .suffix(" dB")
                .step_by(0.5),
        );
    });
}

pub(super) fn time_input(
    ui: &mut egui::Ui,
    text: &mut String,
    desired_width: f32,
    hint_text: &str,
    other_time: Option<(&str, bool)>,
) {
    let p = theme::palette(ui);
    let trimmed = text.trim().to_owned();
    let is_malformed = !trimmed.is_empty()
        && (trimmed.len() > 32
            || trimmed.chars().any(|c| c.is_control())
            || options::parse_timestamp(&trimmed).is_err());

    let is_empty_window = if !is_malformed && !trimmed.is_empty() {
        if let Some((other_str, is_other_start)) = other_time {
            let other_trimmed = other_str.trim();
            if !other_trimmed.is_empty() {
                if let (Ok(Some(my_val)), Ok(Some(other_val))) = (
                    options::parse_timestamp(&trimmed),
                    options::parse_timestamp(other_trimmed),
                ) {
                    if is_other_start {
                        my_val <= other_val
                    } else {
                        my_val >= other_val
                    }
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };

    let mut widget = TextEdit::singleline(text).desired_width(desired_width);
    if !hint_text.is_empty() {
        widget = widget.hint_text(hint_text);
    }
    let response = ui.add(widget);
    if is_malformed {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.5, p.danger),
            StrokeKind::Inside,
        );
        let _ = response.on_hover_text(trf("error.bad_timestamp", &[("value", &trimmed)]));
    } else if is_empty_window {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.5, p.danger),
            StrokeKind::Inside,
        );
        let _ = response.on_hover_text(tr("error.empty_trim"));
    }
}

pub(super) fn trim_rows(ui: &mut egui::Ui, edit: &mut Edit) {
    row(ui, tr("option.start"), |ui| {
        let end_clone = edit.trim_end.clone();
        time_input(
            ui,
            &mut edit.trim_start,
            140.0,
            tr("hint.timestamp"),
            Some((&end_clone, false)),
        );
    });
    row(ui, tr("option.end"), |ui| {
        let start_clone = edit.trim_start.clone();
        time_input(
            ui,
            &mut edit.trim_end,
            140.0,
            tr("hint.timestamp"),
            Some((&start_clone, true)),
        );
    });
}

/// The audio options' rows, for the card they sit in.
pub(super) fn audio_rows(ui: &mut egui::Ui, audio: &mut options::AudioSettings, lossy: bool) {
    {
        if lossy {
            row(ui, tr("option.audio_bitrate"), |ui| {
                optional_number(
                    ui,
                    &mut audio.bitrate_kbps,
                    192,
                    8..=options::MAX_AUDIO_KBPS,
                    " kb/s",
                    tr("option.auto_quality"),
                );
            });
        }
        row(ui, tr("option.sample_rate"), |ui| {
            let mut choices: Vec<Option<u32>> = vec![None];
            choices.extend(options::SAMPLE_RATES.map(Some));
            combo(ui, "sample_rate", &mut audio.sample_rate, &choices, |r| {
                r.map_or_else(|| tr("option.original").to_owned(), |hz| format!("{hz} Hz"))
            });
        });
        row(ui, tr("option.channels"), |ui| {
            combo(ui, "channels", &mut audio.channels, &Channels::ALL, |c| {
                c.label().to_owned()
            });
        });
        volume_row(ui, &mut audio.volume_db);
    }
}

pub(super) fn rect_editor(ui: &mut egui::Ui, rect: &mut Rect) {
    for (label, value) in [
        ("x", &mut rect.x),
        ("y", &mut rect.y),
        ("w", &mut rect.w),
        ("h", &mut rect.h),
    ] {
        ui.label(RichText::new(label).weak());
        ui.add(DragValue::new(value).range(0..=16_384));
    }
}

/// The format, quality and size of a video made from a disc.
pub(super) fn disc_video_rows(ui: &mut egui::Ui, opts: &mut Options) {
    row(ui, tr("option.output_format"), |ui| {
        combo(
            ui,
            "disc_format",
            &mut opts.disc_video_format,
            &[
                VideoFormat::Mp4,
                VideoFormat::Mkv,
                VideoFormat::Avi,
                VideoFormat::Webm,
                VideoFormat::Mpg,
            ],
            |f| f.label().to_owned(),
        );
    });
    quality_row(ui, &mut opts.quality);
    resolution_row(ui, &mut opts.resolution);
}

pub(super) fn watermark_row(ui: &mut egui::Ui, edit: &mut Edit, corner_id: &str) {
    row(ui, tr("option.watermark"), |ui| {
        file_slot(
            ui,
            WATERMARK,
            &mut edit.watermark,
            &["png", "jpg", "jpeg", "webp", "bmp"],
        );
        if edit.watermark.is_some() {
            let mut corner = edit.watermark_corner.unwrap_or(Corner::BottomRight);
            combo(ui, corner_id, &mut corner, &Corner::ALL, |c| {
                c.label().to_owned()
            });
            edit.watermark_corner = Some(corner);
        }
    });
}
