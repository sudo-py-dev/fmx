//! Turning files into jobs. Names and folders are looked up on the disk in the
//! background, one request after the other, so no two jobs get one name.
use super::*;

/// The output names other jobs already have.
pub(super) type Claimed = HashSet<PathBuf>;

/// What a request for new jobs came to.
pub(super) enum Planned {
    Editor(Batch, Result<Vec<JobSpec>, Refusal>),
    /// A right-click conversion: jobs of each tool, and files no tool takes.
    Quick(Vec<(Tool, Result<Vec<JobSpec>, jobs::JobError>)>, usize),
    /// A task list that was opened, or why it could not be.
    Loaded(Result<Vec<JobSpec>, String>),
    /// How many jobs were saved to a task list.
    Saved(std::io::Result<usize>),
    Retry(Vec<(JobId, PathBuf)>),
}

/// What the editor held when its main button was pressed.
pub(super) struct Batch {
    tool: Tool,
    files: Vec<PathBuf>,
    url: String,
    /// Downloads are listed under the video's title once it is known.
    title: Option<String>,
}

pub(super) enum Refusal {
    Missing(PathBuf),
    Job(jobs::JobError),
}

impl FmxApp {
    pub(super) fn enqueue(&mut self, ctx: &egui::Context) {
        if self.tool == Tool::MediaInfo {
            return;
        }
        // The last look can be old: the window sleeps when nothing happens.
        self.look.missing = None;
        if let Some(reason) = self.input_missing() {
            self.toasts.push(ToastKind::Error, reason);
            return;
        }
        let title = match self.link.as_ref().map(|l| (&l.url, &l.state)) {
            Some((url, LinkState::Ready(info)))
                if self.tool == Tool::Download && *url == self.url.trim() =>
            {
                Some(info.title.clone()).filter(|t| !t.is_empty())
            }
            _ => None,
        };
        let batch = Batch {
            tool: self.tool,
            files: self.files.clone(),
            url: self.url.clone(),
            title,
        };
        let tags = (self.tool == Tool::EditTags).then(|| {
            self.tag_editor.sync(&self.files, &self.details);
            self.tag_editor.clone()
        });
        let device = (self.tool.input_kind() == InputKind::Device)
            .then(|| vec![PathBuf::from(self.settings.cd_device.trim())]);
        let output_dir = self.settings.output_dir.clone();
        let options = self.settings.options.clone();
        self.planning.push(move |mut claimed: Claimed| {
            if let Some(missing) = files::first_missing(&batch.files) {
                return Planned::Editor(batch, Err(Refusal::Missing(missing)));
            }
            let selection = Selection {
                tool: batch.tool,
                files: device.as_deref().unwrap_or(&batch.files),
                url: &batch.url,
                output_dir: output_dir.as_deref(),
                options: &options,
            };
            let planned = match tags {
                Some(tags) => tags.plan(&selection, &mut claimed),
                None => plan_jobs(&selection, &mut claimed),
            };
            Planned::Editor(batch, planned.map_err(Refusal::Job))
        });
        self.poll_disk(ctx);
    }

    /// Runs a saved preset on `files` (see `quick_convert`).
    pub(super) fn run_preset(&mut self, id: u32, files: Vec<PathBuf>, ctx: &egui::Context) {
        let Some(preset) = self.settings.preset(id).cloned() else {
            self.toasts.push(ToastKind::Error, tr("preset.missing"));
            return;
        };
        // Format presets are app-wide, not part of a saved preset.
        let options = Options {
            image_presets: self.settings.options.image_presets.clone(),
            ..preset.options
        };
        let tool = preset.tool;
        self.quick_convert(files, options, ctx, move |file| {
            preset_takes(tool, file).then_some(tool)
        });
    }

    /// A right-click conversion: queues each of `files` with the tool `tool_for`
    /// picks for it and `options`, and starts at once, leaving whatever is
    /// open in the editor alone.
    pub(super) fn quick_convert(
        &mut self,
        files: Vec<PathBuf>,
        options: Options,
        ctx: &egui::Context,
        tool_for: impl Fn(&Path) -> Option<Tool> + Send + 'static,
    ) {
        let output_dir = self.settings.output_dir.clone();
        self.planning.push(move |mut claimed: Claimed| {
            let mut by_tool: Vec<(Tool, Vec<PathBuf>)> = Vec::new();
            let mut skipped = 0usize;
            for file in files {
                match tool_for(&file).filter(|_| file.is_file()) {
                    Some(tool) => match by_tool.iter_mut().find(|(t, _)| *t == tool) {
                        Some((_, list)) => list.push(file),
                        None => by_tool.push((tool, vec![file])),
                    },
                    None => skipped += 1,
                }
            }
            let plan = |(tool, files): (Tool, Vec<PathBuf>)| {
                let selection = Selection {
                    tool,
                    files: &files,
                    url: "",
                    output_dir: output_dir.as_deref(),
                    options: &options,
                };
                (tool, plan_jobs(&selection, &mut claimed))
            };
            Planned::Quick(by_tool.into_iter().map(plan).collect(), skipped)
        });
        self.poll_disk(ctx);
    }

    /// Queues one failed or cancelled job again, or all failed ones.
    pub(super) fn retry(&mut self, only: Option<JobId>, ctx: &egui::Context) {
        let failed = self.queue.to_retry(only);
        self.planning
            .push(|claimed| Planned::Retry(jobs::fresh_outputs(failed, claimed)));
        self.poll_disk(ctx);
    }

    pub(super) fn save_task_list(&mut self, path: PathBuf, ctx: &egui::Context) {
        let specs: Vec<JobSpec> = self
            .queue
            .jobs()
            .iter()
            .filter(|j| !matches!(j.state, JobState::Done { .. }))
            .map(|j| j.spec.clone())
            .collect();
        self.planning.push(move |_| {
            let saved = serde_json::to_vec_pretty(&specs)
                .map_err(std::io::Error::other)
                .and_then(|bytes| std::fs::write(path, bytes));
            Planned::Saved(saved.map(|()| specs.len()))
        });
        self.poll_disk(ctx);
    }

    pub(super) fn load_task_list(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.planning
            .push(move |claimed| Planned::Loaded(read_task_list(&path, claimed)));
        self.poll_disk(ctx);
    }

    /// Puts planned jobs into the queue, or says why there are none.
    pub(super) fn take_planned(&mut self, planned: Planned, ctx: &egui::Context) {
        match planned {
            Planned::Editor(batch, Ok(specs)) => self.queue_batch(&batch, specs, ctx),
            Planned::Editor(_, Err(Refusal::Missing(file))) => {
                let name = file_name(&file);
                self.look.missing = Some(file);
                self.toasts.push(
                    ToastKind::Error,
                    trf("need.file_missing", &[("file", &name)]),
                );
            }
            Planned::Editor(_, Err(Refusal::Job(e))) => {
                self.toasts.push(ToastKind::Error, e.to_string());
            }
            Planned::Quick(groups, skipped) => self.queue_quick(groups, skipped),
            Planned::Loaded(Ok(specs)) => {
                for spec in specs {
                    self.queue.push(spec);
                }
            }
            Planned::Loaded(Err(message)) => self.toasts.push(ToastKind::Error, message),
            Planned::Saved(Ok(count)) => self.toasts.push(
                ToastKind::Success,
                trf("notice.list_saved", &[("count", &count)]),
            ),
            Planned::Saved(Err(e)) => self
                .toasts
                .push(ToastKind::Error, trf("error.io", &[("error", &e)])),
            Planned::Retry(names) => self.queue.requeue(names),
        }
    }

    fn queue_batch(&mut self, batch: &Batch, specs: Vec<JobSpec>, ctx: &egui::Context) {
        for spec in specs {
            self.queue.push_titled(spec, batch.title.clone());
        }
        // "Start recording" and "Download" mean now; everything else waits for Start.
        if self.settings.start_on_add
            || matches!(
                batch.tool,
                Tool::Record | Tool::RecordAudio | Tool::Screenshot | Tool::Download
            )
        {
            self.queue.is_running = true;
        }
        // On a slow disk, more files or another tool may have been chosen since.
        let queued: HashSet<&PathBuf> = batch.files.iter().collect();
        self.files.retain(|file| !queued.contains(file));
        if self.tool != batch.tool || !self.files.is_empty() {
            return;
        }
        // A dialog still open for these files must not change the next ones.
        picker::forget(ctx, [SUBTITLE, WATERMARK].map(Id::unique));
        self.invalidate_input_picker();
        self.tag_editor = tag_editor::TagEditor::default();
        if self.url == batch.url {
            self.url.clear();
        }
        self.settings.options.edit = Edit::default();
        // Back to the tools, where the queue shows the new jobs.
        self.in_editor = false;
    }

    fn queue_quick(
        &mut self,
        groups: Vec<(Tool, Result<Vec<JobSpec>, jobs::JobError>)>,
        skipped: usize,
    ) {
        for (tool, planned) in groups {
            match (self.unavailable_reason(tool), planned) {
                (Some(reason), _) => self.toasts.push(ToastKind::Error, reason),
                (None, Err(e)) => self.toasts.push(ToastKind::Error, e.to_string()),
                (None, Ok(specs)) => {
                    // The queue shows the new jobs; no notice needed.
                    self.queue.is_running |= !specs.is_empty();
                    for spec in specs {
                        self.queue.push_titled(spec, None);
                    }
                }
            }
        }
        self.report_skipped(skipped);
    }
}

fn read_task_list(path: &Path, mut claimed: Claimed) -> Result<Vec<JobSpec>, String> {
    let io_error = |e: std::io::Error| trf("error.io", &[("error", &e)]);
    if std::fs::metadata(path).map_err(io_error)?.len() > MAX_TASK_LIST_BYTES {
        return Err(io_error(std::io::Error::other(tr("error.list_too_big"))));
    }
    let bytes = std::fs::read(path).map_err(io_error)?;
    let mut specs: Vec<JobSpec> =
        serde_json::from_slice(&bytes).map_err(|_| tr("error.bad_list").to_owned())?;
    for spec in &specs {
        spec.validate().map_err(|e| e.to_string())?;
    }
    let mut allocator = OutputAllocator::new(&mut claimed);
    for spec in &mut specs {
        spec.output = jobs::fresh_output(spec, &mut allocator);
    }
    Ok(specs)
}
