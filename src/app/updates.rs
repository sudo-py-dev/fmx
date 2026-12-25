//! Looking for, showing and installing updates.
use super::*;

/// Where FMX is with its own updates.
pub(super) enum UpdateState {
    Idle,
    Checking {
        /// Started from Settings, so the result is always shown.
        manual: bool,
        rx: mpsc::Receiver<Result<Option<update::Release>, String>>,
    },
    UpToDate,
    Available(update::Release),
    Downloading {
        release: update::Release,
        /// Progress as `f32` bits.
        progress: Arc<AtomicU32>,
        cancel: Arc<AtomicBool>,
        rx: mpsc::Receiver<Result<update::Installed, String>>,
    },
    Installed(update::Release, update::Installed),
    Failed(String),
}

/// Seconds since 1970, for spacing out update checks.
pub(super) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What the update card asked for.
pub(super) enum UpdateAction {
    Download(update::Release),
    Retry,
    Skip(String),
    Restart,
}

/// Shows release notes written in simple Markdown: headings, bullet lists
/// and paragraphs, with emphasis, code marks and link targets left out.
pub(super) fn release_notes(ui: &mut egui::Ui, notes: &str) {
    let p = theme::palette(ui);
    ui.spacing_mut().item_spacing.y = 4.0;
    for line in notes.lines() {
        let line = line.trim();
        if line.is_empty() {
            ui.add_space(4.0);
        } else if let Some(heading) = line.strip_prefix('#') {
            ui.add_space(4.0);
            let heading = plain_markdown(heading.trim_start_matches('#').trim());
            ui.label(RichText::new(heading).strong().size(15.0));
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new("•").color(p.accent));
                ui.add(egui::Label::new(plain_markdown(item)).wrap());
            });
        } else {
            ui.add(egui::Label::new(RichText::new(plain_markdown(line)).color(p.text_weak)).wrap());
        }
    }
}

/// Markdown text without its marks: `**bold**`, `` `code` `` and
/// `[text](link)` become plain words.
pub(super) fn plain_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find("](").and_then(|mid| {
            after[mid + 2..]
                .find(')')
                .map(|close| (mid, mid + 2 + close))
        }) {
            Some((mid, close)) => {
                out.push_str(&after[..mid]);
                rest = &after[close + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace("__", "").replace('`', "")
}

impl FmxApp {
    pub(super) fn start_update_check(&mut self, ctx: &egui::Context, manual: bool) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(update::check().map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.settings.last_update_check = now_secs();
        self.update = UpdateState::Checking { manual, rx };
    }

    pub(super) fn start_update_download(&mut self, release: update::Release, ctx: &egui::Context) {
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (thread_release, thread_progress, thread_cancel, ctx) = (
            release.clone(),
            Arc::clone(&progress),
            Arc::clone(&cancel),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            // Installing waits for the package manager on Linux, so it runs here too.
            let result = update::download(&thread_release, &thread_cancel, |p| {
                thread_progress.store(p.to_bits(), Ordering::Relaxed);
                ctx.request_repaint();
            })
            .and_then(|file| update::install(&thread_release, &file))
            .map_err(|e| e.to_string());
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.update = UpdateState::Downloading {
            release,
            progress,
            cancel,
            rx,
        };
    }

    pub(super) fn poll_update(&mut self, ctx: &egui::Context) {
        let next = match &self.update {
            UpdateState::Checking { manual, rx } => match rx.try_recv() {
                Ok(Ok(Some(release))) => {
                    let skipped = self.settings.skipped_version.as_deref()
                        == Some(release.version.to_string().as_str());
                    if skipped && !manual {
                        UpdateState::Idle
                    } else {
                        UpdateState::Available(release)
                    }
                }
                Ok(Ok(None)) if *manual => UpdateState::UpToDate,
                Ok(Err(message)) if *manual => UpdateState::Failed(message),
                Ok(result) => {
                    if let Err(message) = result {
                        tracing::info!(%message, "update check failed");
                    }
                    UpdateState::Idle
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => UpdateState::Idle,
            },
            UpdateState::Downloading { release, rx, .. } => match rx.try_recv() {
                Ok(Ok(outcome)) => {
                    if outcome == update::Installed::QuitForInstaller {
                        self.may_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    UpdateState::Installed(release.clone(), outcome)
                }
                Ok(Err(message)) => UpdateState::Failed(message),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => UpdateState::Idle,
            },
            _ => return,
        };
        self.update = next;
    }

    /// Whether there is news about an update that Settings → Updates shows.
    pub(super) fn update_news(&self) -> bool {
        matches!(
            self.update,
            UpdateState::Available(_)
                | UpdateState::Downloading { .. }
                | UpdateState::Installed(..)
                | UpdateState::Failed(_)
        )
    }

    /// The update card in Settings → Updates while an update is available or
    /// underway: what is happening on top, what you can do about it below.
    pub(super) fn update_card(&mut self, ui: &mut egui::Ui) {
        let (glyph, hue, title, detail) = match &self.update {
            UpdateState::Available(release) => (
                art::glyph::DOWNLOAD,
                art::hue::BLUE,
                trf("update.available_title", &[("version", &release.version)]),
                Some(trf(
                    "update.current_version",
                    &[("current", &update::VERSION)],
                )),
            ),
            UpdateState::Downloading { release, .. } => (
                art::glyph::DOWNLOAD,
                art::hue::BLUE,
                trf("update.downloading", &[("version", &release.version)]),
                None,
            ),
            UpdateState::Installed(release, outcome) => {
                let key = match outcome {
                    update::Installed::Restart => "update.restart",
                    update::Installed::FinishInInstaller => "update.finish_in_installer",
                    update::Installed::QuitForInstaller => "update.installer_running",
                };
                (
                    art::glyph::SPARKLE,
                    art::hue::GREEN,
                    trf(key, &[("version", &release.version)]),
                    None,
                )
            }
            UpdateState::Failed(message) => (
                icons::WARNING,
                art::hue::RED,
                tr("update.failed_title").to_owned(),
                Some(message.clone()),
            ),
            _ => return,
        };
        let p = theme::palette(ui);
        let mut action = None;
        egui::Frame::new()
            .fill(p.surface.lerp_to_gamma(hue, 0.08))
            .stroke(Stroke::new(1.0, hue.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(theme::RADIUS + 4))
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    widgets::icon_tile(ui, art::Art { glyph, hue }, 40.0, true);
                    ui.add_space(4.0);
                    dir::vertical(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(&title).size(15.5).strong()).wrap());
                        if let Some(detail) = &detail {
                            ui.add(
                                egui::Label::new(RichText::new(detail).small().color(p.text_weak))
                                    .wrap(),
                            );
                        }
                    });
                });
                ui.add_space(12.0);
                action = self.update_card_actions(ui);
                // The release's notes, right here instead of on GitHub.
                if let UpdateState::Available(release) = &self.update
                    && !release.notes.is_empty()
                {
                    ui.add_space(8.0);
                    widgets::collapsible_section(
                        ui,
                        ("update_notes", release.version.to_string()),
                        Some(icons::SPARKLE),
                        tr("update.whats_new"),
                        None,
                        |ui| {
                            egui::Frame::new()
                                .inner_margin(Margin::symmetric(14, 12))
                                .show(ui, |ui| release_notes(ui, &release.notes));
                        },
                    );
                }
            });
        match action {
            // The Windows setup closes FMX when it is ready, so ask before.
            Some(UpdateAction::Download(release))
                if release.kind == update::InstallKind::WindowsSetup =>
            {
                self.leaving = Some(Leaving::Update(release));
            }
            Some(UpdateAction::Download(release)) => {
                self.start_update_download(release, ui.ctx());
            }
            Some(UpdateAction::Retry) => self.start_update_check(ui.ctx(), true),
            Some(UpdateAction::Skip(version)) => {
                self.settings.skipped_version = Some(version);
                self.update = UpdateState::Idle;
            }
            Some(UpdateAction::Restart) => self.leaving = Some(Leaving::Restart),
            None => {}
        }
    }

    /// The update card's buttons, or its progress bar while downloading.
    pub(super) fn update_card_actions(&self, ui: &mut egui::Ui) -> Option<UpdateAction> {
        let button = |ui: &mut egui::Ui, icon: Option<&str>, text: &str, kind| {
            widgets::button(ui, icon, text, kind, Size::Regular).clicked()
        };
        let mut action = None;
        ui.horizontal(|ui| match &self.update {
            UpdateState::Available(release) => {
                if button(
                    ui,
                    Some(icons::DOWNLOAD),
                    tr("update.install"),
                    Kind::Primary,
                ) {
                    action = Some(UpdateAction::Download(release.clone()));
                }
                // With no notes to show here, "What's new" opens the release page.
                if release.notes.is_empty()
                    && button(
                        ui,
                        Some(icons::ARROW_SQUARE_OUT),
                        tr("update.whats_new"),
                        Kind::Secondary,
                    )
                {
                    open_url(&release.page);
                }
                ui.with_layout(dir::trailing(Align::Center), |ui| {
                    if button(ui, None, tr("update.skip"), Kind::Ghost) {
                        action = Some(UpdateAction::Skip(release.version.to_string()));
                    }
                });
            }
            UpdateState::Downloading {
                progress, cancel, ..
            } => {
                let fraction = f32::from_bits(progress.load(Ordering::Relaxed));
                ui.with_layout(dir::trailing(Align::Center), |ui| {
                    if button(ui, Some(icons::X), tr("action.cancel"), Kind::Ghost) {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    let width = ui.available_width() - ui.spacing().item_spacing.x;
                    widgets::progress(
                        ui,
                        Id::unique("update_download"),
                        fraction,
                        format!("{:.0}%", fraction * 100.0),
                        width,
                    );
                });
            }
            UpdateState::Installed(_, update::Installed::Restart) => {
                action = button(
                    ui,
                    Some(icons::ARROW_CLOCKWISE),
                    tr("update.restart_now"),
                    Kind::Primary,
                )
                .then_some(UpdateAction::Restart);
            }
            UpdateState::Failed(_) => {
                action = button(
                    ui,
                    Some(icons::ARROW_CLOCKWISE),
                    tr("update.try_again"),
                    Kind::Secondary,
                )
                .then_some(UpdateAction::Retry);
            }
            _ => {}
        });
        action
    }

    /// The Updates section of Settings.
    pub(super) fn update_settings(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let mut check_now = false;
        let version = format!("{} {}", tr("update.version_label"), update::VERSION);
        let status = match &self.update {
            UpdateState::Checking { .. } => format!("{version} · {}", tr("update.checking")),
            UpdateState::UpToDate => format!("{version} · {}", tr("update.up_to_date")),
            // The card below has the details and the buttons.
            _ => version,
        };
        pref_group(ui, None, |ui| {
            widgets::pref_row(ui, "fmx (Free Media Xpress)", &status, |ui| {
                let busy = matches!(
                    self.update,
                    UpdateState::Checking { .. } | UpdateState::Downloading { .. }
                );
                check_now = ui
                    .add_enabled_ui(!busy, |ui| {
                        widgets::button(
                            ui,
                            Some(icons::ARROW_CLOCKWISE),
                            tr("update.check_now"),
                            Kind::Secondary,
                            Size::Small,
                        )
                    })
                    .inner
                    .clicked();
            });
            widgets::pref_row(ui, tr("update.automatic"), "", |ui| {
                widgets::switch(ui, &mut self.settings.check_updates);
            });
        });
        ui.add_space(14.0);
        self.update_card(ui);
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                RichText::new(tr("update.safety_hint"))
                    .small()
                    .color(p.text_weak),
            )
            .wrap(),
        );
        if check_now {
            self.start_update_check(ui.ctx(), true);
        }
    }
}
