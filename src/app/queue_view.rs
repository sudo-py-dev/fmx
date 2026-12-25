//! The queue at the bottom of the window.
use super::*;

pub(super) fn job_source(spec: &JobSpec) -> String {
    if let Some(url) = &spec.url {
        return url.clone();
    }
    let first = spec
        .inputs
        .first()
        .map(|p| file_name(p))
        .unwrap_or_else(|| file_name(&spec.output));
    match spec.inputs.len() {
        0 | 1 => first,
        n => trf("queue.more_files", &[("name", &first), ("count", &(n - 1))]),
    }
}

/// Estimated time left from elapsed time and progress.
pub(super) fn time_left(elapsed: Duration, progress: f32) -> Option<Duration> {
    (MIN_PROGRESS_FOR_ETA..1.0)
        .contains(&progress)
        .then(|| elapsed.mul_f32((1.0 - progress) / progress))
}

/// One job of the queue as a list row: its tool's tile, what it works on,
/// the tool and how it is going, then its progress and actions.
pub(super) fn job_row(
    ui: &mut egui::Ui,
    job: &Job,
    can_open: bool,
    cancel: &mut Option<JobId>,
    remove: &mut Option<JobId>,
    retry: &mut Option<JobId>,
) {
    let p = theme::palette(ui);
    let title = job.title.clone().unwrap_or_else(|| job_source(&job.spec));
    let (status, color) = job_status(job, &p);
    let subtitle = format!("{} · {status}", job.spec.tool.label());
    let row = widgets::list_row(
        ui,
        art::tool(job.spec.tool),
        &title,
        &subtitle,
        color,
        |ui| {
            job_controls(ui, job, can_open, cancel, remove, retry);
        },
    );
    let details = match &job.state {
        JobState::Failed(message) => format!("{}\n\n{message}", job.spec.output.display()),
        // A narrow window cuts the subtitle short; the whole status stays here.
        JobState::Running { .. } => format!("{}\n\n{status}", job.spec.output.display()),
        _ => job.spec.output.display().to_string(),
    };
    row.on_hover_text(details);
    if matches!(job.state, JobState::Running { .. }) {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

/// The subtitle's status for a job, and its color.
pub(super) fn job_status(job: &Job, p: &theme::Palette) -> (String, egui::Color32) {
    match &job.state {
        JobState::Queued => (tr("status.queued").to_owned(), p.text_weak),
        // The recorder's own detail: the countdown, then time and size.
        JobState::Running { .. } if matches!(job.spec.tool, Tool::Record | Tool::RecordAudio) => (
            job.detail.clone().unwrap_or_else(|| {
                format!(
                    "{} {}",
                    tr("status.recording"),
                    clock(job.elapsed().unwrap_or_default())
                )
            }),
            p.danger,
        ),
        // A tool's own detail (download size, speed, time left) beats our estimate.
        JobState::Running { .. } if job.detail.is_some() => {
            (job.detail.clone().unwrap_or_default(), p.text_weak)
        }
        JobState::Running {
            progress: Some(fraction),
        } => {
            let left = job.elapsed().and_then(|e| time_left(e, *fraction));
            let text = left.map_or_else(
                || tr("status.running").to_owned(),
                |left| trf("queue.time_left", &[("left", &clock(left))]),
            );
            (text, p.text_weak)
        }
        JobState::Running { progress: None } => (tr("status.running").to_owned(), p.text_weak),
        JobState::Done { elapsed } => (
            trf(
                "status.done",
                &[("secs", &format!("{:.1}", elapsed.as_secs_f32()))],
            ),
            p.success,
        ),
        JobState::Failed(message) => (
            message.lines().next().unwrap_or_default().to_owned(),
            p.danger,
        ),
        JobState::Cancelled => (tr("status.cancelled").to_owned(), p.text_weak),
    }
}

/// A job's progress and its actions, as small icon buttons.
pub(super) fn job_controls(
    ui: &mut egui::Ui,
    job: &Job,
    can_open: bool,
    cancel: &mut Option<JobId>,
    remove: &mut Option<JobId>,
    retry: &mut Option<JobId>,
) {
    let icon = |ui: &mut egui::Ui, icon: &str, hint: &str| {
        widgets::icon_button(ui, icon, hint, Kind::Ghost, Size::Small).clicked()
    };
    match &job.state {
        JobState::Running {
            progress: Some(fraction),
        } if !matches!(job.spec.tool, Tool::Record | Tool::RecordAudio) => {
            let bar_id = Id::unique(("job_progress", job.id));
            let percent = format!("{:.0}%", fraction * 100.0);
            widgets::progress(ui, bar_id, *fraction, percent, PROGRESS_WIDTH);
        }
        JobState::Running { progress: None }
            if !matches!(job.spec.tool, Tool::Record | Tool::RecordAudio) =>
        {
            widgets::busy(ui, "", PROGRESS_WIDTH);
        }
        _ => {}
    }
    match &job.state {
        JobState::Running { .. } if matches!(job.spec.tool, Tool::Record | Tool::RecordAudio) => {
            if widgets::button(
                ui,
                Some(icons::STOP),
                tr("action.stop_recording"),
                Kind::Danger,
                Size::Small,
            )
            .clicked()
            {
                *cancel = Some(job.id);
            }
        }
        // Stopping running work is a different act from taking a waiting
        // job off the list, so the two get different icons.
        JobState::Running { .. } => {
            if icon(ui, icons::STOP, tr("action.cancel")) {
                *cancel = Some(job.id);
            }
        }
        JobState::Queued => {
            if icon(ui, icons::X, tr("action.remove")) {
                *remove = Some(job.id);
            }
        }
        JobState::Done { .. } => {
            if can_open && icon(ui, icons::ARROW_SQUARE_OUT, tr("action.open")) {
                open_path(&job.spec.output);
            }
            if icon(ui, icons::FOLDER, tr("action.open_folder")) {
                reveal(&job.spec.output);
            }
            if icon(ui, icons::X, tr("action.remove")) {
                *remove = Some(job.id);
            }
        }
        JobState::Failed(_) | JobState::Cancelled => {
            if icon(ui, icons::ARROW_CLOCKWISE, tr("action.retry")) {
                *retry = Some(job.id);
            }
            if icon(ui, icons::X, tr("action.remove")) {
                *remove = Some(job.id);
            }
        }
    }
}

impl FmxApp {
    /// Just the app's name and Settings: queue controls live on the queue,
    /// and the output folder sits beside the button that adds jobs.
    /// Start or Pause, then the buttons for what is in the queue right now:
    /// a button only shows when it has something to act on.
    pub(super) fn queue_controls(&mut self, ui: &mut egui::Ui) {
        use art::hue;
        let counts = self.queue.counts();
        if self.queue.is_running {
            if widgets::button_tinted(
                ui,
                Some(icons::PAUSE),
                Some(hue::AMBER),
                tr("action.pause"),
                Kind::Secondary,
                Size::Small,
            )
            .on_hover_text(tr("hint.pause"))
            .clicked()
            {
                self.queue.is_running = false;
            }
        } else if counts.queued > 0
            && widgets::button(
                ui,
                Some(icons::PLAY),
                tr("action.start"),
                Kind::Primary,
                Size::Small,
            )
            .on_hover_text(tr("hint.start"))
            .clicked()
        {
            self.queue.is_running = true;
        }
        // Only running work can be stopped; waiting jobs are removed one by one.
        if counts.running > 0
            && widgets::button(
                ui,
                Some(icons::STOP),
                tr("action.stop_all"),
                Kind::Danger,
                Size::Small,
            )
            .on_hover_text(tr("hint.stop_all"))
            .clicked()
        {
            self.queue.cancel_all();
            self.run_stopped = true;
        }
        if counts.failed > 0
            && widgets::button(
                ui,
                Some(icons::ARROW_CLOCKWISE),
                tr("action.retry"),
                Kind::Ghost,
                Size::Small,
            )
            .clicked()
        {
            self.retry(None, ui.ctx());
        }
        if counts.done + counts.failed > 0
            && widgets::button(
                ui,
                Some(icons::BROOM),
                tr("action.clear_finished"),
                Kind::Ghost,
                Size::Small,
            )
            .clicked()
        {
            self.queue.clear_finished();
        }
    }

    /// The queue header's end: a menu for saving and loading the list. What
    /// to do when the queue finishes is in Settings.
    pub(super) fn queue_menu(&mut self, ui: &mut egui::Ui) {
        // When it doesn't fit at the end, it goes on the next line.
        let pinned = ui.layout().main_dir() == dir::trailing(Align::Center).main_dir();
        if !pinned {
            ui.end_row();
        }
        let has_jobs = !self.queue.jobs().is_empty();
        self.more_menu(ui, has_jobs);
    }

    /// The ⋮ button with Save list (when there is one) and Load list.
    pub(super) fn more_menu(&mut self, ui: &mut egui::Ui, can_save: bool) {
        let more = widgets::button(
            ui,
            Some(icons::DOTS_THREE_VERTICAL),
            tr("action.more"),
            Kind::Ghost,
            Size::Regular,
        );
        let mut save = false;
        let mut load = false;
        egui::Popup::menu(&more).show(|ui| {
            dir::menu(ui, |ui| {
                save = can_save
                    && ui
                        .button(icons::label(icons::FLOPPY_DISK, tr("action.save_list")))
                        .clicked();
                load = ui
                    .button(icons::label(icons::FOLDER_OPEN, tr("action.load_list")))
                    .clicked();
            });
        });
        let filter = tr("filter.task_list");
        if save {
            picker::open(ui.ctx(), Id::unique(SAVE_LIST), move || {
                let dialog = rfd::FileDialog::new().add_filter(filter, &["json"]);
                Some(vec![dialog.set_file_name("fmx-tasks.json").save_file()?])
            });
        }
        if load {
            picker::open(ui.ctx(), Id::unique(LOAD_LIST), move || {
                let dialog = rfd::FileDialog::new().add_filter(filter, &["json"]);
                Some(vec![dialog.pick_file()?])
            });
        }
    }

    pub(super) fn queue_panel(&mut self, ui: &mut egui::Ui) {
        let counts = self.queue.counts();
        let p = theme::palette(ui);
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            // As high as its tallest button from the start, so the title and
            // everything after it share one center line.
            ui.set_row_height(theme::BUTTON_HEIGHT);
            ui.label(RichText::new(tr("queue.title")).strong().size(16.0));
            let total = self.queue.jobs().len();
            let width = widgets::button_width(
                ui,
                Some(icons::DOTS_THREE_VERTICAL),
                tr("action.more"),
                Size::Regular,
            );
            if total == 0 {
                // One line: the hint is cut short rather than pushing the
                // menu, or itself, onto another line in a narrow window or a
                // language with longer words.
                ui.add_space(8.0);
                let spacing = ui.spacing().item_spacing.x;
                let room = (dir::room_left(ui) - width - spacing * 2.0).max(0.0);
                if room > 60.0 {
                    let height = ui.spacing().interact_size.y;
                    ui.allocate_ui_with_layout(
                        egui::vec2(room, height),
                        dir::leading(Align::Center),
                        |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(icons::label(
                                        icons::LIST_PLUS,
                                        tr("queue.empty"),
                                    ))
                                    .color(p.text_weak),
                                )
                                .truncate(),
                            )
                        },
                    );
                }
            } else {
                ui.label(
                    RichText::new(trf(
                        "queue.summary",
                        &[("done", &counts.done), ("total", &total)],
                    ))
                    .weak(),
                );
                ui.add_space(8.0);
                self.queue_controls(ui);
            }
            dir::at_end(ui, width, |ui| self.queue_menu(ui));
        });
        if self.queue.jobs().is_empty() {
            return;
        }
        ui.add_space(4.0);
        let mut cancel = None;
        let mut remove = None;
        let mut retry = None;
        theme::page_scroll().auto_shrink([false; 2]).show(ui, |ui| {
            // Plain rows split by hairlines, without a card around them.
            dir::vertical(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for job in self.queue.jobs() {
                    let can_open = self.look.results.contains(&job.spec.output);
                    job_row(ui, job, can_open, &mut cancel, &mut remove, &mut retry);
                }
            });
        });
        if let Some(id) = cancel {
            self.queue.cancel(id);
        }
        if let Some(id) = remove {
            self.queue.remove(id);
        }
        if let Some(id) = retry {
            self.retry(Some(id), ui.ctx());
        }
    }
}
