//! Saved presets: their cards, menu and dialog.
use super::*;

/// The name box for saving the open tool as a preset, or renaming one.
pub(super) struct PresetDialog {
    /// The preset being renamed; `None` saves a new one.
    pub(super) id: Option<u32>,
    pub(super) name: String,
}

/// What a preset does, for its card: the tool, and the size limit for images.
pub(super) fn preset_summary(preset: &settings::Preset) -> String {
    let tool = preset.tool.label();
    match (preset.tool.input_kind(), preset.options.image_max_side) {
        (InputKind::Images | InputKind::Photos, Some(side)) => {
            format!("{tool} · {}", trf("preset.max_side", &[("px", &side)]))
        }
        _ => tool.to_owned(),
    }
}

/// Whether a preset of `tool` runs on `path` as it is: a name of a kind the tool
/// takes. Tools that take folders, drives or nothing open their editor instead.
pub(super) fn preset_takes(tool: Tool, path: &Path) -> bool {
    let exts = tool.input_kind().extensions();
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| exts.contains(&e.to_ascii_lowercase().as_str()))
}

impl FmxApp {
    /// Lists the presets in the right-click menu, if it is on.
    pub(super) fn presets_changed(&mut self) {
        if self.settings.presets.is_empty() && self.settings.favorite_tools.is_empty() {
            self.show_favorites = false;
        }
        if shell::supported() {
            let presets = self.settings.presets.clone();
            shell::refresh_in_background(presets);
        }
    }

    /// Opens a preset's tool with its settings, or runs it at once on the files
    /// already added when they all fit it.
    pub(super) fn use_preset(&mut self, id: u32, ctx: &egui::Context) {
        let Some(preset) = self.settings.preset(id).cloned() else {
            return;
        };
        let files_fit = !self.files.is_empty()
            && self.look.missing.is_none()
            && self.files.iter().all(|f| preset_takes(preset.tool, f));
        if files_fit {
            let files = std::mem::take(&mut self.files);
            self.run_preset(id, files, ctx);
            self.in_editor = false;
            return;
        }
        self.open_preset(id);
    }

    /// Opens a preset's tool with its settings, without running it.
    pub(super) fn open_preset(&mut self, id: u32) {
        let Some(preset) = self.settings.preset(id).cloned() else {
            return;
        };
        self.select_tool(preset.tool);
        let edit = std::mem::take(&mut self.settings.options.edit);
        let photos = std::mem::take(&mut self.settings.options.collage_photos);
        let image_presets = std::mem::take(&mut self.settings.options.image_presets);
        self.settings.options = Options {
            edit,
            collage_photos: photos,
            image_presets,
            ..preset.options
        };
    }

    /// Saved presets as cards: a click runs one on the files already added, or
    /// opens its tool with its settings.
    pub(super) fn preset_cards(&mut self, ui: &mut egui::Ui) {
        let card_width = widgets::card_width(ui);
        let mut picked = None;
        let presets = self.settings.presets.clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = widgets::CARD_GAP;
            for preset in &presets {
                widgets::tool_card_cell(ui, card_width, |ui| {
                    ui.push_id(("preset", preset.id), |ui| {
                        let reason = self.unavailable_reason(preset.tool);
                        let mut hover = preset_summary(preset);
                        if let Some(r) = &reason {
                            hover = format!("{hover}\n\n{} {r}", icons::WARNING);
                        }
                        let card = widgets::tool_card(
                            ui,
                            card_width,
                            art::Art {
                                glyph: icons::LIGHTNING,
                                ..art::tool(preset.tool)
                            },
                            &preset.name,
                            &preset_summary(preset),
                            reason.is_some(),
                        )
                        .on_hover_text(hover);
                        let mut actions = card_actions(ui, card.rect, "preset_actions");
                        let menu_clicked = self.preset_menu(&mut actions, preset, Some(card.rect));
                        if card.clicked() && !menu_clicked {
                            picked = Some(preset.id);
                        }
                    })
                });
            }
        });
        if let Some(id) = picked {
            self.use_preset(id, ui.ctx());
        }
    }

    /// Rename and delete for a preset card.
    pub(super) fn preset_menu(
        &mut self,
        ui: &mut egui::Ui,
        preset: &settings::Preset,
        card: Option<egui::Rect>,
    ) -> bool {
        let more = widgets::actions_button(ui, tr("preset.actions"), card);
        #[cfg(debug_assertions)]
        if crate::devshot::wants_menu("preset_actions")
            && self
                .settings
                .presets
                .first()
                .is_some_and(|p| p.id == preset.id)
        {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&more));
        }
        let popup = card_menu(&more).show(|ui| {
            dir::menu(ui, |ui| {
                if ui
                    .button(icons::label(icons::SLIDERS, tr("preset.open")))
                    .on_hover_text(tr("preset.open_hint"))
                    .clicked()
                {
                    self.open_preset(preset.id);
                    ui.close();
                }
                if ui
                    .button(icons::label(icons::PENCIL_SIMPLE, tr("preset.rename")))
                    .clicked()
                {
                    self.preset_dialog = Some(PresetDialog {
                        id: Some(preset.id),
                        name: preset.name.clone(),
                    });
                    ui.close();
                }
                ui.separator();
                if ui
                    .button(
                        RichText::new(icons::label(icons::TRASH, tr("preset.delete")))
                            .color(theme::palette(ui).danger),
                    )
                    .clicked()
                {
                    if let Some((index, removed)) = self.settings.remove_preset(preset.id) {
                        let undo = self.toasts.push_action(
                            ToastKind::Success,
                            trf("preset.deleted", &[("name", &preset.name)]),
                            tr("action.undo"),
                        );
                        // Only the last few toasts stay up to be undone.
                        if self.deleted_presets.len() == 4 {
                            self.deleted_presets.remove(0);
                        }
                        self.deleted_presets.push((undo, index, removed));
                    }
                    self.presets_changed();
                    ui.close();
                }
            })
        });
        more.clicked() || popup.is_some()
    }

    /// The editor's presets button: run or open a saved preset, or save the
    /// open tool and its settings as a new one.
    pub(super) fn presets_button(&mut self, ui: &mut egui::Ui) {
        let button = widgets::compact_icon_button(ui, icons::LIGHTNING, tr("preset.title"));
        #[cfg(debug_assertions)]
        if crate::devshot::wants_menu("presets") {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
        }
        egui::Popup::menu(&button).show(|ui| {
            dir::menu(ui, |ui| {
                ui.set_max_width(PRESET_MENU_WIDTH);
                // Saving is what this menu is always for, so it comes first.
                if ui
                    .add_enabled(
                        self.tool != Tool::MediaInfo,
                        egui::Button::new(icons::label(icons::PLUS, tr("preset.save"))),
                    )
                    .clicked()
                {
                    self.preset_dialog = Some(PresetDialog {
                        id: None,
                        name: self.tool_title(),
                    });
                    ui.close();
                }
                ui.separator();
                let weak = theme::palette(ui).text_weak;
                if self.settings.presets.is_empty() {
                    ui.add(
                        Label::new(RichText::new(tr("preset.empty")).color(weak).small()).wrap(),
                    );
                    return;
                }
                // This tool's presets first: they keep the files already added.
                let mut presets: Vec<_> = self.settings.presets.iter().collect();
                presets.sort_by_key(|p| p.tool != self.tool);
                let mut picked = None;
                for preset in presets {
                    // The name sits at the start and gives way to "…"; the
                    // tool sits at the end.
                    use egui::AtomExt as _;
                    let name = RichText::new(&preset.name).atom_shrink(true);
                    let tool = RichText::new(preset.tool.label()).color(weak).small();
                    let button = if dir::is_rtl() {
                        egui::Button::new((name, icons::LIGHTNING)).left_text(tool)
                    } else {
                        egui::Button::new((icons::LIGHTNING, name)).right_text(tool)
                    };
                    let row = ui.add(button.truncate()).on_hover_text(format!(
                        "{}\n{}",
                        preset.name,
                        preset_summary(preset)
                    ));
                    if row.clicked() {
                        picked = Some(preset.id);
                        ui.close();
                    }
                }
                if let Some(id) = picked {
                    self.use_preset(id, ui.ctx());
                }
            })
        });
    }

    /// The name box for saving or renaming a preset.
    pub(super) fn preset_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.preset_dialog else {
            return;
        };
        let width = (ctx.content_rect().width() - 64.0).clamp(1.0, 400.0);
        let mut save = false;
        let modal = dialog_box(ctx, "preset_dialog").show(ctx, |ui| {
            ui.set_width(width);
            dir::vertical(ui, |ui| {
                ui.heading(tr(if dialog.id.is_some() {
                    "preset.rename_title"
                } else {
                    "preset.save_title"
                }));
                if dialog.id.is_none() {
                    ui.add_space(4.0);
                    ui.add(
                        Label::new(
                            RichText::new(tr("preset.save_hint"))
                                .color(theme::palette(ui).text_weak),
                        )
                        .wrap(),
                    );
                }
                ui.add_space(10.0);
                let edit = ui.add(
                    TextEdit::singleline(&mut dialog.name)
                        .hint_text(tr("preset.name"))
                        .align(egui::Align2([dir::start(), Align::Center]))
                        .char_limit(settings::MAX_PRESET_NAME)
                        .margin(Margin::symmetric(10, 8))
                        .desired_width(f32::INFINITY),
                );
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                let valid = !settings::clean_preset_name(&dialog.name).is_empty();
                save |= valid && edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(14.0);
                ui.with_layout(dir::trailing(Align::Center), |ui| {
                    save |= ui
                        .add_enabled_ui(valid, |ui| {
                            widgets::button(
                                ui,
                                None,
                                tr("action.save"),
                                Kind::Primary,
                                Size::Regular,
                            )
                        })
                        .inner
                        .clicked();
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
        if save {
            let dialog = self.preset_dialog.take().expect("open");
            match dialog.id {
                Some(id) => self.settings.rename_preset(id, &dialog.name),
                None => {
                    self.settings.add_preset(
                        &dialog.name,
                        self.tool,
                        &self.settings.options.clone(),
                    );
                    self.toasts.push(
                        ToastKind::Success,
                        trf(
                            "preset.saved",
                            &[("name", &settings::clean_preset_name(&dialog.name))],
                        ),
                    );
                }
            }
            self.presets_changed();
        } else if modal.should_close() {
            self.preset_dialog = None;
        }
    }
}
