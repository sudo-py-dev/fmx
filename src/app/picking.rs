//! The dialogs that choose files and folders.
use super::*;

/// Whether a path is a valid input for this kind of tool.
pub(super) fn accepts_input(kind: InputKind, path: &Path) -> bool {
    if kind.picks_folders() && path.is_dir() {
        return true;
    }
    let exts = kind.extensions();
    path.is_file()
        && (exts.is_empty()
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| exts.contains(&e.to_ascii_lowercase().as_str())))
}

/// Finds up to `limit` supported files without following symlinked directories.
pub(super) fn scan_input_folder(root: PathBuf, kind: InputKind, limit: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root];
    'folders: while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(t) if (t.is_file() || t.is_symlink()) && accepts_input(kind, &path) => {
                    found.push(path);
                    if found.len() >= limit {
                        break 'folders;
                    }
                }
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// Asks for one file when `clicked` and returns it when it is chosen. `name`
/// tells the dialogs apart; no `exts` means any file.
pub(super) fn choose_file(
    ui: &egui::Ui,
    name: impl std::hash::Hash + std::fmt::Debug,
    clicked: bool,
    exts: &'static [&'static str],
) -> Option<PathBuf> {
    let supported = tr("filter.supported");
    picker::choose(ui.ctx(), Id::unique(name), clicked, move || {
        let dialog = rfd::FileDialog::new();
        if exts.is_empty() {
            dialog.pick_file()
        } else {
            dialog.add_filter(supported, exts).pick_file()
        }
    })
}

/// The "Choose" button of a setting that is a file.
pub(crate) fn choose_button(
    ui: &mut egui::Ui,
    name: impl std::hash::Hash + std::fmt::Debug,
    exts: &'static [&'static str],
) -> Option<PathBuf> {
    let clicked = widgets::button(
        ui,
        Some(icons::FOLDER_OPEN),
        tr("action.choose"),
        Kind::Secondary,
        Size::Small,
    )
    .clicked();
    choose_file(ui, name, clicked, exts)
}

/// The file chosen in the dialog called `name`.
pub(super) fn take_one(ctx: &egui::Context, name: &str) -> Option<PathBuf> {
    picker::take(ctx, Id::unique(name))?.pop()
}

/// A file picker slot showing the chosen file with a clear button.
pub(super) fn file_slot(
    ui: &mut egui::Ui,
    name: &str,
    slot: &mut Option<PathBuf>,
    exts: &'static [&'static str],
) {
    if let Some(path) = choose_button(ui, name, exts) {
        *slot = Some(path);
    }
    if let Some(path) = slot.as_ref() {
        ui.label(file_name(path))
            .on_hover_text(path.display().to_string());
        if widgets::icon_button(ui, icons::X, tr("action.remove"), Kind::Ghost, Size::Small)
            .clicked()
        {
            *slot = None;
        }
    }
}

impl FmxApp {
    pub(super) fn invalidate_input_picker(&mut self) {
        self.input_generation = self.input_generation.wrapping_add(1);
    }

    /// The dialogs that add files, as long as the same tool is open.
    pub(super) fn input_dialog(&self) -> Id {
        Id::unique(("add_files", self.input_generation))
    }

    pub(super) fn pick_files(&self, ctx: &egui::Context) {
        let kind = self.tool.input_kind();
        // Translations are captured before the background thread starts.
        let supported = tr("filter.supported");
        let all = tr("filter.all");
        let pick = move || {
            let dialog = rfd::FileDialog::new();
            if kind.picks_folders() {
                dialog.pick_folders()
            } else {
                let exts = kind.extensions();
                let dialog = if exts.is_empty() {
                    dialog
                } else {
                    dialog.add_filter(supported, exts)
                };
                dialog.add_filter(all, &["*"]).pick_files()
            }
        };
        picker::open(ctx, self.input_dialog(), pick);
    }

    /// The dialog that adds a folder. Apart from [`Self::input_dialog`], since
    /// only a folder has a limit.
    pub(super) fn folder_dialog(&self) -> Id {
        Id::unique(("add_folder", self.input_generation))
    }

    /// Adds every matching file under a folder, recursively.
    pub(super) fn add_folder(&self, ctx: &egui::Context) {
        let kind = self.tool.input_kind();
        let pick = move || {
            let root = rfd::FileDialog::new().pick_folder()?;
            // One more than is added tells whether the folder has more.
            Some(scan_input_folder(root, kind, MAX_SCAN_FILES + 1))
        };
        picker::open(ctx, self.folder_dialog(), pick);
    }

    pub(super) fn pick_iso_files(&self, ctx: &egui::Context) {
        let pick = || {
            rfd::FileDialog::new()
                .add_filter("ISO", &["iso"])
                .pick_files()
        };
        picker::open(ctx, self.input_dialog(), pick);
    }

    /// Handles the files chosen in the dialogs that no single control owns.
    pub(super) fn take_picked_files(&mut self, ctx: &egui::Context) {
        if let Some(paths) = picker::take(ctx, self.input_dialog()) {
            self.add_files(paths, false, ctx);
        }
        if let Some(mut paths) = picker::take(ctx, self.folder_dialog()) {
            if paths.len() > MAX_SCAN_FILES {
                paths.truncate(MAX_SCAN_FILES);
                let count = [("count", &paths.len() as &dyn std::fmt::Display)];
                self.toasts
                    .push(ToastKind::Error, trf("notice.scan_limit", &count));
            }
            self.add_files(paths, false, ctx);
        }
        if let Some(path) = take_one(ctx, SAVE_LIST) {
            self.save_task_list(path, ctx);
        }
        if let Some(path) = take_one(ctx, LOAD_LIST) {
            self.load_task_list(path, ctx);
        }
    }
}
