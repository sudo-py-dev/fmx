//! Settings kept for each image format.
use super::*;

/// The Configure Preset box for one image format.
pub(super) struct ImagePresetDialog {
    pub(super) format: ImageFormat,
    pub(super) preset: options::ImageFormatPreset,
    /// The format already had a preset, so it can be removed.
    pub(super) existed: bool,
}

/// What a format preset does, in one line: its quality and width limit.
/// Whether a preset's quality changes the output: the format is lossy and the
/// encoder that will write it reads the setting (WebP needs ffmpeg's libwebp;
/// the native fallback is lossless).
pub(super) fn quality_applies(format: ImageFormat, has_ffmpeg: bool) -> bool {
    format.has_quality() && (format != ImageFormat::Webp || has_ffmpeg)
}

pub(super) fn image_preset_summary(
    preset: options::ImageFormatPreset,
    show_quality: bool,
) -> String {
    let width = preset.max_width.map_or_else(
        || tr("image_preset.original_width").to_owned(),
        |px| trf("image_preset.width_px", &[("px", &px)]),
    );
    if show_quality {
        trf(
            "image_preset.summary",
            &[("quality", &preset.quality), ("width", &width)],
        )
    } else {
        width
    }
}

/// Image size, rotation and grayscale rows; `show_size` is off when a format
/// preset sets the size instead.
pub(super) fn image_rows(ui: &mut egui::Ui, opts: &mut options::Options, show_size: bool) {
    if show_size {
        row(ui, tr("option.max_side"), |ui| {
            optional_number(
                ui,
                &mut opts.image_max_side,
                1920,
                options::MIN_IMAGE_SIDE..=options::MAX_IMAGE_SIDE,
                " px",
                tr("option.original"),
            );
        });
    }
    row(ui, tr("option.rotation"), |ui| {
        let mut choices: Vec<Option<Rotation>> = vec![None];
        choices.extend(Rotation::ALL.map(Some));
        combo(
            ui,
            "image_rotation",
            &mut opts.image_rotation,
            &choices,
            |r| {
                r.map_or_else(
                    || tr("option.none_short").to_owned(),
                    |r| r.label().to_owned(),
                )
            },
        );
    });
    switch_row(ui, tr("option.grayscale"), &mut opts.grayscale);
}

impl FmxApp {
    /// Opens Configure Preset for `format`, starting from its preset or, when
    /// it has none, from the current shared settings.
    pub(super) fn open_image_preset(&mut self, format: ImageFormat) {
        let opts = &self.settings.options;
        let existing = opts.image_presets.get(&format).copied();
        let preset = existing.unwrap_or(options::ImageFormatPreset {
            quality: opts.quality.pick(92, 82, 65),
            max_width: opts.image_max_side,
        });
        self.image_preset_dialog = Some(ImagePresetDialog {
            format,
            preset,
            existed: existing.is_some(),
        });
    }

    /// The Configure Preset box: quality and maximum width for one image format.
    pub(super) fn image_preset_window(&mut self, ctx: &egui::Context) {
        enum Outcome {
            Save,
            Remove,
        }
        let Some(dialog) = &mut self.image_preset_dialog else {
            return;
        };
        let width = (ctx.content_rect().width() - 64.0).clamp(1.0, 440.0);
        let format = dialog.format;
        let adjustable = quality_applies(format, self.toolbox.get(External::Ffmpeg).is_some());
        let mut outcome = None;
        let modal = dialog_box(ctx, "image_preset_dialog").show(ctx, |ui| {
            ui.set_width(width);
            dir::vertical(ui, |ui| {
                ui.heading(trf("image_preset.title", &[("format", &format.label())]));
                ui.add_space(4.0);
                let hint = if adjustable {
                    trf("image_preset.hint", &[("format", &format.label())])
                } else if format.has_quality() {
                    // Without ffmpeg, WebP is written by the lossless native encoder.
                    trf("image_preset.no_encoder", &[("format", &format.label())])
                } else {
                    trf("image_preset.lossless", &[("format", &format.label())])
                };
                ui.add(Label::new(RichText::new(hint).color(theme::palette(ui).text_weak)).wrap());
                ui.add_space(10.0);
                if adjustable {
                    row_hint(
                        ui,
                        tr("option.quality"),
                        tr("image_preset.quality_hint"),
                        |ui| {
                            theme::slider(
                                ui,
                                Slider::new(
                                    &mut dialog.preset.quality,
                                    options::MIN_IMAGE_QUALITY..=options::MAX_IMAGE_QUALITY,
                                ),
                            );
                        },
                    );
                }
                row_hint(
                    ui,
                    tr("image_preset.max_width"),
                    tr("image_preset.max_width_hint"),
                    |ui| {
                        optional_number(
                            ui,
                            &mut dialog.preset.max_width,
                            1920,
                            options::MIN_IMAGE_SIDE..=options::MAX_IMAGE_SIDE,
                            " px",
                            tr("option.original"),
                        );
                    },
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if dialog.existed
                        && widgets::button(
                            ui,
                            None,
                            tr("image_preset.remove"),
                            Kind::Ghost,
                            Size::Regular,
                        )
                        .clicked()
                    {
                        outcome = Some(Outcome::Remove);
                    }
                    ui.with_layout(dir::trailing(Align::Center), |ui| {
                        if widgets::button(
                            ui,
                            None,
                            tr("action.save"),
                            Kind::Primary,
                            Size::Regular,
                        )
                        .clicked()
                        {
                            outcome = Some(Outcome::Save);
                        }
                        if widgets::button(
                            ui,
                            None,
                            tr("action.cancel"),
                            Kind::Secondary,
                            Size::Regular,
                        )
                        .clicked()
                        {
                            ui.close();
                        }
                    });
                });
            });
        });
        match outcome {
            Some(Outcome::Save) => {
                let dialog = self.image_preset_dialog.take().expect("open");
                self.settings
                    .options
                    .image_presets
                    .insert(format, dialog.preset.clamped());
                self.toasts.push(
                    ToastKind::Success,
                    trf("image_preset.saved", &[("format", &format.label())]),
                );
            }
            Some(Outcome::Remove) => {
                self.image_preset_dialog = None;
                self.settings.options.image_presets.remove(&format);
                self.toasts.push(
                    ToastKind::Success,
                    trf("image_preset.removed", &[("format", &format.label())]),
                );
            }
            None if modal.should_close() => self.image_preset_dialog = None,
            None => {}
        }
    }
}
