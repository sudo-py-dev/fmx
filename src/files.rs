//! The files added to the editor: taking them in, their sizes and lengths, and
//! noticing when one is gone. The disk is only asked in the background.
use super::*;

/// Files chosen for the open tool, as the disk described them.
pub(super) struct Added {
    /// What the tool they were chosen for takes.
    kind: InputKind,
    /// The tool that opens for them, when the open one does not take them.
    tool: Option<Tool>,
    /// Each file it takes, with its size.
    files: Vec<(PathBuf, Option<u64>)>,
    skipped: usize,
    /// Show the editor once the files are in.
    open: bool,
}

#[cfg(test)]
impl Added {
    pub(super) fn nothing() -> Self {
        accept(InputKind::Media, None, Vec::new(), false)
    }
}

/// What the last look at the disk found.
#[derive(Default)]
pub(super) struct Look {
    /// The first added file that is gone.
    pub(super) missing: Option<PathBuf>,
    /// The finished files that can be opened.
    pub(super) results: HashSet<PathBuf>,
    /// Where a tool without a source file saves.
    pub(super) folder: Option<(Tool, PathBuf)>,
}

/// What a look depends on: added files, finished jobs and the open tool.
pub(super) type LookKey = (usize, usize, Tool);

pub(super) fn file_size(path: &Path) -> Option<u64> {
    let found = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some(found.len())
}

/// The first of `files` that is gone.
pub(super) fn first_missing(files: &[PathBuf]) -> Option<PathBuf> {
    files.iter().find(|p| !p.exists()).cloned()
}

/// Asks the disk which of `paths` a tool taking `kind` can use.
fn accept(kind: InputKind, tool: Option<Tool>, paths: Vec<PathBuf>, open: bool) -> Added {
    let given = paths.len();
    let files: Vec<_> = paths
        .into_iter()
        .filter(|path| accepts_input(kind, path))
        .map(|path| {
            let size = file_size(&path);
            (path, size)
        })
        .collect();
    Added {
        kind,
        tool,
        skipped: given - files.len(),
        files,
        open,
    }
}

impl FmxApp {
    /// Adds the files the open tool takes; `open` then shows its editor.
    pub(super) fn add_files(&mut self, paths: Vec<PathBuf>, open: bool, ctx: &egui::Context) {
        let kind = self.tool.input_kind();
        self.adding.push(move |()| accept(kind, None, paths, open));
        self.poll_disk(ctx);
    }

    /// Opens files from outside FMX, with a tool for them when the open one
    /// does not take them.
    pub(super) fn open_files(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let kind = self.tool.input_kind();
        self.adding.push(move |()| {
            let other = paths
                .first()
                .filter(|first| !accepts_input(kind, first))
                .and_then(|first| shell::default_tool(first));
            let mut added = accept(other.map_or(kind, Tool::input_kind), other, paths, true);
            added.kind = kind;
            added
        });
        self.poll_disk(ctx);
    }

    /// Takes in what the disk answered, and asks what is still waiting.
    pub(super) fn poll_disk(&mut self, ctx: &egui::Context) {
        while let Some(added) = self.adding.poll(|| ()) {
            self.take_added(added);
        }
        let queue = &self.queue;
        let planned = self
            .planning
            .poll(|| queue.claimed_outputs().cloned().collect());
        if let Some(planned) = planned {
            self.take_planned(planned, ctx);
            self.poll_disk(ctx);
        }
    }

    /// Whether files or jobs are still on their way in.
    pub(super) fn disk_is_busy(&self) -> bool {
        self.adding.is_busy() || self.planning.is_busy()
    }

    /// Waits for the disk, for tests and screenshots.
    #[cfg(debug_assertions)]
    pub(super) fn wait_for_disk(&mut self, ctx: &egui::Context) {
        while self.disk_is_busy() {
            self.poll_disk(ctx);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn take_added(&mut self, added: Added) {
        // Choosing a tool for other files clears the list, these included.
        if added.kind != self.tool.input_kind() {
            return;
        }
        if let Some(tool) = added.tool.filter(|_| !added.files.is_empty()) {
            self.select_tool(tool);
        }
        let mut known: HashSet<PathBuf> = self.files.iter().cloned().collect();
        let new: Vec<_> = added
            .files
            .into_iter()
            .filter(|(path, _)| known.insert(path.clone()))
            .collect();
        self.files.extend(new.iter().map(|(path, _)| path.clone()));
        self.probe_details(new);
        if added.open && !self.files.is_empty() {
            self.in_editor = true;
        }
        self.report_skipped(added.skipped);
    }

    pub(super) fn report_skipped(&mut self, skipped: usize) {
        if skipped > 0 {
            self.toasts.push(
                ToastKind::Error,
                trf("notice.skipped", &[("count", &skipped)]),
            );
        }
    }

    /// Records the size of new files and finds media lengths in the background.
    fn probe_details(&mut self, added: Vec<(PathBuf, Option<u64>)>) {
        self.probe_generation = self.probe_generation.wrapping_add(1);
        let generation = self.probe_generation;
        let ffmpeg = self.toolbox.get(External::Ffmpeg).map(Path::to_path_buf);
        for (index, (path, bytes)) in added.iter().enumerate() {
            self.details.insert(
                path.clone(),
                FileDetails {
                    bytes: *bytes,
                    duration: None,
                    info: None,
                    probed: ffmpeg.is_none() || index >= MAX_PROBED_FILES,
                    generation,
                },
            );
        }
        let has_length = matches!(self.tool.input_kind(), InputKind::Media | InputKind::Slides);
        let Some(ffmpeg) = ffmpeg.filter(|_| has_length && !added.is_empty()) else {
            return;
        };
        let (tx, notify) = (self.probe_tx.clone(), Arc::clone(&self.notifier));
        std::thread::spawn(move || {
            for (path, _) in added.into_iter().take(MAX_PROBED_FILES) {
                let info = ffmpeg::probe(&ffmpeg, &path, None).ok();
                if tx.send((generation, path, info)).is_err() {
                    return;
                }
                notify();
            }
        });
    }

    pub(super) fn poll_details(&mut self) {
        while let Ok((generation, path, info)) = self.probe_rx.try_recv() {
            if let Some(d) = self.details.get_mut(&path)
                && d.generation == generation
            {
                d.duration = info.as_ref().and_then(|i| i.duration_s);
                d.info = info;
                d.probed = true;
            }
        }
        let visible: HashSet<_> = self.files.iter().collect();
        self.details.retain(|path, _| visible.contains(path));
        if self.tool == Tool::EditTags {
            self.tag_editor.sync(&self.files, &self.details);
        }
    }

    /// Looks whether the added and the finished files are still there: when
    /// the lists change, and once a second, not in every frame.
    pub(super) fn check_files(&mut self, ctx: &egui::Context) {
        let key = (self.files.len(), self.queue.counts().done, self.tool);
        let fresh = self
            .files_checked
            .is_some_and(|(at, k)| k == key && at.elapsed() < FILE_CHECK_EVERY);
        // A look that hangs is waited for, not joined by more of them.
        if !fresh && !self.looking.is_busy() {
            self.files_checked = Some((Instant::now(), key));
            self.look_for_files();
        }
        if let Some(look) = self.looking.poll(|| ()) {
            self.look = look;
        }
        if self.look.missing.is_some() {
            // Notice when the file comes back, too.
            ctx.request_repaint_after(FILE_CHECK_EVERY);
        }
    }

    fn look_for_files(&mut self) {
        let (files, tool) = (self.files.clone(), self.tool);
        let done = |job: &&Job| matches!(job.state, JobState::Done { .. });
        let results: Vec<PathBuf> = self
            .queue
            .jobs()
            .iter()
            .filter(done)
            .map(|job| job.spec.output.clone())
            .collect();
        self.looking.push(move |()| Look {
            missing: first_missing(&files),
            results: results.into_iter().filter(|p| p.is_file()).collect(),
            folder: jobs::default_output_dir(tool).map(|dir| (tool, dir)),
        });
    }
}
