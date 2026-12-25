//! After the last job, and before FMX closes.
use super::*;

/// What happens once the whole queue has finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AfterDone {
    Nothing,
    OpenFolder,
    Shutdown,
}

impl AfterDone {
    pub(super) const ALL: [Self; 3] = [Self::Nothing, Self::OpenFolder, Self::Shutdown];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Nothing => tr("after.nothing"),
            Self::OpenFolder => tr("after.open_folder"),
            Self::Shutdown => tr("after.shutdown"),
        }
    }
}

/// Shows a system notification; failures are only logged.
pub(super) fn desktop_notification(title: &str, body: &str) {
    let result = if cfg!(target_os = "macos") {
        // AppleScript strings: escape backslashes and quotes.
        let quote = |t: &str| t.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            quote(body),
            quote(title)
        );
        spawn_detached("osascript", ["-e", &script])
    } else if cfg!(windows) {
        // No dependency-free toast API; the in-app notification covers Windows.
        return;
    } else {
        spawn_detached("notify-send", ["--app-name", title, title, body])
    };
    if let Err(e) = result {
        tracing::debug!(error = %e, "desktop notification unavailable");
    }
}

/// Whether a finished queue may power the machine off: something succeeded,
/// nothing failed or was cancelled, and nothing is still waiting or running.
pub(super) fn shutdown_allowed(counts: &crate::queue::Counts) -> bool {
    counts.done > 0 && counts.failed == 0 && counts.running + counts.queued == 0
}

/// Powers the computer off (the user opted in and saw a countdown).
pub(super) fn power_off() {
    let result = if cfg!(windows) {
        spawn_detached("shutdown", ["/s", "/t", "0"])
    } else if cfg!(target_os = "macos") {
        spawn_detached(
            "osascript",
            ["-e", "tell app \"System Events\" to shut down"],
        )
    } else {
        spawn_detached("systemctl", ["poweroff"])
    };
    if let Err(e) = result {
        tracing::warn!(error = %e, "could not shut down");
    }
}

impl FmxApp {
    pub(super) fn check_after_done(&mut self, ctx: &egui::Context) {
        let counts = self.queue.counts();
        let busy = counts.running + counts.queued > 0 && self.queue.is_running;
        let just_finished = self.was_busy && !busy && self.queue.is_idle();
        if busy && !self.was_busy {
            self.done_before_run = counts.done;
            self.run_stopped = false;
        }
        self.was_busy = busy;
        // Only a run that finished something, and wasn't stopped, ends with the
        // notice, the sound and the "when done" action.
        let finished_something = counts.done > self.done_before_run;
        if just_finished && finished_something && !self.run_stopped {
            self.toasts.push(ToastKind::Success, tr("notice.all_done"));
            if self.settings.notify_when_done {
                desktop_notification(tr("app.name"), tr("notice.all_done"));
            }
            sound::play(
                self.settings.completion_sound.clone(),
                self.toolbox.get(External::Ffmpeg).map(Path::to_path_buf),
            );
            match self.after_done {
                AfterDone::Nothing => {}
                AfterDone::OpenFolder => {
                    if let Some(job) = self
                        .queue
                        .jobs()
                        .iter()
                        .rev()
                        .find(|j| matches!(j.state, JobState::Done { .. }))
                    {
                        reveal(&job.spec.output);
                    }
                }
                AfterDone::Shutdown if shutdown_allowed(&counts) => {
                    self.shutdown_at = Some(Instant::now() + SHUTDOWN_DELAY);
                }
                AfterDone::Shutdown => {}
            }
        }
        // New work cancels a pending countdown; the action re-arms when the
        // next run finishes.
        if counts.running + counts.queued > 0 {
            self.shutdown_at = None;
        }
        if let Some(at) = self.shutdown_at {
            if Instant::now() >= at {
                self.shutdown_at = None;
                self.after_done = AfterDone::Nothing;
                power_off();
            }
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Counts down to shutting the computer down, with a way out.
    pub(super) fn shutdown_window(&mut self, ctx: &egui::Context) {
        let Some(at) = self.shutdown_at else { return };
        let left = at.saturating_duration_since(Instant::now());
        let mut cancel = false;
        egui::Window::new(tr("shutdown.title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                dir::vertical(ui, |ui| {
                    ui.label(trf("shutdown.countdown", &[("secs", &left.as_secs())]));
                    ui.add_space(8.0);
                    cancel = widgets::button(
                        ui,
                        Some(icons::X),
                        tr("action.cancel"),
                        Kind::Primary,
                        Size::Regular,
                    )
                    .clicked();
                });
            });
        if cancel {
            self.shutdown_at = None;
            self.after_done = AfterDone::Nothing;
        }
    }

    /// Closing the window stops the jobs, so ask first while there are any.
    pub(super) fn catch_close(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|i| i.viewport().close_requested());
        if !closing || self.may_close || self.queue.is_idle() {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // The question has to be seen, also when closed from the taskbar.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.leaving = Some(Leaving::Close);
    }

    pub(super) fn leaving_window(&mut self, ctx: &egui::Context) {
        let Some(leaving) = self.leaving.clone() else {
            return;
        };
        let counts = self.queue.counts();
        let unfinished = counts.running + counts.queued;
        let answer = if unfinished == 0 {
            Some(leaving::Answer::Leave)
        } else {
            leaving::ask(ctx, dialog_box(ctx, "leaving_dialog"), unfinished)
        };
        match answer {
            None => {}
            Some(leaving::Answer::Stay) => self.leaving = None,
            Some(leaving::Answer::Leave) => {
                self.leaving = None;
                self.run_stopped = true;
                self.queue.cancel_all();
                self.leave(leaving, ctx);
            }
        }
    }

    pub(super) fn leave(&mut self, leaving: Leaving, ctx: &egui::Context) {
        match leaving {
            Leaving::Close => {}
            Leaving::Restart => {
                if let Err(e) = update::relaunch() {
                    self.update = UpdateState::Failed(e.to_string());
                    return;
                }
            }
            Leaving::Update(release) => return self.start_update_download(release, ctx),
        }
        self.may_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
