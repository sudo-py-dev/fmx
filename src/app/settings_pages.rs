//! The pages of Settings.
use super::*;

/// One row of the language list: the flag, then the name, side by side from
/// the start edge in either direction. Laid out by hand so the two can never
/// overlap, whatever the direction of the name.
pub(super) fn language_item(
    ui: &mut egui::Ui,
    code: Option<&str>,
    text: &str,
    selected: bool,
) -> egui::Response {
    let pad = 8.0;
    let flag = widgets::FLAG_SIZE;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let needed = pad + flag.x + pad + galley.size().x + pad;
    let width = if ui.is_sizing_pass() {
        needed
    } else {
        ui.available_width().max(needed)
    };
    let height = (galley.size().y + 10.0).max(ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        if selected || response.hovered() || response.has_focus() {
            let fill = if selected {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.hovered.weak_bg_fill
            };
            ui.painter().rect_filled(rect, 4.0, fill);
        }
        let rtl = dir::is_rtl();
        let flag_x = if rtl {
            rect.right() - pad - flag.x
        } else {
            rect.left() + pad
        };
        let flag_rect =
            egui::Rect::from_min_size(egui::pos2(flag_x, rect.center().y - flag.y / 2.0), flag);
        flag_for(ui, flag_rect, code);
        let text_x = if rtl {
            flag_x - pad - galley.size().x
        } else {
            flag_x + flag.x + pad
        };
        let pos = egui::pos2(text_x, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
    }
    response
}

/// The flag of a language code, or a globe for "follow the system".
pub(super) fn flag_for(ui: &egui::Ui, rect: egui::Rect, code: Option<&str>) {
    match code {
        Some(code) => widgets::paint_flag(ui, rect, code),
        None => {
            let p = theme::palette(ui);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                icons::GLOBE,
                egui::FontId::proportional(16.0),
                p.text_weak,
            );
        }
    }
}

impl FmxApp {
    /// The controls of the selected Settings section, as GNOME-style
    /// groups of rows: what a setting is on the start edge, its control on
    /// the end edge.
    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.settings_tab {
            SettingsTab::General => {
                let mut theme_changed = false;
                pref_group(ui, Some((tr("settings.group_appearance"), "")), |ui| {
                    widgets::pref_row(ui, tr("settings.language"), "", |ui| {
                        self.language_picker(ui);
                    });
                    widgets::pref_row(ui, tr("settings.theme"), "", |ui| {
                        let labels = ThemeChoice::ALL.map(|t| icons::label(t.icon(), t.label()));
                        let choices: Vec<(ThemeChoice, &str)> = ThemeChoice::ALL
                            .iter()
                            .zip(&labels)
                            .map(|(t, label)| (*t, label.as_str()))
                            .collect();
                        theme_changed |= widgets::segmented(ui, &mut self.settings.theme, &choices);
                    });
                    widgets::pref_row(ui, tr("settings.reduce_motion"), "", |ui| {
                        theme_changed |=
                            widgets::switch(ui, &mut self.settings.reduce_motion).changed();
                    });
                });
                ui.add_space(GROUP_GAP);
                pref_group(ui, Some((tr("settings.group_files"), "")), |ui| {
                    widgets::pref_row(
                        ui,
                        tr("settings.name_tag"),
                        tr("settings.name_tag_hint"),
                        |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.settings.options.name_tag)
                                    .hint_text("_converted")
                                    .char_limit(options::MAX_NAME_TAG_LEN)
                                    .desired_width(150.0),
                            );
                        },
                    );
                });
                ui.add_space(GROUP_GAP);
                pref_group(ui, Some((tr("settings.group_advanced"), "")), |ui| {
                    if shell::supported() {
                        widgets::pref_row(
                            ui,
                            tr("settings.shell_label"),
                            tr("settings.shell_short"),
                            |ui| {
                                if widgets::switch(ui, &mut self.shell_menu)
                                    .on_hover_text(tr("settings.shell_hint"))
                                    .changed()
                                {
                                    self.toggle_shell_menu();
                                }
                            },
                        );
                    }
                    widgets::pref_row(
                        ui,
                        tr("settings.debug_logging"),
                        tr("settings.debug_short"),
                        |ui| {
                            if widgets::icon_button(
                                ui,
                                icons::FOLDER_OPEN,
                                tr("settings.open_logs"),
                                Kind::Ghost,
                                Size::Regular,
                            )
                            .clicked()
                                && let Some(dir) = diagnostics::logs_dir()
                            {
                                let _ = std::fs::create_dir_all(&dir);
                                open_path(&dir);
                            }
                            if widgets::switch(ui, &mut self.debug_logging)
                                .on_hover_text(tr("settings.debug_hint"))
                                .changed()
                            {
                                diagnostics::set_debug(self.debug_logging);
                            }
                        },
                    );
                });
                if theme_changed {
                    self.apply_theme(ctx);
                }
            }
            SettingsTab::Queue => {
                pref_group(ui, Some((tr("settings.group_running"), "")), |ui| {
                    widgets::pref_row(
                        ui,
                        tr("settings.parallel"),
                        tr("settings.parallel_hint"),
                        |ui| {
                            ui.add(
                                DragValue::new(&mut self.settings.parallel_jobs)
                                    .range(1..=MAX_PARALLEL_JOBS),
                            );
                        },
                    );
                    widgets::pref_row(ui, tr("settings.auto_start"), "", |ui| {
                        widgets::switch(ui, &mut self.settings.start_on_add);
                    });
                });
                ui.add_space(GROUP_GAP);
                pref_group(ui, Some((tr("settings.group_finished"), "")), |ui| {
                    // For this session only: a shutdown must not linger.
                    widgets::pref_row(
                        ui,
                        tr("settings.after_done"),
                        tr("settings.after_done_hint"),
                        |ui| {
                            combo(
                                ui,
                                "after_done",
                                &mut self.after_done,
                                &AfterDone::ALL,
                                |a| a.label().to_owned(),
                            );
                        },
                    );
                    widgets::pref_row(ui, tr("settings.notify"), "", |ui| {
                        widgets::switch(ui, &mut self.settings.notify_when_done);
                    });
                    // A custom sound names its file under the title.
                    let file = match &self.settings.completion_sound {
                        crate::settings::CompletionSound::Custom(path) => path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("…")
                            .to_owned(),
                        _ => String::new(),
                    };
                    widgets::pref_row(ui, tr("settings.sound_label"), &file, |ui| {
                        self.sound_picker(ui);
                    });
                });
            }
            SettingsTab::Updates => self.update_settings(ui),
            SettingsTab::Programs => self.programs_settings(ui),
            SettingsTab::About => about_page(ui),
        }
    }

    /// Adds or removes the right-click menu after its switch was flipped.
    pub(super) fn toggle_shell_menu(&mut self) {
        let done = if self.shell_menu {
            shell::register(&self.settings.presets)
        } else {
            shell::unregister()
        };
        if let Err(e) = done {
            self.shell_menu = shell::is_registered();
            self.toasts.push(
                ToastKind::Error,
                trf("settings.shell_failed", &[("error", &e)]),
            );
        }
    }

    /// The completion sound's drop-down, then Play, then Change for a custom file.
    pub(super) fn sound_picker(&mut self, ui: &mut egui::Ui) {
        use crate::settings::CompletionSound;
        let label_for = |s: &CompletionSound| match s {
            CompletionSound::Off => tr("settings.sound_off"),
            CompletionSound::Default => tr("settings.sound_default"),
            CompletionSound::Bell => tr("settings.sound_bell"),
            CompletionSound::Victory => tr("settings.sound_victory"),
            CompletionSound::Custom(_) => tr("settings.sound_custom"),
        };
        let mut browse = false;
        ComboBox::from_id_salt("completion_sound")
            .selected_text(label_for(&self.settings.completion_sound))
            .show_ui(ui, |ui| {
                dir::menu(ui, |ui| {
                    for choice in [
                        CompletionSound::Default,
                        CompletionSound::Bell,
                        CompletionSound::Victory,
                        CompletionSound::Custom(std::path::PathBuf::new()),
                        CompletionSound::Off,
                    ] {
                        let is_custom_variant = matches!(choice, CompletionSound::Custom(_));
                        let text = label_for(&choice);
                        let currently_custom =
                            matches!(self.settings.completion_sound, CompletionSound::Custom(_));
                        let selected = if is_custom_variant {
                            currently_custom
                        } else {
                            self.settings.completion_sound == choice
                        };
                        if ui.selectable_label(selected, text).clicked() {
                            if !is_custom_variant {
                                self.settings.completion_sound = choice;
                            } else if !currently_custom {
                                // Picking "Custom file…" asks for the file right away.
                                browse = true;
                            }
                        }
                    }
                });
            });
        if self.settings.completion_sound != CompletionSound::Off
            && widgets::icon_button(
                ui,
                icons::PLAY,
                tr("settings.sound_test"),
                Kind::Ghost,
                Size::Regular,
            )
            .clicked()
        {
            sound::play(
                self.settings.completion_sound.clone(),
                self.toolbox.get(External::Ffmpeg).map(Path::to_path_buf),
            );
        }
        if matches!(self.settings.completion_sound, CompletionSound::Custom(_)) {
            browse |= widgets::icon_button(
                ui,
                icons::FOLDER_OPEN,
                tr("action.browse"),
                Kind::Ghost,
                Size::Regular,
            )
            .clicked();
        }
        if let Some(file) = choose_file(ui, "sound", browse, sound::CUSTOM_EXTENSIONS) {
            self.settings.completion_sound = CompletionSound::Custom(file);
        }
    }

    pub(super) fn language_picker(&mut self, ui: &mut egui::Ui) {
        let names = i18n::languages();
        let label = |code: &Option<String>| match code {
            None => tr("settings.system_language").to_owned(),
            Some(code) => names
                .iter()
                .find(|(k, _)| k == code)
                .map_or_else(|| code.clone(), |(_, name)| (*name).to_owned()),
        };
        let mut current = self.settings.language.clone();
        // The closed box shows the flag of the chosen language before its name.
        let chosen = self.settings.language.as_deref();
        let flag = egui::Atom::paint(widgets::FLAG_SIZE, move |ui, args| {
            flag_for(ui, args.rect, chosen);
        });
        let shown = ComboBox::from_id_salt("language")
            .selected_text((flag, label(&current)))
            .height(320.0)
            .show_ui(ui, |ui| {
                dir::menu(ui, |ui| {
                    let choices: Vec<Option<String>> = std::iter::once(None)
                        .chain(names.iter().map(|(code, _)| Some((*code).to_owned())))
                        .collect();
                    for choice in choices {
                        let text = label(&choice);
                        let selected = current == choice;
                        if language_item(ui, choice.as_deref(), &text, selected).clicked() {
                            current = choice;
                        }
                    }
                });
            });
        #[cfg(debug_assertions)]
        if crate::devshot::wants_menu("language") {
            egui::Popup::open_id(ui.ctx(), shown.response.id.with("popup"));
        }
        if current != self.settings.language {
            i18n::set_language(current.as_deref());
            self.settings.language = current;
            self.apply_theme(ui.ctx());
        }
    }
}
