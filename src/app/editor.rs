//! The page of one tool, and its main button.
use super::*;

pub(super) fn has_options(tool: Tool) -> bool {
    !matches!(
        tool,
        Tool::Mux
            | Tool::MediaInfo
            | Tool::RemoveImageMetadata
            | Tool::RemoveAudio
            | Tool::Normalize
            | Tool::Repair
            | Tool::PdfToText
            | Tool::PdfToHtml
            | Tool::PdfToWord
            | Tool::OfficeToPdf
            | Tool::PdfMerge
            | Tool::PdfSplit
            | Tool::CsoToIso
            | Tool::PdfToExcel
            | Tool::DiscToIso
            | Tool::ExtractSubtitles
            | Tool::ToEbook(_)
    )
}

/// The first sentence of a tool's description, for the editor header. The
/// full text is shown on hover. Text without a sentence break is kept whole.
pub(super) fn first_sentence(text: &str) -> &str {
    let end = [". ", "。", "! ", "? "]
        .iter()
        .filter_map(|mark| text.find(mark).map(|i| i + mark.trim_end().len()))
        .min();
    match end {
        Some(end) if end < text.len() => text[..end].trim_end(),
        _ => text,
    }
}

impl FmxApp {
    /// The collage canvas beside its inspector, filling `size`.
    pub(super) fn collage_workspace(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let (workspace, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let wide = size.x >= 680.0;
        let inspector_width = if wide {
            320.0
        } else {
            (size.x * 0.42).clamp(160.0, 240.0)
        };
        let inspector = egui::Rect::from_min_max(
            egui::pos2(workspace.max.x - inspector_width, workspace.min.y),
            workspace.max,
        );
        let canvas = egui::Rect::from_min_max(
            workspace.min,
            egui::pos2(inspector.min.x - 12.0, workspace.max.y),
        );
        let p = theme::palette(ui);
        ui.painter().rect_filled(inspector, 10, p.sunken);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inspector.shrink(14.0))
                .layout(dir::column()),
            |ui| {
                ui.set_width(inspector_width - 28.0);
                theme::page_scroll()
                    .id_salt(("collage_inspector", self.collage_editor.tab()))
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        self.collage_editor.inspector(
                            ui,
                            &mut self.files,
                            &mut self.settings.options,
                        );
                        if self.collage_editor.output_tab() {
                            let opts = &mut self.settings.options;
                            ui.separator();
                            ui.label(tr("option.quality"));
                            ui.horizontal_wrapped(|ui| {
                                for quality in Quality::ALL {
                                    ui.selectable_value(
                                        &mut opts.quality,
                                        quality,
                                        quality.label(),
                                    );
                                }
                            });
                            dir::checkbox(ui, &mut opts.grayscale, tr("option.grayscale"));
                            ui.separator();
                            ui.label(tr("option.watermark"));
                            if let Some(path) = &opts.edit.watermark {
                                ui.label(
                                    RichText::new(
                                        path.file_name().unwrap_or_default().to_string_lossy(),
                                    )
                                    .small(),
                                );
                            }
                            ui.horizontal_wrapped(|ui| {
                                let choose = ui.button(tr("action.choose")).clicked();
                                let exts = &["png", "jpg", "jpeg", "webp"];
                                if let Some(path) = choose_file(ui, WATERMARK, choose, exts) {
                                    opts.edit.watermark = Some(path);
                                }
                                if opts.edit.watermark.is_some()
                                    && widgets::icon_button(
                                        ui,
                                        icons::X,
                                        tr("action.clear"),
                                        Kind::Ghost,
                                        Size::Small,
                                    )
                                    .clicked()
                                {
                                    opts.edit.watermark = None;
                                }
                            });
                            if opts.edit.watermark.is_some() {
                                let mut corner =
                                    opts.edit.watermark_corner.unwrap_or(Corner::BottomRight);
                                combo(
                                    ui,
                                    "collage_watermark_corner",
                                    &mut corner,
                                    &Corner::ALL,
                                    |corner| corner.label().to_owned(),
                                );
                                opts.edit.watermark_corner = Some(corner);
                            }
                        }
                    });
            },
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(canvas)
                .layout(dir::column()),
            |ui| {
                self.collage_editor.show(
                    ui,
                    &mut self.files,
                    &mut self.settings.options,
                    self.toolbox.get(External::Ffmpeg).map(Path::to_path_buf),
                );
            },
        );
    }

    /// The tool window: files on the left, settings (or the video) on the right,
    /// sized to the window so nothing scrolls except long lists.
    pub(super) fn task_editor(&mut self, ui: &mut egui::Ui) {
        self.editor_header(ui);
        ui.add_space(12.0);
        if self.tool == Tool::MediaInfo {
            self.media_info_page(ui);
            return;
        }
        if self.tool == Tool::JoinImages {
            self.add_buttons(ui);
            ui.add_space(8.0);
            self.collage_editor.prepare(&mut self.settings.options);
            // The canvas and inspector need room to work; a short window
            // scrolls the page instead of squeezing them until they spill over.
            let size = ui.available_size();
            if size.y >= COLLAGE_MIN_HEIGHT {
                self.collage_workspace(ui, size);
            } else {
                theme::page_scroll().id_salt("collage_page").show(ui, |ui| {
                    let size = egui::vec2(ui.available_width(), COLLAGE_MIN_HEIGHT);
                    self.collage_workspace(ui, size);
                });
            }
            return;
        }
        let (title, help) = self.input_heading();
        // A capture has nothing to add, so its first step is never "done".
        let input_done =
            self.tool.input_kind() != InputKind::Capture && self.input_missing().is_none();
        // Settings wait for the input, except for captures, which have none.
        let settings_ready = input_done || self.tool.input_kind() == InputKind::Capture;
        let size = ui.available_size();
        match self.settings_heading() {
            None if size.y >= PANEL_MIN_HEIGHT => step_panel(
                ui,
                size,
                1,
                StepState::first(input_done),
                title,
                &help,
                |ui| {
                    self.input_ui(ui, true);
                },
            ),
            None => {
                theme::page_scroll()
                    .id_salt("editor_stacked")
                    .show(ui, |ui| {
                        step(ui, 1, StepState::first(input_done), title, &help, |ui| {
                            self.input_ui(ui, false)
                        });
                    });
            }
            Some((settings_title, settings_help))
                if size.x >= TWO_COLUMN_MIN_WIDTH
                    && size.y >= PANEL_MIN_HEIGHT
                    && self.tool.input_kind() != InputKind::Capture =>
            {
                let preview = self.preview_mode();
                let share = if preview.is_some() {
                    FILES_SHARE_BESIDE_PREVIEW
                } else {
                    FILES_SHARE
                };
                let left = ((size.x - PANEL_GAP) * share).floor().max(FILES_MIN_WIDTH);
                let right = size.x - PANEL_GAP - left;
                ui.horizontal_top(|ui| {
                    let files = egui::vec2(left, size.y);
                    step_panel(
                        ui,
                        files,
                        1,
                        StepState::first(input_done),
                        title,
                        &help,
                        |ui| {
                            self.input_ui(ui, true);
                        },
                    );
                    ui.add_space(PANEL_GAP - ui.spacing().item_spacing.x);
                    let settings = egui::vec2(right, size.y);
                    step_panel(
                        ui,
                        settings,
                        2,
                        StepState::later(settings_ready),
                        settings_title,
                        settings_help,
                        |ui| {
                            let reserve = match preview {
                                Some(mode) if mode.clip => PREVIEW_RESERVE_CLIP,
                                _ => PREVIEW_RESERVE_AREA,
                            };
                            let preview_height =
                                (ui.available_height() - reserve).max(MIN_PREVIEW_HEIGHT);
                            theme::page_scroll()
                                .id_salt("settings_panel")
                                .auto_shrink([false; 2])
                                .show(ui, |ui| self.settings_step(ui, preview_height));
                        },
                    );
                });
            }
            Some((settings_title, settings_help)) => {
                theme::page_scroll()
                    .id_salt("editor_stacked")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        step(
                            ui,
                            1,
                            StepState::first(input_done),
                            title,
                            stacked_files_help(&help, input_done),
                            |ui| self.input_ui(ui, false),
                        );
                        ui.add_space(12.0);
                        step(
                            ui,
                            2,
                            StepState::later(settings_ready),
                            settings_title,
                            settings_help,
                            |ui| {
                                self.settings_step(ui, STACKED_PREVIEW_HEIGHT);
                            },
                        );
                    });
            }
        }
    }

    /// A GNOME-style page header: a back button at the start edge and the
    /// tool's name centered over the page, with its purpose below.
    pub(super) fn editor_header(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), theme::BUTTON_HEIGHT),
            egui::Sense::hover(),
        );
        ui.painter().text(
            row.center(),
            egui::Align2::CENTER_CENTER,
            self.tool_title(),
            egui::FontId::proportional(17.0),
            p.text,
        );
        // GNOME's thin back chevron at the start edge, pointing that way.
        let back = if dir::is_rtl() {
            icons::CARET_RIGHT
        } else {
            icons::CARET_LEFT
        };
        let mut start = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row)
                .layout(dir::leading(Align::Center)),
        );
        if widgets::icon_button(
            &mut start,
            back,
            trf("hint.back_to", &[("category", &self.browse_label())]),
            Kind::Ghost,
            Size::Regular,
        )
        .clicked()
        {
            self.in_editor = false;
        }
        let mut end = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("editor_actions")
                .max_rect(row)
                .layout(dir::trailing(Align::Center)),
        );
        self.tool_menu(&mut end, self.tool, None);
        self.presets_button(&mut end);
        let full = self.tool.description();
        let short = first_sentence(full);
        ui.vertical_centered(|ui| {
            let label = ui.add(egui::Label::new(RichText::new(short).color(p.text_weak)).wrap());
            // The rest of the text stays one hover away.
            if short.len() < full.len() {
                label.on_hover_text(full);
            }
        });
        if let Some(reason) = self.unavailable_reason(self.tool) {
            ui.add_space(4.0);
            ui.vertical_centered(|ui| widgets::chip(ui, icons::WARNING, &reason, p.warning));
        }
    }

    /// The second step's title and help, or `None` when the tool has nothing to set.
    pub(super) fn settings_heading(&self) -> Option<(&'static str, &'static str)> {
        match self.tool {
            Tool::Trim => Some((tr("step.trim"), tr("help.trim"))),
            Tool::Crop => Some((tr("step.crop"), tr("help.crop"))),
            Tool::Delogo => Some((tr("step.delogo"), tr("help.delogo"))),
            Tool::Rotate => Some((tr("step.rotate"), tr("help.rotate"))),
            tool if has_options(tool) => Some((tr("step.settings"), tr("help.settings"))),
            _ => None,
        }
    }

    pub(super) fn settings_step(&mut self, ui: &mut egui::Ui, preview_height: f32) {
        if let Some(mode) = self.preview_mode() {
            self.inline_preview(ui, mode, preview_height);
            ui.add_space(12.0);
        }
        if self.tool == Tool::EditTags {
            self.tag_editor.sync(&self.files, &self.details);
            self.tag_editor.show(ui);
            return;
        }
        if self.tool == Tool::Trim {
            trim_settings(ui, &mut self.settings.options);
        } else {
            line_rows(ui, |ui| self.options_ui(ui));
        }
        if let Tool::ToVideo(format) = self.tool {
            ui.add_space(4.0);
            self.advanced_video(ui, format);
            self.edit_panel(ui, true);
        } else if let Tool::ToDevice(_) = self.tool {
            ui.add_space(4.0);
            self.edit_panel(ui, true);
        } else if let Tool::ToAudio(format) = self.tool {
            ui.add_space(4.0);
            self.advanced_audio(ui, !format.is_lossless());
            self.edit_panel(ui, false);
        }
    }

    /// The editor's sticky footer: what will happen, or what is still missing,
    /// next to the main action.
    pub(super) fn action_bar(&mut self, ui: &mut egui::Ui) {
        if self.tool == Tool::MediaInfo {
            ui.label(tr("info.read_only"));
            return;
        }
        let p = theme::palette(ui);
        let blocker = self.blocker();
        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                let (icon, label) = self.primary_action();
                if ui
                    .add_enabled_ui(blocker.is_none(), |ui| {
                        widgets::button(ui, Some(icon), label, Kind::Primary, Size::Large)
                    })
                    .inner
                    .on_hover_text(ui.ctx().format_shortcut(&ENQUEUE))
                    .clicked()
                {
                    self.enqueue(ui.ctx());
                }
                ui.add_space(10.0);
                ui.with_layout(dir::leading(Align::Center), |ui| {
                    let (glyph, color, text, text_color) = match &blocker {
                        Some(reason) => (icons::INFO, p.text_weak, reason.clone(), p.text_weak),
                        None => (icons::CHECK_CIRCLE, p.success, self.ready_summary(), p.text),
                    };
                    ui.label(RichText::new(glyph).size(20.0).color(color));
                    // One line in the room the folder buttons leave; the full
                    // sentence is a tooltip when it is cut short.
                    let picker = if blocker.is_none() {
                        self.output_dir_picker_width(ui) + ui.spacing().item_spacing.x
                    } else {
                        0.0
                    };
                    ui.scope(|ui| {
                        ui.set_max_width((ui.available_width() - picker).max(60.0));
                        ui.add(Label::new(RichText::new(&text).color(text_color)).truncate())
                            .on_hover_text(&text);
                    });
                    if blocker.is_none() {
                        self.output_dir_picker(ui);
                    }
                });
            });
        });
    }

    pub(super) fn primary_action(&self) -> (&'static str, &'static str) {
        match self.tool {
            Tool::Record | Tool::RecordAudio => (icons::RECORD, tr("action.start_recording")),
            Tool::Screenshot => (icons::CAMERA, tr("action.take_screenshot")),
            Tool::Download => (icons::DOWNLOAD, tr("action.download")),
            _ => (icons::LIST_PLUS, tr("action.enqueue")),
        }
    }

    /// What the window bar shows: the open tool, search results, Favorites or
    /// the category. Empty only if there is nothing better than the app name.
    pub(super) fn page_title(&self) -> String {
        if self.in_editor {
            self.tool_title()
        } else if !self.search.trim().is_empty() {
            tr("grid.results").to_owned()
        } else if self.show_favorites {
            tr("favorites.title").to_owned()
        } else {
            self.category.label().to_owned()
        }
    }

    pub(super) fn tool_title(&self) -> String {
        match self.tool {
            Tool::ToVideo(_) | Tool::ToAudio(_) | Tool::ToImage(_) => {
                trf("title.convert_to", &[("format", &self.tool.label())])
            }
            tool => tool.label().to_owned(),
        }
    }
}
