//! The Programs and About pages of Settings.
use super::*;

/// Settings → About, like GNOME's About windows: the app's icon, name and
/// version, then links to its page and its licenses.
pub(super) fn about_page(ui: &mut egui::Ui) {
    let p = theme::palette(ui);
    let repo = REPOSITORY;
    ui.vertical_centered(|ui| {
        ui.add_space(8.0);
        widgets::icon_tile(ui, art::LOGO, 72.0, true);
        ui.add_space(10.0);
        ui.label(RichText::new(tr("app.name")).size(22.0).strong());
        ui.label(RichText::new("Free Media Xpress").color(p.text_weak));
        ui.add_space(6.0);
        // The version in an accent pill, only as wide as its text.
        let version = ui.painter().layout_no_wrap(
            update::VERSION.to_owned(),
            egui::FontId::proportional(12.5),
            p.accent,
        );
        let (pill, _) =
            ui.allocate_exact_size(version.size() + egui::vec2(20.0, 6.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(pill, CornerRadius::same(255), p.accent.gamma_multiply(0.14));
        ui.painter()
            .galley(pill.center() - version.size() / 2.0, version, p.accent);
        ui.add_space(10.0);
        ui.add(Label::new(RichText::new(tr("about.description")).color(p.text_weak)).wrap());
    });
    ui.add_space(GROUP_GAP);
    pref_group(ui, None, |ui| {
        link_row(ui, tr("about.website"), "github.com/sudo-py-dev/fmx", repo);
        link_row(ui, tr("about.report"), "", &format!("{repo}/issues"));
        link_row(ui, tr("about.releases"), "", &format!("{repo}/releases"));
    });
    ui.add_space(GROUP_GAP);
    pref_group(
        ui,
        Some((tr("about.license_title"), tr("about.license"))),
        |ui| {
            link_row(
                ui,
                "MIT License",
                "",
                &format!("{repo}/blob/main/LICENSE-MIT"),
            );
            link_row(
                ui,
                "Apache License 2.0",
                "",
                &format!("{repo}/blob/main/LICENSE-APACHE"),
            );
            link_row(
                ui,
                tr("about.third_party"),
                tr("about.third_party_hint"),
                &format!("{repo}/blob/main/packaging/THIRD-PARTY-NOTICES.md"),
            );
        },
    );
    ui.add_space(8.0);
}

impl FmxApp {
    /// ffmpeg and yt-dlp, then the optional helper programs, each a row
    /// with whether it was found.
    pub(super) fn programs_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            group_title(ui, tr("settings.group_core"));
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                // Labelled, since the hints below tell people to press it.
                if widgets::button(
                    ui,
                    Some(icons::ARROW_CLOCKWISE),
                    tr("action.rescan"),
                    Kind::Ghost,
                    Size::Small,
                )
                .clicked()
                {
                    self.toolbox = Toolbox::detect(self.settings.ffmpeg_path.as_deref());
                }
            });
        });
        ui.add_space(6.0);
        let p = theme::palette(ui);
        let status = |ui: &mut egui::Ui, found: bool| {
            if found {
                widgets::chip(
                    ui,
                    icons::CHECK_CIRCLE,
                    tr("settings.ffmpeg_found"),
                    p.success,
                );
            } else {
                widgets::chip(ui, icons::X_CIRCLE, tr("settings.ffmpeg_missing"), p.danger);
            }
        };
        let path_of = |ext| {
            self.toolbox
                .get(ext)
                .map(|path: &Path| path.display().to_string())
        };
        let ffmpeg = path_of(External::Ffmpeg);
        let ytdlp = path_of(External::YtDlp);
        pref_group(ui, None, |ui| {
            let sub = ffmpeg.clone().unwrap_or_default();
            widgets::pref_row(ui, tr("settings.ffmpeg"), &sub, |ui| {
                if self.settings.ffmpeg_path.is_some()
                    && widgets::button(ui, None, tr("action.auto_detect"), Kind::Ghost, Size::Small)
                        .clicked()
                {
                    self.settings.ffmpeg_path = None;
                    self.toolbox = Toolbox::detect(None);
                }
                let browse = widgets::icon_button(
                    ui,
                    icons::FOLDER_OPEN,
                    tr("action.browse"),
                    Kind::Ghost,
                    Size::Regular,
                )
                .clicked();
                if let Some(path) = choose_file(ui, "ffmpeg", browse, &[]) {
                    self.settings.ffmpeg_path = Some(path);
                    self.toolbox = Toolbox::detect(self.settings.ffmpeg_path.as_deref());
                }
                // Last in reading order: right in LTR, left in RTL.
                status(ui, ffmpeg.is_some());
            });
            let sub = ytdlp
                .clone()
                .unwrap_or_else(|| tr("settings.ytdlp_hint").to_owned());
            widgets::pref_row(ui, "yt-dlp", &sub, |ui| status(ui, ytdlp.is_some()))
                .on_hover_text(tr("settings.ytdlp_hint"));
        });
        ui.add_space(GROUP_GAP);
        pref_group(
            ui,
            Some((tr("settings.programs"), tr("settings.programs_hint"))),
            |ui| {
                let mut seen = HashSet::new();
                let shown_above = [External::Ffmpeg, External::YtDlp];
                for ext in External::ALL
                    .into_iter()
                    .filter(|e| e.installation_supported() && !shown_above.contains(e))
                {
                    if !seen.insert(ext.name()) {
                        continue;
                    }
                    let found = self.toolbox.get(ext).is_some();
                    widgets::pref_row(ui, ext.name(), "", |ui| {
                        ui.hyperlink_to(tr("settings.install_program"), ext.install_url());
                        if found {
                            widgets::chip(
                                ui,
                                icons::CHECK_CIRCLE,
                                tr("settings.program_found"),
                                p.success,
                            );
                        } else {
                            widgets::chip(
                                ui,
                                icons::X_CIRCLE,
                                tr("settings.program_missing"),
                                p.text_weak,
                            );
                        }
                    });
                }
            },
        );
    }
}
