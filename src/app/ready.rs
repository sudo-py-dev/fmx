//! What is still missing before a tool can run, in plain words.
use super::*;

impl FmxApp {
    /// Why a tool can't run here, if it can't.
    pub(super) fn unavailable_reason(&self, tool: Tool) -> Option<String> {
        if let Some(missing) = self.toolbox.missing(tool.requires()) {
            return Some(trf("availability.missing", &[("program", &missing.name())]));
        }
        let encoder = tool.required_encoder()?;
        (!self.toolbox.has_encoder(encoder))
            .then(|| trf("availability.no_encoder", &[("encoder", &encoder)]))
    }

    pub(super) fn can_enqueue(&self) -> bool {
        self.tool != Tool::MediaInfo && self.blocker().is_none()
    }

    /// What is still missing before the tool can run, in plain words.
    pub(super) fn blocker(&self) -> Option<String> {
        self.unavailable_reason(self.tool)
            .or_else(|| self.disk_is_busy().then(|| tr("need.disk").to_owned()))
            .or_else(|| self.input_missing())
            .or_else(|| self.options_error())
    }

    pub(super) fn options_error(&self) -> Option<String> {
        if self.tool == Tool::EditTags {
            return self.tag_editor.validation_error();
        }
        self.settings
            .options
            .validate(self.tool)
            .err()
            .map(|e| e.to_string())
    }

    /// What the first step still needs, if anything.
    pub(super) fn input_missing(&self) -> Option<String> {
        let kind = self.tool.input_kind();
        let count = self.files.len();
        match kind {
            InputKind::Url => {
                let trimmed = self.url.trim();
                if trimmed.is_empty() {
                    Some(tr("need.url").to_owned())
                } else if !docs::is_web_url(trimmed) {
                    Some(tr("error.bad_url").to_owned())
                } else {
                    None
                }
            }
            InputKind::Device => {
                let device = self.settings.cd_device.trim();
                if device.is_empty() {
                    Some(tr("need.device").to_owned())
                } else if device.starts_with("/dev/") && !Path::new(device).exists() {
                    // Nothing to read: don't offer a job that can only fail.
                    Some(trf("need.drive_missing", &[("path", &device)]))
                } else {
                    None
                }
            }
            InputKind::Capture => None,
            _ => {
                if let Some(missing) = &self.look.missing
                    && self.files.contains(missing)
                {
                    return Some(trf("need.file_missing", &[("file", &file_name(missing))]));
                }
                match self.tool.arity() {
                    InputArity::Exactly(n) if count != n => {
                        Some(trf("need.exactly", &[("count", &n), ("got", &count)]))
                    }
                    InputArity::AllAtLeast(n) if n > 1 && count < n => {
                        Some(trf("need.at_least", &[("count", &n)]))
                    }
                    _ if count == 0 && kind.picks_folders() => Some(tr("need.folder").to_owned()),
                    _ if count == 0 => Some(tr("need.file").to_owned()),
                    _ => None,
                }
            }
        }
    }

    /// How many jobs the main action will add.
    pub(super) fn job_count(&self) -> usize {
        match (self.tool.input_kind(), self.tool.arity()) {
            (InputKind::Url | InputKind::Device | InputKind::Capture, _) => 1,
            (_, InputArity::EachFile) => self.files.len(),
            _ => 1,
        }
    }

    /// Whether the current batch comes from more than one folder.
    fn source_folders_differ(&self) -> bool {
        let mut folders = std::collections::HashSet::new();
        for file in &self.files {
            if let Some(parent) = file.parent() {
                folders.insert(parent);
            }
        }
        folders.len() > 1
    }

    /// One sentence telling the user what pressing the main button will do.
    pub(super) fn ready_summary(&self) -> String {
        let place = match (self.settings.output_dir.as_deref(), self.tool) {
            (Some(dir), _) => trf("ready.in_folder", &[("folder", &file_name(dir))]),
            // Downloads have no source file; they go to the Downloads folder.
            (None, Tool::Download) => tr("ready.in_downloads").to_owned(),
            // Recordings, screenshots and discs have no source folder either.
            (None, tool) if jobs::default_output_folder_name(tool).is_some() => {
                match &self.look.folder {
                    Some((of, dir)) if *of == tool => {
                        trf("ready.in_folder", &[("folder", &file_name(dir))])
                    }
                    _ => trf(
                        "ready.in_folder",
                        &[(
                            "folder",
                            &jobs::default_output_folder_name(tool).unwrap_or("Downloads"),
                        )],
                    ),
                }
            }
            _ if self.tool.arity() == InputArity::EachFile && self.source_folders_differ() => {
                tr("ready.beside_each_source").to_owned()
            }
            _ => tr("ready.beside_source").to_owned(),
        };
        match self.job_count() {
            1 => trf("ready.summary_one", &[("where", &place)]),
            count => trf("ready.summary", &[("count", &count), ("where", &place)]),
        }
    }
}
