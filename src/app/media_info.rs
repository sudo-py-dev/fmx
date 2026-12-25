//! Details of one media file.
use super::*;

pub(super) fn start_media_info(ffmpeg: &Path, path: &Path, ctx: &egui::Context) -> MediaInfoDialog {
    let (tx, rx) = mpsc::channel();
    let dialog = MediaInfoDialog {
        name: crate::probe::display_tag(&file_name(path)),
        bytes: Arc::default(),
        result: None,
        rx,
    };
    let bytes = Arc::clone(&dialog.bytes);
    let (ffmpeg, path, ctx) = (ffmpeg.to_path_buf(), path.to_path_buf(), ctx.clone());
    std::thread::spawn(move || {
        if let Some(size) = files::file_size(&path) {
            let _ = bytes.set(size);
        }
        let result = ffmpeg::probe(&ffmpeg, &path, None)
            .map(|info| {
                let text = ffmpeg::describe(&ffmpeg, &path, None)
                    .unwrap_or_default()
                    .lines()
                    .filter(|line| {
                        !line.contains("At least one output file") && !line.starts_with("Exiting")
                    })
                    .take(500)
                    .map(crate::probe::display_tag)
                    .collect::<Vec<_>>()
                    .join("\n");
                MediaInfoDetails { info, text }
            })
            .map_err(|e| e.to_string());
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    dialog
}

pub(super) struct MediaInfoDetails {
    pub(super) info: crate::probe::MediaInfo,
    pub(super) text: String,
}

pub(super) struct MediaInfoDialog {
    pub(super) name: String,
    /// Its size, once the disk told it.
    pub(super) bytes: Arc<OnceLock<u64>>,
    pub(super) result: Option<Result<MediaInfoDetails, String>>,
    pub(super) rx: mpsc::Receiver<Result<MediaInfoDetails, String>>,
}

pub(super) fn media_info_dialog(
    ctx: &egui::Context,
    dialog: &MediaInfoDialog,
) -> egui::ModalResponse<()> {
    let screen = ctx.content_rect();
    let width = (screen.width() - 64.0).clamp(1.0, 520.0);
    dialog_box(ctx, "media_info_dialog").show(ctx, |ui| {
        ui.set_width(width);
        dir::vertical(ui, |ui| {
            ui.heading(tr("action.media_info"));
            ui.add(Label::new(RichText::new(&dialog.name).strong()).truncate())
                .on_hover_text(&dialog.name);
            ui.add_space(8.0);
            ScrollArea::vertical()
                .id_salt("media_info_body")
                .max_height((screen.height() - 204.0).max(40.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    media_info_contents(ui, dialog);
                });
            ui.add_space(12.0);
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                if widgets::button(ui, None, tr("action.close"), Kind::Secondary, Size::Regular)
                    .clicked()
                {
                    ui.close();
                }
            });
        });
    })
}

pub(super) fn media_info_contents(ui: &mut egui::Ui, dialog: &MediaInfoDialog) {
    if let Some(&bytes) = dialog.bytes.get() {
        row(ui, tr("info.size"), |ui| {
            ui.label(human_size(bytes));
        });
    }
    match &dialog.result {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("preview.loading"));
            });
        }
        Some(Err(error)) => {
            ui.label(tr("info.failed"));
            widgets::collapsible_section(
                ui,
                "media_info_technical",
                None,
                tr("info.technical"),
                None,
                |ui| {
                    ui.label(error);
                },
            );
        }
        Some(Ok(details)) => {
            let info = &details.info;
            if let Some(format) = &info.format {
                row(ui, tr("info.container"), |ui| {
                    ui.add(Label::new(format).wrap());
                });
            }
            if let Some(bitrate) = info.bitrate_bps {
                row(ui, tr("info.bitrate"), |ui| {
                    ui.label(format!("{:.1} kb/s", bitrate as f64 / 1000.0));
                });
            }
            if let Some(duration) = info.duration_s {
                row(ui, tr("info.duration"), |ui| {
                    ui.label(options::display_time(duration));
                });
            }
            if let (Some(w), Some(h)) = (info.width, info.height) {
                row(ui, tr("info.dimensions"), |ui| {
                    ui.label(format!("{w} × {h}"));
                });
            }
            if let Some(fps) = info.fps {
                row(ui, tr("info.frame_rate"), |ui| {
                    ui.label(format!("{fps:.2}"));
                });
            }
            for (label, present) in [
                ("info.video", info.has_video),
                ("info.audio", info.has_audio),
                ("info.subtitles", info.has_subtitles),
            ] {
                row(ui, tr(label), |ui| {
                    ui.label(tr(if present {
                        "info.present"
                    } else {
                        "info.absent"
                    }));
                });
            }
            for (position, stream) in info.streams.iter().enumerate() {
                ui.add_space(GROUP_GAP);
                ui.push_id(("stream", position), |ui| {
                    let kind = if stream.attached_picture {
                        tr("info.cover")
                    } else {
                        match stream.kind.as_str() {
                            "video" => tr("info.video"),
                            "audio" => tr("info.audio"),
                            "subtitle" => tr("info.subtitles"),
                            "data" => tr("info.data"),
                            "attachment" => tr("info.attachment"),
                            _ => tr("info.other"),
                        }
                    };
                    let title = format!("{} · {}", stream.index, kind);
                    pref_group(ui, Some((&title, "")), |ui| {
                        if let Some(codec) = &stream.codec {
                            row(ui, tr("info.codec"), |ui| {
                                ui.add(Label::new(codec).wrap());
                            });
                        }
                        if let Some(bitrate) = stream.bitrate_bps {
                            row(ui, tr("info.bitrate"), |ui| {
                                ui.label(format!("{:.1} kb/s", bitrate as f64 / 1000.0));
                            });
                        }
                        if let (Some(w), Some(h)) = (stream.width, stream.height) {
                            row(ui, tr("info.dimensions"), |ui| {
                                ui.label(format!("{w} × {h}"));
                            });
                        }
                        if let Some(rate) = stream.sample_rate {
                            row(ui, tr("info.sample_rate"), |ui| {
                                ui.label(format!("{rate} Hz"));
                            });
                        }
                        if let Some(channels) = stream.channels {
                            row(ui, tr("info.channels"), |ui| {
                                ui.label(channels.to_string());
                            });
                        }
                        if let Some(language) = &stream.language {
                            row(ui, tr("info.language"), |ui| {
                                ui.add(Label::new(language).wrap());
                            });
                        }
                    });
                });
            }
            if info.stream_count > info.streams.len() {
                ui.label(tr("info.stream_limit"));
            }
            ui.add_space(8.0);
            widgets::collapsible_section(
                ui,
                "media_info_technical",
                None,
                tr("info.technical"),
                None,
                |ui| {
                    ScrollArea::both()
                        .id_salt("media_info_raw")
                        .max_height(180.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            // Diagnostic output keeps its line structure and a compact font.
                            ui.add(
                                Label::new(
                                    RichText::new(&details.text)
                                        .font(egui::FontId::monospace(11.0)),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            );
                        });
                },
            );
        }
    }
}

impl FmxApp {
    pub(super) fn show_media_info(&mut self, index: usize, ctx: &egui::Context) {
        if let (Some(ffmpeg), Some(path)) =
            (self.toolbox.get(External::Ffmpeg), self.files.get(index))
        {
            self.media_info = Some(start_media_info(ffmpeg, path, ctx));
        }
    }

    pub(super) fn media_info_page(&mut self, ui: &mut egui::Ui) {
        self.add_buttons(ui);
        if self.files.is_empty() {
            self.media_inspector = None;
            self.inspected_path = None;
            ui.add_space(12.0);
            ui.label(tr("info.choose_file"));
            return;
        }
        ui.add_space(12.0);
        self.preview_index = self.preview_index.min(self.files.len() - 1);
        let mut rescan = false;
        ui.horizontal_wrapped(|ui| {
            ComboBox::from_id_salt("inspected_file")
                .selected_text(crate::probe::display_tag(&file_name(
                    &self.files[self.preview_index],
                )))
                .width(ui.available_width().min(440.0))
                .show_ui(ui, |ui| {
                    for (index, path) in self.files.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.preview_index,
                            index,
                            crate::probe::display_tag(&file_name(path)),
                        );
                    }
                });
            rescan = widgets::button(
                ui,
                Some(icons::ARROW_CLOCKWISE),
                tr("action.rescan"),
                Kind::Secondary,
                Size::Small,
            )
            .clicked();
        });
        let path = self.files[self.preview_index].clone();
        if rescan || self.inspected_path.as_ref() != Some(&path) {
            self.media_inspector = self
                .toolbox
                .get(External::Ffmpeg)
                .map(|ffmpeg| start_media_info(ffmpeg, &path, ui.ctx()));
            self.inspected_path = Some(path);
        }
        if let Some(dialog) = self.media_inspector.as_mut() {
            if let Ok(result) = dialog.rx.try_recv() {
                dialog.result = Some(result);
            }
            ui.add_space(12.0);
            theme::page_scroll()
                .id_salt("inspector_body")
                .show(ui, |ui| {
                    media_info_contents(ui, dialog);
                });
        } else {
            ui.label(tr("info.failed"));
        }
    }

    /// A centered, bounded summary; raw probe output is secondary.
    pub(super) fn media_info_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.media_info else {
            return;
        };
        if dialog.result.is_none() {
            match dialog.rx.try_recv() {
                Ok(result) => dialog.result = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    dialog.result = Some(Err(tr("info.failed").to_owned()));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let modal = media_info_dialog(ctx, dialog);
        if modal.should_close() {
            self.media_info = None;
        }
    }
}
