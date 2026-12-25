//! The settings of the open tool.
use super::*;

impl FmxApp {
    /// Starts finding the recorder's devices, or picks up what was found.
    pub(super) fn poll_capture_devices(&mut self, ctx: &egui::Context) {
        if self.capture_devices.is_some() {
            return;
        }
        if let Some(rx) = &self.capture_rx {
            if let Ok(devices) = rx.try_recv() {
                self.capture_devices = Some(devices);
                self.capture_rx = None;
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ffmpeg = self.toolbox.get(External::Ffmpeg).map(Path::to_path_buf);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(capture::detect(ffmpeg.as_deref()));
            ctx.request_repaint();
        });
        self.capture_rx = Some(rx);
    }

    /// Shows the controls for the selected tool and updates its saved options.
    pub(super) fn options_ui(&mut self, ui: &mut egui::Ui) {
        let tool = self.tool;
        if matches!(tool, Tool::Record | Tool::RecordAudio | Tool::Screenshot) {
            self.poll_capture_devices(ui.ctx());
        }
        let mut configure_format = None;
        let has_ffmpeg = self.toolbox.get(External::Ffmpeg).is_some();
        let opts = &mut self.settings.options;
        match tool {
            Tool::Slideshow => {
                row(ui, tr("slideshow.photo_duration"), |ui| {
                    ui.add(
                        DragValue::new(&mut opts.slide_duration)
                            .range(1.0..=60.0)
                            .speed(0.1)
                            .suffix(" s"),
                    );
                });
                row(ui, tr("slideshow.transition"), |ui| {
                    combo(
                        ui,
                        "slide_transition",
                        &mut opts.slide_transition,
                        &SlideTransition::ALL,
                        |t| t.label().to_owned(),
                    );
                });
                if opts.slide_transition != SlideTransition::Cut {
                    row(ui, tr("slideshow.transition_duration"), |ui| {
                        ui.add(
                            DragValue::new(&mut opts.slide_transition_duration)
                                .range(0.1..=5.0)
                                .speed(0.1)
                                .suffix(" s"),
                        );
                    });
                }
                ui.label(tr("slideshow.details"));
                quality_row(ui, &mut opts.quality);
            }
            Tool::ToVideo(_) | Tool::JoinVideo | Tool::VideoMix => {
                quality_row(ui, &mut opts.quality);
                resolution_row(ui, &mut opts.resolution);
            }
            Tool::ToAudio(_) | Tool::Rotate | Tool::Speed | Tool::Delogo | Tool::PdfCompress => {
                quality_row(ui, &mut opts.quality);
            }
            Tool::ToImage(format) => {
                let preset = opts.image_presets.get(&format).copied();
                let summary = preset.map_or_else(
                    || tr("image_preset.none").to_owned(),
                    |p| image_preset_summary(p, quality_applies(format, has_ffmpeg)),
                );
                row_hint(ui, tr("image_preset.row"), &summary, |ui| {
                    if widgets::button(
                        ui,
                        Some(icons::SLIDERS),
                        tr("image_preset.configure"),
                        Kind::Secondary,
                        Size::Small,
                    )
                    .clicked()
                    {
                        configure_format = Some(format);
                    }
                });
                // A format preset sets quality and size itself.
                if preset.is_none() {
                    quality_row(ui, &mut opts.quality);
                }
                image_rows(ui, opts, preset.is_none());
                watermark_row(ui, &mut opts.edit, "image_wm_corner");
            }
            Tool::ImagesToPdf => {
                quality_row(ui, &mut opts.quality);
                image_rows(ui, opts, true);
                watermark_row(ui, &mut opts.edit, "image_wm_corner");
            }
            Tool::ToDevice(device) => {
                let p = device.profile();
                row(ui, tr("option.profile"), |ui| {
                    ui.label(trf(
                        "device.summary",
                        &[
                            ("w", &p.max_width),
                            ("h", &p.max_height),
                            ("profile", &p.profile),
                            ("kbps", &p.max_kbps),
                        ],
                    ));
                });
                quality_row(ui, &mut opts.quality);
            }
            Tool::BluRayToVideo => {
                disc_video_rows(ui, opts);
            }
            Tool::Crop => {
                row_hint(ui, tr("option.crop"), tr("hint.rect_exact"), |ui| {
                    let mut rect = opts.edit.crop.unwrap_or_default();
                    rect_editor(ui, &mut rect);
                    opts.edit.crop = Some(rect);
                });
                quality_row(ui, &mut opts.quality);
            }
            Tool::AddSubtitles => {
                row_hint(
                    ui,
                    tr("option.match_subtitles"),
                    tr("hint.match_subtitles"),
                    |ui| {
                        widgets::switch(ui, &mut opts.edit.match_subtitles);
                    },
                );
                if !opts.edit.match_subtitles {
                    row(ui, tr("option.subtitle_file"), |ui| {
                        file_slot(
                            ui,
                            SUBTITLE,
                            &mut opts.edit.subtitle,
                            &["srt", "ass", "ssa", "vtt"],
                        );
                    });
                }
            }
            Tool::JoinAudio | Tool::AudioMix => {
                quality_row(ui, &mut opts.quality);
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "join_audio",
                        &mut opts.join_audio_format,
                        &AudioFormat::ALL,
                        |f| f.label().to_owned(),
                    );
                });
            }
            Tool::Split => {
                row(ui, tr("option.split_mode"), |ui| {
                    widgets::segmented(
                        ui,
                        &mut opts.split_by_parts,
                        &[
                            (false, tr("option.split_by_time")),
                            (true, tr("option.split_by_parts")),
                        ],
                    );
                });
                if opts.split_by_parts {
                    row(ui, tr("option.parts"), |ui| {
                        ui.add(
                            DragValue::new(&mut opts.split_parts)
                                .range(2..=options::MAX_SPLIT_PARTS),
                        );
                    });
                } else {
                    row(ui, tr("option.segment_length"), |ui| {
                        ui.add(
                            DragValue::new(&mut opts.split_secs)
                                .range(options::MIN_SPLIT_SECS..=86_400.0)
                                .suffix(" s"),
                        );
                    });
                }
            }
            Tool::Compress => {
                row_hint(ui, tr("option.target_size"), tr("hint.target_size"), |ui| {
                    ui.add(
                        DragValue::new(&mut opts.target_size_mb)
                            .range(options::MIN_TARGET_MB..=options::MAX_TARGET_MB)
                            .suffix(" MB"),
                    );
                });
                resolution_row(ui, &mut opts.resolution);
            }
            Tool::ExtractFrames => {
                let hint = match opts.frame_mode {
                    FrameMode::Times => tr("frames.mode_times_hint"),
                    _ => tr("frames.range_hint"),
                };
                row_hint(ui, tr("frames.which"), hint, |ui| {
                    let choices = FrameMode::ALL.map(|m| (m, m.label()));
                    widgets::segmented(ui, &mut opts.frame_mode, &choices);
                });
                match opts.frame_mode {
                    FrameMode::Interval => {
                        row(ui, tr("option.interval"), |ui| {
                            ui.add(
                                DragValue::new(&mut opts.frame_interval_s)
                                    .range(
                                        options::MIN_FRAME_INTERVAL_S
                                            ..=options::MAX_FRAME_INTERVAL_S,
                                    )
                                    .speed(0.1)
                                    .suffix(" s"),
                            );
                        });
                    }
                    FrameMode::All => {}
                    FrameMode::Times => frame_times_rows(
                        ui,
                        &mut opts.frame_times,
                        &mut self.frame_times_text,
                        &mut self.frame_times_error,
                    ),
                }
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "frame_format",
                        &mut opts.frame_format,
                        &[
                            ImageFormat::Jpeg,
                            ImageFormat::Png,
                            ImageFormat::Webp,
                            ImageFormat::Bmp,
                        ],
                        |f| f.label().to_owned(),
                    );
                });
            }
            tool if tool_options::supports(tool) => tool_options::show(ui, tool, opts),
            Tool::Volume => volume_row(ui, &mut opts.audio.volume_db),
            Tool::PdfToImages => {
                row(ui, tr("option.dpi"), |ui| {
                    ui.add(
                        DragValue::new(&mut opts.pdf_dpi)
                            .range(options::MIN_PDF_DPI..=options::MAX_PDF_DPI),
                    );
                });
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "pdf_format",
                        &mut opts.pdf_image_format,
                        &[ImageFormat::Png, ImageFormat::Jpeg],
                        |f| f.label().to_owned(),
                    );
                });
            }
            Tool::DvdToVideo => {
                row(ui, tr("option.dvd_title"), |ui| {
                    ui.add(DragValue::new(&mut opts.dvd_title).range(0..=99))
                        .on_hover_text(tr("hint.dvd_title"));
                });
                disc_video_rows(ui, opts);
            }
            Tool::CdToAudio => {
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "cd_format",
                        &mut opts.cd_audio_format,
                        &[
                            AudioFormat::Mp3,
                            AudioFormat::Flac,
                            AudioFormat::Wav,
                            AudioFormat::Ogg,
                            AudioFormat::M4a,
                            AudioFormat::Opus,
                        ],
                        |f| f.label().to_owned(),
                    );
                });
                quality_row(ui, &mut opts.quality);
            }
            Tool::FolderToIso => {
                row(ui, tr("option.volume_label"), |ui| {
                    ui.add(
                        TextEdit::singleline(&mut opts.iso_label)
                            .char_limit(32)
                            .desired_width(160.0),
                    );
                });
            }
            Tool::IsoToCso => {
                row(ui, tr("option.compression"), |ui| {
                    theme::slider(
                        ui,
                        Slider::new(&mut opts.cso_level, 1..=options::MAX_CSO_LEVEL),
                    );
                });
            }
            Tool::Download => {
                let best = match self.link.as_ref().map(|l| &l.state) {
                    Some(LinkState::Ready(info)) => info.max_height,
                    _ => None,
                };
                download_rows(ui, &mut opts.download, best);
            }
            Tool::Record => {
                record_rows(ui, &mut opts.record, self.capture_devices.as_ref(), false);
            }
            Tool::RecordAudio => {
                record_rows(
                    ui,
                    &mut opts.sound_record,
                    self.capture_devices.as_ref(),
                    true,
                );
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "sound_format",
                        &mut opts.sound_format,
                        &[
                            AudioFormat::Mp3,
                            AudioFormat::Wav,
                            AudioFormat::Flac,
                            AudioFormat::Ogg,
                            AudioFormat::Opus,
                            AudioFormat::M4a,
                        ],
                        |f| f.label().to_owned(),
                    );
                });
            }
            Tool::Screenshot => {
                screenshot_rows(ui, &mut opts.screenshot, self.capture_devices.as_ref());
            }
            // The tools `has_options` lists have nothing to set.
            _ => {}
        }
        if tool == Tool::Speed {
            row_hint(ui, tr("option.speed"), tr("hint.speed"), |ui| {
                theme::slider(
                    ui,
                    Slider::new(&mut opts.speed, options::MIN_SPEED..=options::MAX_SPEED)
                        .suffix("×")
                        .step_by(0.05),
                );
            });
        }
        if tool == Tool::VideoMix {
            row(ui, tr("option.layout"), |ui| {
                let choices = MixLayout::ALL.map(|l| (l, l.label()));
                widgets::segmented(ui, &mut opts.mix_layout, &choices);
            });
        }
        if tool == Tool::Delogo {
            row_hint(ui, tr("option.logo_area"), tr("hint.rect_exact"), |ui| {
                rect_editor(ui, &mut opts.delogo)
            });
        }
        if let Some(format) = configure_format {
            self.open_image_preset(format);
        }
    }

    pub(super) fn advanced_video(&mut self, ui: &mut egui::Ui, format: VideoFormat) {
        let toolbox = &self.toolbox;
        let opts = &mut self.settings.options;
        widgets::collapsible_section(
            ui,
            "adv_video",
            Some(icons::SLIDERS),
            tr("section.output_settings"),
            None,
            |ui| {
                // The section's card holds the rows; no card of their own.
                {
                    let choices = format.encoder_choices();
                    if choices.len() > 1 {
                        row(ui, tr("option.codec"), |ui| {
                            combo(ui, "codec", &mut opts.video.encoder, choices, |e| {
                                e.label().to_owned()
                            });
                        });
                        row(ui, tr("option.hardware"), |ui| {
                            let available: Vec<HwAccel> = HwAccel::ALL
                                .into_iter()
                                .filter(|hw| {
                                    hw.suffix()
                                        .is_none_or(|s| toolbox.has_encoder(&format!("h264_{s}")))
                                })
                                .collect();
                            combo(ui, "hw", &mut opts.video.hw, &available, |h| {
                                h.label().to_owned()
                            });
                        });
                    }
                    row(ui, tr("option.video_bitrate"), |ui| {
                        optional_number(
                            ui,
                            &mut opts.video.bitrate_kbps,
                            4000,
                            100..=options::MAX_VIDEO_KBPS,
                            " kb/s",
                            tr("option.auto_quality"),
                        );
                    });
                    row(ui, tr("option.hw_decode_on"), |ui| {
                        widgets::switch(ui, &mut opts.video.hw_decode);
                    });
                    row(ui, tr("option.fps"), |ui| {
                        let mut choices: Vec<Option<u32>> = vec![None];
                        choices.extend(options::FRAME_RATES.map(Some));
                        combo(ui, "fps", &mut opts.video.fps, &choices, |f| {
                            f.map_or_else(|| tr("option.original").to_owned(), |n| n.to_string())
                        });
                    });
                }
                if !format.is_animation() {
                    audio_rows(ui, &mut opts.audio, true);
                }
            },
        );
    }

    pub(super) fn advanced_audio(&mut self, ui: &mut egui::Ui, lossy: bool) {
        let opts = &mut self.settings.options;
        widgets::collapsible_section(
            ui,
            "adv_audio",
            Some(icons::SLIDERS),
            tr("section.output_settings"),
            None,
            |ui| audio_rows(ui, &mut opts.audio, lossy),
        );
    }

    pub(super) fn edit_panel(&mut self, ui: &mut egui::Ui, video: bool) {
        let edit = &mut self.settings.options.edit;
        widgets::collapsible_section(
            ui,
            "edit_panel",
            Some(icons::SCISSORS),
            tr("section.edit"),
            None,
            |ui| {
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icons::INFO).color(theme::palette(ui).accent));
                            ui.label(RichText::new(tr("hint.edit_applies")).weak());
                        });
                    });
                trim_rows(ui, edit);
                if video {
                    row(ui, tr("option.crop"), |ui| {
                        let mut on = edit.crop.is_some();
                        dir::checkbox(ui, &mut on, "");
                        let mut rect = edit.crop.unwrap_or_default();
                        if on {
                            rect_editor(ui, &mut rect);
                        }
                        edit.crop = on.then_some(rect);
                    });
                    row(ui, tr("option.rotation"), |ui| {
                        let mut choices: Vec<Option<Rotation>> = vec![None];
                        choices.extend(Rotation::ALL.map(Some));
                        combo(ui, "edit_rotation", &mut edit.rotation, &choices, |r| {
                            r.map_or_else(
                                || tr("option.none_short").to_owned(),
                                |r| r.label().to_owned(),
                            )
                        });
                    });
                    row(ui, tr("option.subtitles"), |ui| {
                        file_slot(
                            ui,
                            SUBTITLE,
                            &mut edit.subtitle,
                            &["srt", "ass", "ssa", "vtt"],
                        );
                    });
                    watermark_row(ui, edit, "wm_corner");
                }
            },
        );
    }
}
