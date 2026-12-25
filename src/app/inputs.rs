//! What a tool works on: files, a web address or a drive.
use super::*;

/// Names for the two inputs of tools that take exactly two files.
pub(super) fn slot_roles(tool: Tool) -> Option<[&'static str; 2]> {
    match tool {
        Tool::Mux => Some([tr("role.video"), tr("role.audio")]),
        Tool::VideoMix => Some([tr("role.main_video"), tr("role.second_video")]),
        _ => None,
    }
}

/// A small circled position number for ordered lists.
pub(super) fn position_badge(ui: &mut egui::Ui, number: usize) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 11.0, p.control);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        number.to_string(),
        egui::FontId::proportional(12.5),
        p.text_weak,
    );
}

/// A placeholder row for a named input that has not been added yet.
/// Returns `true` when its button was clicked.
pub(super) fn empty_slot(ui: &mut egui::Ui, number: usize, role: &str) -> bool {
    let p = theme::palette(ui);
    let mut clicked = false;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                position_badge(ui, number);
                dir::vertical(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(role).small().strong().color(p.accent));
                    ui.label(RichText::new(tr("slot.empty")).color(p.text_weak));
                });
                ui.with_layout(dir::trailing(Align::Center), |ui| {
                    clicked = widgets::button(
                        ui,
                        Some(icons::PLUS),
                        tr("action.choose"),
                        Kind::Secondary,
                        Size::Small,
                    )
                    .clicked();
                });
            });
        });
    clicked
}

/// A drive as the picker lists it: "HL-DT-ST DVDRAM GH24 (/dev/sr0)".
pub(super) fn drive_label(drive: &disc::Drive) -> String {
    if drive.name.is_empty() {
        drive.path.clone()
    } else {
        format!("{} ({})", drive.name, drive.path)
    }
}

impl FmxApp {
    /// Starts looking for disc drives, or picks up what was found: the drive
    /// already chosen stays, a default one gives way to the first drive found.
    pub(super) fn poll_drives(&mut self, ctx: &egui::Context) {
        if self.drives.is_some() {
            return;
        }
        if let Some(rx) = &self.drives_rx {
            if let Ok(drives) = rx.try_recv() {
                let current = self.settings.cd_device.trim();
                let known = drives.iter().any(|d| d.path == current);
                let typed = !current.is_empty() && current != crate::settings::default_cd_device();
                self.other_drive = !known && typed;
                if !known
                    && !typed
                    && let Some(first) = drives.first()
                {
                    self.settings.cd_device = first.path.clone();
                }
                self.drives = Some(drives);
                self.drives_rx = None;
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(disc::optical_drives());
            ctx.request_repaint();
        });
        self.drives_rx = Some(rx);
    }

    /// Which drive holds the disc: picked from the drives found, or typed.
    pub(super) fn drive_picker(&mut self, ui: &mut egui::Ui) {
        self.poll_drives(ui.ctx());
        let p = theme::palette(ui);
        let Some(drives) = self.drives.clone() else {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                ui.label(RichText::new(tr("drive.looking")).color(p.text_weak));
            });
            return;
        };
        let refresh = |ui: &mut egui::Ui| {
            widgets::icon_button(
                ui,
                icons::ARROW_CLOCKWISE,
                tr("drive.refresh"),
                Kind::Ghost,
                Size::Regular,
            )
            .clicked()
        };
        let mut look_again = false;
        if drives.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(icons::label(icons::DISC, tr("drive.none_found")))
                        .color(p.text_weak),
                )
                .wrap(),
            );
            ui.add_space(6.0);
        } else {
            ui.horizontal(|ui| {
                // `None` is "Other drive…", typed in below.
                let mut choice = if self.other_drive {
                    None
                } else {
                    drives
                        .iter()
                        .position(|d| d.path == self.settings.cd_device.trim())
                };
                let mut choices: Vec<Option<usize>> = (0..drives.len()).map(Some).collect();
                choices.push(None);
                combo(ui, "cd_drive", &mut choice, &choices, |c| match c {
                    Some(i) => drive_label(&drives[i]),
                    None => tr("drive.other").to_owned(),
                });
                match choice {
                    Some(i) => {
                        self.other_drive = false;
                        self.settings.cd_device = drives[i].path.clone();
                    }
                    None => self.other_drive = true,
                }
                look_again = refresh(ui);
            });
        }
        if drives.is_empty() || self.other_drive {
            if self.other_drive {
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.settings.cd_device)
                        .hint_text(tr("drive.path_hint"))
                        .desired_width(240.0),
                );
                if drives.is_empty() {
                    look_again = refresh(ui);
                }
            });
        }
        if look_again {
            self.drives = None;
        }
    }

    /// The first step's controls. With `fill`, the file list or drop zone takes
    /// all the height that is left.
    pub(super) fn input_ui(&mut self, ui: &mut egui::Ui, fill: bool) {
        let p = theme::palette(ui);
        match self.tool.input_kind() {
            InputKind::Url => self.url_input(ui),
            InputKind::Device => self.drive_picker(ui),
            InputKind::Capture => {
                let screenshot = self.tool == Tool::Screenshot;
                ui.label(tr(if self.tool == Tool::RecordAudio {
                    "desc.record_audio"
                } else if screenshot {
                    "shot.input"
                } else {
                    "input.capture"
                }));
                let note = if self.tool == Tool::RecordAudio {
                    None
                } else if capture::system_picks_area() {
                    Some(tr(if screenshot {
                        "shot.system_picks"
                    } else {
                        "record.system_picks"
                    }))
                } else if cfg!(target_os = "macos") {
                    Some(tr("record.mac_permission"))
                } else {
                    None
                };
                if let Some(note) = note {
                    ui.add_space(4.0);
                    ui.colored_label(p.text_weak, note);
                }
            }
            _ => self.file_list(ui, fill),
        }
    }

    /// The first step's title and a sentence on what to add.
    pub(super) fn input_heading(&self) -> (&'static str, String) {
        let kind = self.tool.input_kind();
        if self.tool == Tool::RemoveImageMetadata {
            return (tr("step.files"), tr("photo.privacy_hint").into());
        }
        match kind {
            InputKind::Url => (tr("step.url"), tr("hint.download_rights").to_owned()),
            InputKind::Device => (tr("step.device"), tr("help.device").to_owned()),
            InputKind::Capture if self.tool == Tool::Screenshot => (tr("shot.step"), String::new()),
            InputKind::Capture => (tr("step.capture"), String::new()),
            _ => {
                let title = if kind.picks_folders() {
                    tr("step.folders")
                } else {
                    tr("step.files")
                };
                let help = match self.tool.arity() {
                    InputArity::Exactly(_) if self.tool == Tool::Mux => {
                        tr("hint.mux_order").to_owned()
                    }
                    InputArity::Exactly(_) => tr("hint.mix_order").to_owned(),
                    InputArity::AllAtLeast(n) if n > 1 => trf("help.combine", &[("count", &n)]),
                    InputArity::AllAtLeast(_) => tr("help.in_order").to_owned(),
                    _ if kind.picks_folders() => tr("help.each_folder").to_owned(),
                    _ => tr("help.each_file").to_owned(),
                };
                (title, help)
            }
        }
    }

    /// The web-address box with a Paste button beside it.
    pub(super) fn url_input(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                let paste = widgets::button(
                    ui,
                    Some(icons::CLIPBOARD),
                    tr("action.paste"),
                    Kind::Secondary,
                    Size::Regular,
                )
                .on_hover_text(tr("hint.paste_url"))
                .clicked();
                let trimmed = self.url.trim();
                let invalid_url = !trimmed.is_empty() && !docs::is_web_url(trimmed);
                let mut edit = ui.add(
                    TextEdit::singleline(&mut self.url)
                        .hint_text("https://…")
                        .font(egui::FontId::proportional(16.0))
                        .margin(Margin::symmetric(10, 6))
                        .desired_width(f32::INFINITY),
                );
                if invalid_url {
                    let p = theme::palette(ui);
                    ui.painter().rect_stroke(
                        edit.rect,
                        CornerRadius::same(theme::RADIUS),
                        Stroke::new(1.5, p.danger),
                        StrokeKind::Inside,
                    );
                    edit = edit.on_hover_text(tr("error.bad_url"));
                }
                if edit.changed() {
                    self.url_edited = Some(Instant::now());
                }
                if paste {
                    // Replace whatever was there with the clipboard's address.
                    self.url.clear();
                    edit.request_focus();
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                } else if std::mem::take(&mut self.focus_url) {
                    edit.request_focus();
                }
            });
        });
        ui.add_space(12.0);
        self.link_card(ui);
    }
}
